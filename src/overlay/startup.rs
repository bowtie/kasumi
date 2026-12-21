//! Checks and helpers for starting up: one instance, administrator rights, the old service.

use std::process::Command;
use std::time::Duration;
use windows::core::{PCWSTR, Result, w};

/// Takes the one-overlay-at-a-time mutex, which lives as long as the process. `Some(true)` when
/// another copy has it, `Some(false)` when this one now does, `None` when that can't be told. The
/// mutex lets users signed in at the PC open it, so a normal copy can see an elevated one's (with the
/// default access it would be refused, and the second copy would start anyway).
pub fn single_instance() -> Option<bool> {
    use windows::core::w;
    use windows::Win32::Foundation::{GetLastError, LocalFree, ERROR_ACCESS_DENIED, ERROR_ALREADY_EXISTS, HLOCAL};
    use windows::Win32::Security::Authorization::{ConvertStringSecurityDescriptorToSecurityDescriptorW, SDDL_REVISION_1};
    use windows::Win32::Security::{PSECURITY_DESCRIPTOR, SECURITY_ATTRIBUTES};
    use windows::Win32::System::Threading::CreateMutexW;
    unsafe {
        let mut sd = PSECURITY_DESCRIPTOR::default();
        // Full access for SYSTEM, administrators and signed-in users.
        let have_sd = ConvertStringSecurityDescriptorToSecurityDescriptorW(
            w!("D:(A;;0x1F0001;;;SY)(A;;0x1F0001;;;BA)(A;;0x1F0001;;;IU)"),
            SDDL_REVISION_1,
            &mut sd,
            None,
        )
        .is_ok();
        let sa = SECURITY_ATTRIBUTES {
            nLength: std::mem::size_of::<SECURITY_ATTRIBUTES>() as u32,
            lpSecurityDescriptor: sd.0,
            bInheritHandle: false.into(),
        };
        let made = CreateMutexW(have_sd.then_some(&sa as *const _), true, w!("Local\\Kasumi.Overlay.Single"));
        let last = GetLastError();
        if have_sd {
            let _ = LocalFree(Some(HLOCAL(sd.0)));
        }
        match made {
            Ok(_) if last == ERROR_ALREADY_EXISTS => Some(true),
            Ok(_) => Some(false),
            Err(_) if last == ERROR_ACCESS_DENIED => Some(true),
            Err(_) => None,
        }
    }
}

pub fn is_elevated() -> bool {
    use windows::Win32::Foundation::{CloseHandle, HANDLE};
    use windows::Win32::Security::{GetTokenInformation, TokenElevation, TOKEN_ELEVATION, TOKEN_QUERY};
    use windows::Win32::System::Threading::{GetCurrentProcess, OpenProcessToken};
    unsafe {
        let mut token = HANDLE::default();
        if OpenProcessToken(GetCurrentProcess(), TOKEN_QUERY, &mut token).is_err() {
            return false;
        }
        let mut elevation = TOKEN_ELEVATION::default();
        let mut len = 0u32;
        let ok = GetTokenInformation(
            token,
            TokenElevation,
            Some(&mut elevation as *mut _ as *mut core::ffi::c_void),
            std::mem::size_of::<TOKEN_ELEVATION>() as u32,
            &mut len,
        )
        .is_ok();
        let _ = CloseHandle(token);
        ok && elevation.TokenIsElevated != 0
    }
}

/// Whether another Kasumi already holds the single-instance mutex (see `single_instance`), without
/// taking it: a copy started without administrator rights checks this before it asks for them.
pub fn already_running() -> bool {
    use windows::core::w;
    use windows::Win32::Foundation::CloseHandle;
    use windows::Win32::System::Threading::{OpenMutexW, SYNCHRONIZATION_SYNCHRONIZE};
    unsafe {
        match OpenMutexW(SYNCHRONIZATION_SYNCHRONIZE, false, w!("Local\\Kasumi.Overlay.Single")) {
            Ok(h) => {
                let _ = CloseHandle(h);
                true
            }
            Err(_) => false,
        }
    }
}

/// Whether Kasumi 0.1's background service is still installed.
pub fn old_service_exists() -> bool {
    use windows::Win32::System::Services::{CloseServiceHandle, OpenSCManagerW, OpenServiceW, SC_MANAGER_CONNECT, SERVICE_QUERY_STATUS};
    unsafe {
        let Ok(manager) = OpenSCManagerW(None, None, SC_MANAGER_CONNECT) else { return false };
        let found = match OpenServiceW(manager, w!("Kasumi"), SERVICE_QUERY_STATUS) {
            Ok(service) => {
                let _ = CloseServiceHandle(service);
                true
            }
            Err(_) => false,
        };
        let _ = CloseServiceHandle(manager);
        found
    }
}

/// Kasumi 0.1 could install a background service, which is gone: Kasumi runs as administrator itself.
/// Removes one left behind (and its copy in Program Files), once, if it is there.
pub fn remove_old_service() {
    use std::os::windows::process::CommandExt;
    const CREATE_NO_WINDOW: u32 = 0x0800_0000;
    let sc = |args: &[&str]| Command::new("sc.exe").args(args).creation_flags(CREATE_NO_WINDOW).output().ok();
    // Asked of the service manager directly: no process is started on a launch with nothing to remove.
    if !old_service_exists() {
        return;
    }
    let _ = sc(&["stop", "Kasumi"]);
    let _ = sc(&["delete", "Kasumi"]);
    // Program Files comes from the known folder, not the environment, which any program running as
    // the user can change.
    use windows::Win32::System::Com::CoTaskMemFree;
    use windows::Win32::UI::Shell::{FOLDERID_ProgramFiles, KF_FLAG_DEFAULT, SHGetKnownFolderPath};
    let dir = unsafe {
        let Ok(path) = SHGetKnownFolderPath(&FOLDERID_ProgramFiles, KF_FLAG_DEFAULT, None) else { return };
        let dir = path.to_string();
        CoTaskMemFree(Some(path.0 as *const _));
        let Ok(dir) = dir else { return };
        dir
    };
    // The service stops a moment after the stop request; the copy is locked until then.
    for _ in 0..20 {
        if std::fs::remove_file(std::path::Path::new(&dir).join("Kasumi").join("kasumi-service.exe")).is_ok() {
            let _ = std::fs::remove_dir(std::path::Path::new(&dir).join("Kasumi"));
            return;
        }
        std::thread::sleep(Duration::from_millis(250));
    }
}

/// Gives `--frametest` somewhere to print: the terminal it was started from, or its own console
/// when there is none (for example after the UAC relaunch, which has no parent terminal).
pub fn attach_parent_console() {
    use windows::Win32::System::Console::{ATTACH_PARENT_PROCESS, AllocConsole, AttachConsole};
    unsafe {
        if AttachConsole(ATTACH_PARENT_PROCESS).is_err() {
            let _ = AllocConsole();
        }
    }
}

/// Shows an error in a message box: a windowed program has no console to print it to.
pub fn error_box(text: &str) {
    use windows::Win32::UI::WindowsAndMessaging::{MB_ICONERROR, MB_OK, MessageBoxW};
    let text: Vec<u16> = text.encode_utf16().chain([0]).collect();
    unsafe {
        MessageBoxW(None, PCWSTR(text.as_ptr()), w!("Kasumi"), MB_OK | MB_ICONERROR);
    }
}

/// Starts this program again with administrator rights (shows the UAC prompt).
pub fn relaunch_elevated(params: &str) -> Result<()> {
    use windows::Win32::UI::Shell::{ShellExecuteExW, SHELLEXECUTEINFOW};
    use windows::Win32::UI::WindowsAndMessaging::SW_SHOWNORMAL;
    let exe = std::env::current_exe().map_err(|e| windows::core::Error::new(windows::core::HRESULT(-1), e.to_string()))?;
    let exe: Vec<u16> = exe.as_os_str().to_string_lossy().encode_utf16().chain([0]).collect();
    let params: Vec<u16> = params.encode_utf16().chain([0]).collect();
    let mut info = SHELLEXECUTEINFOW {
        cbSize: std::mem::size_of::<SHELLEXECUTEINFOW>() as u32,
        lpVerb: w!("runas"),
        lpFile: PCWSTR(exe.as_ptr()),
        lpParameters: if params.len() > 1 { PCWSTR(params.as_ptr()) } else { PCWSTR::null() },
        nShow: SW_SHOWNORMAL.0,
        ..Default::default()
    };
    unsafe { ShellExecuteExW(&mut info) }
}
