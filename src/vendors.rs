//! Who made the card the game runs on, and so whose library knows it. Each maker's is asked in turn for the card at a
//! place on the PCI bus (which `gpu` finds): NVIDIA's through NVML always, AMD's and Intel's only when the file
//! `%ProgramData%\Kasumi\amd-intel.on` is there (see `others_enabled`), as they have not been tried on real hardware
//! yet. `Kasumi.exe --gputest` tries every one regardless and says what it reads (`diagnose`).
//!
//! When a driver goes (it restarted, or was updated) its library answers nothing; it is opened again five seconds
//! later, and Windows' figures stand in until then.

use crate::amd::Amd;
use crate::hw::{GpuReadout, NoFigures, Nvml, PciPlace};
use crate::intel::Intel;
use std::time::{Duration, Instant};

/// How long after a library stopped answering before it is opened again.
pub const VENDOR_RETRY: Duration = Duration::from_secs(5);

/// The file that turns the AMD and Intel libraries on, in the logs' folder.
const OTHERS_ON: &str = "amd-intel.on";

/// Whether the AMD and Intel libraries are to be loaded in the overlay: only while the file `amd-intel.on` is in
/// `%ProgramData%\Kasumi`. They are written from their headers and from how PresentMon and LibreHardwareMonitor read
/// them, but no one has run them on the hardware; this keeps them from reaching anyone until someone has compared
/// their figures with Adrenalin and Arc Control.
pub fn others_enabled() -> bool {
    crate::logs::folder().join(OTHERS_ON).exists()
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
}

impl Reader for Intel {
    fn read(&self, game_pid: Option<u32>, card: Option<PciPlace>) -> Result<GpuReadout, NoFigures> {
        Intel::read(self, game_pid, card)
    }

    fn places(&self) -> Vec<Option<PciPlace>> {
        Intel::places(self)
    }
}

/// A maker's library as it stands.
enum Lib {
    There(Box<dyn Reader + Send>),
    /// It stopped answering at this time, until it is opened again.
    Gone(Instant),
}

/// Every maker's library that is on this computer, asked in turn for the game's card.
pub struct Vendors {
    /// NVIDIA's first, as the one that has been tried; then the others that are there.
    makers: Vec<(Maker, Lib)>,
}

impl Vendors {
    /// The libraries on this computer, NVIDIA's always and the others when `others` says (see `others_enabled`).
    pub fn open(others: bool) -> Vendors {
        let mut makers = Vec::new();
        for maker in Maker::ALL {
            if maker != Maker::Nvidia && !others {
                continue;
            }
            if let Some(reader) = maker.open() {
                makers.push((maker, Lib::There(reader)));
            }
        }
        Vendors { makers }
    }

    /// Whether no library answered.
    pub fn is_empty(&self) -> bool {
        self.makers.is_empty()
    }

    /// Whether `maker`'s library is on this computer and answering.
    pub fn has(&self, maker: Maker) -> bool {
        self.makers.iter().any(|(m, l)| *m == maker && matches!(l, Lib::There(_)))
    }

    /// Asks each library for the card at `card`: the first with an answer. `None` if no library has the card, or
    /// none is there. A library that answers nothing is let go until it is due (`overdue`), and `Err` is said once.
    pub fn read(&mut self, game_pid: Option<u32>, card: Option<PciPlace>) -> Option<Result<GpuReadout, NoFigures>> {
        for (maker, lib) in &mut self.makers {
            let Lib::There(reader) = lib else { continue };
            match reader.read(game_pid, card) {
                // Another maker's card: the next library may have it.
                Err(NoFigures::OtherCard) => {}
                Err(NoFigures::DriverGone) => {
                    eprintln!("[hardware] {} stopped answering: opening it again in {} s", maker.name(), VENDOR_RETRY.as_secs());
                    *lib = Lib::Gone(Instant::now());
                    return Some(Err(NoFigures::DriverGone));
                }
                Ok(read) => return Some(Ok(read)),
            }
        }
        None
    }

    /// Whether a library that stopped answering is due to be opened again.
    pub fn overdue(&self) -> bool {
        self.makers.iter().any(|(_, l)| matches!(l, Lib::Gone(t) if t.elapsed() >= VENDOR_RETRY))
    }

    /// Opens the libraries that are due again, and keeps only those that answer; true if one is back.
    pub fn retry(&mut self) -> bool {
        self.reopen(|maker| maker.open())
    }

    fn reopen(&mut self, mut open: impl FnMut(Maker) -> Option<Box<dyn Reader + Send>>) -> bool {
        let mut back = false;
        for (maker, lib) in &mut self.makers {
            if let Lib::Gone(t) = *lib
                && t.elapsed() >= VENDOR_RETRY
            {
                let reader = open(*maker).filter(|r| r.read(None, None).is_ok());
                back |= reader.is_some();
                *lib = reader.map(Lib::There).unwrap_or_else(|| Lib::Gone(Instant::now()));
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
        if others_enabled() { "on (amd-intel.on is there)" } else { "off (no amd-intel.on)" }
    ));
    say(&format!("The file that turns them on: {}", crate::logs::folder().join(OTHERS_ON).display()));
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
    use std::sync::Arc;
    use std::sync::atomic::{AtomicU32, Ordering};

    // A made-up library: says what it is told, and counts how often it is asked.
    struct Fake {
        answer: Answer,
        reads: Arc<AtomicU32>,
    }
    #[derive(Clone, Copy)]
    enum Answer {
        Card(f64),
        OtherCard,
        Gone,
    }
    impl Fake {
        fn made(answer: Answer, reads: &Arc<AtomicU32>) -> Box<dyn Reader + Send> {
            Box::new(Fake { answer, reads: Arc::clone(reads) })
        }
    }
    impl Reader for Fake {
        fn read(&self, _: Option<u32>, _: Option<PciPlace>) -> Result<GpuReadout, NoFigures> {
            self.reads.fetch_add(1, Ordering::Relaxed);
            match self.answer {
                Answer::Card(w) => Ok(GpuReadout { power_w: Some(w), ..Default::default() }),
                Answer::OtherCard => Err(NoFigures::OtherCard),
                Answer::Gone => Err(NoFigures::DriverGone),
            }
        }
        fn places(&self) -> Vec<Option<PciPlace>> {
            vec![Some((1, 0))]
        }
    }
    fn vendors(makers: Vec<(Maker, Box<dyn Reader + Send>)>) -> Vendors {
        Vendors { makers: makers.into_iter().map(|(m, r)| (m, Lib::There(r))).collect() }
    }
    /// Makes the one library of `v` due for its next try.
    fn due(v: &mut Vendors) {
        if let Some((_, Lib::Gone(t))) = v.makers.first_mut() {
            *t = Instant::now() - VENDOR_RETRY;
        } else {
            panic!("the library is not gone");
        }
    }

    #[test]
    fn the_first_library_with_the_card_answers() {
        let reads = Arc::new(AtomicU32::new(0));
        let mut all = vendors(vec![(Maker::Nvidia, Fake::made(Answer::OtherCard, &reads)), (Maker::Amd, Fake::made(Answer::Card(150.0), &reads))]);
        assert!(all.has(Maker::Nvidia) && all.has(Maker::Amd) && !all.has(Maker::Intel));
        let seen = all.read(None, Some((1, 0)));
        assert_eq!(seen.and_then(|r| r.ok()).and_then(|r| r.power_w), Some(150.0));
        assert_eq!(reads.load(Ordering::Relaxed), 2, "NVIDIA was asked first and had it not");
    }

    #[test]
    fn nobody_has_the_card_or_nobody_is_there() {
        let reads = Arc::new(AtomicU32::new(0));
        let mut other = vendors(vec![(Maker::Nvidia, Fake::made(Answer::OtherCard, &reads))]);
        assert!(other.read(None, Some((3, 0))).is_none(), "another maker's card is no answer, not an error");
        let mut none = Vendors { makers: Vec::new() };
        assert!(none.is_empty());
        assert!(none.read(None, None).is_none());
        assert!(!none.overdue() && !none.retry());
    }

    #[test]
    fn a_library_that_stops_answering_is_let_go_until_it_is_due() {
        let reads = Arc::new(AtomicU32::new(0));
        let mut gone = vendors(vec![(Maker::Nvidia, Fake::made(Answer::Gone, &reads))]);
        assert!(matches!(gone.read(None, None), Some(Err(NoFigures::DriverGone))), "said once");
        assert!(!gone.has(Maker::Nvidia));
        assert!(!gone.overdue(), "not at once");
        // Not asked again meanwhile.
        assert!(gone.read(None, None).is_none());
        assert_eq!(reads.load(Ordering::Relaxed), 1);

        // Due: opened again, and kept only if it answers. Nothing comes of the first two tries.
        due(&mut gone);
        assert!(gone.overdue());
        assert!(!gone.reopen(|_| None));
        assert!(!gone.overdue(), "a try that fails waits again");
        due(&mut gone);
        assert!(!gone.reopen(|_| Some(Fake::made(Answer::Gone, &reads))), "one that answers nothing is not kept");
        assert!(!gone.has(Maker::Nvidia));
        due(&mut gone);
        assert!(gone.reopen(|_| Some(Fake::made(Answer::Card(200.0), &reads))));
        assert!(gone.has(Maker::Nvidia) && !gone.overdue());
        assert_eq!(gone.read(None, None).and_then(|r| r.ok()).and_then(|r| r.power_w), Some(200.0));
    }

    #[test]
    fn every_maker_has_a_name() {
        assert_eq!(Maker::ALL.map(|m| m.name()), ["NVIDIA (nvml.dll)", "AMD (atiadlxx.dll)", "Intel (ControlLib.dll)"]);
    }
}
