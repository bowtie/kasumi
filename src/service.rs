//! Background service that runs the event tracing, so the overlay itself needs no administrator
//! rights. Meant for an installed copy of Kasumi (an installer runs `--install-service` once, with
//! one UAC prompt); a portable or development copy runs as administrator instead and does not use
//! it. Like Intel PresentMon's shared service it runs as LocalSystem from Program Files.
//!
//! - It starts on demand, not with Windows: the overlay starts it when it opens (users signed in
//!   at this PC may start it, nothing more), and it stops itself 10 s after the last client leaves.
//! - Clients talk to it over the named pipe `\\.\pipe\Kasumi`: one JSON request per line
//!   (`{"v":2,"pid":1234}`), one JSON reply per line (that process's `Stats`, or an error). Nothing
//!   else is accepted: no raw events, no commands.
//! - The pipe accepts only local clients signed in at this PC (not network or service logons), and
//!   the overlay checks that the pipe really belongs to the service before trusting it.
//! - The service runs from Program Files, which only administrators can write to: a copy of the
//!   program in a folder the user can write to would let any program running as the user replace it
//!   and run code as LocalSystem.

use crate::collector::{Collector, Stats};
use serde::{Deserialize, Serialize};
use std::ffi::OsString;
use std::fs::File;
use std::io::{BufRead, BufReader, Read, Write};
use std::os::windows::io::FromRawHandle;
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};
use windows::Win32::Foundation::{CloseHandle, ERROR_PIPE_CONNECTED, GENERIC_READ, GENERIC_WRITE, GetLastError, HANDLE};
use windows::Win32::Security::Authorization::{ConvertStringSecurityDescriptorToSecurityDescriptorW, SDDL_REVISION_1};
use windows::Win32::Security::{PSECURITY_DESCRIPTOR, SECURITY_ATTRIBUTES};
use windows::Win32::Storage::FileSystem::{
    CreateFileW, FILE_FLAG_FIRST_PIPE_INSTANCE, FILE_SHARE_NONE, OPEN_EXISTING, PIPE_ACCESS_DUPLEX,
    SECURITY_IDENTIFICATION, SECURITY_SQOS_PRESENT,
};
use windows::Win32::System::Pipes::{
    ConnectNamedPipe, CreateNamedPipeW, GetNamedPipeServerProcessId, PIPE_READMODE_BYTE, PIPE_REJECT_REMOTE_CLIENTS,
    PIPE_TYPE_BYTE, PIPE_WAIT,
};
use windows::core::HSTRING;
use windows_service::service::{
    ServiceAccess, ServiceControl, ServiceControlAccept, ServiceErrorControl, ServiceExitCode, ServiceInfo,
    ServiceStartType, ServiceState, ServiceStatus, ServiceType,
};
use windows_service::service_control_handler::{self, ServiceControlHandlerResult};
use windows_service::service_manager::{ServiceManager, ServiceManagerAccess};

pub const SERVICE_NAME: &str = "Kasumi";
const DISPLAY_NAME: &str = "Kasumi";
const DESCRIPTION: &str = "Reads frame timings with Windows event tracing for the Kasumi overlay, so it \
    runs without administrator rights. Only traces while the overlay is open.";
const PIPE: &str = r"\\.\pipe\Kasumi";
const SESSION: &str = "KasumiService";
const INSTALL_DIR: &str = "Kasumi";
const INSTALL_EXE: &str = "kasumi-service.exe";
/// Bump when `Request`, `Reply` or `Stats` change shape.
const PROTOCOL: u32 = 2;
/// How long the service waits with no client before it stops itself: long enough for the overlay
/// to restart, short enough that tracing doesn't outlive it.
const IDLE_STOP: Duration = Duration::from_secs(10);
/// The service's access: the defaults (SYSTEM and Administrators manage it, users signed in at this
/// PC and services may query it), plus start (RP) for users signed in at this PC, so the overlay can
/// start it without admin rights. Stopping and changing it stay with administrators.
const SERVICE_SDDL: &str =
    "D:(A;;CCLCSWRPWPDTLOCRRC;;;SY)(A;;CCDCLCSWRPWPDTLOCRSDRCWDWO;;;BA)(A;;CCLCSWRPLOCRRC;;;IU)(A;;CCLCSWLOCRRC;;;SU)";
/// Longest request line accepted; a request is about 25 bytes.
const MAX_REQUEST: u64 = 256;
const MAX_CLIENTS: u32 = 8;
/// Pipe access: SYSTEM and Administrators full, users signed in at this PC read/write. Nobody else
/// (network logons, services, other session types) can open it.
const PIPE_SDDL: &str = "D:P(A;;GA;;;SY)(A;;GA;;;BA)(A;;GRGW;;;IU)";

#[derive(Serialize, Deserialize)]
struct Request {
    v: u32,
    /// The process to report; 0 only checks the connection (and does not start tracing).
    pid: u32,
}

#[derive(Serialize, Deserialize)]
enum Reply {
    Stats(Option<Stats>),
    Error(String),
}

// ---- Service side ----

windows_service::define_windows_service!(ffi_service_main, service_main);

/// Entry point for `--service`: hands this process to the service control manager.
pub fn run_as_service() -> Result<(), String> {
    windows_service::service_dispatcher::start(SERVICE_NAME, ffi_service_main).map_err(|e| e.to_string())
}

fn service_main(_args: Vec<OsString>) {
    let _ = serve();
}

fn serve() -> windows_service::Result<()> {
    let stop = Arc::new(AtomicBool::new(false));
    let stop_flag = stop.clone();
    let handle = service_control_handler::register(SERVICE_NAME, move |control| match control {
        ServiceControl::Stop | ServiceControl::Shutdown => {
            stop_flag.store(true, Ordering::SeqCst);
            // The accept loop waits for a client: be one, so it sees the flag.
            wake_accept_loop();
            ServiceControlHandlerResult::NoError
        }
        ServiceControl::Interrogate => ServiceControlHandlerResult::NoError,
        _ => ServiceControlHandlerResult::NotImplemented,
    })?;
    let status = |state, accept| ServiceStatus {
        service_type: ServiceType::OWN_PROCESS,
        current_state: state,
        controls_accepted: accept,
        exit_code: ServiceExitCode::Win32(0),
        checkpoint: 0,
        wait_hint: Duration::from_secs(5),
        process_id: None,
    };
    handle.set_service_status(status(ServiceState::Running, ServiceControlAccept::STOP | ServiceControlAccept::SHUTDOWN))?;
    serve_pipe(&stop);
    handle.set_service_status(status(ServiceState::Stopped, ServiceControlAccept::empty()))?;
    Ok(())
}

#[derive(Default)]
struct Shared {
    collector: Option<Collector>,
    clients: usize,
    idle_since: Option<Instant>,
}

fn serve_pipe(stop: &Arc<AtomicBool>) {
    // Started on demand: when no client comes, or shortly after the last one leaves, stop the tracing
    // and the service.
    let shared = Arc::new(Mutex::new(Shared { idle_since: Some(Instant::now()), ..Shared::default() }));
    {
        let shared = shared.clone();
        let stop = stop.clone();
        std::thread::spawn(move || {
            loop {
                std::thread::sleep(Duration::from_secs(2));
                let mut s = shared.lock().unwrap_or_else(|e| e.into_inner());
                if s.clients == 0 && s.idle_since.is_some_and(|t| t.elapsed() > IDLE_STOP) {
                    s.collector = None;
                    stop.store(true, Ordering::SeqCst);
                    drop(s);
                    // The accept loop waits for a client: be one, so it sees the flag.
                    wake_accept_loop();
                    return;
                }
            }
        });
    }
    let Some(security) = pipe_security() else { return };
    // The first instance is created with FILE_FLAG_FIRST_PIPE_INSTANCE, so this fails rather than
    // joining a pipe of the same name that another program created first.
    let mut first = true;
    while !stop.load(Ordering::SeqCst) {
        let Some(pipe) = create_pipe_instance(&security, first) else {
            std::thread::sleep(Duration::from_secs(1));
            continue;
        };
        first = false;
        let connected = unsafe { ConnectNamedPipe(pipe, None) }.is_ok() || unsafe { GetLastError() } == ERROR_PIPE_CONNECTED;
        if stop.load(Ordering::SeqCst) || !connected {
            unsafe {
                let _ = CloseHandle(pipe);
            }
            continue;
        }
        let file = unsafe { File::from_raw_handle(pipe.0) };
        // Counted before the thread starts, so the idle timer can't stop the service in between.
        shared.lock().unwrap_or_else(|e| e.into_inner()).clients += 1;
        let shared = shared.clone();
        std::thread::spawn(move || handle_client(file, &shared));
    }
    ACCEPT_DONE.store(true, Ordering::SeqCst);
    shared.lock().unwrap_or_else(|e| e.into_inner()).collector = None;
}

/// Set when the accept loop has ended.
static ACCEPT_DONE: AtomicBool = AtomicBool::new(false);

/// The accept loop waits in `ConnectNamedPipe` for a client: connect to the pipe so it wakes and sees
/// the stop flag. Between two pipe instances there is a moment with nothing to connect to, so keep
/// trying (on a thread of its own, the control handler must return at once) until the loop has ended.
fn wake_accept_loop() {
    std::thread::spawn(|| {
        for _ in 0..50 {
            if ACCEPT_DONE.load(Ordering::SeqCst) {
                return;
            }
            let _ = std::fs::OpenOptions::new().read(true).write(true).open(PIPE);
            std::thread::sleep(Duration::from_millis(100));
        }
    });
}

fn pipe_security() -> Option<SECURITY_ATTRIBUTES> {
    let mut descriptor = PSECURITY_DESCRIPTOR::default();
    unsafe {
        ConvertStringSecurityDescriptorToSecurityDescriptorW(&HSTRING::from(PIPE_SDDL), SDDL_REVISION_1, &mut descriptor, None)
            .ok()?;
    }
    // The descriptor is kept for the life of the service.
    Some(SECURITY_ATTRIBUTES {
        nLength: std::mem::size_of::<SECURITY_ATTRIBUTES>() as u32,
        lpSecurityDescriptor: descriptor.0,
        bInheritHandle: false.into(),
    })
}

fn create_pipe_instance(security: &SECURITY_ATTRIBUTES, first: bool) -> Option<HANDLE> {
    let mut mode = PIPE_ACCESS_DUPLEX;
    if first {
        mode |= FILE_FLAG_FIRST_PIPE_INSTANCE;
    }
    let pipe = unsafe {
        CreateNamedPipeW(
            &HSTRING::from(PIPE),
            mode,
            PIPE_TYPE_BYTE | PIPE_READMODE_BYTE | PIPE_WAIT | PIPE_REJECT_REMOTE_CLIENTS,
            MAX_CLIENTS,
            64 * 1024,
            4096,
            0,
            Some(security),
        )
    };
    (!pipe.is_invalid()).then_some(pipe)
}

/// Serves one client; the caller has already counted it in `Shared::clients`.
fn handle_client(file: File, shared: &Mutex<Shared>) {
    if let Ok(mut writer) = file.try_clone() {
        let mut reader = BufReader::new(file);
        loop {
            let mut line = String::new();
            match (&mut reader).take(MAX_REQUEST).read_line(&mut line) {
                Ok(n) if n > 0 && line.ends_with('\n') => {}
                // Closed, failed, or a line longer than any real request.
                _ => break,
            }
            let reply = match serde_json::from_str::<Request>(&line) {
                Ok(request) => answer(request, shared),
                Err(_) => break,
            };
            let mut out = serde_json::to_vec(&reply).unwrap_or_default();
            out.push(b'\n');
            if writer.write_all(&out).is_err() {
                break;
            }
        }
    }
    let mut s = shared.lock().unwrap_or_else(|e| e.into_inner());
    s.clients -= 1;
    if s.clients == 0 {
        s.idle_since = Some(Instant::now());
    }
}

fn answer(request: Request, shared: &Mutex<Shared>) -> Reply {
    if request.v != PROTOCOL {
        return Reply::Error(format!("protocol {PROTOCOL} expected, got {}", request.v));
    }
    if request.pid == 0 {
        return Reply::Stats(None);
    }
    let mut s = shared.lock().unwrap_or_else(|e| e.into_inner());
    if s.collector.is_none() {
        match Collector::start(SESSION) {
            Ok((collector, _warning)) => s.collector = Some(collector),
            Err(e) => return Reply::Error(e),
        }
    }
    Reply::Stats(s.collector.as_ref().and_then(|c| c.stats(request.pid)))
}

// ---- Client side ----

/// A connection to the service.
pub struct ServiceClient {
    reader: BufReader<File>,
    writer: File,
}

impl ServiceClient {
    /// Connects, and checks that the pipe is served by the installed service (not by another program
    /// that took the name).
    pub fn connect() -> Result<ServiceClient, String> {
        let pipe = unsafe {
            CreateFileW(
                &HSTRING::from(PIPE),
                (GENERIC_READ | GENERIC_WRITE).0,
                FILE_SHARE_NONE,
                None,
                OPEN_EXISTING,
                // The service may identify this client but not act as it.
                SECURITY_SQOS_PRESENT | SECURITY_IDENTIFICATION,
                None,
            )
        }
        .map_err(|e| format!("could not connect to the background service: {e}"))?;
        let mut server_pid = 0u32;
        let server_ok = unsafe { GetNamedPipeServerProcessId(pipe, &mut server_pid) }.is_ok()
            && service_process_id() == Some(server_pid);
        let file = unsafe { File::from_raw_handle(pipe.0) };
        if !server_ok {
            return Err(String::from("the frame data pipe does not belong to the background service"));
        }
        let writer = file.try_clone().map_err(|e| e.to_string())?;
        Ok(ServiceClient { reader: BufReader::new(file), writer })
    }

    /// The statistics of one process. `pid` 0 only checks the connection.
    pub fn stats(&mut self, pid: u32) -> Result<Option<Stats>, String> {
        let mut out = serde_json::to_vec(&Request { v: PROTOCOL, pid }).map_err(|e| e.to_string())?;
        out.push(b'\n');
        self.writer.write_all(&out).map_err(|e| format!("background service: {e}"))?;
        let mut line = String::new();
        match self.reader.read_line(&mut line) {
            Ok(0) => return Err(String::from("the background service closed the connection")),
            Err(e) => return Err(format!("background service: {e}")),
            Ok(_) => {}
        }
        match serde_json::from_str::<Reply>(&line) {
            Ok(Reply::Stats(stats)) => Ok(stats),
            Ok(Reply::Error(e)) => Err(e),
            Err(e) => Err(format!("unreadable reply from the background service: {e}")),
        }
    }
}

/// Whether the overlay can use the service now, or what it takes.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Readiness {
    Ready,
    NotInstalled,
    Stopped,
    /// Installed from a different build of this program.
    Outdated,
    /// Running, but not answering properly.
    Broken(String),
}

pub fn readiness() -> Readiness {
    let Ok(manager) = ServiceManager::local_computer(None::<&str>, ServiceManagerAccess::CONNECT) else {
        return Readiness::NotInstalled;
    };
    let Ok(service) = manager.open_service(SERVICE_NAME, ServiceAccess::QUERY_STATUS) else {
        return Readiness::NotInstalled;
    };
    // A copy from another build is out of date whether or not the service is running now.
    if installed_copy_differs() {
        return Readiness::Outdated;
    }
    match service.query_status() {
        Ok(status) if status.current_state == ServiceState::Running => {}
        _ => return Readiness::Stopped,
    }
    match ServiceClient::connect().and_then(|mut c| c.stats(0)) {
        Ok(_) => Readiness::Ready,
        Err(e) if e.starts_with("protocol") => Readiness::Outdated,
        Err(e) => Readiness::Broken(e),
    }
}

fn service_process_id() -> Option<u32> {
    let manager = ServiceManager::local_computer(None::<&str>, ServiceManagerAccess::CONNECT).ok()?;
    let service = manager.open_service(SERVICE_NAME, ServiceAccess::QUERY_STATUS).ok()?;
    service.query_status().ok()?.process_id
}

/// True when the installed service program is not a copy of this one (a newer or older build). The
/// contents decide, not the file's date: an installer or an archive may not keep it.
fn installed_copy_differs() -> bool {
    // Read and compared at most every 2 s: waiting for the service to start asks many times.
    static LAST: Mutex<Option<(Instant, bool)>> = Mutex::new(None);
    let mut last = LAST.lock().unwrap_or_else(|e| e.into_inner());
    if let Some((at, differs)) = *last {
        if at.elapsed() < Duration::from_secs(2) {
            return differs;
        }
    }
    let differs = compare_installed_copy();
    *last = Some((Instant::now(), differs));
    differs
}

fn compare_installed_copy() -> bool {
    use std::io::Read as _;
    let (Ok(this), Ok(installed)) = (std::env::current_exe(), install_path()) else { return true };
    let (Ok(a), Ok(b)) = (std::fs::metadata(&this), std::fs::metadata(&installed)) else { return true };
    if a.len() != b.len() {
        return true;
    }
    let (Ok(mut fa), Ok(mut fb)) = (File::open(&this), File::open(&installed)) else { return true };
    let (mut xa, mut xb) = (vec![0u8; 1 << 16], vec![0u8; 1 << 16]);
    let mut left = a.len() as usize;
    while left > 0 {
        let n = left.min(xa.len());
        if fa.read_exact(&mut xa[..n]).is_err() || fb.read_exact(&mut xb[..n]).is_err() || xa[..n] != xb[..n] {
            return true;
        }
        left -= n;
    }
    false
}

// ---- Install and uninstall (run elevated) ----

/// `Program Files\Kasumi\kasumi-service.exe`. Program Files comes from the known
/// folder, not the environment, which any program running as the user can change.
fn install_path() -> Result<PathBuf, String> {
    use windows::Win32::System::Com::CoTaskMemFree;
    use windows::Win32::UI::Shell::{FOLDERID_ProgramFiles, KF_FLAG_DEFAULT, SHGetKnownFolderPath};
    let dir = unsafe {
        let path = SHGetKnownFolderPath(&FOLDERID_ProgramFiles, KF_FLAG_DEFAULT, None)
            .map_err(|e| format!("could not find Program Files: {e}"))?;
        let dir = path.to_string();
        CoTaskMemFree(Some(path.0 as *const _));
        dir.map_err(|e| e.to_string())?
    };
    Ok(PathBuf::from(dir).join(INSTALL_DIR).join(INSTALL_EXE))
}

/// Held by an install or removal while it runs, so a running overlay doesn't start the service again
/// in the middle of it.
struct ChangeInProgress(HANDLE);

const CHANGE_MUTEX: windows::core::PCWSTR = windows::core::w!("Local\\KasumiServiceChange");

impl ChangeInProgress {
    fn begin() -> Option<Self> {
        unsafe {
            let mut sd = PSECURITY_DESCRIPTOR::default();
            // Signed-in users may look for it (synchronize), nothing more.
            ConvertStringSecurityDescriptorToSecurityDescriptorW(
                windows::core::w!("D:(A;;0x1F0001;;;SY)(A;;0x1F0001;;;BA)(A;;0x100000;;;IU)"),
                SDDL_REVISION_1,
                &mut sd,
                None,
            )
            .ok()?;
            let sa = SECURITY_ATTRIBUTES {
                nLength: std::mem::size_of::<SECURITY_ATTRIBUTES>() as u32,
                lpSecurityDescriptor: sd.0,
                bInheritHandle: false.into(),
            };
            let made = windows::Win32::System::Threading::CreateMutexW(Some(&sa), false, CHANGE_MUTEX);
            let _ = windows::Win32::Foundation::LocalFree(Some(windows::Win32::Foundation::HLOCAL(sd.0)));
            made.ok().map(ChangeInProgress)
        }
    }
}

impl Drop for ChangeInProgress {
    fn drop(&mut self) {
        unsafe {
            let _ = CloseHandle(self.0);
        }
    }
}

/// Whether an install, update or removal of the service is running now (in another process).
pub fn change_in_progress() -> bool {
    unsafe {
        match windows::Win32::System::Threading::OpenMutexW(windows::Win32::System::Threading::SYNCHRONIZATION_SYNCHRONIZE, false, CHANGE_MUTEX) {
            Ok(h) => {
                let _ = CloseHandle(h);
                true
            }
            Err(_) => false,
        }
    }
}

/// Copies this program to Program Files and registers it as an on-demand LocalSystem service that
/// users signed in at this PC may start, or updates the copy and settings if it is already installed.
pub fn install() -> Result<(), String> {
    let _busy = ChangeInProgress::begin();
    let path = install_path()?;
    let manager = ServiceManager::local_computer(None::<&str>, ServiceManagerAccess::CONNECT | ServiceManagerAccess::CREATE_SERVICE)
        .map_err(|e| format!("could not open the service manager: {e}"))?;
    let info = ServiceInfo {
        name: OsString::from(SERVICE_NAME),
        display_name: OsString::from(DISPLAY_NAME),
        service_type: ServiceType::OWN_PROCESS,
        start_type: ServiceStartType::OnDemand,
        error_control: ServiceErrorControl::Normal,
        executable_path: path.clone(),
        launch_arguments: vec![OsString::from("--service")],
        dependencies: vec![],
        // None is LocalSystem, as for PresentMon's service.
        account_name: None,
        account_password: None,
    };
    // The app was called "Frame Overlay" before: remove that service and its folder.
    remove_service(&manager, LEGACY_SERVICE_NAME, &legacy_install_dir(&install_dir()?))?;
    let access = ServiceAccess::QUERY_STATUS | ServiceAccess::START | ServiceAccess::STOP | ServiceAccess::CHANGE_CONFIG;
    let service = match manager.open_service(SERVICE_NAME, access) {
        Ok(service) => {
            stop_and_wait(&service);
            copy_program(&path)?;
            service.change_config(&info).map_err(|e| format!("could not update the service: {e}"))?;
            service
        }
        Err(_) => {
            copy_program(&path)?;
            manager.create_service(&info, access).map_err(|e| format!("could not create the service: {e}"))?
        }
    };
    let _ = service.set_description(DESCRIPTION);
    drop(service);
    allow_users_to_start()
}

/// Lets users signed in at this PC start the service (see `SERVICE_SDDL`).
fn allow_users_to_start() -> Result<(), String> {
    use windows::Win32::Security::DACL_SECURITY_INFORMATION;
    use windows::Win32::System::Services::{
        CloseServiceHandle, OpenSCManagerW, OpenServiceW, SetServiceObjectSecurity, SC_MANAGER_CONNECT,
    };
    const WRITE_DAC: u32 = 0x0004_0000;
    const READ_CONTROL: u32 = 0x0002_0000;
    unsafe {
        let mut sd = PSECURITY_DESCRIPTOR::default();
        ConvertStringSecurityDescriptorToSecurityDescriptorW(&HSTRING::from(SERVICE_SDDL), SDDL_REVISION_1, &mut sd, None)
            .map_err(|e| format!("bad service access description: {e}"))?;
        let manager = OpenSCManagerW(None, None, SC_MANAGER_CONNECT).map_err(|e| format!("could not open the service manager: {e}"))?;
        let result = match OpenServiceW(manager, &HSTRING::from(SERVICE_NAME), WRITE_DAC | READ_CONTROL) {
            Ok(service) => {
                let r = SetServiceObjectSecurity(service, DACL_SECURITY_INFORMATION, sd)
                    .map_err(|e| format!("could not let users start the service: {e}"));
                let _ = CloseServiceHandle(service);
                r
            }
            Err(e) => Err(format!("could not open the service: {e}")),
        };
        let _ = CloseServiceHandle(manager);
        let _ = windows::Win32::Foundation::LocalFree(Some(windows::Win32::Foundation::HLOCAL(sd.0)));
        result
    }
}

/// Starts the installed service (no admin rights needed, see `SERVICE_SDDL`) and waits up to 5 s
/// for it to answer. Returns whether it is ready.
pub fn start_on_demand() -> bool {
    let Ok(manager) = ServiceManager::local_computer(None::<&str>, ServiceManagerAccess::CONNECT) else { return false };
    let Ok(service) = manager.open_service(SERVICE_NAME, ServiceAccess::QUERY_STATUS | ServiceAccess::START) else {
        return false;
    };
    let _ = service.start(&[] as &[&std::ffi::OsStr]);
    for _ in 0..20 {
        match readiness() {
            Readiness::Ready => return true,
            Readiness::Outdated | Readiness::NotInstalled => return false,
            _ => {}
        }
        std::thread::sleep(Duration::from_millis(250));
    }
    false
}

/// Runs this program again as administrator with `flag` (`--install-service` or
/// `--uninstall-service`, one UAC prompt) and waits for it to finish.
pub fn run_elevated(flag: &str) -> Result<(), String> {
    use windows::Win32::System::Threading::{GetExitCodeProcess, WaitForSingleObject, INFINITE};
    use windows::Win32::UI::Shell::{ShellExecuteExW, SEE_MASK_NOCLOSEPROCESS, SHELLEXECUTEINFOW};
    use windows::Win32::UI::WindowsAndMessaging::SW_HIDE;
    use windows::core::{w, PCWSTR};
    let exe = std::env::current_exe().map_err(|e| e.to_string())?;
    let exe: Vec<u16> = exe.as_os_str().to_string_lossy().encode_utf16().chain([0]).collect();
    let params: Vec<u16> = flag.encode_utf16().chain([0]).collect();
    let mut info = SHELLEXECUTEINFOW {
        cbSize: std::mem::size_of::<SHELLEXECUTEINFOW>() as u32,
        fMask: SEE_MASK_NOCLOSEPROCESS,
        lpVerb: w!("runas"),
        lpFile: PCWSTR(exe.as_ptr()),
        lpParameters: PCWSTR(params.as_ptr()),
        nShow: SW_HIDE.0,
        ..Default::default()
    };
    unsafe { ShellExecuteExW(&mut info) }.map_err(|_| String::from("The administrator prompt was declined"))?;
    let process = info.hProcess;
    let mut code = 1u32;
    unsafe {
        WaitForSingleObject(process, INFINITE);
        let _ = GetExitCodeProcess(process, &mut code);
        let _ = CloseHandle(process);
    }
    if code == 0 { Ok(()) } else { Err(String::from("It did not finish, see the message it showed")) }
}

/// Stops and removes the service and its folder in Program Files (and the one from before the
/// rename, if it is still there).
pub fn uninstall() -> Result<(), String> {
    let _busy = ChangeInProgress::begin();
    let manager = ServiceManager::local_computer(None::<&str>, ServiceManagerAccess::CONNECT)
        .map_err(|e| format!("could not open the service manager: {e}"))?;
    let dir = install_dir()?;
    remove_service(&manager, SERVICE_NAME, &dir)?;
    remove_service(&manager, LEGACY_SERVICE_NAME, &legacy_install_dir(&dir))
}

/// The service's name and folder before the app was renamed to Kasumi.
const LEGACY_SERVICE_NAME: &str = "FrameOverlay";
const LEGACY_INSTALL_DIR: &str = "Frame Overlay";

fn install_dir() -> Result<PathBuf, String> {
    let path = install_path()?;
    path.parent().map(PathBuf::from).ok_or_else(|| String::from("no install folder"))
}

fn legacy_install_dir(dir: &std::path::Path) -> PathBuf {
    dir.with_file_name(LEGACY_INSTALL_DIR)
}

/// Stops and deletes a service if it exists, then deletes its program folder.
fn remove_service(manager: &ServiceManager, name: &str, dir: &std::path::Path) -> Result<(), String> {
    if let Ok(service) = manager.open_service(name, ServiceAccess::QUERY_STATUS | ServiceAccess::STOP | ServiceAccess::DELETE) {
        stop_and_wait(&service);
        service.delete().map_err(|e| format!("could not remove the {name} service: {e}"))?;
    }
    // The program can stay locked for a moment after the service stops.
    for _ in 0..20 {
        if !dir.exists() || std::fs::remove_dir_all(dir).is_ok() {
            break;
        }
        std::thread::sleep(Duration::from_millis(250));
    }
    Ok(())
}

fn stop_and_wait(service: &windows_service::service::Service) {
    let _ = service.stop();
    for _ in 0..40 {
        match service.query_status() {
            Ok(status) if status.current_state != ServiceState::Stopped => std::thread::sleep(Duration::from_millis(250)),
            _ => break,
        }
    }
}

fn copy_program(path: &PathBuf) -> Result<(), String> {
    let this = std::env::current_exe().map_err(|e| e.to_string())?;
    if let Some(dir) = path.parent() {
        std::fs::create_dir_all(dir).map_err(|e| format!("could not create {}: {e}", dir.display()))?;
    }
    // Right after the service stops, the old copy can still be locked for a moment.
    let mut last = String::new();
    for _ in 0..20 {
        match std::fs::copy(&this, path) {
            Ok(_) => return Ok(()),
            Err(e) => last = e.to_string(),
        }
        std::thread::sleep(Duration::from_millis(250));
    }
    Err(format!("could not copy the program to {}: {last}", path.display()))
}


#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn wrong_protocol_is_refused() {
        let shared = Mutex::new(Shared::default());
        match answer(Request { v: PROTOCOL + 1, pid: 1234 }, &shared) {
            Reply::Error(e) => assert!(e.starts_with("protocol"), "{e}"),
            Reply::Stats(_) => panic!("accepted a request from another protocol version"),
        }
        assert!(shared.lock().unwrap_or_else(|e| e.into_inner()).collector.is_none());
    }

    #[test]
    fn probe_does_not_start_tracing() {
        let shared = Mutex::new(Shared::default());
        assert!(matches!(answer(Request { v: PROTOCOL, pid: 0 }, &shared), Reply::Stats(None)));
        assert!(shared.lock().unwrap_or_else(|e| e.into_inner()).collector.is_none());
    }

    #[test]
    fn replies_survive_the_pipe_format() {
        let line = serde_json::to_string(&Reply::Error(String::from("x"))).unwrap();
        assert!(!line.contains('\n'));
        assert!(matches!(serde_json::from_str::<Reply>(&line), Ok(Reply::Error(e)) if e == "x"));
        let line = serde_json::to_string(&Reply::Stats(None)).unwrap();
        assert!(matches!(serde_json::from_str::<Reply>(&line), Ok(Reply::Stats(None))));
    }
}
