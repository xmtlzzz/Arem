use std::fmt::Write;
use std::io::Read;
use std::os::windows::fs::{MetadataExt, OpenOptionsExt};
use windows::Win32::Security::Cryptography::{
    BCRYPT_HASH_HANDLE, BCRYPT_SHA256_ALG_HANDLE, BCryptCreateHash, BCryptDestroyHash,
    BCryptFinishHash, BCryptHashData,
};

use super::{
    FILE_ATTRIBUTE_REPARSE_POINT, FILE_FLAG_OPEN_REPARSE_POINT, FILE_SHARE_READ, OpenOptions,
    WinError, dialog, validate_source,
};

struct Hash(BCRYPT_HASH_HANDLE);
impl Drop for Hash {
    fn drop(&mut self) {
        let _ = unsafe { BCryptDestroyHash(self.0) };
    }
}

pub(super) fn sha256(path: &str) -> Result<String, WinError> {
    validate_source(path)?;
    let mut input = OpenOptions::new()
        .read(true)
        .share_mode(FILE_SHARE_READ.0)
        .custom_flags(FILE_FLAG_OPEN_REPARSE_POINT.0)
        .open(path)?;
    let metadata = input.metadata()?;
    if !metadata.is_file() || metadata.file_attributes() & FILE_ATTRIBUTE_REPARSE_POINT.0 != 0 {
        return Err(WinError::InvalidInput(
            "Regular files only / 仅支持普通文件",
        ));
    }
    let mut raw = BCRYPT_HASH_HANDLE::default();
    unsafe { BCryptCreateHash(BCRYPT_SHA256_ALG_HANDLE, &mut raw, None, None, 0).ok()? };
    let hash = Hash(raw);
    let mut chunk = vec![0; 128 * 1024];
    loop {
        let n = input.read(&mut chunk)?;
        if n == 0 {
            break;
        }
        unsafe { BCryptHashData(hash.0, &chunk[..n], 0).ok()? };
    }
    let mut digest = [0u8; 32];
    unsafe { BCryptFinishHash(hash.0, &mut digest, 0).ok()? };
    let mut hex = String::with_capacity(64);
    for byte in digest {
        write!(hex, "{byte:02x}").unwrap();
    }
    Ok(hex)
}

pub(super) fn show(paths: &[String]) -> Result<(), WinError> {
    let mut text = String::new();
    for path in paths {
        let digest = sha256(path).map_err(|e| std::io::Error::other(format!("{path}\n{e}")))?;
        write!(text, "{digest}  {path}\r\n").unwrap();
    }
    if dialog::review_hashes(&text)? {
        crate::set_clipboard_text(&text)?;
    }
    Ok(())
}
