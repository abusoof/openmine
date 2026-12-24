//! Bedrock's `level.dat`: an 8-byte header (version, length; u32 little-endian) and one
//! little-endian NBT compound. Read and written whole, so tags we do not know survive.

use crate::error::{Error, Result};

#[derive(Debug, Clone, PartialEq)]
pub enum Tag {
    End,
    Byte(i8),
    Short(i16),
    Int(i32),
    Long(i64),
    Float(f32),
    Double(f64),
    ByteArray(Vec<i8>),
    String(String),
    /// The element type's id, and the elements.
    List(u8, Vec<Tag>),
    Compound(Vec<(String, Tag)>),
    IntArray(Vec<i32>),
    LongArray(Vec<i64>),
}

impl Tag {
    fn id(&self) -> u8 {
        match self {
            Tag::End => 0,
            Tag::Byte(_) => 1,
            Tag::Short(_) => 2,
            Tag::Int(_) => 3,
            Tag::Long(_) => 4,
            Tag::Float(_) => 5,
            Tag::Double(_) => 6,
            Tag::ByteArray(_) => 7,
            Tag::String(_) => 8,
            Tag::List(..) => 9,
            Tag::Compound(_) => 10,
            Tag::IntArray(_) => 11,
            Tag::LongArray(_) => 12,
        }
    }
}

#[derive(Debug, Clone, PartialEq)]
pub struct LevelDat {
    pub version: u32,
    /// The root compound's name, usually empty.
    pub name: String,
    pub root: Vec<(String, Tag)>,
}

/// A game rule's value: rules saved as a byte are on or off, rules saved as an int are numbers.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Rule {
    Bool(bool),
    Int(i32),
}

const MAX_DEPTH: usize = 64;
const ROLE: &str = "playerPermissionsLevel";

fn damaged() -> Error {
    Error::Invalid("level.dat is damaged. Nothing was changed.".into())
}

struct Reader<'a> {
    bytes: &'a [u8],
    at: usize,
}

impl<'a> Reader<'a> {
    fn left(&self) -> usize {
        self.bytes.len() - self.at
    }

    fn take(&mut self, count: usize) -> Result<&'a [u8]> {
        if count > self.left() {
            return Err(damaged());
        }
        let part = &self.bytes[self.at..self.at + count];
        self.at += count;
        Ok(part)
    }

    fn array<const N: usize>(&mut self) -> Result<[u8; N]> {
        Ok(self.take(N)?.try_into().expect("took N bytes"))
    }

    fn u8(&mut self) -> Result<u8> {
        Ok(self.take(1)?[0])
    }

    /// An array or list length: not negative, and not more items of `size` bytes than are left.
    fn count(&mut self, size: usize) -> Result<usize> {
        let count = usize::try_from(i32::from_le_bytes(self.array()?)).map_err(|_| damaged())?;
        if count.saturating_mul(size) > self.left() {
            return Err(damaged());
        }
        Ok(count)
    }

    fn string(&mut self) -> Result<String> {
        let length = u16::from_le_bytes(self.array()?) as usize;
        String::from_utf8(self.take(length)?.to_vec()).map_err(|_| damaged())
    }

    fn payload(&mut self, id: u8, depth: usize) -> Result<Tag> {
        if depth > MAX_DEPTH {
            return Err(damaged());
        }
        Ok(match id {
            1 => Tag::Byte(i8::from_le_bytes(self.array()?)),
            2 => Tag::Short(i16::from_le_bytes(self.array()?)),
            3 => Tag::Int(i32::from_le_bytes(self.array()?)),
            4 => Tag::Long(i64::from_le_bytes(self.array()?)),
            5 => Tag::Float(f32::from_le_bytes(self.array()?)),
            6 => Tag::Double(f64::from_le_bytes(self.array()?)),
            7 => {
                let count = self.count(1)?;
                Tag::ByteArray(self.take(count)?.iter().map(|b| *b as i8).collect())
            }
            8 => Tag::String(self.string()?),
            9 => {
                let element = self.u8()?;
                let count = self.count(1)?;
                if element == 0 && count > 0 || element > 12 {
                    return Err(damaged());
                }
                let items = (0..count).map(|_| self.payload(element, depth + 1)).collect::<Result<_>>()?;
                Tag::List(element, items)
            }
            10 => {
                let mut fields = Vec::new();
                loop {
                    let id = self.u8()?;
                    if id == 0 {
                        break;
                    }
                    let name = self.string()?;
                    fields.push((name, self.payload(id, depth + 1)?));
                }
                Tag::Compound(fields)
            }
            11 => {
                let count = self.count(4)?;
                Tag::IntArray((0..count).map(|_| self.array().map(i32::from_le_bytes)).collect::<Result<_>>()?)
            }
            12 => {
                let count = self.count(8)?;
                Tag::LongArray((0..count).map(|_| self.array().map(i64::from_le_bytes)).collect::<Result<_>>()?)
            }
            _ => return Err(damaged()),
        })
    }
}

pub fn read_level_dat(bytes: &[u8]) -> Result<LevelDat> {
    let mut reader = Reader { bytes, at: 0 };
    let version = u32::from_le_bytes(reader.array()?);
    let length = u32::from_le_bytes(reader.array()?) as usize;
    if length != reader.left() || reader.u8()? != 10 {
        return Err(damaged());
    }
    let name = reader.string()?;
    let Tag::Compound(root) = reader.payload(10, 0)? else { unreachable!("id 10 is a compound") };
    if reader.left() != 0 {
        return Err(damaged());
    }
    Ok(LevelDat { version, name, root })
}

fn put_string(out: &mut Vec<u8>, text: &str) {
    // Names and texts in level.dat are short; a longer one would not load in the game either.
    let bytes = &text.as_bytes()[..text.len().min(u16::MAX as usize)];
    out.extend((bytes.len() as u16).to_le_bytes());
    out.extend(bytes);
}

fn put_count(out: &mut Vec<u8>, count: usize) {
    out.extend(i32::try_from(count).unwrap_or(i32::MAX).to_le_bytes());
}

fn put_payload(out: &mut Vec<u8>, tag: &Tag) {
    match tag {
        Tag::End => {}
        Tag::Byte(v) => out.extend(v.to_le_bytes()),
        Tag::Short(v) => out.extend(v.to_le_bytes()),
        Tag::Int(v) => out.extend(v.to_le_bytes()),
        Tag::Long(v) => out.extend(v.to_le_bytes()),
        Tag::Float(v) => out.extend(v.to_le_bytes()),
        Tag::Double(v) => out.extend(v.to_le_bytes()),
        Tag::ByteArray(items) => {
            put_count(out, items.len());
            out.extend(items.iter().map(|b| *b as u8));
        }
        Tag::String(text) => put_string(out, text),
        Tag::List(element, items) => {
            out.push(*element);
            put_count(out, items.len());
            items.iter().for_each(|item| put_payload(out, item));
        }
        Tag::Compound(fields) => {
            for (name, tag) in fields {
                out.push(tag.id());
                put_string(out, name);
                put_payload(out, tag);
            }
            out.push(0);
        }
        Tag::IntArray(items) => {
            put_count(out, items.len());
            items.iter().for_each(|v| out.extend(v.to_le_bytes()));
        }
        Tag::LongArray(items) => {
            put_count(out, items.len());
            items.iter().for_each(|v| out.extend(v.to_le_bytes()));
        }
    }
}

pub fn write_level_dat(dat: &LevelDat) -> Vec<u8> {
    let mut body = vec![10];
    put_string(&mut body, &dat.name);
    for (name, tag) in &dat.root {
        body.push(tag.id());
        put_string(&mut body, name);
        put_payload(&mut body, tag);
    }
    body.push(0);
    let mut out = Vec::with_capacity(body.len() + 8);
    out.extend(dat.version.to_le_bytes());
    out.extend((body.len() as u32).to_le_bytes());
    out.extend(body);
    out
}

fn is_rule_name(name: &str) -> bool {
    !name.is_empty() && name.bytes().all(|b| b.is_ascii_lowercase())
}

/// Every game rule saved in the file: the top-level bytes and ints whose names are all lowercase
/// letters, in the file's order.
pub fn game_rules(dat: &LevelDat) -> Vec<(String, Rule)> {
    dat.root
        .iter()
        .filter(|(name, _)| is_rule_name(name))
        .filter_map(|(name, tag)| match tag {
            Tag::Byte(v) => Some((name.clone(), Rule::Bool(*v != 0))),
            Tag::Int(v) => Some((name.clone(), Rule::Int(*v))),
            _ => None,
        })
        .collect()
}

/// Changes a rule the file already has, keeping its type.
pub fn set_rule(dat: &mut LevelDat, name: &str, rule: Rule) -> Result<()> {
    let found = dat.root.iter_mut().find(|(n, tag)| n == name && is_rule_name(n) && matches!(tag, Tag::Byte(_) | Tag::Int(_)));
    let Some((_, tag)) = found else { return Err(Error::Invalid(format!("This world has no rule {name}."))) };
    match (tag, rule) {
        (Tag::Byte(v), Rule::Bool(on)) => *v = i8::from(on),
        (Tag::Int(v), Rule::Int(number)) => *v = number,
        (Tag::Byte(_), Rule::Int(_)) => return Err(Error::Invalid(format!("{name} is on or off, not a number."))),
        _ => return Err(Error::Invalid(format!("{name} is a number, not on or off."))),
    }
    Ok(())
}

/// The role new players get: 0 Visitor, 1 Member, 2 Operator.
pub fn default_role(dat: &LevelDat) -> Option<i32> {
    dat.root.iter().find_map(|(name, tag)| match tag {
        Tag::Int(v) if name == ROLE => Some(*v),
        _ => None,
    })
}

/// Whether experiment `key` of `experiments` is on, like `gametest` (Beta APIs) or
/// `offhand_parity` (Off-hand Parity).
pub fn experiment(dat: &LevelDat, key: &str) -> bool {
    dat.root.iter().any(|(name, tag)| match tag {
        Tag::Compound(items) if name == "experiments" => items.iter().any(|(n, t)| n == key && matches!(t, Tag::Byte(1))),
        _ => false,
    })
}

/// Turns experiment `key` on or off. A world that used one stays marked, as Minecraft marks it.
pub fn set_experiment(dat: &mut LevelDat, key: &str, on: bool) {
    let at = match dat.root.iter().position(|(name, tag)| name == "experiments" && matches!(tag, Tag::Compound(_))) {
        Some(at) => at,
        None => {
            dat.root.push(("experiments".into(), Tag::Compound(Vec::new())));
            dat.root.len() - 1
        }
    };
    if let Tag::Compound(items) = &mut dat.root[at].1 {
        items.retain(|(n, _)| n != key);
        items.push((key.into(), Tag::Byte(i8::from(on))));
        if on {
            for mark in ["experiments_ever_used", "saved_with_toggled_experiments"] {
                items.retain(|(n, _)| n != mark);
                items.push((mark.into(), Tag::Byte(1)));
            }
        }
    }
}

/// Whether the Beta APIs experiment (`experiments.gametest`) is on.
pub fn beta_apis(dat: &LevelDat) -> bool {
    experiment(dat, "gametest")
}

/// Turns the Beta APIs experiment on.
pub fn set_beta_apis(dat: &mut LevelDat) {
    set_experiment(dat, "gametest", true);
}

pub fn set_default_role(dat: &mut LevelDat, level: i32) {
    match dat.root.iter_mut().find(|(name, _)| name == ROLE) {
        Some((_, tag)) => *tag = Tag::Int(level),
        None => dat.root.push((ROLE.into(), Tag::Int(level))),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Every tag type, nested lists and compounds, rules and other tags.
    fn sample() -> LevelDat {
        let inner = Tag::Compound(vec![("deep".into(), Tag::List(10, vec![Tag::Compound(vec![("x".into(), Tag::Long(-5))]), Tag::Compound(Vec::new())]))]);
        LevelDat {
            version: 10,
            name: String::new(),
            root: vec![
                ("keepinventory".into(), Tag::Byte(0)),
                ("pvp".into(), Tag::Byte(1)),
                ("randomtickspeed".into(), Tag::Int(1)),
                ("LevelName".into(), Tag::String("Mountainvalley عالم".into())),
                ("playerPermissionsLevel".into(), Tag::Int(1)),
                ("SpawnX".into(), Tag::Int(-12)),
                ("lightningLevel".into(), Tag::Float(0.25)),
                ("rainTime".into(), Tag::Short(-3)),
                ("Time".into(), Tag::Long(1 << 40)),
                ("weight".into(), Tag::Double(-2.5)),
                ("bytes".into(), Tag::ByteArray(vec![-1, 0, 7])),
                ("ints".into(), Tag::IntArray(vec![i32::MIN, 0, 9])),
                ("longs".into(), Tag::LongArray(vec![i64::MAX])),
                ("empty".into(), Tag::List(0, Vec::new())),
                ("names".into(), Tag::List(8, vec![Tag::String("a".into()), Tag::String(String::new())])),
                ("nested".into(), Tag::List(9, vec![Tag::List(1, vec![Tag::Byte(3)])])),
                ("experiments".into(), inner),
                ("abilities".into(), Tag::Compound(vec![("mayfly".into(), Tag::Byte(0))])),
            ],
        }
    }

    #[test]
    fn unknown_tags_survive_a_round_trip() {
        let bytes = write_level_dat(&sample());
        assert_eq!(u32::from_le_bytes(bytes[4..8].try_into().unwrap()) as usize, bytes.len() - 8, "the header holds the length");
        let read = read_level_dat(&bytes).unwrap();
        assert_eq!(read, sample());
        assert_eq!(write_level_dat(&read), bytes);
    }

    #[test]
    fn a_short_file_is_refused() {
        let bytes = write_level_dat(&sample());
        for end in 0..bytes.len() {
            let error = read_level_dat(&bytes[..end]).unwrap_err();
            assert_eq!(error.to_string(), "level.dat is damaged. Nothing was changed.", "cut at {end}");
        }
        let mut longer = bytes.clone();
        longer.push(0);
        assert!(read_level_dat(&longer).is_err(), "bytes after the end");
        let mut huge = bytes.clone();
        let at = bytes.windows(5).position(|w| w == b"bytes").unwrap() + 5;
        huge[at..at + 4].copy_from_slice(&i32::MAX.to_le_bytes());
        assert!(read_level_dat(&huge).is_err(), "an array longer than the file");
    }

    #[test]
    fn deep_nesting_is_refused() {
        let mut tag = Tag::Compound(Vec::new());
        for _ in 0..70 {
            tag = Tag::Compound(vec![("a".into(), tag)]);
        }
        let bytes = write_level_dat(&LevelDat { version: 10, name: String::new(), root: vec![("a".into(), tag)] });
        assert!(read_level_dat(&bytes).is_err());
    }

    #[test]
    fn rules_are_the_lowercase_bytes_and_ints() {
        let rules = game_rules(&sample());
        assert_eq!(rules, [("keepinventory".to_string(), Rule::Bool(false)), ("pvp".into(), Rule::Bool(true)), ("randomtickspeed".into(), Rule::Int(1))]);
        let known = [
            "commandblockoutput", "dodaylightcycle", "keepinventory", "mobgriefing", "pvp", "randomtickspeed", "showcoordinates",
            "playerssleepingpercentage", "spawnradius", "tntexplodes", "doweathercycle", "naturalregeneration", "falldamage",
        ];
        let root = known.iter().map(|k| (k.to_string(), if k.ends_with("speed") || k.ends_with("percentage") || k.ends_with("radius") { Tag::Int(3) } else { Tag::Byte(1) })).collect();
        let rules = game_rules(&LevelDat { version: 10, name: String::new(), root });
        assert_eq!(rules.len(), known.len(), "none goes missing");
        assert_eq!(default_role(&sample()), Some(1));
    }

    #[test]
    fn set_rule_changes_only_that_tag() {
        let before = write_level_dat(&sample());
        let mut dat = sample();
        set_rule(&mut dat, "keepinventory", Rule::Bool(true)).unwrap();
        let after = write_level_dat(&dat);
        assert_eq!(before.len(), after.len());
        let differ: Vec<usize> = (0..before.len()).filter(|i| before[*i] != after[*i]).collect();
        assert_eq!(differ.len(), 1, "one byte changes");
        assert_eq!(set_rule(&mut dat, "nosuchrule", Rule::Bool(true)).unwrap_err().to_string(), "This world has no rule nosuchrule.");
        assert_eq!(set_rule(&mut dat, "SpawnX", Rule::Int(1)).unwrap_err().to_string(), "This world has no rule SpawnX.");
        assert_eq!(set_rule(&mut dat, "pvp", Rule::Int(4)).unwrap_err().to_string(), "pvp is on or off, not a number.");
        assert_eq!(set_rule(&mut dat, "randomtickspeed", Rule::Bool(true)).unwrap_err().to_string(), "randomtickspeed is a number, not on or off.");
        set_rule(&mut dat, "randomtickspeed", Rule::Int(3)).unwrap();
        assert!(game_rules(&dat).contains(&("randomtickspeed".into(), Rule::Int(3))));
        set_default_role(&mut dat, 2);
        assert_eq!(default_role(&dat), Some(2));
        let mut bare = LevelDat { version: 10, name: String::new(), root: Vec::new() };
        assert_eq!(default_role(&bare), None);
        set_default_role(&mut bare, 1);
        assert_eq!(default_role(&bare), Some(1));
    }

    /// Run by hand against a real world: `OC24_LEVEL_DAT=<path> cargo test -- --ignored real_level_dat`.
    /// It only reads the file.
    #[test]
    #[ignore]
    fn a_real_level_dat_round_trips() {
        let path = std::env::var("OC24_LEVEL_DAT").expect("set OC24_LEVEL_DAT");
        let bytes = std::fs::read(path).unwrap();
        let dat = read_level_dat(&bytes).unwrap();
        assert_eq!(write_level_dat(&dat), bytes);
        println!("rules: {:?}\ndefault role: {:?}", game_rules(&dat), default_role(&dat));
    }
}
