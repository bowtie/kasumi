//! The settings window's process: started from the tray, tied to this one by a job object.

use std::process::Command;
use windows::Win32::Foundation::{HWND, LPARAM};

/// The settings window process, tied to this process by a job object: Windows closes the job
/// handle when this process ends (normal exit, Ctrl+C, or a crash) and then kills the window.
pub struct SettingsProcess {
    child: std::process::Child,
    job: Option<windows::Win32::Foundation::HANDLE>,
}

impl SettingsProcess {
    pub fn stop(&mut self) {
        if let Some(job) = self.job.take() {
            unsafe {
                let _ = windows::Win32::Foundation::CloseHandle(job);
            }
        }
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

impl Drop for SettingsProcess {
    fn drop(&mut self) {
        self.stop();
    }
}

/// Starts the settings window in its own process (this exe with `--settings`).
pub fn start_settings() -> Option<SettingsProcess> {
    use std::os::windows::process::CommandExt;
    const CREATE_NO_WINDOW: u32 = 0x0800_0000;
    let exe = std::env::current_exe().ok()?;
    let mut cmd = Command::new(exe);
    cmd.arg("--settings").creation_flags(CREATE_NO_WINDOW);
    match spawn_tied(&mut cmd) {
        Ok(p) => Some(p),
        Err(e) => {
            eprintln!("Could not start the settings window: {e}");
            None
        }
    }
}

/// Spawns `cmd` and puts the child in a job object that kills it when the job handle closes.
/// Returns an error (and kills the child) if the job cannot be set up.
pub fn spawn_tied(cmd: &mut Command) -> std::result::Result<SettingsProcess, String> {
    let mut child = cmd.spawn().map_err(|e| format!("spawn: {e}"))?;
    match unsafe { attach_job(&child) } {
        Ok(job) => Ok(SettingsProcess { child, job: Some(job) }),
        Err(e) => {
            let _ = child.kill();
            let _ = child.wait();
            Err(e)
        }
    }
}

pub unsafe fn attach_job(
    child: &std::process::Child,
) -> std::result::Result<windows::Win32::Foundation::HANDLE, String> {
    use windows::Win32::Foundation::{CloseHandle, HANDLE};
    use windows::Win32::System::JobObjects::{
        AssignProcessToJobObject, CreateJobObjectW, JOBOBJECT_EXTENDED_LIMIT_INFORMATION,
        JOB_OBJECT_LIMIT_BREAKAWAY_OK, JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE, JobObjectExtendedLimitInformation,
        SetInformationJobObject,
    };
    use windows::Win32::System::Threading::{OpenProcess, PROCESS_SET_QUOTA, PROCESS_TERMINATE};

    let job: HANDLE = CreateJobObjectW(None, None).map_err(|e| format!("CreateJobObjectW: {e}"))?;
    let mut info = JOBOBJECT_EXTENDED_LIMIT_INFORMATION::default();
    info.BasicLimitInformation.LimitFlags = JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE | JOB_OBJECT_LIMIT_BREAKAWAY_OK;
    if let Err(e) = SetInformationJobObject(
        job,
        JobObjectExtendedLimitInformation,
        &info as *const _ as *const core::ffi::c_void,
        std::mem::size_of::<JOBOBJECT_EXTENDED_LIMIT_INFORMATION>() as u32,
    ) {
        let _ = CloseHandle(job);
        return Err(format!("SetInformationJobObject: {e}"));
    }
    let process = match OpenProcess(PROCESS_SET_QUOTA | PROCESS_TERMINATE, false, child.id()) {
        Ok(p) => p,
        Err(e) => {
            let _ = CloseHandle(job);
            return Err(format!("OpenProcess: {e}"));
        }
    };
    let assigned = AssignProcessToJobObject(job, process);
    let _ = CloseHandle(process);
    if let Err(e) = assigned {
        let _ = CloseHandle(job);
        return Err(format!("AssignProcessToJobObject: {e}"));
    }
    Ok(job)
}

pub fn focus_settings_window(pid: u32) {
    use windows::core::BOOL;
    use windows::Win32::UI::WindowsAndMessaging::{
        EnumWindows, GetWindowTextW, GetWindowThreadProcessId, IsWindowVisible, SetForegroundWindow, ShowWindow, SW_RESTORE, SW_SHOW,
    };
    struct Ctx {
        pid: u32,
        found: Option<HWND>,
    }
    // The settings window, shown or hidden (closing it only hides it): the process's window titled
    // "Kasumi".
    unsafe extern "system" fn find(hwnd: HWND, lparam: LPARAM) -> BOOL {
        let ctx = &mut *(lparam.0 as *mut Ctx);
        let mut wpid = 0u32;
        GetWindowThreadProcessId(hwnd, Some(&mut wpid));
        if wpid == ctx.pid {
            let mut title = [0u16; 16];
            let n = GetWindowTextW(hwnd, &mut title).max(0) as usize;
            if String::from_utf16_lossy(&title[..n.min(16)]) == "Kasumi" {
                ctx.found = Some(hwnd);
                return BOOL(0);
            }
        }
        BOOL(1)
    }
    let mut ctx = Ctx { pid, found: None };
    unsafe {
        let _ = EnumWindows(Some(find), LPARAM(&mut ctx as *mut Ctx as isize));
        if let Some(hwnd) = ctx.found {
            if !IsWindowVisible(hwnd).as_bool() {
                let _ = ShowWindow(hwnd, SW_SHOW);
            }
            let _ = ShowWindow(hwnd, SW_RESTORE);
            let _ = SetForegroundWindow(hwnd);
        }
    }
}

/// Shows the settings window, or brings it back to the front when it is already open.
pub fn open_or_focus_settings(settings: &mut Option<SettingsProcess>) {
    if let Some(s) = settings.as_mut() && s.child.try_wait().ok().flatten().is_none() {
        focus_settings_window(s.child.id());
        return;
    }
    *settings = None;
    *settings = start_settings();
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::Duration;

    #[test]
    fn closing_the_job_handle_kills_the_child() {
        let mut cmd = Command::new("cmd");
        cmd.args(["/C", "ping -n 30 127.0.0.1 > nul"]);
        let mut p = spawn_tied(&mut cmd).expect("spawn child in job");
        let job = p.job.take().unwrap();
        unsafe {
            let _ = windows::Win32::Foundation::CloseHandle(job);
        }
        let mut exited = false;
        for _ in 0..50 {
            if p.child.try_wait().unwrap().is_some() {
                exited = true;
                break;
            }
            std::thread::sleep(Duration::from_millis(100));
        }
        assert!(exited, "child must be killed when the job handle closes");
    }
}
