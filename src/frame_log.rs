//! The frame log: one CSV line per present of the shown game, for checking Kasumi's figures frame by
//! frame against another tool. Columns are named as PresentMon names them where they mean the same.
//!
//! Switched on and off in the tray menu, or by making the file `log-frames.on` in
//! %ProgramData%\Kasumi. The logs go to the folder `frames` there.

use std::fs::File;
use std::io::{BufWriter, Write};
use std::path::PathBuf;
use std::time::{Duration, Instant};

use crate::collector::{Collector, LoggedFrame};

/// The log switches itself off at this size, in case it is forgotten (about an hour at 240 fps).
const MAX_BYTES: u64 = 100_000_000;

const COLUMNS: &str = "Application,ProcessID,SwapChainAddress,PresentRuntime,PresentMode,PresentStartTime,MsBetweenPresents,\
MsInPresentAPI,MsRenderPresentLatency,MsUntilDisplayed,MsBetweenDisplayChange,MsFlipDelay,MsCPUBusy,MsGPUBusy,MsPCLatency,\
MsAnimationError,ReflexFrame";

fn folder() -> PathBuf {
    PathBuf::from(std::env::var_os("ProgramData").unwrap_or_else(|| "C:\\ProgramData".into())).join("Kasumi")
}

fn switch() -> PathBuf {
    folder().join("log-frames.on")
}

pub fn is_on() -> bool {
    switch().exists()
}

pub fn set_on(on: bool) {
    if on {
        let _ = std::fs::create_dir_all(folder());
        let _ = std::fs::write(switch(), "");
    } else {
        let _ = std::fs::remove_file(switch());
    }
}

struct OpenLog {
    pid: u32,
    app: String,
    file: BufWriter<File>,
    bytes: u64,
    /// The start of the last present written.
    last: i64,
    /// Per swap chain: its last present, and the last screen time.
    chains: Vec<(u64, i64, Option<i64>)>,
}

#[derive(Default)]
pub struct FrameLog {
    looked: Option<Instant>,
    open: Option<OpenLog>,
}

impl FrameLog {
    /// Once a second: writes the frames `pid` presented since the last call, while the log is on.
    pub fn tick(&mut self, collector: &Collector, pid: Option<u32>, app: impl FnOnce(u32) -> String) {
        if self.looked.is_some_and(|t| t.elapsed() < Duration::from_secs(1)) {
            return;
        }
        self.looked = Some(Instant::now());
        let Some(pid) = pid.filter(|_| is_on()) else {
            self.open = None;
            return;
        };
        if self.open.as_ref().is_none_or(|log| log.pid != pid) {
            self.open = OpenLog::create(pid, app(pid));
        }
        let Some(log) = &mut self.open else { return };
        let frames = collector.frames_since(pid, log.last);
        if log.write(&frames).is_err() || log.bytes > MAX_BYTES {
            self.open = None;
            set_on(false);
        }
    }
}

impl OpenLog {
    fn create(pid: u32, app: String) -> Option<OpenLog> {
        let dir = folder().join("frames");
        std::fs::create_dir_all(&dir).ok()?;
        let app: String = app.chars().map(|c| if c.is_alphanumeric() || " -_.".contains(c) { c } else { '_' }).collect();
        let stamp = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(0, |d| d.as_secs());
        let mut file = BufWriter::new(File::create(dir.join(format!("{app}-{stamp}.csv"))).ok()?);
        writeln!(file, "{COLUMNS}").ok()?;
        Some(OpenLog { pid, app, file, bytes: 0, last: 0, chains: Vec::new() })
    }

    fn write(&mut self, frames: &[LoggedFrame]) -> std::io::Result<()> {
        for f in frames {
            let line = self.line(f);
            self.bytes += line.len() as u64 + 1;
            writeln!(self.file, "{line}")?;
        }
        self.file.flush()
    }

    fn line(&mut self, f: &LoggedFrame) -> String {
        self.last = self.last.max(f.start);
        line(self.pid, &self.app, &mut self.chains, f)
    }
}

/// One line. `NA` where a figure is not known: a frame never shown has no screen times.
fn line(pid: u32, app: &str, chains: &mut Vec<(u64, i64, Option<i64>)>, f: &LoggedFrame) -> String {
    let ms = |from: i64, to: i64| (to - from) as f64 / 10_000.0;
    let i = chains.iter().position(|c| c.0 == f.chain).unwrap_or_else(|| {
        chains.push((f.chain, 0, None));
        chains.len() - 1
    });
    let (_, last_start, last_screen) = &mut chains[i];
    let between = (*last_start != 0).then(|| ms(*last_start, f.start));
    let change = f.screen.zip(*last_screen).map(|(now, before)| ms(before, now));
    *last_start = f.start;
    *last_screen = f.screen.or(*last_screen);
    let na = |v: Option<f64>| v.map_or("NA".to_string(), |v| format!("{v:.4}"));
    format!(
        "{app},{pid},0x{:X},{},{},{},{},{},{},{},{},{:.4},{},{},{},{},{}",
        f.chain,
        f.runtime,
        f.mode,
        f.start,
        na(between),
        na(f.in_present),
        na(f.render_present),
        na(f.to_screen),
        na(change),
        f.flip_delay,
        na(f.cpu_busy),
        na(f.gpu_busy),
        na(f.pc_latency),
        na(f.anim_error),
        f.reflex_frame.map_or("NA".to_string(), |n| n.to_string()),
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    fn frame(chain: u64, start: i64, screen: Option<i64>) -> LoggedFrame {
        LoggedFrame {
            start,
            chain,
            runtime: "DXGI",
            mode: "independent flip",
            screen,
            in_present: Some(0.5),
            render_present: None,
            to_screen: screen.map(|s| (s - start) as f64 / 10_000.0),
            flip_delay: 0.0,
            cpu_busy: None,
            gpu_busy: None,
            pc_latency: None,
            anim_error: None,
            reflex_frame: None,
        }
    }

    #[test]
    fn each_swap_chain_is_measured_against_its_own_frames() {
        let mut chains = Vec::new();
        let mut cells = |f: LoggedFrame| -> Vec<String> { line(1, "game", &mut chains, &f).split(',').map(String::from).collect() };
        let (between, change) = (6, 10);
        assert_eq!(cells(frame(1, 100_000, Some(150_000))).len(), COLUMNS.split(',').count());
        cells(frame(2, 110_000, Some(160_000)));
        // Never shown: no change on screen, and the next one is measured from the last shown.
        let dropped = cells(frame(1, 200_000, None));
        assert_eq!((dropped[between].as_str(), dropped[change].as_str()), ("10.0000", "NA"));
        let next = cells(frame(1, 300_000, Some(350_000)));
        assert_eq!((next[between].as_str(), next[change].as_str()), ("10.0000", "20.0000"));
    }
}
