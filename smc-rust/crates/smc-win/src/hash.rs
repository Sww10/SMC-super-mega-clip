//! SHA-256 of a file, calculated by Windows.

use std::io::Read;
use std::path::Path;

use windows::Win32::Security::Cryptography::{
    BCryptCreateHash, BCryptDestroyHash, BCryptFinishHash, BCryptHashData, BCRYPT_HASH_HANDLE, BCRYPT_SHA256_ALG_HANDLE,
};

struct Hash(BCRYPT_HASH_HANDLE);

impl Drop for Hash {
    fn drop(&mut self) {
        // SAFETY: a handle we own.
        let _ = unsafe { BCryptDestroyHash(self.0) };
    }
}

/// 64 small hex digits.
pub fn sha256(file: &Path) -> std::io::Result<String> {
    let windows = |e: windows::core::Error| std::io::Error::other(e);
    let mut f = std::fs::File::open(file)?;
    let mut h = Hash(BCRYPT_HASH_HANDLE::default());
    // SAFETY: the handle lives until `h` is dropped; the buffers are passed with their lengths.
    unsafe { BCryptCreateHash(BCRYPT_SHA256_ALG_HANDLE, &mut h.0, None, None, 0).ok().map_err(windows)? };
    let mut buffer = vec![0u8; 256 * 1024];
    loop {
        let n = f.read(&mut buffer)?;
        if n == 0 {
            break;
        }
        unsafe { BCryptHashData(h.0, &buffer[..n], 0).ok().map_err(windows)? };
    }
    let mut out = [0u8; 32];
    unsafe { BCryptFinishHash(h.0, &mut out, 0).ok().map_err(windows)? };
    Ok(out.iter().map(|b| format!("{b:02x}")).collect())
}

#[cfg(test)]
mod tests {
    #[test]
    fn known_value() {
        let file = std::env::temp_dir().join(format!("smc-hash-{}", std::process::id()));
        std::fs::write(&file, "abc").unwrap();
        let got = super::sha256(&file).unwrap();
        std::fs::remove_file(&file).unwrap();
        assert_eq!(got, "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad");
    }
}
