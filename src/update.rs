//! The update check: asks GitHub for the newest release and says whether it is newer than this
//! build. It only looks. Nothing is downloaded or replaced; the settings window shows a notice and
//! opens the release page.

use windows::core::{w, PCWSTR};
use windows::Win32::Networking::WinHttp::*;

/// The GitHub repository whose releases are checked, as `owner/name`. Empty until the repository
/// exists: nothing is checked then.
pub const REPO: &str = "bowtie/kasumi";

/// A published release.
#[derive(Clone, Debug, PartialEq)]
pub struct Release {
    /// The version without a leading "v".
    pub version: String,
    /// Its page on GitHub.
    pub url: String,
}

/// "v0.2.1" or "0.2" as numbers. `None` when a part is not a number.
fn parse_version(v: &str) -> Option<Vec<u64>> {
    let v = v.trim().trim_start_matches(['v', 'V']);
    let core = v.split(['-', '+']).next()?;
    core.split('.').map(|p| p.parse().ok()).collect()
}

/// Whether `latest` is a higher version than `current`.
pub fn is_newer(latest: &str, current: &str) -> bool {
    match (parse_version(latest), parse_version(current)) {
        (Some(mut a), Some(mut b)) => {
            let n = a.len().max(b.len());
            a.resize(n, 0);
            b.resize(n, 0);
            a > b
        }
        _ => false,
    }
}

/// The release in GitHub's "latest release" reply. Its page must be on github.com, so a reply can
/// never send the user somewhere else.
fn parse_release(body: &str) -> Option<Release> {
    let v: serde_json::Value = serde_json::from_str(body).ok()?;
    let tag = v.get("tag_name")?.as_str()?;
    let url = v.get("html_url")?.as_str()?;
    parse_version(tag)?;
    url.starts_with("https://github.com/").then(|| Release { version: tag.trim_start_matches(['v', 'V']).to_string(), url: url.to_string() })
}

/// Asks GitHub for the latest release. `None` when there is none, when the network fails, or when
/// no repository is set.
pub fn latest() -> Option<Release> {
    if let Ok(v) = std::env::var("KASUMI_FAKE_UPDATE") {
        // Development builds only: shows the notice without a release.
        if cfg!(debug_assertions) {
            return Some(Release { version: v, url: "https://github.com/".into() });
        }
    }
    if REPO.is_empty() {
        return None;
    }
    parse_release(&get(&format!("/repos/{REPO}/releases/latest"))?)
}

/// The body of `https://api.github.com{path}`, over HTTPS with short timeouts.
fn get(path: &str) -> Option<String> {
    unsafe {
        let session = WinHttpOpen(w!("Kasumi"), WINHTTP_ACCESS_TYPE_AUTOMATIC_PROXY, PCWSTR::null(), PCWSTR::null(), 0);
        if session.is_null() {
            return None;
        }
        let out = request(session, path);
        let _ = WinHttpCloseHandle(session);
        out
    }
}

unsafe fn request(session: *mut core::ffi::c_void, path: &str) -> Option<String> {
    unsafe {
        let _ = WinHttpSetTimeouts(session, 5000, 5000, 5000, 8000);
        let connection = WinHttpConnect(session, w!("api.github.com"), INTERNET_DEFAULT_HTTPS_PORT, 0);
        if connection.is_null() {
            return None;
        }
        let wide: Vec<u16> = path.encode_utf16().chain(Some(0)).collect();
        let request = WinHttpOpenRequest(connection, w!("GET"), PCWSTR(wide.as_ptr()), PCWSTR::null(), PCWSTR::null(), std::ptr::null(), WINHTTP_FLAG_SECURE);
        let out = if request.is_null() {
            None
        } else {
            let body = read_body(request);
            let _ = WinHttpCloseHandle(request);
            body
        };
        let _ = WinHttpCloseHandle(connection);
        out
    }
}

unsafe fn read_body(request: *mut core::ffi::c_void) -> Option<String> {
    unsafe {
        WinHttpSendRequest(request, None, None, 0, 0, 0).ok()?;
        WinHttpReceiveResponse(request, std::ptr::null_mut()).ok()?;
        let mut body = Vec::new();
        loop {
            let mut available = 0u32;
            WinHttpQueryDataAvailable(request, &mut available).ok()?;
            if available == 0 || body.len() > 1 << 20 {
                break;
            }
            let mut chunk = vec![0u8; available as usize];
            let mut read = 0u32;
            WinHttpReadData(request, chunk.as_mut_ptr() as *mut _, available, &mut read).ok()?;
            body.extend_from_slice(&chunk[..read as usize]);
        }
        String::from_utf8(body).ok()
    }
}

/// Opens a release page in the browser.
pub fn open(url: &str) {
    use windows::Win32::UI::Shell::ShellExecuteW;
    use windows::Win32::UI::WindowsAndMessaging::SW_SHOWNORMAL;
    if !url.starts_with("https://github.com/") {
        return;
    }
    let wide: Vec<u16> = url.encode_utf16().chain(Some(0)).collect();
    unsafe {
        ShellExecuteW(None, w!("open"), PCWSTR(wide.as_ptr()), PCWSTR::null(), PCWSTR::null(), SW_SHOWNORMAL);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn newer_versions_compare_by_number_not_text() {
        assert!(is_newer("v0.2.0", "0.1.0"));
        assert!(is_newer("0.10.0", "0.9.9"));
        assert!(is_newer("1.0", "0.9.9"));
        assert!(!is_newer("0.1.0", "0.1"));
        assert!(!is_newer("0.1.0", "0.1.0"));
        assert!(!is_newer("0.0.9", "0.1.0"));
        assert!(!is_newer("nightly", "0.1.0"));
    }

    #[test]
    fn a_release_reply_gives_its_version_and_page() {
        let body = r#"{"tag_name":"v0.2.0","html_url":"https://github.com/o/r/releases/tag/v0.2.0","draft":false}"#;
        assert_eq!(parse_release(body), Some(Release { version: "0.2.0".into(), url: "https://github.com/o/r/releases/tag/v0.2.0".into() }));
    }

    #[test]
    fn replies_that_are_not_releases_or_point_elsewhere_are_refused() {
        assert_eq!(parse_release(r#"{"message":"Not Found"}"#), None);
        assert_eq!(parse_release("not json"), None);
        assert_eq!(parse_release(r#"{"tag_name":"v0.2.0","html_url":"https://example.com/x"}"#), None);
        assert_eq!(parse_release(r#"{"tag_name":"nightly","html_url":"https://github.com/o/r"}"#), None);
    }
}
