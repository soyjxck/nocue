// SPDX-License-Identifier: GPL-3.0-or-later
//! Synchronous, anonymous HTTPS downloads for the update worker. No URL
//! or response text enters an error, including signed CDN query strings.
use std::{
    ffi::c_void,
    mem::size_of_val,
    ptr::{null, null_mut},
    time::{Duration, Instant},
};
use windows::{
    Win32::{Foundation::WIN32_ERROR, Networking::WinHttp::*},
    core::{HSTRING, PCWSTR, w},
};

const API: &str = "api.github.com";
const RELEASES: &str = "/repos/soyjxck/nocue/releases?per_page=50";
const DOWNLOAD: &str = "/soyjxck/nocue/releases/download/";
const MAX_URL: usize = 8192;
const MAX_REDIRECTS: usize = 3;
const NETWORK: &str = "Could not reach GitHub over HTTPS. Check your connection and try again.";
const INVALID: &str = "GitHub returned an unexpected update response.";
const TOO_LARGE: &str = "The update download exceeds the size limit.";

fn segment(s: &str) -> bool {
    (1..=255).contains(&s.len())
        && !matches!(s, "." | "..")
        && s.bytes().all(|b| b.is_ascii_alphanumeric() || matches!(b, b'.' | b'_' | b'-' | b'+'))
}

// WinHttpConnect receives the exact validated host, never a parsed port,
// user name or hostname taken from a relative redirect.
fn target(url: &str, redirected: bool) -> Option<(&str, &str)> {
    if url.len() > MAX_URL || !url.bytes().all(|b| b.is_ascii_graphic() && !matches!(b, b'#' | b'\\' | b'"')) {
        return None;
    }
    let rest = url.strip_prefix("https://")?;
    let (host, path) = rest.split_at(rest.find('/')?);
    match (redirected, host) {
        (false, API) if path == RELEASES => (),
        (false, "github.com") => {
            let (tag, file) = path.strip_prefix(DOWNLOAD)?.split_once('/')?;
            if !segment(tag) || !segment(file) {
                return None;
            }
        }
        (true, "release-assets.githubusercontent.com" | "objects.githubusercontent.com") => {
            // The signed query must be preserved byte for byte. Only the
            // release-asset namespace is valid on the shared objects host.
            let route = path.split_once('?').map_or(path, |(route, _)| route);
            let (repo, object) = route
                .strip_prefix("/github-production-release-asset/")
                .or_else(|| route.strip_prefix("/github-production-release-asset-2e65be/"))?
                .split_once('/')?;
            if repo.is_empty() || !repo.bytes().all(|b| b.is_ascii_digit()) || !segment(object) {
                return None;
            }
        }
        _ => return None,
    }
    Some((host, path))
}

struct Handle(*mut c_void);

impl Drop for Handle {
    fn drop(&mut self) {
        // SAFETY: Each synchronous WinHTTP handle has one owner. Request,
        // connection and session drop in that order, with no outstanding I/O.
        unsafe {
            let _ = WinHttpCloseHandle(self.0);
        }
    }
}

impl Handle {
    fn new(raw: *mut c_void) -> Result<Self, String> {
        if raw.is_null() { Err(NETWORK.into()) } else { Ok(Self(raw)) }
    }

    fn set(&self, option: u32, value: u32) -> Result<(), String> {
        // SAFETY: The handle is live and all options here take a DWORD
        // that WinHTTP copies synchronously.
        unsafe { WinHttpSetOption(Some(self.0), option, Some(&value.to_ne_bytes())) }.map_err(|_| NETWORK.into())
    }

    fn header(&self, field: u32) -> Result<Option<String>, String> {
        let mut buf = [0u16; MAX_URL + 1];
        let mut bytes = size_of_val(&buf) as u32;
        // SAFETY: This request has received a response. All queries use
        // string headers. The buffer is writable for the stated byte count.
        let result = unsafe { WinHttpQueryHeaders(self.0, field, PCWSTR::null(), Some(buf.as_mut_ptr().cast()), &mut bytes, null_mut()) };
        match result {
            Ok(()) if bytes.is_multiple_of(2) => {
                // WinHTTP excludes the terminating NUL from the result length.
                let text = buf.get(..bytes as usize / 2).ok_or(INVALID)?;
                String::from_utf16(text).map(Some).map_err(|_| INVALID.into())
            }
            Err(e) if e.code() == WIN32_ERROR(ERROR_WINHTTP_HEADER_NOT_FOUND).to_hresult() => Ok(None),
            _ => Err(INVALID.into()),
        }
    }

    fn body(&self, max: usize, start: Instant) -> Result<Vec<u8>, String> {
        let length = self.header(WINHTTP_QUERY_CONTENT_LENGTH)?.map(|s| s.parse::<usize>()).transpose().map_err(|_| INVALID)?;
        if length.is_some_and(|n| n > max) {
            return Err(TOO_LARGE.into());
        }
        let mut data = Vec::new();
        let mut chunk = [0u8; 16 * 1024];
        loop {
            check_time(start)?;
            // Read one extra byte at the limit to distinguish EOF from a
            // larger chunked response, without growing the output past max.
            let room = max.saturating_sub(data.len());
            let ask = chunk.len().min(room.saturating_add(1));
            let mut count = 0;
            // SAFETY: The synchronous request and both output buffers are live.
            // The requested length never exceeds the local buffer.
            unsafe { WinHttpReadData(self.0, chunk.as_mut_ptr().cast(), ask as u32, &mut count) }.map_err(|_| NETWORK)?;
            check_time(start)?;
            let count = count as usize;
            if count == 0 {
                return if length.is_some_and(|n| n != data.len()) { Err(INVALID.into()) } else { Ok(data) };
            }
            if count > room || count > ask {
                return Err(TOO_LARGE.into());
            }
            data.try_reserve(count).map_err(|_| TOO_LARGE)?;
            data.extend_from_slice(&chunk[..count]);
        }
    }
}

fn check_time(start: Instant) -> Result<(), String> {
    if start.elapsed() >= Duration::from_secs(180) {
        return Err("The update download timed out. Try again.".into());
    }
    Ok(())
}

pub(crate) fn get(url: &str, max: usize) -> Result<Vec<u8>, String> {
    let (mut host, mut path) = target(url, false).ok_or(INVALID)?;
    let start = Instant::now();
    // SAFETY: Constant NUL-terminated agent, no proxy credentials or
    // callbacks. This session is synchronous and owned for the entire call.
    let session = Handle::new(unsafe { WinHttpOpen(w!("noCUE"), WINHTTP_ACCESS_TYPE_NO_PROXY, PCWSTR::null(), PCWSTR::null(), 0) })?;
    // SAFETY: The session is live. Timeouts are in milliseconds.
    unsafe { WinHttpSetTimeouts(session.0, 5_000, 10_000, 10_000, 15_000) }.map_err(|_| NETWORK)?;
    session.set(WINHTTP_OPTION_CONNECT_RETRIES, 1)?;
    let mut location;
    for hop in 0..=MAX_REDIRECTS {
        check_time(start)?;
        let server = HSTRING::from(host);
        let object = HSTRING::from(path);
        // SAFETY: These validated, NUL-terminated strings outlive the calls.
        // WinHTTP owns its connection and request handles until we close them.
        let connection = Handle::new(unsafe { WinHttpConnect(session.0, &server, 443, 0) })?;
        // SAFETY: The connection remains alive until the request is dropped.
        // Null optional parameters select default HTTP version and no referrer.
        let request = Handle::new(unsafe {
            WinHttpOpenRequest(connection.0, w!("GET"), &object, PCWSTR::null(), PCWSTR::null(), null(), WINHTTP_FLAG_SECURE)
        })?;
        request
            .set(WINHTTP_OPTION_DISABLE_FEATURE, WINHTTP_DISABLE_AUTHENTICATION | WINHTTP_DISABLE_COOKIES | WINHTTP_DISABLE_REDIRECTS)?;
        // SAFETY: Synchronous GET with no extra headers, body or callbacks.
        // The request retains Windows' normal certificate and hostname checks.
        unsafe {
            WinHttpSendRequest(request.0, None, None, 0, 0, 0).map_err(|_| NETWORK)?;
            WinHttpReceiveResponse(request.0, null_mut()).map_err(|_| NETWORK)?;
        }
        check_time(start)?;
        let status = request.header(WINHTTP_QUERY_STATUS_CODE)?.ok_or(INVALID)?;
        match status.as_str() {
            "200" => return request.body(max, start),
            "301" | "302" | "303" | "307" | "308" if host != API && hop < MAX_REDIRECTS => {
                location = request.header(WINHTTP_QUERY_LOCATION)?.ok_or(INVALID)?;
                (host, path) = target(&location, true).ok_or(INVALID)?;
            }
            "403" | "429" => return Err("GitHub limited update checks. Try again in an hour.".into()),
            "404" => return Err("The requested noCUE release is unavailable.".into()),
            _ => return Err(INVALID.into()),
        }
    }
    Err(INVALID.into())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_exact_release_routes_can_start_a_download() {
        assert_eq!(target("https://api.github.com/repos/soyjxck/nocue/releases?per_page=50", false), Some((API, RELEASES)));
        let base = "https://github.com/soyjxck/nocue/releases/download/";
        for name in ["v0.2.1/noCUE-0.2.1-x64.exe", "v1.0.0-rc.2/SHA256SUMS.txt"] {
            assert!(target(&format!("{base}{name}"), false).is_some());
        }
        for name in ["", "tag", "tag/", "/file", "../file", "tag/.", "tag/file?x", "tag/a/b", "tag/a%2Fb", "tag/f#x", "tag/f\0"] {
            assert!(target(&format!("{base}{name}"), false).is_none());
        }
        for url in [
            "https://api.github.com/repos/soyjxck/nocue/releases?per_page=51",
            "https://github.com/another/nocue/releases/download/tag/file",
            "https://github.com/soyjxck/nocue/releases/latest/download/file",
            "https://github.com:443/soyjxck/nocue/releases/download/tag/file",
            "https://github.com@elsewhere.invalid/soyjxck/nocue/releases/download/tag/file",
            "http://github.com/soyjxck/nocue/releases/download/tag/file",
        ] {
            assert!(target(url, false).is_none());
        }
    }

    #[test]
    fn only_release_cdn_locations_can_be_followed() {
        let path = "/github-production-release-asset/123/abcd-1234?sig=a%2Fb%3D&name=foo%20bar";
        let host = "release-assets.githubusercontent.com";
        let url = format!("https://{host}{path}");
        assert_eq!(target(&url, true), Some((host, path)));
        assert!(target(&url, false).is_none());
        assert!(target("https://objects.githubusercontent.com/github-production-release-asset-2e65be/123/file", true).is_some());
        for bad in [
            format!("http://{host}{path}"),
            format!("//{host}{path}"),
            format!("https://{host}.invalid{path}"),
            format!("https://{host}@attacker.invalid{path}"),
            format!("https://{host}\\extra{path}"),
            format!("https://{host}/other/123/file"),
            format!("https://{host}/github-production-release-asset/123/.."),
            format!("https://{host}{path}\r\nX-Bad: yes"),
            format!("{url}{}", "x".repeat(MAX_URL)),
            format!("https://{API}{RELEASES}"),
        ] {
            assert!(target(&bad, true).is_none());
        }
    }
}
