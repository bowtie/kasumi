//! The global hotkeys and what they switch.

use kasumi::config::{Config, HotkeyAction, Hotkeys};

/// The global hotkeys. They are watched by polling the keyboard state, not registered with Windows, so
/// the keys still reach the game: a registered hotkey is swallowed, and a game that uses Alt+1 itself
/// would never see it.
#[derive(Default)]
pub struct HotkeySet {
    /// What is watched now: the keys, and whether they are let go for the settings window.
    applied: Option<(Hotkeys, bool)>,
    /// Each watched hotkey: its action, modifiers and key, and whether it was down at the last look.
    watched: Vec<(HotkeyAction, u32, u32, bool)>,
}

impl HotkeySet {
    /// Watches `keys`, or lets them all go while `paused`. Does nothing when that is already so.
    pub fn apply(&mut self, keys: &Hotkeys, paused: bool) {
        if self.applied.as_ref().is_some_and(|(k, p)| k == keys && *p == paused) {
            return;
        }
        self.watched.clear();
        if !paused {
            for &action in HotkeyAction::ALL.iter() {
                if let Some((mods, vk)) = kasumi::config::parse_hotkey(keys.get(action)) {
                    // Held already (typing the combination for something else): it fires on the next press.
                    self.watched.push((action, mods, vk, true));
                }
            }
        }
        self.applied = Some((keys.clone(), paused));
    }

    /// The hotkeys pressed since the last call: the key just went down with exactly the modifiers asked for.
    pub fn pressed(&mut self) -> Vec<HotkeyAction> {
        use kasumi::config::{MOD_ALT, MOD_CONTROL, MOD_SHIFT, MOD_WIN};
        use windows::Win32::UI::Input::KeyboardAndMouse::GetAsyncKeyState;
        let down = |vk: u32| unsafe { (GetAsyncKeyState(vk as i32) as u16) & 0x8000 != 0 };
        let have = [(MOD_ALT, 0x12), (MOD_CONTROL, 0x11), (MOD_SHIFT, 0x10), (MOD_WIN, 0x5B)]
            .iter()
            .fold(0u32, |m, &(flag, vk)| m | if down(vk) || (vk == 0x5B && down(0x5C)) { flag } else { 0 });
        let mut out = Vec::new();
        for (action, mods, vk, was) in self.watched.iter_mut() {
            let now = have == *mods && down(*vk);
            if now && !*was {
                out.push(*action);
            }
            *was = now;
        }
        out
    }
}

/// Whether the settings window is waiting for a new hotkey (see `settings_ui::RECORDING_EVENT`).
pub fn hotkey_being_recorded() -> bool {
    use windows::Win32::Foundation::{CloseHandle, WAIT_OBJECT_0};
    use windows::Win32::System::Threading::{OpenEventW, WaitForSingleObject, SYNCHRONIZATION_SYNCHRONIZE};
    unsafe {
        match OpenEventW(SYNCHRONIZATION_SYNCHRONIZE, false, kasumi::settings_ui::RECORDING_EVENT) {
            Ok(h) => {
                let set = WaitForSingleObject(h, 0) == WAIT_OBJECT_0;
                let _ = CloseHandle(h);
                set
            }
            Err(_) => false,
        }
    }
}

/// Shows or hides one part (from its hotkey) and saves it, so the settings window shows it too.
pub fn toggle_part(cfg: &mut Config, part: HotkeyAction) {
    match part {
        HotkeyAction::Panel => cfg.show_panel = !cfg.show_panel,
        HotkeyAction::Pacing => cfg.pacing.shown = !cfg.pacing.shown,
        HotkeyAction::Latency => cfg.latency.shown = !cfg.latency.shown,
        HotkeyAction::Toggle => return,
    }
    let _ = cfg.save();
}

pub fn or_none(key: &str) -> &str {
    if key.is_empty() { "(no key)" } else { key }
}

/// The show/hide hotkey or the tray menu. With a game in front it switches the overlay on or off and saves
/// that, so the settings window shows it too. Without one it shows the waiting panel until pressed
/// again, so the panel can be checked outside a game.
pub fn toggle_shown(cfg: &mut Config, game_in_front: bool, forced: &mut bool) {
    if game_in_front {
        cfg.enabled = !cfg.enabled;
        let _ = cfg.save();
        *forced = false;
    } else {
        *forced = !*forced;
    }
}
