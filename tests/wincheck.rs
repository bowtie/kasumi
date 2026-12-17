#[test]
fn win() {
    let t = unsafe { windows::Win32::System::SystemInformation::GetTickCount() };
    assert!(t > 0);
}
