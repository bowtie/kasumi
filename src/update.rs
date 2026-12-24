//! The update check and the update itself. It asks GitHub for the newest release and says whether it
//! is newer than this build. Installing downloads `Kasumi.exe` and its `.sha256` from that release,
//! checks the hash, swaps the running program's file for the new one, and starts it.

use windows::core::{w, PCWSTR};
use windows::Win32::Networking::WinHttp::*;

/// The GitHub repository whose releases are checked, as `owner/name`. Empty until the repository
/// exists: nothing is checked then.
pub const REPO: &str = "bowtie/kasumi";

/// A newer version found while the settings window was hidden waits in one file beside the config, for the overlay to
/// announce from the tray; the last one the user was told about is kept in another, so each is announced once.
fn note_file(name: &str) -> std::path::PathBuf {
    crate::config::Config::path().with_file_name(name)
}

/// Leaves `version` for the overlay to announce, unless the user has been told already.
pub fn announce(version: &str) {
    if std::fs::read_to_string(note_file("update-told.txt")).is_ok_and(|told| told.trim() == version) {
        return;
    }
    let _ = std::fs::write(note_file("update-found.txt"), version);
}

/// The version waiting to be announced, if it is still newer than this one.
pub fn to_announce() -> Option<String> {
    let found = std::fs::read_to_string(note_file("update-found.txt")).ok()?;
    let found = found.trim();
    is_newer(found, env!("CARGO_PKG_VERSION")).then(|| found.to_string())
}

/// The user has been told about `version`.
pub fn told(version: &str) {
    // The tests' windows show made-up versions.
    if cfg!(test) {
        return;
    }
    let _ = std::fs::write(note_file("update-told.txt"), version);
    let _ = std::fs::remove_file(note_file("update-found.txt"));
}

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

/// The newest release, or `None` in a build without a repository; an error when GitHub can't be reached
/// or doesn't give one. For the "Check now" button, which says which.
pub fn check() -> Result<Option<Release>, String> {
    // Development builds: a `fake-update.txt` beside the program (the version, then the path of a program to
    // install) stands in for the environment variables below, which do not survive the administrator prompt.
    if cfg!(debug_assertions)
        && let Some(text) = std::env::current_exe().ok().and_then(|p| std::fs::read_to_string(p.with_file_name("fake-update.txt")).ok())
    {
        let mut lines = text.lines().map(str::trim);
        if let Some(version) = lines.next().filter(|v| !v.is_empty()) {
            let (exe_url, sha_url) = match lines.next().filter(|f| !f.is_empty()) {
                Some(f) => (Some(format!("file:{f}")), Some(format!("file:{f}.sha256"))),
                None => (None, None),
            };
            return Ok(Some(Release { version: version.to_string(), url: "https://github.com/".into(), exe_url, sha_url }));
        }
    }
    if let Ok(v) = std::env::var("KASUMI_FAKE_UPDATE") {
        // Development builds only: shows the notice without a release.
        if cfg!(debug_assertions) {
            // KASUMI_FAKE_UPDATE_FILE: a local program to install, with its checksum beside it (`<file>.sha256`).
            let file = std::env::var("KASUMI_FAKE_UPDATE_FILE").ok();
            let (exe_url, sha_url) = match file {
                Some(f) => (Some(format!("file:{f}")), Some(format!("file:{f}.sha256"))),
                None => (None, None),
            };
            return Ok(Some(Release { version: v, url: "https://github.com/".into(), exe_url, sha_url }));
        }
    }
    if REPO.is_empty() {
        return Ok(None);
    }
    let (status, body) = get(&format!("/repos/{REPO}/releases/latest")).ok_or_else(|| String::from("Couldn't reach GitHub."))?;
    read_answer(status, &body).map(Some)
}

/// The release in GitHub's answer. Any other answer is an error: it doesn't say that there is nothing newer.
fn read_answer(status: u32, body: &str) -> Result<Release, String> {
    match status {
        200 => parse_release(body).ok_or_else(|| String::from("Couldn't read GitHub's answer.")),
        403 | 429 => Err(String::from("GitHub is busy. Try again later.")),
        404 => Err(String::from("Couldn't find a release on GitHub.")),
        _ => Err(format!("GitHub answered {status}.")),
    }
}

/// The status and the body of `https://api.github.com{path}`, over HTTPS with short timeouts.
fn get(path: &str) -> Option<(u32, String)> {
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

unsafe fn request(session: *mut core::ffi::c_void, path: &str) -> Option<(u32, String)> {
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

/// The HTTP status of an answer that has begun to arrive.
unsafe fn status_of(request: *mut core::ffi::c_void) -> Option<u32> {
    let mut status = 0u32;
    let mut len = std::mem::size_of::<u32>() as u32;
    unsafe {
        WinHttpQueryHeaders(
            request,
            WINHTTP_QUERY_STATUS_CODE | WINHTTP_QUERY_FLAG_NUMBER,
            PCWSTR::null(),
            Some(&mut status as *mut u32 as *mut core::ffi::c_void),
            &mut len,
            std::ptr::null_mut(),
        )
    }
    .ok()?;
    Some(status)
}

unsafe fn read_body(request: *mut core::ffi::c_void) -> Option<(u32, String)> {
    unsafe {
        WinHttpSendRequest(request, None, None, 0, 0, 0).ok()?;
        WinHttpReceiveResponse(request, std::ptr::null_mut()).ok()?;
        let status = status_of(request)?;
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
        Some((status, String::from_utf8_lossy(&body).into_owned()))
    }
}

/// How far an install has got, for the update card: the stage (see `Stage`) and the bytes of the program
/// downloaded so far and in all (0 until the server says).
pub static STAGE: std::sync::atomic::AtomicU8 = std::sync::atomic::AtomicU8::new(0);
pub static DONE: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
pub static TOTAL: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);

/// What an install is doing, in order.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Stage {
    Downloading = 1,
    Checking = 2,
    Saving = 3,
    Restarting = 4,
}

pub fn stage() -> Option<Stage> {
    use std::sync::atomic::Ordering::Relaxed;
    match STAGE.load(Relaxed) {
        1 => Some(Stage::Downloading),
        2 => Some(Stage::Checking),
        3 => Some(Stage::Saving),
        4 => Some(Stage::Restarting),
        _ => None,
    }
}

fn set_stage(s: Option<Stage>) {
    STAGE.store(s.map_or(0, |s| s as u8), std::sync::atomic::Ordering::Relaxed);
}

/// The bytes at a github.com address (a release's files redirect to GitHub's download servers), at
/// most `limit` of them.
fn download(url: &str, limit: usize) -> Result<Vec<u8>, String> {
    // Development builds: a `file:` address reads a local file, for trying the update without a release.
    if cfg!(debug_assertions) && let Some(path) = url.strip_prefix("file:") {
        let bytes = std::fs::read(path).map_err(|e| format!("Couldn't read {path}: {e}"))?;
        if limit > 4096 {
            TOTAL.store(bytes.len() as u64, std::sync::atomic::Ordering::Relaxed);
            // Slowed down on purpose, so the card's bar can be watched.
            for step in 1..=10u64 {
                DONE.store(bytes.len() as u64 * step / 10, std::sync::atomic::Ordering::Relaxed);
                std::thread::sleep(std::time::Duration::from_millis(250));
            }
        }
        return Ok(bytes);
    }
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
        let status = status_of(request).ok_or(FAILED)?;
        if status != 200 {
            return Err(format!("GitHub answered {status}."));
        }
        // The size, when the server says; the card shows a bar from it. The small checksum file goes by too.
        let mut total = 0u32;
        let mut tl = std::mem::size_of::<u32>() as u32;
        if WinHttpQueryHeaders(request, WINHTTP_QUERY_CONTENT_LENGTH | WINHTTP_QUERY_FLAG_NUMBER, PCWSTR::null(), Some(&mut total as *mut u32 as *mut core::ffi::c_void), &mut tl, std::ptr::null_mut()).is_err() {
            total = 0;
        }
        if limit > 4096 {
            TOTAL.store(total as u64, std::sync::atomic::Ordering::Relaxed);
        }
        let mut body = Vec::with_capacity((total as usize).min(limit));
        let mut chunk = vec![0u8; 64 * 1024];
        loop {
            let mut read = 0u32;
            WinHttpReadData(request, chunk.as_mut_ptr() as *mut _, chunk.len() as u32, &mut read).map_err(|_| FAILED)?;
            if read == 0 {
                break;
            }
            body.extend_from_slice(&chunk[..read as usize]);
            if limit > 4096 {
                DONE.store(body.len() as u64, std::sync::atomic::Ordering::Relaxed);
            }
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
    const HEX: &[u8; 16] = b"0123456789abcdef";
    let mut s = String::with_capacity(64);
    for b in out {
        s.push(HEX[(b >> 4) as usize] as char);
        s.push(HEX[(b & 15) as usize] as char);
    }
    s
}

/// The hash in a `sha256sum` line ("<64 hex digits>  Kasumi.exe"), lower-cased.
fn parse_sha(text: &str) -> Option<String> {
    let first = text.split_whitespace().next()?;
    (first.len() == 64 && first.bytes().all(|b| b.is_ascii_hexdigit())).then(|| first.to_ascii_lowercase())
}

/// Where a downloaded program waits for the restart: `<name>.new` beside the running one.
fn staged_path(this: &std::path::Path) -> std::path::PathBuf {
    let name = this.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_else(|| String::from("Kasumi.exe"));
    this.with_file_name(format!("{name}.new"))
}

/// Swaps the staged program (`<name>.new`) in for the program file at `this`. A running program's file
/// can be renamed but not overwritten, so the old one is renamed to `<name>.old` and the new one takes
/// its name. An error leaves `this` as it was.
fn swap_files(this: &std::path::Path) -> Result<(), String> {
    let new = staged_path(this);
    let old = this.with_file_name(format!("{}.old", this.file_name().unwrap_or_default().to_string_lossy()));
    let _ = std::fs::remove_file(&old);
    if let Err(e) = std::fs::rename(this, &old) {
        return Err(format!("Couldn't replace the program: {e}"));
    }
    if let Err(e) = std::fs::rename(&new, this) {
        let _ = std::fs::rename(&old, this);
        return Err(format!("Couldn't replace the program: {e}"));
    }
    Ok(())
}

/// Saves `bytes` as the staged program beside `this`.
fn stage_bytes(this: &std::path::Path, bytes: &[u8]) -> Result<(), String> {
    let new = staged_path(this);
    std::fs::write(&new, bytes).map_err(|e| {
        let _ = std::fs::remove_file(&new);
        format!("Couldn't save the update: {e}")
    })
}

/// Puts `bytes` in place of the program file at `this` (stage, then swap).
fn swap_in(this: &std::path::Path, bytes: &[u8]) -> Result<(), String> {
    stage_bytes(this, bytes)?;
    swap_files(this).inspect_err(|_| {
        let _ = std::fs::remove_file(staged_path(this));
    })
}

/// The hash of the program `download_update` staged, which `restart_update` checks it against again.
static STAGED_HASH: std::sync::Mutex<Option<String>> = std::sync::Mutex::new(None);

/// Removes the leftovers of an update from beside the running program: the old program an update set aside,
/// and a downloaded one that was never restarted into.
pub fn clean_up() {
    if let Ok(this) = std::env::current_exe() {
        let _ = std::fs::remove_file(staged_path(&this));
        let _ = std::fs::remove_file(this.with_file_name(format!("{}.old", this.file_name().unwrap_or_default().to_string_lossy())));
    }
}

/// Downloads the release's `Kasumi.exe` and checks it against the release's `Kasumi.exe.sha256`. Only a
/// program that matches is returned.
/// The verified program and its SHA-256, so the caller need not hash it again.
fn fetch_verified(release: &Release) -> Result<(Vec<u8>, String), String> {
    let (Some(exe_url), Some(sha_url)) = (&release.exe_url, &release.sha_url) else {
        return Err(String::from("This release has no download."));
    };
    DONE.store(0, std::sync::atomic::Ordering::Relaxed);
    TOTAL.store(0, std::sync::atomic::Ordering::Relaxed);
    set_stage(Some(Stage::Downloading));
    let sha = parse_sha(&String::from_utf8_lossy(&download(sha_url, 4096)?)).ok_or_else(|| String::from("The release's checksum file is unreadable."))?;
    let bytes = download(exe_url, 256 << 20)?;
    set_stage(Some(Stage::Checking));
    if bytes.len() < 1 << 20 || !bytes.starts_with(b"MZ") {
        return Err(String::from("The download isn't a program."));
    }
    if sha256_hex(&bytes) != sha {
        return Err(String::from("The download doesn't match its checksum, so it wasn't installed."));
    }
    Ok((bytes, sha))
}

/// Runs the downloaded program once (`--version`, which exits at once). Windows scans a program the first time
/// it runs, which took seconds; doing it here keeps that wait out of the restart. It also shows the file runs.
fn warm_up(path: &std::path::Path) {
    use std::os::windows::process::CommandExt;
    const CREATE_NO_WINDOW: u32 = 0x0800_0000;
    crate::collector::startup_log("update", "warm-up: started");
    let _ = std::process::Command::new(path).arg("--version").creation_flags(CREATE_NO_WINDOW).status();
    crate::collector::startup_log("update", "warm-up: done");
}

/// Downloads the release, checks it against its checksum, and saves it beside the running program as
/// `<name>.new`. Nothing is replaced: that waits for `restart_update`, when the person says so.
pub fn download_update(release: &Release) -> Result<(), String> {
    let (bytes, sha) = fetch_verified(release)?;
    let this = std::env::current_exe().map_err(|e| e.to_string())?;
    set_stage(Some(Stage::Saving));
    stage_bytes(&this, &bytes)?;
    warm_up(&staged_path(&this));
    *STAGED_HASH.lock().unwrap_or_else(|e| e.into_inner()) = Some(sha);
    // The stage stays "saving" until the card moves on, so its text doesn't fall back to "downloading".
    Ok(())
}

/// Swaps in the program `download_update` saved and starts it (`--restart`: it waits for this copy to
/// end). The caller then asks the running copies to quit. The old program stays as `<name>.old` until the
/// new copy removes it. The saved file is checked against its hash once more first.
pub fn restart_update() -> Result<(), String> {
    use std::os::windows::process::CommandExt;
    const CREATE_NEW_PROCESS_GROUP: u32 = 0x0000_0200;
    const CREATE_BREAKAWAY_FROM_JOB: u32 = 0x0100_0000;
    crate::collector::startup_log("update", "restart: clicked");
    let this = std::env::current_exe().map_err(|e| e.to_string())?;
    let expected = STAGED_HASH.lock().unwrap_or_else(|e| e.into_inner()).clone().ok_or_else(|| String::from("There is no update downloaded."))?;
    let staged = std::fs::read(staged_path(&this)).map_err(|_| String::from("The downloaded update is gone. Download it again."))?;
    if sha256_hex(&staged) != expected {
        let _ = std::fs::remove_file(staged_path(&this));
        return Err(String::from("The downloaded update changed on disk, so it wasn't installed. Download it again."));
    }
    crate::collector::startup_log("update", "restart: staged file checked");
    drop(staged);
    set_stage(Some(Stage::Restarting));
    swap_files(&this)?;
    crate::collector::startup_log("update", "restart: files swapped");
    std::process::Command::new(&this)
        .arg("--restart")
        .creation_flags(CREATE_NEW_PROCESS_GROUP | CREATE_BREAKAWAY_FROM_JOB)
        .spawn()
        .map_err(|e| format!("Updated, but Kasumi couldn't restart ({e}). Start it again."))?;
    crate::collector::startup_log("update", "restart: new copy started");
    Ok(())
}

/// The update test (development builds): run from a copy of the program, it asks GitHub for the latest
/// release, downloads and checks it, swaps it in for the copy and reports each step to `log`. It does
/// not start the new program.
pub fn selftest(log: &mut dyn FnMut(&str)) {
    let release = match check() {
        Ok(Some(r)) => r,
        Ok(None) => return log("FAIL no release found"),
        Err(e) => return log(&format!("FAIL check: {e}")),
    };
    log(&format!("release {} exe={:?} sha={:?}", release.version, release.exe_url, release.sha_url));
    let this = match std::env::current_exe() {
        Ok(p) => p,
        Err(e) => return log(&format!("FAIL current_exe: {e}")),
    };
    let before = std::fs::read(&this).map(|b| sha256_hex(&b)).unwrap_or_default();
    log(&format!("before {} {before}", this.display()));
    let (bytes, bytes_sha) = match fetch_verified(&release) {
        Ok(b) => b,
        Err(e) => return log(&format!("FAIL download: {e}")),
    };
    log(&format!("downloaded {} bytes, checksum matches {}", bytes.len(), bytes_sha));
    if let Err(e) = swap_in(&this, &bytes) {
        return log(&format!("FAIL swap: {e}"));
    }
    let after = std::fs::read(&this).map(|b| sha256_hex(&b)).unwrap_or_default();
    let old = this.with_file_name(format!("{}.old", this.file_name().unwrap_or_default().to_string_lossy()));
    let old_hash = std::fs::read(&old).map(|b| sha256_hex(&b)).unwrap_or_default();
    log(&format!("after  {after}"));
    log(&format!("old kept as {} {old_hash}", old.display()));
    log(if after == bytes_sha && old_hash == before { "PASS" } else { "FAIL files don't match" });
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
    use proptest::prelude::*;

    #[test]
    fn sha256_is_the_standards() {
        // Its published examples: nothing else can vouch for it.
        assert_eq!(sha256_hex(b"abc"), "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad");
        assert_eq!(sha256_hex(b""), "e3b0c44298fc1c149afbf4c8996fb92427ae41e4649b934ca495991b7852b855");
    }

    proptest! {
        #![proptest_config(ProptestConfig { failure_persistence: None, ..Default::default() })]

        /// Only a higher version is an update.
        #[test]
        fn versions_compare_by_number(a in [0..30u32, 0..30u32, 0..3u32], b in [0..30u32, 0..30u32, 0..3u32], v in any::<bool>()) {
            // A last zero may be left out.
            let text = |n: [u32; 3]| if n[2] == 0 { format!("{}.{}", n[0], n[1]) } else { format!("{}.{}.{}", n[0], n[1], n[2]) };
            prop_assert_eq!(is_newer(&format!("{}{}", if v { "v" } else { "" }, text(a)), &text(b)), a > b);
        }

        /// Nothing is ever fetched or opened from anywhere but github.com, whatever a reply says.
        #[test]
        fn a_reply_never_leads_elsewhere(
            page in "(https://github\\.com/|https://github\\.com\\.x\\.io/|http://github\\.com/|https://x\\.io/|file:|)[a-z/@.]{0,12}",
            link in "(https://github\\.com/|https://github\\.com\\.x\\.io/|http://github\\.com/|https://x@github\\.com/|https://x\\.io/|file:|)[a-z]{0,4}(/releases/download/)?[a-z.]{0,8}",
            cut in 0..400usize,
        ) {
            let body = serde_json::json!({"tag_name": "v9.9", "html_url": page, "assets": [
                {"name": "Kasumi.exe", "browser_download_url": link}, {"name": "Kasumi.exe.sha256", "browser_download_url": link}]}).to_string();
            let github = |url: &str| url.starts_with("https://github.com/");
            let release = parse_release(&body);
            prop_assert_eq!(release.is_some(), github(&page));
            if let Some(r) = release {
                prop_assert_eq!(r.exe_url.is_some(), github(&link) && link.contains("/releases/download/"));
                prop_assert!(r.exe_url.iter().chain(&r.sha_url).all(|u| github(u)));
            }
            // A reply that breaks off is none.
            if cut < body.len() {
                prop_assert_eq!(parse_release(&body[..cut]), None);
            }
        }

        /// Only an answer with a release in it counts as one; every other is an error, never "up to date".
        #[test]
        fn an_answer_without_a_release_is_an_error(status in prop_oneof![Just(200u32), 100..600u32], whole in any::<bool>()) {
            let body = if whole { r#"{"tag_name": "v9.9", "html_url": "https://github.com/x"}"# } else { r#"{"message": "Not Found"}"# };
            prop_assert_eq!(read_answer(status, body).is_ok(), status == 200 && whole);
        }

        /// A checksum file gives its hash, or nothing if it isn't one.
        #[test]
        fn a_checksum_is_read_whole_or_not_at_all(hash in "[0-9a-fA-F]{60,68}", after in "( {1,2}Kasumi\\.exe)?\n?") {
            prop_assert_eq!(parse_sha(&format!("{hash}{after}")), (hash.len() == 64).then(|| hash.to_lowercase()));
        }

        /// Through any run of updates, some of which fail: there is always a whole program, the newest that went in, and
        /// the one before it aside.
        #[test]
        fn an_update_never_leaves_half_a_program(updates in proptest::collection::vec((any::<Vec<u8>>(), any::<bool>()), 1..8)) {
            let dir = std::env::temp_dir().join(format!("kasumi-swap-{}", std::process::id()));
            let _ = std::fs::remove_dir_all(&dir);
            std::fs::create_dir_all(&dir).unwrap();
            let exe = dir.join("Kasumi.exe");
            let mut now = b"first".to_vec();
            std::fs::write(&exe, &now).unwrap();
            for (new, fails) in updates {
                // A folder in the way of the staged file.
                if fails {
                    std::fs::create_dir(staged_path(&exe)).unwrap();
                    prop_assert!(swap_in(&exe, &new).is_err());
                    std::fs::remove_dir(staged_path(&exe)).unwrap();
                } else {
                    swap_in(&exe, &new).unwrap();
                    prop_assert_eq!(&std::fs::read(dir.join("Kasumi.exe.old")).unwrap(), &now);
                    now = new;
                }
                prop_assert_eq!(&std::fs::read(&exe).unwrap(), &now);
                prop_assert!(!staged_path(&exe).exists());
            }
            let _ = std::fs::remove_dir_all(&dir);
        }
    }
}
