//! What the overlay is showing, for the settings window's preview: the game it follows now and the
//! games it has followed lately. The overlay writes it next to the config file (`live.json`) when it
//! changes; the settings window reads it twice a second.

use serde::{Deserialize, Serialize};
use std::path::PathBuf;

/// How many recent games the picker lists.
pub const RECENT_MAX: usize = 4;

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Live {
    /// The game shown now, if any.
    pub game: Option<LiveGame>,
    /// Games followed lately, the latest first.
    pub recent: Vec<RecentGame>,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct LiveGame {
    /// The process's name without ".exe".
    pub name: String,
    /// Its file name ("Client-Win64-Shipping.exe"), what pinning matches.
    pub exe: String,
    /// Its process.
    pub pid: u32,
    /// Its full path, for its icon; empty when Windows won't say (some anti-cheats).
    pub path: String,
    pub api: String,
    /// How its frames reach the screen ("Independent flip"), and whether that is a direct path.
    pub mode: String,
    pub mode_ok: bool,
    /// Its window's client size in pixels.
    pub size: Option<(u32, u32)>,
    /// The frame generation running ("DLSS").
    pub frame_gen: Option<String>,
    /// Whether it sends Reflex markers.
    pub reflex: bool,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct RecentGame {
    pub name: String,
    pub exe: String,
    pub path: String,
}

impl Live {
    pub fn path() -> PathBuf {
        crate::config::Config::path().with_file_name("live.json")
    }

    /// The last saved state, or an empty one.
    pub fn load() -> Live {
        let mut live: Live = std::fs::read_to_string(Self::path()).ok().and_then(|s| serde_json::from_str(&s).ok()).unwrap_or_default();
        // Kasumi 0.3 could take its own window for a game when its file had another name.
        live.recent.retain(|g| g.name != KASUMI);
        live
    }

    /// Writes it whole, through a temporary file, so a reader never sees half of it.
    pub fn save(&self) {
        let path = Self::path();
        let tmp = path.with_extension(format!("json.{}.tmp", std::process::id()));
        if let Some(dir) = path.parent() {
            let _ = std::fs::create_dir_all(dir);
        }
        if let Ok(text) = serde_json::to_string(self)
            && std::fs::write(&tmp, text).is_ok() && std::fs::rename(&tmp, &path).is_err()
        {
            // Windows can refuse to replace a file a reader holds open: try once more without it.
            let _ = std::fs::remove_file(&path);
            let _ = std::fs::rename(&tmp, &path);
        }
    }

    /// Puts a game at the top of the recent list (once, by file name), keeping at most `RECENT_MAX`.
    pub fn note(&mut self, game: RecentGame) {
        // A process Windows won't describe has no name or icon worth listing.
        if game.path.is_empty() {
            return;
        }
        self.recent.retain(|g| !g.exe.eq_ignore_ascii_case(&game.exe));
        self.recent.insert(0, game);
        self.recent.truncate(RECENT_MAX);
    }
}

/// The product name in Kasumi's own file.
const KASUMI: &str = "Kasumi";

/// Whether a program's file is a copy of Kasumi, whatever it is called.
pub fn is_kasumi(path: &str) -> bool {
    display_name(path, "") == KASUMI
}

/// What a game is called for people: the product name in its file's version information
/// ("Marvel Rivals"), else its description, else `fallback` (the process name). Engine names
/// ("Unreal Engine") are skipped, since they name every game made with it. Looked up once per file.
pub fn display_name(path: &str, fallback: &str) -> String {
    use std::collections::HashMap;
    use std::sync::{Mutex, OnceLock};
    static CACHE: OnceLock<Mutex<HashMap<String, String>>> = OnceLock::new();
    let cache = CACHE.get_or_init(Default::default);
    if path.is_empty() {
        return fallback.to_string();
    }
    if let Some(found) = cache.lock().unwrap().get(path) {
        return found.clone();
    }
    let name = version_string(path, "ProductName")
        .filter(|n| usable_name(n))
        .or_else(|| version_string(path, "FileDescription").filter(|n| usable_name(n)))
        .unwrap_or_else(|| fallback.to_string());
    cache.lock().unwrap().insert(path.to_string(), name.clone());
    name
}

fn usable_name(name: &str) -> bool {
    let lower = name.to_ascii_lowercase();
    !lower.is_empty() && !["unreal engine", "unity", "windows", "operating system", "application"].iter().any(|g| lower.contains(g))
}

/// One string from a file's version information, such as "ProductName".
fn version_string(path: &str, key: &str) -> Option<String> {
    use windows::core::PCWSTR;
    use windows::Win32::Storage::FileSystem::{GetFileVersionInfoSizeW, GetFileVersionInfoW, VerQueryValueW};
    let wide = |s: &str| -> Vec<u16> { s.encode_utf16().chain([0]).collect() };
    let file = wide(path);
    unsafe {
        let size = GetFileVersionInfoSizeW(PCWSTR(file.as_ptr()), None);
        if size == 0 {
            return None;
        }
        let mut data = vec![0u8; size as usize];
        GetFileVersionInfoW(PCWSTR(file.as_ptr()), None, size, data.as_mut_ptr() as *mut _).ok()?;
        // The languages the file has strings in; the first is the one to read.
        let mut lang: *mut core::ffi::c_void = std::ptr::null_mut();
        let mut len = 0u32;
        let translation = wide("\\VarFileInfo\\Translation");
        let (l, cp) = if VerQueryValueW(data.as_ptr() as *const _, PCWSTR(translation.as_ptr()), &mut lang, &mut len).as_bool() && len >= 4 {
            let pair = std::slice::from_raw_parts(lang as *const u16, 2);
            (pair[0], pair[1])
        } else {
            (0x0409, 0x04b0)
        };
        let query = wide(&format!("\\StringFileInfo\\{l:04x}{cp:04x}\\{key}"));
        let mut text: *mut core::ffi::c_void = std::ptr::null_mut();
        let mut chars = 0u32;
        if !VerQueryValueW(data.as_ptr() as *const _, PCWSTR(query.as_ptr()), &mut text, &mut chars).as_bool() || chars == 0 {
            return None;
        }
        let s = std::slice::from_raw_parts(text as *const u16, chars as usize);
        let s = String::from_utf16_lossy(s);
        let s = s.trim_end_matches('\0').trim().to_string();
        (!s.is_empty()).then_some(s)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use proptest::prelude::*;

    proptest! {
        #![proptest_config(ProptestConfig { failure_persistence: None, ..Default::default() })]

        /// Whatever is played: the last game is on top, none is listed twice, and there are never too many.
        #[test]
        fn recent_games_are_listed_once_latest_first(games in proptest::collection::vec((0..20u32, any::<bool>(), any::<bool>()), 1..60)) {
            let mut live = Live::default();
            let mut want: Vec<String> = Vec::new();
            for (n, upper, known) in games {
                let exe = if upper { format!("GAME{n}.EXE") } else { format!("game{n}.exe") };
                live.note(RecentGame { name: exe.clone(), exe: exe.clone(), path: if known { format!("C:\\games\\{exe}") } else { String::new() } });
                if known {
                    want.retain(|e| !e.eq_ignore_ascii_case(&exe));
                    want.insert(0, exe);
                    want.truncate(RECENT_MAX);
                }
                prop_assert_eq!(live.recent.iter().map(|g| g.exe.clone()).collect::<Vec<_>>(), want.clone());
            }
        }
    }
}
