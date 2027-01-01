//! Who made the card the game runs on, and so whose library knows it. Each maker's is asked in turn for the card at a
//! place on the PCI bus (which `gpu` finds): NVIDIA's through NVML, AMD's and Intel's through their own. Those two
//! have not been tried on real hardware yet, so the file `%ProgramData%\Kasumi\amd-intel.off` turns them off (see
//! `others_enabled`). `Kasumi.exe --gputest` tries every one regardless and says what it reads (`diagnose`).
//!
//! When a driver goes (it restarted, or was updated) its library answers nothing; it is opened again a few seconds
//! later, then ever less often while it stays silent, and Windows' figures stand in until then.

use crate::amd::Amd;
use crate::hw::{GpuReadout, NoFigures, Nvml, PciPlace};
use crate::intel::Intel;
use crate::vrr::Display;
use std::time::{Duration, Instant};

/// How long after a library stopped answering before it is opened again. Each time it has no figures after that, it
/// takes twice as long, up to the second: one that never answers for a card is not opened over and over.
const RETRY_FIRST: Duration = Duration::from_secs(5);
const RETRY_LAST: Duration = Duration::from_secs(60);

/// How long what a library said of a display's variable refresh is kept: it only changes when someone changes it.
const VRR_KEPT: Duration = Duration::from_secs(3);

/// The file that turns the AMD and Intel libraries off, in the logs' folder.
const OTHERS_OFF: &str = "amd-intel.off";

/// Whether the AMD and Intel libraries are to be loaded in the overlay: always, unless the file `amd-intel.off` is in
/// `%ProgramData%\Kasumi`. They are written from their headers and from how PresentMon and LibreHardwareMonitor read
/// them, but no one has run them on the hardware; the file is the way out for someone whose driver they crash in or
/// misread, as Windows' figures then stand in as before.
pub fn others_enabled() -> bool {
    !crate::logs::folder().join(OTHERS_OFF).exists()
}

/// Who made a card.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Maker {
    Nvidia,
    Amd,
    Intel,
}

impl Maker {
    pub const ALL: [Maker; 3] = [Maker::Nvidia, Maker::Amd, Maker::Intel];

    /// The library, as a line of a log names it.
    pub fn name(self) -> &'static str {
        match self {
            Maker::Nvidia => "NVIDIA (nvml.dll)",
            Maker::Amd => "AMD (atiadlxx.dll)",
            Maker::Intel => "Intel (ControlLib.dll)",
        }
    }

    /// Its library on this computer; `None` without the driver, or with one that doesn't answer.
    fn open(self) -> Option<Box<dyn Reader + Send>> {
        match self {
            Maker::Nvidia => Nvml::open().map(|nvidia| Box::new(nvidia) as Box<dyn Reader + Send>),
            Maker::Amd => Amd::open().map(|amd| Box::new(amd) as Box<dyn Reader + Send>),
            Maker::Intel => Intel::open().map(|intel| Box::new(intel) as Box<dyn Reader + Send>),
        }
    }
}

/// What is asked of every maker's library.
trait Reader: Send {
    /// The card at `card`, or the first one where that is not known.
    fn read(&self, game_pid: Option<u32>, card: Option<PciPlace>) -> Result<GpuReadout, NoFigures>;

    /// Where its cards are, each if the library says.
    fn places(&self) -> Vec<Option<PciPlace>>;

    /// Whether variable refresh is switched on for a display; `None` if it can't or the library doesn't say. NVIDIA's
    /// says more, through another library (`vrr::Nvidia`).
    fn vrr(&self, _: &Display) -> Option<bool> {
        None
    }
}

impl Reader for Nvml {
    fn read(&self, game_pid: Option<u32>, card: Option<PciPlace>) -> Result<GpuReadout, NoFigures> {
        Nvml::read(self, game_pid, card)
    }

    fn places(&self) -> Vec<Option<PciPlace>> {
        Nvml::places(self)
    }
}

impl Reader for Amd {
    fn read(&self, game_pid: Option<u32>, card: Option<PciPlace>) -> Result<GpuReadout, NoFigures> {
        Amd::read(self, game_pid, card)
    }

    fn places(&self) -> Vec<Option<PciPlace>> {
        Amd::places(self)
    }

    fn vrr(&self, display: &Display) -> Option<bool> {
        Amd::vrr(self, display)
    }
}

impl Reader for Intel {
    fn read(&self, game_pid: Option<u32>, card: Option<PciPlace>) -> Result<GpuReadout, NoFigures> {
        Intel::read(self, game_pid, card)
    }

    fn places(&self) -> Vec<Option<PciPlace>> {
        Intel::places(self)
    }

    fn vrr(&self, display: &Display) -> Option<bool> {
        Intel::vrr(self, display)
    }
}

/// A maker's library as it stands.
struct Library {
    maker: Maker,
    /// None while it doesn't answer.
    reader: Option<Box<dyn Reader + Send>>,
    /// When it is opened again, while it doesn't answer.
    due: Instant,
    /// How long it is let go the next time it has no figures.
    wait: Duration,
}

impl Library {
    fn new(maker: Maker, reader: Box<dyn Reader + Send>, now: Instant) -> Library {
        Library { maker, reader: Some(reader), due: now, wait: RETRY_FIRST }
    }

    fn let_go(&mut self, now: Instant) {
        self.reader = None;
        self.due = now + self.wait;
        self.wait = (self.wait * 2).min(RETRY_LAST);
    }

    fn overdue(&self, now: Instant) -> bool {
        self.reader.is_none() && now >= self.due
    }
}

/// Every maker's library that is on this computer, asked in turn for the game's card.
pub struct Vendors {
    /// NVIDIA's first, as the one that has been tried; then the others that are there.
    libraries: Vec<Library>,
    /// The display last asked about, when, and whether variable refresh is switched on for it.
    vrr: Option<(String, Instant, Option<bool>)>,
}

impl Vendors {
    /// The libraries on this computer, NVIDIA's always and the others if `others` says (see `others_enabled`).
    pub fn open(others: bool) -> Vendors {
        let wanted = Maker::ALL.into_iter().filter(|m| *m == Maker::Nvidia || others);
        Vendors { libraries: wanted.filter_map(|m| m.open().map(|reader| Library::new(m, reader, Instant::now()))).collect(), vrr: None }
    }

    /// Whether no library answered.
    pub fn is_empty(&self) -> bool {
        self.libraries.is_empty()
    }

    /// Whether `maker`'s library is on this computer and answering.
    pub fn has(&self, maker: Maker) -> bool {
        self.libraries.iter().any(|l| l.maker == maker && l.reader.is_some())
    }

    /// Asks each library for the card at `card`: the first with an answer. `None` if no library has the card, or
    /// none is there. A library that answers nothing is let go until it is due (`overdue`), and `Err` is said once.
    pub fn read(&mut self, game_pid: Option<u32>, card: Option<PciPlace>, now: Instant) -> Option<Result<GpuReadout, NoFigures>> {
        for library in &mut self.libraries {
            let Some(reader) = &library.reader else { continue };
            match reader.read(game_pid, card) {
                // Another maker's card: the next library may have it.
                Err(NoFigures::OtherCard) => {}
                Err(NoFigures::DriverGone) => {
                    eprintln!("[hardware] {} stopped answering: opening it again in {} s", library.maker.name(), library.wait.as_secs());
                    library.let_go(now);
                    return Some(Err(NoFigures::DriverGone));
                }
                Ok(read) => {
                    library.wait = RETRY_FIRST;
                    return Some(Ok(read));
                }
            }
        }
        None
    }

    /// Whether variable refresh is switched on for the display Windows calls `name`, from AMD's or Intel's library;
    /// `None` if it can't, or neither knows it.
    pub fn vrr(&mut self, name: &str, now: Instant) -> Option<bool> {
        if !self.has(Maker::Amd) && !self.has(Maker::Intel) {
            return None;
        }
        if let Some((_, _, said)) = self.vrr.as_ref().filter(|(n, at, _)| n == name && now.duration_since(*at) < VRR_KEPT) {
            return *said;
        }
        let display = crate::vrr::displays().into_iter().find(|d| d.name == name);
        let said = display.and_then(|d| self.libraries.iter().filter_map(|l| l.reader.as_ref()).find_map(|r| r.vrr(&d)));
        self.vrr = Some((name.to_string(), now, said));
        said
    }

    /// Whether a library that stopped answering is due to be opened again.
    pub fn overdue(&self, now: Instant) -> bool {
        self.libraries.iter().any(|l| l.overdue(now))
    }

    /// Opens the libraries that are due again, and keeps only those that answer; true if one is back.
    pub fn retry(&mut self, now: Instant) -> bool {
        self.reopen(now, |maker| maker.open())
    }

    fn reopen(&mut self, now: Instant, mut open: impl FnMut(Maker) -> Option<Box<dyn Reader + Send>>) -> bool {
        let mut back = false;
        for library in self.libraries.iter_mut().filter(|l| l.overdue(now)) {
            // Any of its cards will do: which one the game runs on may not be known now.
            library.reader = open(library.maker).filter(|r| r.places().into_iter().any(|place| r.read(None, place).is_ok()));
            if library.reader.is_some() {
                back = true;
            } else {
                library.let_go(now);
            }
        }
        back
    }
}

/// Says what Windows sees of the computer's cards and what every maker's library reads off them, one line at a
/// time, for `Kasumi.exe --gputest`. Every library is tried, whatever `others_enabled` says.
pub fn diagnose(say: &mut dyn FnMut(&str)) {
    let windows = crate::gpu::cards_by_luid();
    if windows.is_empty() {
        say("Windows sees no graphics card.");
    }
    for (_, name, place) in &windows {
        say(&format!("Windows: {name} {}", where_is(place.as_ref().copied())));
    }
    say(&format!(
        "AMD and Intel libraries in the overlay: {}",
        if others_enabled() { "on" } else { "off (amd-intel.off is there)" }
    ));
    say(&format!("The file that turns them off: {}", crate::logs::folder().join(OTHERS_OFF).display()));
    let displays = crate::vrr::displays();
    let nvidia = crate::vrr::Nvidia::open();
    for display in &displays {
        let said = nvidia.as_ref().and_then(|n| n.state_of(&display.name)).unwrap_or("not one of its displays, or it can't");
        say(&format!("{}: variable refresh now, NVIDIA: {said}", display.name));
    }
    for maker in Maker::ALL {
        let Some(reader) = maker.open() else {
            say(&format!("{}: not on this computer, or it doesn't answer.", maker.name()));
            continue;
        };
        let places = reader.places();
        say(&format!("{}: {} {}", maker.name(), places.len(), if places.len() == 1 { "card" } else { "cards" }));
        for place in places {
            // A power from an energy counter (Intel's) takes two readings.
            let _ = reader.read(None, place);
            std::thread::sleep(Duration::from_millis(200));
            let said = match reader.read(None, place) {
                Ok(r) => {
                    let watts = r.power_w.map(|w| format!("{w:.0} W")).unwrap_or_else(|| String::from("-- W"));
                    let degrees = r.temp_c.map(|t| format!("{t} °C")).unwrap_or_else(|| String::from("-- °C"));
                    format!("{watts}, {degrees}, {}", crate::hw::slowdown_name(r.slowdown).unwrap_or("no limit"))
                }
                Err(NoFigures::OtherCard) => String::from("another maker's card, it says now"),
                Err(NoFigures::DriverGone) => String::from("answers nothing"),
            };
            say(&format!("  {}: {said}", where_is(place)));
        }
        if maker != Maker::Nvidia {
            for display in &displays {
                let said = match reader.vrr(display) {
                    Some(true) => "switched on",
                    Some(false) => "switched off",
                    None => "not one of its displays, or it can't",
                };
                say(&format!("  {}: variable refresh {said} {:x?}", display.name, display.targets));
            }
        }
    }
}

/// Where a card is, as a line says it: "(PCI bus 1, device 0)", or "(place unknown)".
fn where_is(place: Option<PciPlace>) -> String {
    match place {
        Some((bus, device)) => format!("(PCI bus {bus}, device {device})"),
        None => String::from("(place unknown)"),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use proptest::prelude::*;
    use std::cell::Cell;
    use std::sync::Arc;
    use std::sync::atomic::{AtomicU32, Ordering};

    /// What a made-up library says, as it is at the moment.
    #[derive(Clone, Copy, Debug, PartialEq)]
    enum Answer {
        Card,
        OtherCard,
        Gone,
    }

    /// Says what its cell says, and counts how often it is asked.
    struct Fake {
        number: usize,
        answer: Arc<AtomicU32>,
        asked: Arc<AtomicU32>,
    }

    impl Reader for Fake {
        fn read(&self, _: Option<u32>, _: Option<PciPlace>) -> Result<GpuReadout, NoFigures> {
            self.asked.fetch_add(1, Ordering::Relaxed);
            match self.answer.load(Ordering::Relaxed) {
                0 => Ok(GpuReadout { power_w: Some(self.number as f64), ..Default::default() }),
                1 => Err(NoFigures::OtherCard),
                _ => Err(NoFigures::DriverGone),
            }
        }

        fn places(&self) -> Vec<Option<PciPlace>> {
            vec![Some((self.number as u32, 0))]
        }
    }

    proptest! {
        #![proptest_config(ProptestConfig { failure_persistence: None, ..Default::default() })]

        /// Whatever the libraries answer and however long apart they are asked: the first that is there and has the card
        /// gives the figures, one let go is not asked until it is due, and it is opened again after five seconds at first
        /// and never more than a minute, each wait twice the last until it has figures.
        #[test]
        fn the_first_library_with_the_card_answers_and_a_silent_one_is_left_alone(steps in proptest::collection::vec((proptest::array::uniform3(prop_oneof![3 => Just(Answer::Card), 2 => Just(Answer::OtherCard), 3 => Just(Answer::Gone)]), 0u64..90), 1..60)) {
            let answers: [Arc<AtomicU32>; 3] = Default::default();
            let asked: [Arc<AtomicU32>; 3] = Default::default();
            let fake = |number: usize| Box::new(Fake { number, answer: answers[number].clone(), asked: asked[number].clone() }) as Box<dyn Reader + Send>;
            let mut now = Instant::now();
            let mut all = Vendors { libraries: Maker::ALL.into_iter().enumerate().map(|(i, m)| Library::new(m, fake(i), now)).collect(), vrr: None };
            // When each is due while it is gone, and how long it is let go next.
            let mut due: [Option<Instant>; 3] = [None; 3];
            let mut wait = [5u64; 3];
            for (says, seconds) in steps {
                now += Duration::from_secs(seconds);
                for (cell, answer) in answers.iter().zip(says) {
                    cell.store(answer as u32, Ordering::Relaxed);
                }
                let let_go = |i: usize, due: &mut [Option<Instant>; 3], wait: &mut [u64; 3]| {
                    due[i] = Some(now + Duration::from_secs(wait[i]));
                    wait[i] = (wait[i] * 2).min(60);
                };

                let ready: Vec<usize> = (0..3).filter(|&i| due[i].is_some_and(|t| now >= t)).collect();
                prop_assert_eq!(all.overdue(now), !ready.is_empty());
                let opened = Cell::new(0);
                let back = all.reopen(now, |m| {
                    opened.set(opened.get() + 1);
                    Some(fake(Maker::ALL.iter().position(|a| *a == m).unwrap()))
                });
                prop_assert_eq!(opened.get(), ready.len());
                prop_assert_eq!(back, ready.iter().any(|&i| says[i] == Answer::Card));
                for i in ready {
                    if says[i] == Answer::Card { due[i] = None } else { let_go(i, &mut due, &mut wait) }
                }

                let before = [0, 1, 2].map(|i| asked[i].load(Ordering::Relaxed));
                let there = due.map(|d| d.is_none());
                let first = (0..3).find(|&i| there[i] && says[i] != Answer::OtherCard);
                let seen = all.read(None, Some((1, 0)), now).map(|r| r.map(|r| r.power_w));
                prop_assert_eq!(seen, first.map(|i| if says[i] == Answer::Card { Ok(Some(i as f64)) } else { Err(NoFigures::DriverGone) }));
                for i in 0..3 {
                    let turn = there[i] && first.is_none_or(|f| i <= f);
                    prop_assert_eq!(asked[i].load(Ordering::Relaxed) - before[i], u32::from(turn));
                }
                match first {
                    Some(i) if says[i] == Answer::Card => wait[i] = 5,
                    Some(i) => let_go(i, &mut due, &mut wait),
                    None => {}
                }
                prop_assert_eq!(Maker::ALL.map(|m| all.has(m)), due.map(|d| d.is_none()));
            }
        }
    }
}
