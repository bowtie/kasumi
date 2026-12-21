//! Frame data test (`Kasumi.exe --frametest`): prints, once a second, the frame statistics of the
//! window in front. See `crate::collector` for what is measured and how. Needs administrator rights.
//! Stop with Ctrl+C.

use crate::collector::Collector;
use crate::process::{foreground_pid, process_name};
use std::time::Duration;

pub fn run(load_gfx_first: bool) {
    // Diagnostic: `--load-gfx` creates a Direct3D 11 device and a DirectComposition device first,
    // as the overlay does, to test whether loading the graphics stack affects event tracing.
    if load_gfx_first {
        load_gfx();
    }
    crate::collector::stop_session_on_console_exit("OverlayFrameTest");
    let collector = match Collector::start("OverlayFrameTest") {
        Ok((c, warning)) => {
            if let Some(w) = warning {
                eprintln!("{w}");
            }
            c
        }
        Err(e) => {
            eprintln!("{e}");
            eprintln!("Run this from a terminal opened as administrator.");
            std::process::exit(1);
        }
    };

    println!("Listening. Switch to your game; stats for the window in front print every second. Ctrl+C to stop.\n");
    let mut tick = 0u64;
    loop {
        std::thread::sleep(Duration::from_secs(1));
        tick += 1;
        let pid = foreground_pid();
        let name = process_name(pid).unwrap_or_else(|| format!("pid {pid}"));
        let debug = if tick.is_multiple_of(10) {
            format!("{}  [debug] {}\n", collector.debug_text(pid), collector.session_report())
        } else {
            String::new()
        };

        let Some(st) = collector.stats(pid, true) else {
            println!("{debug}{name}: no frame events (not presenting)");
            continue;
        };

        let mut out = format!(
            "{name}\n  presented {:>4} fps | present interval avg {:5.2} ms, p99 {:5.2} ms",
            st.presented_fps, st.present_avg_ms, st.present_p99_ms
        );
        match (st.real_fps, st.frame_gen_ratio()) {
            (Some(real), Some(ratio)) => out += &format!(" | Reflex real {real:>4} fps | ratio {ratio:.2}x"),
            _ if !st.reflex_seen => out += " | no Reflex markers seen yet",
            _ => out += " | no Reflex markers from this game",
        }

        let modes: Vec<String> = st.modes.iter().map(|(m, n)| format!("{m} {n}")).collect();
        out += &format!(
            "\n  displayed {:>4} fps | display interval avg {:5.2} ms, p99 {:5.2} ms | modes: {}",
            st.displayed_fps,
            st.display_avg_ms,
            st.display_p99_ms,
            if modes.is_empty() { "none".into() } else { modes.join(", ") }
        );

        out += &format!("\n  GPU busy {:3.0}%", st.gpu_busy_pct);
        if st.gpu_ms > 0.0 {
            let per = if st.real_fps.is_some() { "real frame" } else { "presented frame" };
            out += &format!(" | {:5.2} ms per {per} ({:4.0} fps possible)", st.gpu_ms, 1000.0 / st.gpu_ms);
        }
        match &st.cpu {
            None => out += " | CPU busy n/a (needs Reflex markers)",
            Some(c) => {
                let how = match c.limiter.as_str() {
                    "serial" => "serial: sum".to_string(),
                    t => format!("{t} limits"),
                };
                out += &format!(
                    " | CPU busy {:5.2} ms ({:4.0} fps possible; {how}; sim {:.2}, submit {:.2}, present {:.2}; overlap {}/{})",
                    c.ms,
                    1000.0 / c.ms.max(0.001),
                    c.sim,
                    c.submit,
                    c.present,
                    c.overlapped,
                    c.pairs
                );
            }
        }
        if let Some(v) = st.verdict() {
            out += &format!(" | {v}");
        }
        if let Some(l) = st.latency_ms {
            out += &format!(" | sim->present latency {l:5.2} ms");
        }
        if let Some(g) = st.render_present_ms {
            out += &format!(" | Present()->GPU done {g:5.2} ms");
        }
        println!("{debug}{out}");
    }
}

fn load_gfx() {
    use windows::core::Interface;
    use windows::Win32::Foundation::HMODULE;
    use windows::Win32::Graphics::Direct3D::{D3D_DRIVER_TYPE_HARDWARE, D3D_FEATURE_LEVEL_11_0};
    use windows::Win32::Graphics::Direct3D11::{D3D11CreateDevice, ID3D11Device, D3D11_CREATE_DEVICE_BGRA_SUPPORT, D3D11_SDK_VERSION};
    use windows::Win32::Graphics::DirectComposition::{DCompositionCreateDevice, IDCompositionDevice};
    use windows::Win32::Graphics::Dxgi::IDXGIDevice;
    unsafe {
        let mut device: Option<ID3D11Device> = None;
        let r = D3D11CreateDevice(
            None,
            D3D_DRIVER_TYPE_HARDWARE,
            HMODULE::default(),
            D3D11_CREATE_DEVICE_BGRA_SUPPORT,
            Some(&[D3D_FEATURE_LEVEL_11_0]),
            D3D11_SDK_VERSION,
            Some(&mut device),
            None,
            None,
        );
        println!("--load-gfx: D3D11 device {:?}", r.is_ok());
        if let Some(d) = device {
            let dxgi: IDXGIDevice = d.cast().unwrap();
            let dcomp: windows::core::Result<IDCompositionDevice> = DCompositionCreateDevice(&dxgi);
            println!("--load-gfx: DirectComposition device {:?}", dcomp.is_ok());
            std::mem::forget(dcomp);
            std::mem::forget(d);
        }
    }
}
