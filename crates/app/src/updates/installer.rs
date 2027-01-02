// SPDX-License-Identifier: GPL-3.0-or-later
//! Installation stays with the normal noCUE installer. Its cooling hand-off,
//! app shutdown, UAC and recovery checks also apply to in-app updates.
use super::release::{Release, SIGNATURE_SIZE};
use crate::desktop;
use semver::Version;
use std::{
    fs::{self, File, OpenOptions},
    io::{Read, Write},
    os::windows::fs::OpenOptionsExt,
    path::{Path, PathBuf},
};

const BAD_FILE: &str = "The installer did not match GitHub’s size and SHA-256. Nothing was installed.";
const BAD_SIGNATURE: &str = "The noCUE signature file is damaged. Check for updates again.";
const DISK: &str = "Couldn’t save the update. Check free space and your local noCUE folder.";

type Signature = [u8; SIGNATURE_SIZE];

// Keep future versions across restarts until the first successful feed check.
pub(super) fn prune_installed() {
    if let Ok(base) = super::folder()
        && let Ok(current) = Version::parse(super::VERSION)
    {
        prune(&base.join("Updates"), |version| version.cmp_precedence(&current).is_gt());
    }
}

pub(super) fn prune_except(latest: Option<&Release>) {
    if let Ok(base) = super::folder() {
        prune(&base.join("Updates"), |version| latest.is_some_and(|r| version.to_string() == r.version));
    }
}

fn prune(folder: &Path, keep: impl Fn(&Version) -> bool) {
    let Ok(files) = fs::read_dir(folder) else { return };
    for file in files.flatten() {
        if !file.file_type().is_ok_and(|kind| kind.is_file()) {
            continue;
        }
        let name = file.file_name();
        let Some(name) = name.to_str() else { continue };
        let obsolete = name
            .strip_prefix("noCUE-")
            .and_then(|s| s.strip_suffix("-x64.exe"))
            .and_then(|s| Version::parse(s).ok())
            .is_some_and(|version| !keep(&version));
        // Another session can be writing a fresh part for the same user.
        let abandoned = name.strip_prefix("update-").and_then(|s| s.strip_suffix(".part")).and_then(|s| s.split_once('-')).is_some_and(
            |(pid, time)| pid.parse::<u32>().is_ok() && time.parse::<u64>().is_ok_and(|t| super::seconds().saturating_sub(t) > 3600),
        );
        if obsolete || abandoned {
            // The running installer can still be locked. Retry next time.
            let _ = fs::remove_file(file.path());
        }
    }
}

fn signature_for(info: &Release, data: &[u8]) -> Result<Signature, String> {
    let signature = Signature::try_from(data).map_err(|_| BAD_SIGNATURE)?;
    if desktop::sha256(&signature)? != info.signature_sha256 {
        return Err(BAD_SIGNATURE.into());
    }
    // Authenticate the advertised installer hash before requesting the larger file.
    desktop::verify_update(&info.sha256, &signature)?;
    Ok(signature)
}

fn verify(info: &Release, signature: &Signature, bytes: &[u8]) -> Result<(), String> {
    if bytes.len() != info.size || desktop::sha256(bytes)? != info.sha256 {
        return Err(BAD_FILE.into());
    }
    desktop::verify_update(&info.sha256, signature)
}

fn checked_file(info: &Release, signature: &Signature, path: &Path) -> Result<File, String> {
    // No concurrent writes or deletion during verification and ShellExecute.
    let mut file = OpenOptions::new().read(true).share_mode(1).open(path).map_err(|_| DISK)?;
    if file.metadata().map_err(|_| DISK)?.len() != info.size as u64 {
        return Err(BAD_FILE.into());
    }
    let mut bytes = Vec::new();
    (&mut file).take(info.size as u64 + 1).read_to_end(&mut bytes).map_err(|_| DISK)?;
    verify(info, signature, &bytes)?;
    Ok(file)
}

#[derive(Clone)]
pub(super) struct Installer {
    pub info: Release,
    path: PathBuf,
    // The on-disk cache never supplies its own verification data.
    signature: Signature,
}

impl Installer {
    pub fn download(info: Release) -> Result<Self, String> {
        let folder = super::folder()?.join("Updates");
        Self::fetch(info, &folder, desktop::update_http::get)
    }

    fn fetch(info: Release, folder: &Path, get: impl Fn(&str, usize) -> Result<Vec<u8>, String>) -> Result<Self, String> {
        let signature = signature_for(&info, &get(&format!("{}.sig", info.url), SIGNATURE_SIZE)?)?;
        fs::create_dir_all(folder).map_err(|_| DISK)?;
        // Always derive the local filename from parsed SemVer, never a response header.
        let path = folder.join(format!("noCUE-{}-x64.exe", info.version));
        if checked_file(&info, &signature, &path).is_err() {
            let bytes = get(&info.url, info.size)?;
            verify(&info, &signature, &bytes)?;
            let temp = folder.join(format!("update-{}-{}.part", std::process::id(), super::seconds()));
            let mut file = File::create_new(&temp).map_err(|_| DISK)?;
            let result = (|| -> std::io::Result<()> {
                file.write_all(&bytes)?;
                file.sync_all()?;
                drop(file);
                // A detached project signature does not replace Windows' Internet-zone handling.
                let mut zone = temp.as_os_str().to_os_string();
                zone.push(":Zone.Identifier");
                fs::write(zone, b"[ZoneTransfer]\r\nZoneId=3\r\n")?;
                fs::rename(&temp, &path)
            })();
            if result.is_err() {
                let _ = fs::remove_file(&temp);
                return Err(DISK.into());
            }
        }
        let setup = Self { info, path, signature };
        if let Err(error) = setup.checked_setup() {
            let _ = fs::remove_file(&setup.path);
            return Err(error);
        }
        prune(folder, |version| version.to_string() == setup.info.version);
        Ok(setup)
    }

    fn checked_setup(&self) -> Result<File, String> {
        let guard = checked_file(&self.info, &self.signature, &self.path)?;
        // The version inside the signed installer must match the selected release.
        desktop::check_update_version(&self.path, &self.info.version)?;
        Ok(guard)
    }

    pub fn launch(&self, wait_for_exit: bool) -> Result<(), String> {
        // The file may have been replaced since an automatic download. Keep
        // the original digest in memory and check the file at the final path.
        let guard = self.checked_setup()?;
        let wait = desktop::start_setup(&self.path)?;
        drop(guard);
        if wait_for_exit {
            wait()?;
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn cache_cleanup_recognises_only_our_installers_and_abandoned_parts() {
        let folder = crate::tests::Folder::new("update-cache");
        let old = folder.write("noCUE-0.2.1-x64.exe", b"");
        let installed = folder.write("noCUE-0.2.9+build-x64.exe", b"");
        let next = folder.write("noCUE-0.2.10-x64.exe", b"");
        let preview = folder.write("noCUE-0.3.0-rc.2-x64.exe", b"");
        let stale = folder.write("update-1-1.part", b"");
        let fresh = folder.write(&format!("update-1-{}.part", super::super::seconds()), b"");
        let unrelated =
            ["noCUE-backup-x64.exe", "other-0.2.1-x64.exe", "update-mine.part", "notes.txt"].map(|name| folder.write(name, b""));
        let path = old.parent().unwrap();
        let dir = path.join("noCUE-0.1.0-x64.exe");
        fs::create_dir(&dir).unwrap();
        let current = Version::new(0, 2, 9);
        prune(path, |version| version.cmp_precedence(&current).is_gt());
        assert!(!old.exists() && !installed.exists() && !stale.exists());
        assert!(next.exists() && preview.exists());
        prune(path, |version| version.to_string() == "0.2.10");
        assert!(next.exists() && !preview.exists());
        prune(path, |_| false);
        assert!(!next.exists());
        assert!(unrelated.iter().all(|file| file.exists()) && dir.is_dir() && fresh.exists());
    }

    #[test]
    fn a_signed_download_with_a_wrong_version_is_removed() {
        let folder = crate::tests::Folder::new("update-wrong-version");
        let path = folder.write("noCUE-0.2.2-x64.exe", b"abc");
        let sample = Installer::fixture();
        let result = Installer::fetch(sample.info, path.parent().unwrap(), |_, _| Ok(sample.signature.to_vec()));
        assert!(result.is_err() && !path.exists());
    }

    #[test]
    #[ignore = "Downloads the public 0.2.1 installer into memory only. No files or setup processes."]
    fn check_published_installer_download() {
        // A fixed historical release exercises HTTPS redirects and the Windows hash
        // provider without relying on the latest tag or making an installation.
        let metadata = br#"[{"tag_name":"v0.2.1","draft":false,"prerelease":true,"assets":[{
            "name":"noCUE-0.2.1-x64.exe","state":"uploaded","size":12174689,
            "browser_download_url":"https://github.com/soyjxck/nocue/releases/download/v0.2.1/noCUE-0.2.1-x64.exe",
            "digest":"sha256:7ae3479057a567756ed8ee57eecc8077e6cbf46f19449b7d58f3b97e4cd6ecff"
        }]}]"#;
        assert!(crate::updates::release::select(metadata, "0.2.0", true).is_err(), "legacy releases do not have a signature");
        let url = "https://github.com/soyjxck/nocue/releases/download/v0.2.1/noCUE-0.2.1-x64.exe";
        let bytes = desktop::update_http::get(url, 12_174_689).unwrap();
        assert_eq!(bytes.len(), 12_174_689);
        assert_eq!(
            desktop::sha256(&bytes).unwrap(),
            [
                0x7a, 0xe3, 0x47, 0x90, 0x57, 0xa5, 0x67, 0x75, 0x6e, 0xd8, 0xee, 0x57, 0xee, 0xcc, 0x80, 0x77, 0xe6, 0xcb, 0xf4, 0x6f,
                0x19, 0x44, 0x9b, 0x7d, 0x58, 0xf3, 0xb9, 0x7e, 0x4c, 0xd6, 0xec, 0xff,
            ]
        );
    }
    impl Installer {
        pub(in crate::updates) fn fixture() -> Self {
            let info = Release {
                version: "0.2.2".into(),
                url: "https://github.com/soyjxck/nocue/releases/download/v0.2.2/noCUE-0.2.2-x64.exe".into(),
                size: 3,
                preview: true,
                signature_sha256: desktop::sha256(&desktop::TEST_UPDATE_SIGNATURE).unwrap(),
                sha256: [
                    0xba, 0x78, 0x16, 0xbf, 0x8f, 0x01, 0xcf, 0xea, 0x41, 0x41, 0x40, 0xde, 0x5d, 0xae, 0x22, 0x23, 0xb0, 0x03, 0x61, 0xa3,
                    0x96, 0x17, 0x7a, 0x9c, 0xb4, 0x10, 0xff, 0x61, 0xf2, 0x00, 0x15, 0xad,
                ],
            };
            Self { info, path: PathBuf::new(), signature: desktop::TEST_UPDATE_SIGNATURE }
        }
    }

    #[test]
    fn the_checked_file_is_locked_until_launch_and_rechecked_after_replacement() {
        let sample = Installer::fixture();
        let folder = crate::tests::Folder::new("update-lock");
        let path = folder.write("sample.bin", b"abc");
        let guard = checked_file(&sample.info, &sample.signature, &path).unwrap();
        assert!(OpenOptions::new().write(true).open(&path).is_err());
        assert!(fs::remove_file(&path).is_err());
        drop(guard);
        fs::write(&path, b"abd").unwrap();
        assert_eq!(checked_file(&sample.info, &sample.signature, &path).unwrap_err(), BAD_FILE);
    }

    #[test]
    fn truncated_extended_or_replaced_setup_is_refused() {
        let sample = Installer::fixture();
        assert!(verify(&sample.info, &sample.signature, b"abc").is_ok());
        for other in [b"ab".as_slice(), b"abd", b"abcd"] {
            assert!(verify(&sample.info, &sample.signature, other).is_err())
        }
    }

    #[test]
    fn digest_matches_alone_cannot_authorise_replaced_bytes_or_signature() {
        let Installer { mut info, mut signature, .. } = Installer::fixture();
        assert_eq!(signature_for(&info, &signature).unwrap(), signature);
        assert!(signature_for(&info, &signature[..63]).is_err());
        assert!(signature_for(&info, &[0; 65]).is_err());
        info.sha256 = desktop::sha256(b"abd").unwrap();
        assert!(signature_for(&info, &signature).is_err());
        assert!(verify(&info, &signature, b"abd").is_err());
        info.sha256 = desktop::sha256(b"abc").unwrap();
        signature[0] ^= 1;
        assert_eq!(signature_for(&info, &signature).unwrap_err(), BAD_SIGNATURE);
        info.signature_sha256 = desktop::sha256(&signature).unwrap();
        assert!(signature_for(&info, &signature).is_err());
        assert!(verify(&info, &signature, b"abc").is_err());
    }

    #[test]
    fn reject_invalid_signatures_before_requesting_or_reusing_setup() {
        let folder = crate::tests::Folder::new("invalid-signature");
        let path = folder.write("noCUE-0.2.2-x64.exe", b"abc");
        let Installer { mut info, mut signature, .. } = Installer::fixture();
        signature[10] ^= 1;
        info.signature_sha256 = desktop::sha256(&signature).unwrap();
        for exists in [true, false] {
            if !exists {
                fs::remove_file(&path).unwrap();
            }
            let result = Installer::fetch(info.clone(), path.parent().unwrap(), |url, max| {
                assert_eq!(url, format!("{}.sig", info.url));
                assert_eq!(max, SIGNATURE_SIZE);
                Ok(signature.to_vec())
            });
            assert!(result.is_err());
            assert_eq!(path.exists(), exists);
        }
    }

    #[test]
    fn a_valid_signature_without_a_matching_product_version_is_insufficient() {
        let folder = crate::tests::Folder::new("invalid-version");
        let sample = Installer { path: folder.write("noCUE-0.2.2-x64.exe", b"abc"), ..Installer::fixture() };
        assert!(sample.checked_setup().is_err());
    }

    #[test]
    #[ignore = "Checks the staged installer and adjacent .sig selected by NOCUE_TEST_INSTALLER without launching Setup."]
    fn check_signed_installer_pair() {
        let path = PathBuf::from(std::env::var_os("NOCUE_TEST_INSTALLER").unwrap());
        let mut sig = path.as_os_str().to_os_string();
        sig.push(".sig");
        let bytes = fs::read(&path).unwrap();
        let data = fs::read(sig).unwrap();
        let mut info = Installer::fixture().info;
        info.version = super::super::VERSION.to_owned();
        info.url = format!("https://github.com/soyjxck/nocue/releases/download/v{0}/noCUE-{0}-x64.exe", info.version);
        info.size = bytes.len();
        info.sha256 = desktop::sha256(&bytes).unwrap();
        info.signature_sha256 = desktop::sha256(&data).unwrap();
        let folder = crate::tests::Folder::new("signed-candidate");
        let marker = folder.write("temp", b"");
        for cached in [false, true] {
            let mut setup = Installer::fetch(info.clone(), marker.parent().unwrap(), |url, max| {
                if url == info.url {
                    assert!(!cached);
                    assert_eq!(max, info.size);
                    Ok(bytes.clone())
                } else {
                    assert_eq!(url, format!("{}.sig", info.url));
                    assert_eq!(max, SIGNATURE_SIZE);
                    Ok(data.clone())
                }
            })
            .unwrap();
            let guard = setup.checked_setup().unwrap();
            assert!(OpenOptions::new().write(true).open(&setup.path).is_err());
            drop(guard);
            setup.info.version = "9999.0.0".into();
            assert!(setup.checked_setup().is_err());
        }
    }
}
