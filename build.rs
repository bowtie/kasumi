//! Embeds assets/kasumi.ico in kasumi.exe as icon resource 1, so Explorer, the
//! taskbar and the tray show it. GPUI loads resource 1 as the window icon on its own.
//!
//! The icon is compiled with rc.exe from the Windows SDK and handed to the linker,
//! which avoids a resource crate. Without the SDK the build still works, without an icon.

use std::path::{Path, PathBuf};
use std::process::Command;

fn main() {
    println!("cargo:rerun-if-changed=assets/kasumi.ico");
    println!("cargo:rerun-if-changed=Cargo.toml");
    if std::env::var("CARGO_CFG_TARGET_ENV").as_deref() != Ok("msvc") {
        return;
    }
    let Some(rc) = find_rc() else {
        println!("cargo:warning=rc.exe from the Windows SDK was not found, so kasumi.exe has no icon");
        return;
    };
    let out = PathBuf::from(std::env::var("OUT_DIR").unwrap());
    let ico = Path::new(&std::env::var("CARGO_MANIFEST_DIR").unwrap()).join("assets").join("kasumi.ico");
    let script = out.join("kasumi.rc");
    let res = out.join("kasumi.res");
    let ico = ico.display().to_string().replace('\\', "\\\\");
    // The version information names the program "Kasumi" where Windows shows a name: the taskbar menu,
    // Task Manager and the Start menu would otherwise say "kasumi.exe".
    let version = std::env::var("CARGO_PKG_VERSION").unwrap();
    let numbers: Vec<&str> = version.split('.').collect();
    let (major, minor, patch) = (numbers[0], numbers.get(1).copied().unwrap_or("0"), numbers.get(2).copied().unwrap_or("0"));
    std::fs::write(
        &script,
        format!(
            "1 ICON \"{ico}\"\n\
1 VERSIONINFO\nFILEVERSION {major},{minor},{patch},0\nPRODUCTVERSION {major},{minor},{patch},0\nBEGIN\n\
 BLOCK \"StringFileInfo\"\n BEGIN\n  BLOCK \"040904b0\"\n  BEGIN\n\
   VALUE \"FileDescription\", \"Kasumi\"\n   VALUE \"ProductName\", \"Kasumi\"\n\
   VALUE \"InternalName\", \"kasumi\"\n   VALUE \"OriginalFilename\", \"kasumi.exe\"\n\
   VALUE \"FileVersion\", \"{version}\"\n   VALUE \"ProductVersion\", \"{version}\"\n\
  END\n END\n BLOCK \"VarFileInfo\"\n BEGIN\n  VALUE \"Translation\", 0x409, 1200\n END\nEND\n\
STRINGTABLE\nBEGIN\n 101 \"Kasumi\"\nEND\n"
        ),
    )
    .unwrap();
    let status = Command::new(&rc).arg("/nologo").arg("/fo").arg(&res).arg(&script).status();
    match status {
        Ok(s) if s.success() => println!("cargo:rustc-link-arg-bins={}", res.display()),
        _ => println!("cargo:warning=rc.exe failed, so kasumi.exe has no icon"),
    }
}

/// The newest x64 rc.exe in the Windows 10/11 SDK.
fn find_rc() -> Option<PathBuf> {
    let root = std::env::var_os("ProgramFiles(x86)")?;
    let bin = Path::new(&root).join("Windows Kits").join("10").join("bin");
    let mut versions: Vec<PathBuf> = std::fs::read_dir(&bin)
        .ok()?
        .filter_map(|e| e.ok().map(|e| e.path().join("x64").join("rc.exe")))
        .filter(|p| p.exists())
        .collect();
    versions.sort();
    versions.pop()
}
