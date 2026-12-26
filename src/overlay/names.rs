//! Short names of the graphics card and the processor.

use windows::core::w;

/// The GPU's and CPU's names for the latency widget's header, shortened ("RTX 4070 SUPER",
/// "AMD Ryzen 7 3700X"). This GPU is the adapter the overlay draws with, for when the game's is not known.
pub static GPU_NAME: std::sync::OnceLock<String> = std::sync::OnceLock::new();

pub static CPU_NAME: std::sync::OnceLock<String> = std::sync::OnceLock::new();

pub fn short_gpu_name(full: &str) -> String {
    let s = full.replace("(R)", "").replace("(TM)", "").replace("NVIDIA ", "").replace("GeForce ", "");
    clip_name(s.split_whitespace().collect::<Vec<_>>().join(" "))
}

pub fn short_cpu_name(full: &str) -> String {
    let s = full.replace("(R)", "").replace("(TM)", "");
    let s = s.split(" CPU @").next().unwrap_or(&s).split(" @ ").next().unwrap_or(&s).to_string();
    let words: Vec<&str> = s
        .split_whitespace()
        .filter(|w| *w != "Processor" && *w != "CPU" && !(w.ends_with("-Core") || w.ends_with("-core")))
        .collect();
    clip_name(words.join(" "))
}

pub fn clip_name(s: String) -> String {
    const MAX: usize = 22;
    if s.chars().count() <= MAX { s } else { s.chars().take(MAX - 1).collect::<String>() + "…" }
}

pub fn cpu_name() -> &'static str {
    CPU_NAME.get_or_init(|| {
        use windows::Win32::System::Registry::{RegGetValueW, HKEY_LOCAL_MACHINE, RRF_RT_REG_SZ};
        let mut buf = [0u16; 128];
        let mut len = (buf.len() * 2) as u32;
        let ok = unsafe {
            RegGetValueW(
                HKEY_LOCAL_MACHINE,
                w!("HARDWARE\\DESCRIPTION\\System\\CentralProcessor\\0"),
                w!("ProcessorNameString"),
                RRF_RT_REG_SZ,
                None,
                Some(buf.as_mut_ptr().cast()),
                Some(&mut len),
            )
        }
        .is_ok();
        if !ok {
            return "CPU".into();
        }
        let n = buf.iter().position(|&c| c == 0).unwrap_or(buf.len());
        short_cpu_name(&String::from_utf16_lossy(&buf[..n]))
    })
}

/// The card the game runs on, by its full name from the record.
pub fn gpu_name(of_game: Option<&str>) -> String {
    of_game.map(short_gpu_name).or_else(|| GPU_NAME.get().cloned()).unwrap_or_else(|| "GPU".into())
}
