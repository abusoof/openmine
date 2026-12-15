//! Random bytes, SHA-256 and the P-256 device key, through BCrypt.

use super::wide;
use crate::error::{Error, Result};
use std::ffi::c_void;
use std::ptr::{null, null_mut};

type Handle = *mut c_void;

// Built-in algorithm handles of Windows 10 and later. They are never closed.
const SHA256: Handle = 0x41 as Handle;
const ECDSA_P256: Handle = 0x2e1 as Handle;

const SYSTEM_RNG: u32 = 2;
const PRIVATE_BLOB: &str = "ECCPRIVATEBLOB";
/// Magic, key length, X, Y and the private number.
const BLOB_LEN: usize = 8 + 3 * 32;
const PRIVATE_MAGIC: u32 = 0x3253_4345;
const INVALID_SIGNATURE: i32 = 0xc000_a000_u32 as i32;

#[link(name = "bcrypt")]
unsafe extern "system" {
    fn BCryptGenRandom(algorithm: Handle, out: *mut u8, len: u32, flags: u32) -> i32;
    fn BCryptHash(algorithm: Handle, secret: *const u8, secret_len: u32, data: *const u8, len: u32, out: *mut u8, out_len: u32) -> i32;
    fn BCryptGenerateKeyPair(algorithm: Handle, key: *mut Handle, bits: u32, flags: u32) -> i32;
    fn BCryptFinalizeKeyPair(key: Handle, flags: u32) -> i32;
    fn BCryptImportKeyPair(algorithm: Handle, wrap: Handle, kind: *const u16, key: *mut Handle, blob: *const u8, len: u32, flags: u32) -> i32;
    fn BCryptExportKey(key: Handle, wrap: Handle, kind: *const u16, out: *mut u8, len: u32, written: *mut u32, flags: u32) -> i32;
    fn BCryptSignHash(key: Handle, padding: *const c_void, hash: *const u8, hash_len: u32, out: *mut u8, len: u32, written: *mut u32, flags: u32) -> i32;
    fn BCryptVerifySignature(key: Handle, padding: *const c_void, hash: *const u8, hash_len: u32, sig: *const u8, sig_len: u32, flags: u32) -> i32;
    fn BCryptDestroyKey(key: Handle) -> i32;
}

fn check(call: &'static str, status: i32) -> Result<()> {
    if status < 0 { Err(Error::Os { call, code: status as u32 }) } else { Ok(()) }
}

pub fn random<const N: usize>() -> Result<[u8; N]> {
    let mut out = [0; N];
    // SAFETY: the pointer and length describe `out`.
    check("BCryptGenRandom", unsafe { BCryptGenRandom(null_mut(), out.as_mut_ptr(), N as u32, SYSTEM_RNG) })?;
    Ok(out)
}

pub fn sha256(data: &[u8]) -> Result<[u8; 32]> {
    let mut out = [0; 32];
    let len = u32::try_from(data.len()).map_err(|_| Error::Protocol("too much data to hash".into()))?;
    // SAFETY: both pointers and lengths describe live buffers; there is no secret.
    check("BCryptHash", unsafe { BCryptHash(SHA256, null(), 0, data.as_ptr(), len, out.as_mut_ptr(), 32) })?;
    Ok(out)
}

/// The P-256 key that identifies this installation to Xbox and Minecraft.
pub struct DeviceKey(Handle);

// SAFETY: a BCrypt key is not tied to a thread, and it is never changed after it is created.
unsafe impl Send for DeviceKey {}
// SAFETY: as above; signing and exporting only read the key.
unsafe impl Sync for DeviceKey {}

impl Drop for DeviceKey {
    fn drop(&mut self) {
        // SAFETY: the handle is valid and owned by `self`.
        unsafe { BCryptDestroyKey(self.0) };
    }
}

impl DeviceKey {
    pub fn generate() -> Result<DeviceKey> {
        let mut key = null_mut();
        // SAFETY: `key` receives a handle that `DeviceKey` then owns.
        check("BCryptGenerateKeyPair", unsafe { BCryptGenerateKeyPair(ECDSA_P256, &mut key, 256, 0) })?;
        let key = DeviceKey(key);
        // SAFETY: the handle is valid and not finalized yet.
        check("BCryptFinalizeKeyPair", unsafe { BCryptFinalizeKeyPair(key.0, 0) })?;
        Ok(key)
    }

    /// Reads what `to_blob` wrote.
    pub fn from_blob(blob: &[u8]) -> Result<DeviceKey> {
        if blob.len() != BLOB_LEN || blob[..4] != PRIVATE_MAGIC.to_le_bytes() {
            return Err(Error::Protocol("not a device key".into()));
        }
        let mut key = null_mut();
        let kind = wide(PRIVATE_BLOB);
        // SAFETY: `kind` ends with zero, the length describes `blob`, and `DeviceKey` owns the new handle.
        check("BCryptImportKeyPair", unsafe {
            BCryptImportKeyPair(ECDSA_P256, null_mut(), kind.as_ptr(), &mut key, blob.as_ptr(), blob.len() as u32, 0)
        })?;
        Ok(DeviceKey(key))
    }

    /// The whole key, private part included. Only ever stored encrypted.
    pub fn to_blob(&self) -> Result<Vec<u8>> {
        let mut out = vec![0; BLOB_LEN];
        let mut written = 0;
        let kind = wide(PRIVATE_BLOB);
        // SAFETY: `kind` ends with zero and the length describes `out`.
        check("BCryptExportKey", unsafe {
            BCryptExportKey(self.0, null_mut(), kind.as_ptr(), out.as_mut_ptr(), BLOB_LEN as u32, &mut written, 0)
        })?;
        if written as usize == BLOB_LEN { Ok(out) } else { Err(Error::Protocol("the device key has a wrong size".into())) }
    }

    pub fn public_xy(&self) -> Result<([u8; 32], [u8; 32])> {
        let blob = self.to_blob()?;
        let (mut x, mut y) = ([0; 32], [0; 32]);
        x.copy_from_slice(&blob[8..40]);
        y.copy_from_slice(&blob[40..72]);
        Ok((x, y))
    }

    /// ECDSA over SHA-256, as r followed by s.
    pub fn sign(&self, data: &[u8]) -> Result<[u8; 64]> {
        let hash = sha256(data)?;
        let mut out = [0; 64];
        let mut written = 0;
        // SAFETY: the pointers and lengths describe live buffers; ECDSA takes no padding.
        check("BCryptSignHash", unsafe {
            BCryptSignHash(self.0, null(), hash.as_ptr(), 32, out.as_mut_ptr(), 64, &mut written, 0)
        })?;
        if written == 64 { Ok(out) } else { Err(Error::Protocol("the signature has a wrong size".into())) }
    }

    pub fn verify(&self, data: &[u8], signature: &[u8; 64]) -> Result<bool> {
        let hash = sha256(data)?;
        // SAFETY: the pointers and lengths describe live buffers.
        let status = unsafe { BCryptVerifySignature(self.0, null(), hash.as_ptr(), 32, signature.as_ptr(), 64, 0) };
        if status == INVALID_SIGNATURE {
            return Ok(false);
        }
        check("BCryptVerifySignature", status).map(|()| true)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::codec::hex;

    #[test]
    fn sha256_known_vector() {
        assert_eq!(
            hex(&sha256(b"abc").unwrap()),
            "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad"
        );
    }

    #[test]
    fn random_bytes_differ() {
        assert_ne!(random::<16>().unwrap(), random::<16>().unwrap());
    }

    #[test]
    fn key_survives_export_and_import() {
        let a = DeviceKey::generate().unwrap();
        let b = DeviceKey::from_blob(&a.to_blob().unwrap()).unwrap();
        assert_eq!(a.public_xy().unwrap(), b.public_xy().unwrap());
        let sig = b.sign(b"hello").unwrap();
        assert!(a.verify(b"hello", &sig).unwrap());
        assert!(!a.verify(b"hellp", &sig).unwrap());
    }

    #[test]
    fn bad_blob_is_an_error() {
        assert!(DeviceKey::from_blob(&[0; 104]).is_err());
        assert!(DeviceKey::from_blob(&[]).is_err());
    }
}
