//! What the overlay is showing, for the settings window's preview: the game it follows now and the
//! games it has followed lately. The overlay writes it next to the config file (`live.json`) when it
//! changes; the settings window reads it twice a second.

use serde::{Deserialize, Serialize};
use std::path::PathBuf;

/// How many recent games the picker lists.
pub const RECENT_MAX: usize = 8;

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
        std::fs::read_to_string(Self::path()).ok().and_then(|s| serde_json::from_str(&s).ok()).unwrap_or_default()
    }

    /// Writes it whole, through a temporary file, so a reader never sees half of it.
    pub fn save(&self) {
        let path = Self::path();
        let tmp = path.with_extension(format!("json.{}.tmp", std::process::id()));
        if let Some(dir) = path.parent() {
            let _ = std::fs::create_dir_all(dir);
        }
        if let Ok(text) = serde_json::to_string(self) {
            if std::fs::write(&tmp, text).is_ok() && std::fs::rename(&tmp, &path).is_err() {
                // Windows can refuse to replace a file a reader holds open: try once more without it.
                let _ = std::fs::remove_file(&path);
                let _ = std::fs::rename(&tmp, &path);
            }
        }
    }

    /// Puts a game at the top of the recent list (once, by file name), keeping at most `RECENT_MAX`.
    pub fn note(&mut self, game: RecentGame) {
        self.recent.retain(|g| !g.exe.eq_ignore_ascii_case(&game.exe));
        self.recent.insert(0, game);
        self.recent.truncate(RECENT_MAX);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn recent_games_are_listed_once_latest_first() {
        let mut live = Live::default();
        let g = |exe: &str| RecentGame { name: exe.into(), exe: exe.into(), path: String::new() };
        for i in 0..10 {
            live.note(g(&format!("game{i}.exe")));
        }
        live.note(g("GAME5.exe"));
        assert_eq!(live.recent.len(), RECENT_MAX);
        assert_eq!(live.recent[0].exe, "GAME5.exe");
        assert_eq!(live.recent.iter().filter(|r| r.exe.eq_ignore_ascii_case("game5.exe")).count(), 1);
    }
}
