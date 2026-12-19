//! The update check and the update itself. It asks GitHub for the newest release and says whether it
//! is newer than this build. Installing downloads `Kasumi.exe` and its `.sha256` from that release,
//! checks the hash, swaps the running program's file for the new one, and starts it.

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
    /// Where `Kasumi.exe` and its `Kasumi.exe.sha256` can be downloaded, when the release has them.
    pub exe_url: Option<String>,
    pub sha_url: Option<String>,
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
    if !url.starts_with("https://github.com/") {
        return None;
    }
    // A download must come from this release's own files on github.com.
    let asset = |name: &str| {
        v.get("assets")?.as_array()?.iter().find_map(|a| {
            let link = a.get("browser_download_url")?.as_str()?;
            (a.get("name")?.as_str()?.eq_ignore_ascii_case(name) && link.starts_with("https://github.com/") && link.contains("/releases/download/"))
                .then(|| link.to_string())
        })
    };
    Some(Release {
        version: tag.trim_start_matches(['v', 'V']).to_string(),
        url: url.to_string(),
        exe_url: asset("Kasumi.exe"),
        sha_url: asset("Kasumi.exe.sha256"),
    })
}

/// The newest release, or `None` when the repository has none yet; an error when GitHub can't be
/// reached. For the "Check now" button, which says which.
pub fn check() -> Result<Option<Release>, String> {
    if let Ok(v) = std::env::var("KASUMI_FAKE_UPDATE") {
        // Development builds only: shows the notice without a release.
        if cfg!(debug_assertions) {
            return Ok(Some(Release { version: v, url: "https://github.com/".into(), exe_url: None, sha_url: None }));
        }
    }
    if REPO.is_empty() {
        return Ok(None);
    }
    let body = get(&format!("/repos/{REPO}/releases/latest")).ok_or_else(|| String::from("Couldn't reach GitHub."))?;
    Ok(parse_release(&body))
}

/// Asks GitHub for the latest release. `None` when there is none, when the network fails, or when
/// no repository is set.
pub fn latest() -> Option<Release> {
    if let Ok(v) = std::env::var("KASUMI_FAKE_UPDATE") {
        // Development builds only: shows the notice without a release.
        if cfg!(debug_assertions) {
            return Some(Release { version: v, url: "https://github.com/".into(), exe_url: None, sha_url: None });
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

/// The bytes at a github.com address (a release's files redirect to GitHub's download servers), at
/// most `limit` of them.
fn download(url: &str, limit: usize) -> Result<Vec<u8>, String> {
    let rest = url.strip_prefix("https://github.com/").ok_or_else(|| String::from("Not a GitHub address."))?;
    let path = format!("/{rest}");
    unsafe {
        let session = WinHttpOpen(w!("Kasumi"), WINHTTP_ACCESS_TYPE_AUTOMATIC_PROXY, PCWSTR::null(), PCWSTR::null(), 0);
        if session.is_null() {
            return Err(String::from("Couldn't start the download."));
        }
        let out = fetch(session, &path, limit);
        let _ = WinHttpCloseHandle(session);
        out
    }
}

unsafe fn fetch(session: *mut core::ffi::c_void, path: &str, limit: usize) -> Result<Vec<u8>, String> {
    const FAILED: &str = "Couldn't download the update.";
    unsafe {
        let _ = WinHttpSetTimeouts(session, 10_000, 10_000, 15_000, 30_000);
        let connection = WinHttpConnect(session, w!("github.com"), INTERNET_DEFAULT_HTTPS_PORT, 0);
        if connection.is_null() {
            return Err(FAILED.into());
        }
        let wide: Vec<u16> = path.encode_utf16().chain(Some(0)).collect();
        let request = WinHttpOpenRequest(connection, w!("GET"), PCWSTR(wide.as_ptr()), PCWSTR::null(), PCWSTR::null(), std::ptr::null(), WINHTTP_FLAG_SECURE);
        let out = if request.is_null() {
            Err(FAILED.into())
        } else {
            let body = read_all(request, limit);
            let _ = WinHttpCloseHandle(request);
            body
        };
        let _ = WinHttpCloseHandle(connection);
        out
    }
}

unsafe fn read_all(request: *mut core::ffi::c_void, limit: usize) -> Result<Vec<u8>, String> {
    const FAILED: &str = "Couldn't download the update.";
    unsafe {
        WinHttpSendRequest(request, None, None, 0, 0, 0).map_err(|_| FAILED)?;
        WinHttpReceiveResponse(request, std::ptr::null_mut()).map_err(|_| FAILED)?;
        let mut status = 0u32;
        let mut len = std::mem::size_of::<u32>() as u32;
        WinHttpQueryHeaders(
            request,
            WINHTTP_QUERY_STATUS_CODE | WINHTTP_QUERY_FLAG_NUMBER,
            PCWSTR::null(),
            Some(&mut status as *mut u32 as *mut core::ffi::c_void),
            &mut len,
            std::ptr::null_mut(),
        )
        .map_err(|_| FAILED)?;
        if status != 200 {
            return Err(format!("GitHub answered {status}."));
        }
        let mut body = Vec::new();
        let mut chunk = vec![0u8; 64 * 1024];
        loop {
            let mut read = 0u32;
            WinHttpReadData(request, chunk.as_mut_ptr() as *mut _, chunk.len() as u32, &mut read).map_err(|_| FAILED)?;
            if read == 0 {
                break;
            }
            body.extend_from_slice(&chunk[..read as usize]);
            if body.len() > limit {
                return Err(String::from("The download is larger than expected."));
            }
        }
        Ok(body)
    }
}

/// The SHA-256 of `data` as lower-case hex.
pub fn sha256_hex(data: &[u8]) -> String {
    use windows::Win32::Security::Cryptography::{BCryptHash, BCRYPT_SHA256_ALG_HANDLE};
    let mut out = [0u8; 32];
    // A failure leaves zeros, which match no checksum.
    unsafe {
        let _ = BCryptHash(BCRYPT_SHA256_ALG_HANDLE, None, data, &mut out);
    }
    out.iter().map(|b| format!("{b:02x}")).collect()
}

/// The hash in a `sha256sum` line ("<64 hex digits>  Kasumi.exe"), lower-cased.
fn parse_sha(text: &str) -> Option<String> {
    let first = text.split_whitespace().next()?;
    (first.len() == 64 && first.bytes().all(|b| b.is_ascii_hexdigit())).then(|| first.to_ascii_lowercase())
}

/// Downloads the release's `Kasumi.exe`, checks it against the release's `Kasumi.exe.sha256`, swaps
/// the running program's file for it, and starts it (`--restart`: it waits for this copy to end). The
/// caller then asks the running copies to quit. The old file stays as `Kasumi.exe.old` until the new
/// copy removes it. An error leaves the running file as it was, unless the swap itself had finished.
pub fn install(release: &Release) -> Result<(), String> {
    use std::os::windows::process::CommandExt;
    const CREATE_NEW_PROCESS_GROUP: u32 = 0x0000_0200;
    const CREATE_BREAKAWAY_FROM_JOB: u32 = 0x0100_0000;
    let (Some(exe_url), Some(sha_url)) = (&release.exe_url, &release.sha_url) else {
        return Err(String::from("This release has no download."));
    };
    let sha = parse_sha(&String::from_utf8_lossy(&download(sha_url, 4096)?)).ok_or_else(|| String::from("The release's checksum file is unreadable."))?;
    let bytes = download(exe_url, 256 << 20)?;
    if bytes.len() < 1 << 20 || !bytes.starts_with(b"MZ") {
        return Err(String::from("The download isn't a program."));
    }
    if sha256_hex(&bytes) != sha {
        return Err(String::from("The download doesn't match its checksum, so it wasn't installed."));
    }
    let this = std::env::current_exe().map_err(|e| e.to_string())?;
    let name = this.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_else(|| String::from("Kasumi.exe"));
    let (new, old) = (this.with_file_name(format!("{name}.new")), this.with_file_name(format!("{name}.old")));
    std::fs::write(&new, &bytes).map_err(|e| format!("Couldn't save the update: {e}"))?;
    let _ = std::fs::remove_file(&old);
    // A running program's file can be renamed but not overwritten.
    if let Err(e) = std::fs::rename(&this, &old) {
        let _ = std::fs::remove_file(&new);
        return Err(format!("Couldn't replace the program: {e}"));
    }
    if let Err(e) = std::fs::rename(&new, &this) {
        let _ = std::fs::rename(&old, &this);
        let _ = std::fs::remove_file(&new);
        return Err(format!("Couldn't replace the program: {e}"));
    }
    std::process::Command::new(&this)
        .arg("--restart")
        .creation_flags(CREATE_NEW_PROCESS_GROUP | CREATE_BREAKAWAY_FROM_JOB)
        .spawn()
        .map_err(|e| format!("Updated, but Kasumi couldn't restart ({e}). Start it again."))?;
    Ok(())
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
        assert_eq!(parse_release(body), Some(Release { version: "0.2.0".into(), url: "https://github.com/o/r/releases/tag/v0.2.0".into(), exe_url: None, sha_url: None }));
    }


    #[test]
    fn a_release_lists_its_program_and_checksum_downloads() {
        let body = r#"{"tag_name":"v0.2.0","html_url":"https://github.com/o/r/releases/tag/v0.2.0","assets":[
            {"name":"Kasumi.exe","browser_download_url":"https://github.com/o/r/releases/download/v0.2.0/Kasumi.exe"},
            {"name":"Kasumi.exe.sha256","browser_download_url":"https://github.com/o/r/releases/download/v0.2.0/Kasumi.exe.sha256"}]}"#;
        let r = parse_release(body).unwrap();
        assert_eq!(r.exe_url.as_deref(), Some("https://github.com/o/r/releases/download/v0.2.0/Kasumi.exe"));
        assert_eq!(r.sha_url.as_deref(), Some("https://github.com/o/r/releases/download/v0.2.0/Kasumi.exe.sha256"));
    }

    #[test]
    fn downloads_from_other_addresses_are_ignored() {
        let body = r#"{"tag_name":"v0.2.0","html_url":"https://github.com/o/r/releases/tag/v0.2.0","assets":[
            {"name":"Kasumi.exe","browser_download_url":"https://example.com/Kasumi.exe"}]}"#;
        assert_eq!(parse_release(body).unwrap().exe_url, None);
    }

    #[test]
    fn sha256_matches_the_known_digest() {
        assert_eq!(sha256_hex(b"abc"), "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad");
        assert_eq!(sha256_hex(b""), "e3b0c44298fc1c149afbf4c8996fb92427ae41e4649b934ca495991b7852b855");
    }

    #[test]
    fn a_checksum_line_gives_its_hash() {
        let hash = "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad";
        assert_eq!(parse_sha(&format!("{}  Kasumi.exe\n", hash.to_uppercase())).as_deref(), Some(hash));
        assert_eq!(parse_sha("not a hash"), None);
    }
    #[test]
    fn replies_that_are_not_releases_or_point_elsewhere_are_refused() {
        assert_eq!(parse_release(r#"{"message":"Not Found"}"#), None);
        assert_eq!(parse_release("not json"), None);
        assert_eq!(parse_release(r#"{"tag_name":"v0.2.0","html_url":"https://example.com/x"}"#), None);
        assert_eq!(parse_release(r#"{"tag_name":"nightly","html_url":"https://github.com/o/r"}"#), None);
    }
}
