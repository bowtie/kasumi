//! The logs that release builds keep too, in %ProgramData%\Kasumi: the overlay runs without a console. They stay on
//! this computer.

use std::io::Write;
use std::path::PathBuf;

pub fn folder() -> PathBuf {
    PathBuf::from(std::env::var_os("ProgramData").unwrap_or_else(|| "C:\\ProgramData".into())).join("Kasumi")
}

/// Adds a line to `<name>.log`. Past 1 MB the log is replaced by a fresh one, keeping the last as `<name>.old.log`.
pub fn append(name: &str, line: &str) {
    let dir = folder();
    let _ = std::fs::create_dir_all(&dir);
    let path = dir.join(format!("{name}.log"));
    if std::fs::metadata(&path).is_ok_and(|m| m.len() > 1_000_000) {
        let _ = std::fs::rename(&path, dir.join(format!("{name}.old.log")));
    }
    if let Ok(mut file) = std::fs::OpenOptions::new().create(true).append(true).open(path) {
        let _ = file.write_all(format!("{line}\n").as_bytes());
    }
}

/// The local time, as the logs date their lines.
pub fn stamp() -> String {
    let t = unsafe { windows::Win32::System::SystemInformation::GetLocalTime() };
    format!("{:04}-{:02}-{:02} {:02}:{:02}:{:02}", t.wYear, t.wMonth, t.wDay, t.wHour, t.wMinute, t.wSecond)
}

/// Notes in crash.log why `part` of Kasumi (the overlay, the settings window) ended.
pub fn crash(part: &str, why: &str) {
    append("crash", &format!("{} Kasumi {} {part}: {why}", stamp(), env!("CARGO_PKG_VERSION")));
}

/// From now on every panic is noted, with where in the code it was. In release builds a panic ends the program at once,
/// but this still runs first.
pub fn note_panics(part: &'static str) {
    let usual = std::panic::take_hook();
    std::panic::set_hook(Box::new(move |info| {
        crash(part, &info.to_string().replace('\n', " "));
        usual(info);
    }));
}
