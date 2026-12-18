//! A quit signal for running copies of Kasumi, so `kasumi.exe --quit` (or a build script) can close
//! them even when they run as admin and the caller does not: Windows will not let a normal process
//! end an elevated one, but it may set an event whose security lets signed-in users set it.

use windows::Win32::Foundation::{CloseHandle, HANDLE, WAIT_OBJECT_0};
use windows::Win32::Security::Authorization::{ConvertStringSecurityDescriptorToSecurityDescriptorW, SDDL_REVISION_1};
use windows::Win32::Security::{PSECURITY_DESCRIPTOR, SECURITY_ATTRIBUTES};
use windows::Win32::System::Threading::{
    CreateEventW, EVENT_MODIFY_STATE, OpenEventW, ResetEvent, SetEvent, WaitForSingleObject,
};
use windows::core::w;

/// One event per sign-in session ("Local\"), manual reset so every running copy sees it.
const NAME: windows::core::PCWSTR = w!("Local\\KasumiQuit");
/// Full access for SYSTEM, admins and signed-in users, so an admin copy's event can be set by a
/// normal one. Objects made by an admin process carry no integrity label, so a normal process may
/// write to them.
const SDDL: windows::core::PCWSTR = w!("D:(A;;0x1F0003;;;SY)(A;;0x1F0003;;;BA)(A;;0x1F0003;;;IU)");

/// The quit signal, held by a running copy.
pub struct QuitSignal(HANDLE);

// The handle is only waited on; Windows event handles may be used from any thread.
unsafe impl Send for QuitSignal {}
unsafe impl Sync for QuitSignal {}

impl QuitSignal {
    /// Opens (or makes) the signal and clears it, so a quit asked for before this copy started
    /// does not close it.
    pub fn listen() -> Option<Self> {
        unsafe {
            let mut sd = PSECURITY_DESCRIPTOR::default();
            ConvertStringSecurityDescriptorToSecurityDescriptorW(SDDL, SDDL_REVISION_1, &mut sd, None).ok()?;
            let sa = SECURITY_ATTRIBUTES {
                nLength: size_of::<SECURITY_ATTRIBUTES>() as u32,
                lpSecurityDescriptor: sd.0,
                bInheritHandle: false.into(),
            };
            let made = CreateEventW(Some(&sa), true, false, NAME);
            // The event keeps its own copy of the descriptor.
            let _ = windows::Win32::Foundation::LocalFree(Some(windows::Win32::Foundation::HLOCAL(sd.0)));
            let h = made.ok()?;
            let _ = ResetEvent(h);
            Some(Self(h))
        }
    }

    /// Whether a quit was asked for since this copy started listening.
    pub fn requested(&self) -> bool {
        unsafe { WaitForSingleObject(self.0, 0) == WAIT_OBJECT_0 }
    }

    /// Blocks until a quit is asked for.
    pub fn wait(&self) {
        unsafe {
            WaitForSingleObject(self.0, u32::MAX);
        }
    }
}

impl Drop for QuitSignal {
    fn drop(&mut self) {
        unsafe {
            let _ = CloseHandle(self.0);
        }
    }
}

/// Asks every running copy to quit. Returns false when none is listening.
pub fn ask_all() -> bool {
    unsafe {
        match OpenEventW(EVENT_MODIFY_STATE, false, NAME) {
            Ok(h) => {
                let ok = SetEvent(h).is_ok();
                let _ = CloseHandle(h);
                ok
            }
            Err(_) => false,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_quit_reaches_listeners_and_new_ones_start_clear() {
        let a = QuitSignal::listen().expect("event");
        assert!(!a.requested());
        assert!(ask_all());
        assert!(a.requested());
        let b = QuitSignal::listen().expect("event");
        assert!(!b.requested() && !a.requested(), "a new copy clears an old quit");
    }
}
