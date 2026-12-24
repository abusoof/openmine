//! Zip files: BDS downloads, `.mcworld`, `.mcpack` and `.mcaddon`. Reads stored and deflated
//! entries (inflate written here, RFC 1951) and writes stored ones. Extraction refuses any path
//! that would leave the target folder.

use crate::error::{Error, Result};
use std::fs::File;
use std::io::{Read, Seek, SeekFrom, Write};
use std::path::{Component, Path, PathBuf};

/// The most entries and bytes one archive may unpack to.
pub const MAX_ENTRIES: usize = 100_000;
pub const MAX_TOTAL: u64 = 4 * 1024 * 1024 * 1024;
/// The most entries this writes into one zip, which counts them in 16 bits.
const MAX_WRITTEN: usize = 0xFFFE;

fn bad(what: &str) -> Error {
    Error::Invalid(format!("The zip file is damaged or not supported: {what}."))
}

fn u16_at(b: &[u8], at: usize) -> u16 {
    u16::from_le_bytes([b[at], b[at + 1]])
}

fn u32_at(b: &[u8], at: usize) -> u32 {
    u32::from_le_bytes([b[at], b[at + 1], b[at + 2], b[at + 3]])
}

const CRC_TABLE: [u32; 256] = {
    let mut table = [0u32; 256];
    let mut i = 0;
    while i < 256 {
        let mut c = i as u32;
        let mut k = 0;
        while k < 8 {
            c = if c & 1 != 0 { 0xEDB8_8320 ^ (c >> 1) } else { c >> 1 };
            k += 1;
        }
        table[i] = c;
        i += 1;
    }
    table
};

pub fn crc32(data: &[u8]) -> u32 {
    crc32_more(0, data)
}

fn crc32_more(crc: u32, data: &[u8]) -> u32 {
    let mut c = !crc;
    for &b in data {
        c = CRC_TABLE[((c ^ b as u32) & 0xFF) as usize] ^ (c >> 8);
    }
    !c
}

#[derive(Clone, Debug)]
pub struct Entry {
    pub name: String,
    method: u16,
    crc: u32,
    pub packed: u64,
    pub size: u64,
    offset: u64,
}

impl Entry {
    pub fn is_dir(&self) -> bool {
        self.name.ends_with('/')
    }
}

pub struct Zip {
    file: File,
    pub entries: Vec<Entry>,
}

impl Zip {
    pub fn open(path: &Path) -> Result<Zip> {
        let mut file = File::open(path).map_err(|e| Error::Invalid(format!("{} cannot be opened: {e}", path.display())))?;
        let len = file.seek(SeekFrom::End(0)).map_err(|_| bad("unreadable"))?;
        let tail_len = len.min(65_557);
        let mut tail = vec![0u8; tail_len as usize];
        file.seek(SeekFrom::Start(len - tail_len)).and_then(|_| file.read_exact(&mut tail)).map_err(|_| bad("unreadable"))?;
        let end = (0..tail.len().saturating_sub(21)).rev().find(|&i| u32_at(&tail, i) == 0x0605_4b50).ok_or_else(|| bad("no end record"))?;
        let count = u16_at(&tail, end + 10) as usize;
        let dir_size = u32_at(&tail, end + 12) as u64;
        let dir_at = u32_at(&tail, end + 16) as u64;
        if dir_at == 0xFFFF_FFFF || count == 0xFFFF {
            return Err(bad("zip64 is not supported"));
        }
        if count > MAX_ENTRIES || dir_at + dir_size > len {
            return Err(bad("too many entries"));
        }
        let mut dir = vec![0u8; dir_size as usize];
        file.seek(SeekFrom::Start(dir_at)).and_then(|_| file.read_exact(&mut dir)).map_err(|_| bad("unreadable directory"))?;
        let mut entries = Vec::with_capacity(count);
        let mut at = 0;
        for _ in 0..count {
            if at + 46 > dir.len() || u32_at(&dir, at) != 0x0201_4b50 {
                return Err(bad("broken directory"));
            }
            let flags = u16_at(&dir, at + 8);
            let method = u16_at(&dir, at + 10);
            let crc = u32_at(&dir, at + 16);
            let packed = u32_at(&dir, at + 20) as u64;
            let size = u32_at(&dir, at + 24) as u64;
            let (name_len, extra_len, comment_len) = (u16_at(&dir, at + 28) as usize, u16_at(&dir, at + 30) as usize, u16_at(&dir, at + 32) as usize);
            let offset = u32_at(&dir, at + 42) as u64;
            if at + 46 + name_len > dir.len() {
                return Err(bad("broken name"));
            }
            if flags & 1 != 0 {
                return Err(bad("encrypted entries"));
            }
            let raw = &dir[at + 46..at + 46 + name_len];
            let name = if flags & 0x800 != 0 { String::from_utf8_lossy(raw).into_owned() } else { raw.iter().map(|&b| b as char).collect() };
            entries.push(Entry { name: name.replace('\\', "/"), method, crc, packed, size, offset });
            at += 46 + name_len + extra_len + comment_len;
        }
        Ok(Zip { file, entries })
    }

    /// The bytes of one entry, checked against its CRC-32.
    pub fn read(&mut self, entry: &Entry) -> Result<Vec<u8>> {
        let mut head = [0u8; 30];
        self.file.seek(SeekFrom::Start(entry.offset)).and_then(|_| self.file.read_exact(&mut head)).map_err(|_| bad("unreadable entry"))?;
        if u32_at(&head, 0) != 0x0403_4b50 {
            return Err(bad("broken entry header"));
        }
        let skip = 30 + u16_at(&head, 26) as u64 + u16_at(&head, 28) as u64;
        let mut packed = vec![0u8; entry.packed as usize];
        self.file.seek(SeekFrom::Start(entry.offset + skip)).and_then(|_| self.file.read_exact(&mut packed)).map_err(|_| bad("unreadable entry data"))?;
        let data = match entry.method {
            0 => packed,
            8 => inflate(&packed, entry.size as usize)?,
            _ => return Err(bad("an unknown compression method")),
        };
        if data.len() as u64 != entry.size || crc32(&data) != entry.crc {
            return Err(bad(&format!("{} does not match its checksum", entry.name)));
        }
        Ok(data)
    }

    /// Unpacks every entry under `to`, or only those under `prefix` (with the prefix cut off).
    pub fn extract(&mut self, to: &Path, prefix: &str) -> Result<()> {
        let total: u64 = self.entries.iter().map(|e| e.size).sum();
        if total > MAX_TOTAL {
            return Err(bad("it unpacks to more than 4 GB"));
        }
        for entry in self.entries.clone() {
            let Some(rest) = entry.name.strip_prefix(prefix) else { continue };
            if rest.is_empty() {
                continue;
            }
            let target = to.join(safe_path(rest)?);
            if entry.is_dir() {
                std::fs::create_dir_all(&target).map_err(|e| Error::Invalid(format!("{} cannot be made: {e}", target.display())))?;
                continue;
            }
            if let Some(parent) = target.parent() {
                std::fs::create_dir_all(parent).map_err(|e| Error::Invalid(format!("{} cannot be made: {e}", parent.display())))?;
            }
            let data = self.read(&entry)?;
            std::fs::write(&target, data).map_err(|e| Error::Invalid(format!("{} cannot be written: {e}", target.display())))?;
        }
        Ok(())
    }

    /// The folder all entries share, like `My World/`, or "" when they sit at the top.
    pub fn common_folder(&self) -> String {
        let first = self.entries.iter().find_map(|e| e.name.split_once('/').map(|(top, _)| format!("{top}/")));
        match first {
            Some(top) if self.entries.iter().all(|e| e.name.starts_with(&top)) => top,
            _ => String::new(),
        }
    }

    pub fn find(&self, name: &str) -> Option<Entry> {
        self.entries.iter().find(|e| e.name.eq_ignore_ascii_case(name)).cloned()
    }
}

/// A relative path inside the archive, or an error if it could point outside the target.
fn safe_path(name: &str) -> Result<PathBuf> {
    let trimmed = name.trim_end_matches('/');
    if trimmed.is_empty() || trimmed.contains(':') || trimmed.starts_with('/') {
        return Err(bad(&format!("the unsafe path {name}")));
    }
    let path = PathBuf::from(trimmed);
    if path.components().any(|c| !matches!(c, Component::Normal(_))) {
        return Err(bad(&format!("the unsafe path {name}")));
    }
    Ok(path)
}

/// Writes a zip of stored (uncompressed) entries: `(name in the zip, file on disk)`.
pub fn write(to: &Path, files: &[(String, PathBuf)]) -> Result<()> {
    write_with(to, files, |path| read_whole(path))
}

/// How long [`write`] makes a zip of files with these names and sizes.
pub fn written_size<'a>(files: impl IntoIterator<Item = (&'a str, u64)>) -> u64 {
    // Two heads with the name in each, and the end record.
    files.into_iter().map(|(name, size)| 30 + 46 + 2 * name.len() as u64 + size).sum::<u64>() + 22
}

/// The bytes of a file that goes into a zip.
pub fn read_whole(path: &Path) -> Result<Vec<u8>> {
    std::fs::read(path).map_err(|e| Error::Invalid(format!("{} cannot be read: {e}", path.display())))
}

/// Like [`write`], with the bytes of each entry from `read`. The zip is safe on the disk when
/// this returns.
pub fn write_with<T>(to: &Path, files: &[(String, T)], mut read: impl FnMut(&T) -> Result<Vec<u8>>) -> Result<()> {
    let fail = |e: std::io::Error| Error::Invalid(format!("{} cannot be written: {e}", to.display()));
    let too_big = || Error::Invalid("The world is too big for a .mcworld file (over 4 GB).".into());
    if files.len() > MAX_WRITTEN {
        return Err(Error::Invalid(format!("{} cannot be written: it would hold too many files.", to.display())));
    }
    let mut out = std::io::BufWriter::new(File::create(to).map_err(fail)?);
    let mut central = Vec::new();
    let mut at: u64 = 0;
    for (name, from) in files {
        let data = read(from)?;
        if data.len() as u64 >= 0xFFFF_FFFF || at >= 0xFFFF_FFFF {
            return Err(too_big());
        }
        let crc = crc32(&data);
        let name_bytes = name.as_bytes();
        let mut head = Vec::with_capacity(30 + name_bytes.len());
        head.extend_from_slice(&0x0403_4b50u32.to_le_bytes());
        head.extend_from_slice(&[20, 0, 0, 8, 0, 0, 0, 0, 0x21, 0]);
        head.extend_from_slice(&crc.to_le_bytes());
        head.extend_from_slice(&(data.len() as u32).to_le_bytes());
        head.extend_from_slice(&(data.len() as u32).to_le_bytes());
        head.extend_from_slice(&(name_bytes.len() as u16).to_le_bytes());
        head.extend_from_slice(&0u16.to_le_bytes());
        head.extend_from_slice(name_bytes);
        out.write_all(&head).and_then(|_| out.write_all(&data)).map_err(fail)?;
        central.extend_from_slice(&0x0201_4b50u32.to_le_bytes());
        central.extend_from_slice(&[20, 0, 20, 0, 0, 8, 0, 0, 0, 0, 0x21, 0]);
        central.extend_from_slice(&crc.to_le_bytes());
        central.extend_from_slice(&(data.len() as u32).to_le_bytes());
        central.extend_from_slice(&(data.len() as u32).to_le_bytes());
        central.extend_from_slice(&(name_bytes.len() as u16).to_le_bytes());
        central.extend_from_slice(&[0; 12]);
        central.extend_from_slice(&(at as u32).to_le_bytes());
        central.extend_from_slice(name_bytes);
        at += head.len() as u64 + data.len() as u64;
    }
    if at >= 0xFFFF_FFFF {
        return Err(too_big());
    }
    let mut end = Vec::new();
    end.extend_from_slice(&0x0605_4b50u32.to_le_bytes());
    end.extend_from_slice(&[0; 4]);
    end.extend_from_slice(&(files.len() as u16).to_le_bytes());
    end.extend_from_slice(&(files.len() as u16).to_le_bytes());
    end.extend_from_slice(&(central.len() as u32).to_le_bytes());
    end.extend_from_slice(&(at as u32).to_le_bytes());
    end.extend_from_slice(&0u16.to_le_bytes());
    out.write_all(&central).and_then(|_| out.write_all(&end)).and_then(|_| out.flush()).and_then(|_| out.get_ref().sync_all()).map_err(fail)
}

/// Every file under `dir`, named by its path from `dir` with `/`, for `write`.
pub fn files_under(dir: &Path, prefix: &str) -> Result<Vec<(String, PathBuf)>> {
    let mut found = Vec::new();
    let mut stack = vec![(dir.to_path_buf(), prefix.to_string())];
    while let Some((at, name)) = stack.pop() {
        let read = std::fs::read_dir(&at).map_err(|e| Error::Invalid(format!("{} cannot be read: {e}", at.display())))?;
        for item in read.flatten() {
            let child = format!("{name}{}", item.file_name().to_string_lossy());
            let path = item.path();
            if path.is_dir() {
                stack.push((path, format!("{child}/")));
            } else {
                found.push((child, path));
            }
        }
    }
    found.sort();
    Ok(found)
}

struct Bits<'a> {
    data: &'a [u8],
    at: usize,
    bit: u32,
    held: u32,
}

impl Bits<'_> {
    fn need(&mut self, n: u32) -> Result<u32> {
        while self.held < n {
            let byte = *self.data.get(self.at).ok_or_else(|| bad("the data ends early"))?;
            self.at += 1;
            self.bit |= (byte as u32) << self.held;
            self.held += 8;
        }
        let value = self.bit & ((1u32 << n) - 1);
        self.bit >>= n;
        self.held -= n;
        Ok(value)
    }
}

/// A canonical Huffman code: how many codes of each length, then the symbols in order.
struct Huffman {
    counts: [u16; 16],
    symbols: Vec<u16>,
}

impl Huffman {
    fn new(lengths: &[u8]) -> Result<Huffman> {
        let mut counts = [0u16; 16];
        for &l in lengths {
            counts[l as usize] += 1;
        }
        counts[0] = 0;
        let mut offsets = [0u16; 16];
        for i in 1..16 {
            offsets[i] = offsets[i - 1] + counts[i - 1];
        }
        let mut symbols = vec![0u16; lengths.len()];
        for (symbol, &l) in lengths.iter().enumerate() {
            if l != 0 {
                symbols[offsets[l as usize] as usize] = symbol as u16;
                offsets[l as usize] += 1;
            }
        }
        Ok(Huffman { counts, symbols })
    }

    fn decode(&self, bits: &mut Bits) -> Result<u16> {
        let (mut code, mut first, mut index) = (0i32, 0i32, 0i32);
        for len in 1..16 {
            code |= bits.need(1)? as i32;
            let count = self.counts[len] as i32;
            if code - count < first {
                return self.symbols.get((index + code - first) as usize).copied().ok_or_else(|| bad("a bad code"));
            }
            index += count;
            first += count;
            first <<= 1;
            code <<= 1;
        }
        Err(bad("a bad code"))
    }
}

const LENGTH_BASE: [u16; 29] = [3, 4, 5, 6, 7, 8, 9, 10, 11, 13, 15, 17, 19, 23, 27, 31, 35, 43, 51, 59, 67, 83, 99, 115, 131, 163, 195, 227, 258];
const LENGTH_EXTRA: [u8; 29] = [0, 0, 0, 0, 0, 0, 0, 0, 1, 1, 1, 1, 2, 2, 2, 2, 3, 3, 3, 3, 4, 4, 4, 4, 5, 5, 5, 5, 0];
const DIST_BASE: [u16; 30] = [1, 2, 3, 4, 5, 7, 9, 13, 17, 25, 33, 49, 65, 97, 129, 193, 257, 385, 513, 769, 1025, 1537, 2049, 3073, 4097, 6145, 8193, 12289, 16385, 24577];
const DIST_EXTRA: [u8; 30] = [0, 0, 0, 0, 1, 1, 2, 2, 3, 3, 4, 4, 5, 5, 6, 6, 7, 7, 8, 8, 9, 9, 10, 10, 11, 11, 12, 12, 13, 13];
const ORDER: [usize; 19] = [16, 17, 18, 0, 8, 7, 9, 6, 10, 5, 11, 4, 12, 3, 13, 2, 14, 1, 15];

/// Raw deflate data to at most `limit` bytes.
pub fn inflate(data: &[u8], limit: usize) -> Result<Vec<u8>> {
    let mut out: Vec<u8> = Vec::with_capacity(limit);
    let mut bits = Bits { data, at: 0, bit: 0, held: 0 };
    loop {
        let last = bits.need(1)? == 1;
        match bits.need(2)? {
            0 => {
                bits.bit = 0;
                bits.held = 0;
                if bits.at + 4 > data.len() {
                    return Err(bad("the data ends early"));
                }
                let len = u16_at(data, bits.at) as usize;
                bits.at += 4;
                let block = data.get(bits.at..bits.at + len).ok_or_else(|| bad("the data ends early"))?;
                out.extend_from_slice(block);
                bits.at += len;
            }
            1 => {
                let mut lengths = [0u8; 288];
                lengths[..144].fill(8);
                lengths[144..256].fill(9);
                lengths[256..280].fill(7);
                lengths[280..].fill(8);
                let lit = Huffman::new(&lengths)?;
                let dist = Huffman::new(&[5u8; 30])?;
                codes(&mut bits, &mut out, &lit, &dist, limit)?;
            }
            2 => {
                let nlen = bits.need(5)? as usize + 257;
                let ndist = bits.need(5)? as usize + 1;
                let ncode = bits.need(4)? as usize + 4;
                let mut code_lengths = [0u8; 19];
                for &i in ORDER.iter().take(ncode) {
                    code_lengths[i] = bits.need(3)? as u8;
                }
                let code = Huffman::new(&code_lengths)?;
                let mut lengths = vec![0u8; nlen + ndist];
                let mut i = 0;
                while i < nlen + ndist {
                    let symbol = code.decode(&mut bits)?;
                    let (value, repeat) = match symbol {
                        0..=15 => (symbol as u8, 1),
                        16 => (*lengths.get(i.wrapping_sub(1)).filter(|_| i > 0).ok_or_else(|| bad("a bad repeat"))?, 3 + bits.need(2)? as usize),
                        17 => (0, 3 + bits.need(3)? as usize),
                        _ => (0, 11 + bits.need(7)? as usize),
                    };
                    if i + repeat > lengths.len() {
                        return Err(bad("a bad repeat"));
                    }
                    lengths[i..i + repeat].fill(value);
                    i += repeat;
                }
                let lit = Huffman::new(&lengths[..nlen])?;
                let dist = Huffman::new(&lengths[nlen..])?;
                codes(&mut bits, &mut out, &lit, &dist, limit)?;
            }
            _ => return Err(bad("a bad block type")),
        }
        if out.len() > limit {
            return Err(bad("it is bigger than it says"));
        }
        if last {
            return Ok(out);
        }
    }
}

fn codes(bits: &mut Bits, out: &mut Vec<u8>, lit: &Huffman, dist: &Huffman, limit: usize) -> Result<()> {
    loop {
        let symbol = lit.decode(bits)?;
        match symbol {
            0..=255 => out.push(symbol as u8),
            256 => return Ok(()),
            _ => {
                let i = (symbol - 257) as usize;
                if i >= 29 {
                    return Err(bad("a bad length"));
                }
                let len = LENGTH_BASE[i] as usize + bits.need(LENGTH_EXTRA[i] as u32)? as usize;
                let d = dist.decode(bits)? as usize;
                if d >= 30 {
                    return Err(bad("a bad distance"));
                }
                let back = DIST_BASE[d] as usize + bits.need(DIST_EXTRA[d] as u32)? as usize;
                if back > out.len() || out.len() + len > limit + 258 {
                    return Err(bad("a bad distance"));
                }
                let start = out.len() - back;
                for k in 0..len {
                    let b = out[start + k];
                    out.push(b);
                }
            }
        }
    }
}
