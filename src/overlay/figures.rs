//! What the stats panel says about the game: the same figures for the Card and the Bar.

use crate::overlay::bar_parts::{BarPiece, chip, Pair};
use crate::overlay::history::{History, LOW_CUTOFFS, Record};
use crate::overlay::style::{lows_color, th};
use crate::overlay::widget::{frame_gen_color, frame_gen_label};
use kasumi::config::{BarGroup, FpsShown};

/// The figures of one moment.
pub struct Figures<'a> {
    pub rec: &'a Record,
    pub hist: &'a History,
    /// VRAM and RAM: what the whole system uses, instead of the game alone.
    pub system: [bool; 2],
    /// A recent hitch takes the frame time's place, in red.
    pub hitch: bool,
    /// How far the GPU's and the CPU's limit highlights are lit (0 to 1).
    pub limit: [f32; 2],
}

/// A number, or a dash while it is not known.
fn num(v: Option<f32>, digits: usize) -> String {
    v.map_or(String::from("–"), |v| format!("{v:.digits$}"))
}

/// Frame times of 100 ms and more lose their decimal, so they fit the frame time's room.
pub fn ms_text(ms: f32) -> String {
    if ms >= 99.95 { format!("{ms:.0}") } else { format!("{ms:.1}") }
}

/// The frame time has two decimals while there is room for them: always four characters below 100 ms.
fn frame_text(ms: f32) -> String {
    if ms < 9.995 { format!("{ms:.2}") } else { ms_text(ms) }
}

/// Hardware values are muted unless they need attention.
fn load(pct: f32) -> u32 {
    if pct >= 95.0 { th().red } else { th().dim }
}

impl Figures<'_> {
    /// The frame rate. While frames are generated it goes by the generator's name, unless only the real one is asked for.
    /// `lost`: the figures are wrong for now.
    pub fn fps(&self, shown: FpsShown, lost: bool) -> BarPiece {
        let color = if lost { th().yellow } else { th().fg };
        let screen = self.rec.s("fps").unwrap_or("0");
        let generated = frame_gen_label(self.rec).zip(self.rec.s("real"));
        let both = generated.as_ref().filter(|_| shown == FpsShown::Both).map(|(kind, real)| Pair::new(kind, frame_gen_color(self.rec), real));
        let (name, value, tint) = match (generated, shown) {
            (Some((kind, _)), FpsShown::Screen) => (kind, screen.into(), frame_gen_color(self.rec)),
            (Some((_, real)), FpsShown::Real) => ("FPS".into(), real.into(), th().fps()),
            (None, _) | (_, FpsShown::Both) => ("FPS".into(), screen.into(), th().fps()),
        };
        BarPiece { pair: both, ..chip(&name, value, tint, color, 0.0) }
    }

    pub fn frame(&self) -> BarPiece {
        let (text, color) = match self.hist.fresh_hitch().filter(|_| self.hitch) {
            Some(ms) => (ms_text(ms), th().red),
            None => (self.rec.f("pms").or(self.rec.f("ms")).map_or("–".into(), frame_text), th().fg),
        };
        chip("FT", format!("{text} ms"), th().frame(), color, 0.0)
    }

    pub fn lows(&self) -> BarPiece {
        let ring = self.hist.lows(LOW_CUTOFFS);
        let average = ring.avg_fps.or(self.rec.f("fps")).unwrap_or(0.0);
        let [one, tenth] = ring.lows;
        // Tinted by the slower of the two, which says more about stutter.
        let color = tenth.map_or(th().fg, |l| lows_color(l, average, false));
        chip("LOW", format!("{} / {}", num(one, 0), num(tenth, 0)), th().lows(), color, 0.0)
    }

    pub fn latency(&self) -> BarPiece {
        let total = match (self.rec.f("lat"), self.rec.f("to_screen")) {
            (Some(l), ts) => Some(l + ts.unwrap_or(0.0)),
            (None, ts) => ts,
        };
        chip("LAT", format!("{} ms", total.map_or("–".into(), ms_text)), th().latency(), th().dim, 0.0)
    }

    pub fn gpu(&self) -> BarPiece {
        // Never a warning: a game that uses the whole GPU is as it should be.
        self.usage("GPU", th().gpu(), "gpu_util", self.limit[0], |_| th().dim)
    }

    pub fn cpu(&self) -> BarPiece {
        self.usage("CPU", th().cpu(), "cpu_pct", self.limit[1], load)
    }

    fn usage(&self, name: &str, color: u32, key: &str, limit: f32, warn: fn(f32) -> u32) -> BarPiece {
        let u = self.rec.f(key);
        chip(name, format!("{}%", num(u, 0)), color, u.map_or(th().comment, warn), limit)
    }

    /// VRAM or RAM: what the game uses, or the whole system by choice; red when the whole system is nearly full.
    pub fn memory(&self, group: BarGroup) -> BarPiece {
        let (name, color, keys, system) = if group == BarGroup::Vram {
            ("VRAM", th().vram(), ["vram_used", "vram_total", "vram_game"], self.system[0])
        } else {
            ("RAM", th().ram(), ["ram_used", "ram_total", "ram_game"], self.system[1])
        };
        let [used, total, game] = keys.map(|k| self.rec.f(k));
        let pct = used.zip(total).filter(|&(_, t)| t > 0.0).map(|(u, t)| u / t * 100.0);
        let shown = if system { used } else { game.or(used) };
        chip(name, format!("{} GB", num(shown, 1)), color, pct.map_or(th().dim, load), 0.0)
    }

    /// What the hardware behind `group` does.
    pub fn load(&self, group: BarGroup) -> BarPiece {
        match group {
            BarGroup::Gpu => self.gpu(),
            BarGroup::Cpu => self.cpu(),
            group => self.memory(group),
        }
    }
}

/// What is wrong with the figures, in as few words as a strip has room for (see `lost_notice`).
pub fn lost_short(rec: &Record) -> Option<&'static str> {
    crate::overlay::widget::lost_notice(rec).map(|_| if rec.s("halt").is_some() { "NO FRAMES" } else { "DATA LOST" })
}
