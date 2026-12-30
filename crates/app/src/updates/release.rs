// SPDX-License-Identifier: GPL-3.0-or-later
//! Pick the newest eligible noCUE release first. An invalid installer on that release is an
//! error even if an older release has a usable installer.
use std::cmp::Ordering;

use semver::Version;
use serde_json::Value;

const MAX_INSTALLER: usize = 100 * 1024 * 1024;
pub(super) const SIGNATURE_SIZE: usize = 64;

#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) struct Release {
    pub version: String,
    pub url: String,
    pub size: usize,
    pub sha256: [u8; 32],
    pub signature_sha256: [u8; 32],
    pub preview: bool,
}

pub(super) fn select(json: &[u8], current: &str, previews: bool) -> Result<Option<Release>, String> {
    let current = Version::parse(current.strip_prefix('v').unwrap_or(current)).map_err(|_| "The installed noCUE version is invalid.")?;
    let list: Value = serde_json::from_slice(json).map_err(|_| "GitHub returned unreadable release information.")?;
    let entries = list.as_array().ok_or("GitHub did not return a list of releases.")?;
    let mut newest: Option<(Version, &Value)> = None;
    let mut ambiguous = false;
    for entry in entries {
        let Some(tag) = entry["tag_name"].as_str().and_then(|name| name.strip_prefix('v')) else { continue };
        let Ok(version) = Version::parse(tag) else { continue };
        if entry["draft"].as_bool() == Some(true) || !previews && (!version.pre.is_empty() || entry["prerelease"].as_bool() == Some(true)) {
            continue;
        }
        // Build metadata alone never represents an upgrade. GitHub's list is ordered by
        // publication time, which can put an older maintenance release ahead of a newer version.
        if !version.cmp_precedence(&current).is_gt() {
            continue;
        }
        match newest.as_ref().map(|(best, _)| version.cmp_precedence(best)) {
            None | Some(Ordering::Greater) => {
                newest = Some((version, entry));
                ambiguous = false;
            }
            Some(Ordering::Equal) => ambiguous = true,
            Some(Ordering::Less) => {}
        }
    }
    let Some((version, entry)) = newest else { return Ok(None) };
    if ambiguous {
        return Err(format!("GitHub lists more than one release for noCUE {version}."));
    }
    if entry["draft"].as_bool() != Some(false) || !entry["prerelease"].is_boolean() {
        return Err(format!("GitHub did not identify the release type for noCUE {version}."));
    }
    let preview = !version.pre.is_empty() || entry["prerelease"].as_bool() == Some(true);
    let name = format!("noCUE-{version}-x64.exe");
    let url = format!("https://github.com/soyjxck/nocue/releases/download/v{version}/{name}");
    let (size, sha256) = asset(entry, &name, &url, "installer")?;
    if !(1..=MAX_INSTALLER).contains(&size) {
        return Err(format!("The installer for noCUE {version} is empty or over 100 MiB."));
    }
    let (length, signature_sha256) = asset(entry, &format!("{name}.sig"), &format!("{url}.sig"), "signature")?;
    if length != SIGNATURE_SIZE {
        return Err(format!("The noCUE {version} signature has the wrong size."));
    }
    Ok(Some(Release { version: version.to_string(), url, size, sha256, signature_sha256, preview }))
}

/// Both files must belong to the same release. Never follow a URL supplied by the feed.
fn asset(entry: &Value, name: &str, url: &str, kind: &str) -> Result<(usize, [u8; 32]), String> {
    let mut found = entry["assets"].as_array().into_iter().flatten().filter(|a| a["name"].as_str() == Some(name));
    let asset = found.next().ok_or_else(|| format!("The noCUE {kind} is missing from GitHub. Try again later."))?;
    if found.next().is_some() {
        return Err(format!("GitHub lists more than one noCUE {kind} for this release."));
    }
    if asset["state"] != "uploaded" {
        return Err(format!("The noCUE {kind} is still being uploaded. Try again later."));
    }
    if asset["browser_download_url"].as_str() != Some(url) {
        return Err(format!("The noCUE {kind} address does not match the official release."));
    }
    let size = asset["size"]
        .as_u64()
        .and_then(|n| usize::try_from(n).ok())
        .ok_or_else(|| format!("The noCUE {kind} size is missing or invalid."))?;
    let sha256 = asset["digest"]
        .as_str()
        .and_then(sha256)
        .ok_or_else(|| format!("GitHub did not supply a valid SHA-256 checksum for the noCUE {kind}."))?;
    Ok((size, sha256))
}

fn sha256(digest: &str) -> Option<[u8; 32]> {
    let hex = digest.strip_prefix("sha256:")?;
    if hex.len() != 64 || !hex.bytes().all(|b| b.is_ascii_hexdigit()) {
        return None;
    }
    let mut hash = [0; 32];
    for (byte, digits) in hash.iter_mut().zip(hex.as_bytes().as_chunks::<2>().0) {
        *byte = u8::from_str_radix(std::str::from_utf8(digits).ok()?, 16).ok()?;
    }
    Some(hash)
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;

    fn release(version: &str) -> Value {
        json!({
            "tag_name": format!("v{version}"), "draft": false, "prerelease": false,
            "assets": [{
                "name": format!("noCUE-{version}-x64.exe"),
                "browser_download_url": format!("https://github.com/soyjxck/nocue/releases/download/v{version}/noCUE-{version}-x64.exe"),
                "state": "uploaded", "size": 7654321, "digest": format!("sha256:{}", "aB".repeat(32)),
            }, {
                "name": format!("noCUE-{version}-x64.exe.sig"),
                "browser_download_url": format!("https://github.com/soyjxck/nocue/releases/download/v{version}/noCUE-{version}-x64.exe.sig"),
                "state": "uploaded", "size": 64, "digest": format!("sha256:{}", "cD".repeat(32)),
            }]
        })
    }

    fn choose(list: Value, previews: bool) -> Result<Option<Release>, String> {
        select(&serde_json::to_vec(&list).unwrap(), "0.2.0", previews)
    }

    #[test]
    fn matches_the_installer_among_other_assets_and_decodes_its_digest() {
        let mut entry = release("0.2.1");
        let assets = entry["assets"].as_array_mut().unwrap();
        assets.insert(0, json!({"name": "SHA256SUMS.txt"}));
        assets.push(json!({"name": "noCUE-0.2.1-source.zip"}));
        let expected = Release {
            version: "0.2.1".into(),
            url: "https://github.com/soyjxck/nocue/releases/download/v0.2.1/noCUE-0.2.1-x64.exe".into(),
            size: 7_654_321,
            sha256: [0xab; 32],
            signature_sha256: [0xcd; 32],
            preview: false,
        };
        assert_eq!(choose(json!([entry]), false), Ok(Some(expected)));
    }

    #[test]
    fn uses_semver_order_and_never_downgrades_or_reinstalls_a_build() {
        let list = json!([release("0.2.9"), release("0.2.11"), release("0.2.10"), release("nonversion")]);
        assert_eq!(choose(list, false).unwrap().unwrap().version, "0.2.11");
        let old = json!([release("0.1.99"), release("0.2.0-rc.4"), release("0.2.0+build.4")]);
        assert_eq!(choose(old, true), Ok(None));
        assert_eq!(choose(json!([]), false), Ok(None));
        let final_version = serde_json::to_vec(&json!([release("0.2.0")])).unwrap();
        assert!(select(&final_version, "0.2.0-rc.9", false).unwrap().is_some());
    }

    #[test]
    fn both_preview_markers_count_and_drafts_are_always_excluded() {
        let mut draft = release("4.0.0");
        draft["draft"] = json!(true);
        let mut preview = release("2.0.0");
        preview["prerelease"] = json!(true);
        let list = json!([draft, release("1.0.1"), preview, release("3.0.0-rc.10"), release("3.0.0-rc.2")]);
        assert_eq!(choose(list.clone(), false).unwrap().unwrap().version, "1.0.1");
        let selected = choose(list, true).unwrap().unwrap();
        assert_eq!(selected.version, "3.0.0-rc.10");
        assert!(selected.preview);
        assert!(choose(json!([preview]), true).unwrap().unwrap().preview);
    }

    #[test]
    fn a_damaged_newest_release_cannot_cause_a_fallback() {
        for key in ["draft", "prerelease", "assets"] {
            let mut bad = release("2.0.0");
            bad[key] = Value::Null;
            assert!(choose(json!([release("1.0.0"), bad]), false).is_err());
            assert_eq!(choose(json!([bad, release("3.0.0")]), true).unwrap().unwrap().version, "3.0.0");
        }
        let mut duplicate = release("2.0.0");
        duplicate["assets"] = json!([duplicate["assets"][0], duplicate["assets"][0], duplicate["assets"][1]]);
        assert!(choose(json!([duplicate]), true).is_err());
        assert!(choose(json!([release("2.0.0"), release("2.0.0+other")]), true).is_err());
    }

    #[test]
    fn requires_exactly_one_complete_signature_on_the_selected_release() {
        let sample = release("2.0.0");
        let url = sample["assets"][1]["browser_download_url"].as_str().unwrap();
        let mut missing = sample.clone();
        missing["assets"].as_array_mut().unwrap().pop();
        assert!(choose(json!([release("1.0.0"), missing]), true).is_err());
        let mut duplicate = sample.clone();
        duplicate["assets"].as_array_mut().unwrap().push(sample["assets"][1].clone());
        assert!(choose(json!([duplicate]), true).is_err());
        for (field, value) in [
            ("name", json!("noCUE-2.0.0-x64.exe.SIG")),
            ("state", json!("starter")),
            ("size", json!(63)),
            ("size", json!(65)),
            ("size", json!("64")),
            ("digest", Value::Null),
            ("digest", json!(format!("sha256:{}", "xy".repeat(32)))),
            ("browser_download_url", json!(format!("{url}?other"))),
            ("browser_download_url", json!(url.replace("/v2.0.0/", "/v1.0.0/"))),
            ("browser_download_url", json!(url.replace("soyjxck", "another"))),
        ] {
            let mut bad = sample.clone();
            bad["assets"][1][field] = value;
            assert!(choose(json!([bad]), true).is_err());
        }
    }

    #[test]
    fn requires_an_uploaded_official_installer_at_its_exact_url() {
        let valid = release("1.0.0");
        let url = valid["assets"][0]["browser_download_url"].as_str().unwrap();
        for (key, value) in [
            ("name", "noCUE-1.0.0-arm64.exe".into()),
            ("state", "starter".into()),
            ("browser_download_url", url.replace("github.com", "github.com.example.org")),
            ("browser_download_url", url.replace("soyjxck", "someone")),
            ("browser_download_url", url.replace("/v1.0.0/", "/v0.1.0/")),
            ("browser_download_url", format!("{url}?redirect=1")),
        ] {
            let mut bad = valid.clone();
            bad["assets"][0][key] = json!(value);
            assert!(choose(json!([bad, release("0.3.0")]), false).is_err());
        }
    }

    #[test]
    fn requires_an_integer_size_in_range_and_a_complete_hex_digest() {
        let mut entry = release("1.0.0");
        for size in [json!(0), json!(-1), json!(1.5), json!("100"), json!(MAX_INSTALLER + 1), Value::Null] {
            entry["assets"][0]["size"] = size;
            assert!(choose(json!([entry]), true).is_err());
        }
        entry["assets"][0]["size"] = json!(MAX_INSTALLER);
        assert!(choose(json!([entry]), true).is_ok());
        for digest in [
            Value::Null,
            json!(format!("sha512:{}", "ab".repeat(32))),
            json!(format!("sha256:{}", "ab".repeat(31))),
            json!(format!("sha256:{}", "ab".repeat(33))),
            json!(format!("sha256:+1{}", "ab".repeat(31))),
            json!(format!("sha256:{}", "é".repeat(32))),
        ] {
            entry["assets"][0]["digest"] = digest;
            assert!(choose(json!([entry]), false).is_err());
        }
    }

    #[test]
    fn errors_on_invalid_json_api_errors_or_an_unknown_installed_version() {
        assert!(select(b"[", "0.2.0", false).is_err());
        assert!(select(br#"{"message":"Not Found"}"#, "0.2.0", false).is_err());
        assert!(select(b"[]", "unknown", true).is_err());
    }
}
