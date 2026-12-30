// SPDX-License-Identifier: GPL-3.0-or-later
//! noCUE has its own release key. No key from the update feed is trusted.
use std::{ffi::c_void, path::Path, ptr::null_mut};
use windows::{
    Win32::{Security::Cryptography::*, Storage::FileSystem::*},
    core::{HSTRING, w},
};

const PUBLIC: &[u8; 72] = include_bytes!("../../assets/update-key.bin");
const BAD_SIG: &str = "The installer does not have a valid noCUE signature. Nothing was installed.";
const BAD_VERSION: &str = "The signed installer version does not match the release. Nothing was installed.";

/// ECDSA P-256 over the SHA-256 of the exact installer. CNG expects two 32-byte integers.
pub(crate) fn verify_update(hash: &[u8; 32], signature: &[u8]) -> Result<(), String> {
    if signature.len() != 64 {
        return Err(BAD_SIG.into());
    }
    let mut key = BCRYPT_KEY_HANDLE::default();
    // SAFETY: the OS provides the algorithm pseudo-handle. The embedded public blob,
    // hash and signature are bounded and live throughout these synchronous calls.
    // Only the successfully imported key belongs to us and is destroyed exactly once.
    unsafe {
        BCryptImportKeyPair(BCRYPT_ECDSA_P256_ALG_HANDLE, None, BCRYPT_ECCPUBLIC_BLOB, &mut key, PUBLIC, 0)
            .ok()
            .map_err(|_| "Windows could not load the noCUE update key.")?;
        let result = BCryptVerifySignature(key, None, hash, signature, BCRYPT_FLAGS(0));
        let _ = BCryptDestroyKey(key);
        result.ok().map_err(|_| BAD_SIG.into())
    }
}

/// The caller keeps the signed file locked. Prevent a valid older installer from
/// being advertised under a newer tag. Read the fixed fields, independent of locale.
pub(crate) fn check_update_version(path: &Path, version: &str) -> Result<(), String> {
    if !path.is_absolute() {
        return Err(BAD_VERSION.into());
    }
    let path = HSTRING::from(path.as_os_str());
    // SAFETY: the NUL-terminated file name lives across both calls. Storage is aligned
    // for DWORDs and rounded up to hold all bytes requested by the OS.
    let size = unsafe { GetFileVersionInfoSizeW(&path, None) };
    if !(1..=1024 * 1024).contains(&size) {
        return Err(BAD_VERSION.into());
    }
    let mut data = vec![0u32; (size as usize).div_ceil(4)];
    let mut value: *mut c_void = null_mut();
    let mut len = 0;
    // SAFETY: the buffer has at least size bytes, and the query uses the same
    // unmodified buffer. Both out parameters live through the synchronous query.
    unsafe {
        GetFileVersionInfoW(&path, None, size, data.as_mut_ptr().cast()).map_err(|_| BAD_VERSION)?;
        VerQueryValueW(data.as_ptr().cast(), w!("\\"), &mut value, &mut len).ok().map_err(|_| BAD_VERSION)?;
    }
    let width = size_of::<VS_FIXEDFILEINFO>();
    let offset = (value as usize).checked_sub(data.as_ptr() as usize).ok_or(BAD_VERSION)?;
    if (len as usize) < width || offset.checked_add(width).is_none_or(|end| end > size as usize) {
        return Err(BAD_VERSION.into());
    }
    // SAFETY: the root query returns a VS_FIXEDFILEINFO made entirely of integer
    // fields. We checked the full range in the live initialized buffer above.
    let info = unsafe { value.cast::<VS_FIXEDFILEINFO>().read_unaligned() };
    let (ms, ls) = (info.dwProductVersionMS, info.dwProductVersionLS);
    if info.dwSignature != 0xFEEF04BD
        || (info.dwFileVersionMS, info.dwFileVersionLS) != (ms, ls)
        || ls & 0xffff != 0
        || version != format!("{}.{}.{}", ms >> 16, ms & 0xffff, ls >> 16)
    {
        return Err(BAD_VERSION.into());
    }
    Ok(())
}

/// Public test vector for b"abc", generated once by the release key.
#[cfg(test)]
pub(crate) const TEST_UPDATE_SIGNATURE: [u8; 64] = [
    147, 114, 191, 28, 229, 46, 140, 183, 191, 108, 25, 98, 198, 67, 45, 106, 52, 229, 7, 58, 20, 51, 153, 14, 97, 251, 61, 118, 212, 243,
    6, 233, 56, 138, 30, 5, 146, 42, 162, 242, 63, 195, 12, 250, 176, 45, 84, 247, 148, 121, 4, 130, 120, 175, 20, 53, 154, 192, 78, 138,
    100, 213, 234, 36,
];

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn release_signature_requires_the_exact_file_and_signature() {
        let hash = super::super::sha256(b"abc").unwrap();
        let signature = TEST_UPDATE_SIGNATURE;
        verify_update(&hash, &signature).unwrap();
        assert!(verify_update(&super::super::sha256(b"abd").unwrap(), &signature).is_err());
        for i in 0..signature.len() {
            let mut wrong = signature;
            wrong[i] ^= 1;
            assert!(verify_update(&hash, &wrong).is_err());
        }
        for wrong in [&[][..], &[0; 64], &[1; 65], &signature[..63]] {
            assert!(verify_update(&hash, wrong).is_err());
        }
        assert!(check_update_version(Path::new("installer.exe"), "0.2.2").is_err());
    }
}
