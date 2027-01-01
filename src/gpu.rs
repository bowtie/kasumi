//! What Windows itself knows about the graphics card, whoever made it: the performance counters Task Manager
//! reads (usage and memory) and the temperature some drivers hand to Windows. The maker's own library knows
//! more (`hw::Nvml`, `amd`, `intel`; see `vendors`), so for the cards it has, only what it leaves unsaid comes from
//! here: usage and memory always, and the rest where the library has none.

use crate::hw::{GpuReadout, PciPlace, GB};
use std::collections::HashMap;
use windows::core::{w, PCWSTR};
use windows::Win32::Foundation::LUID;
use windows::Win32::Graphics::Dxgi::{CreateDXGIFactory1, IDXGIFactory1, DXGI_ADAPTER_FLAG_SOFTWARE};
use windows::Win32::System::Performance::{
    PdhAddEnglishCounterW, PdhCloseQuery, PdhCollectQueryData, PdhGetFormattedCounterArrayW, PdhOpenQueryW, PDH_FMT, PDH_FMT_COUNTERVALUE_ITEM_W,
    PDH_FMT_DOUBLE, PDH_HCOUNTER, PDH_HQUERY, PDH_MORE_DATA,
};

/// With less memory of its own than this (GB) it is graphics inside the processor, which work in the
/// computer's RAM: that counts as theirs too.
const OWN_MEMORY: f64 = 1.0;

/// A performance counter with one value for each program or each part of a card.
struct Counter(PDH_HCOUNTER);

impl Counter {
    fn add(query: PDH_HQUERY, path: PCWSTR) -> Option<Counter> {
        let mut counter = PDH_HCOUNTER::default();
        (unsafe { PdhAddEnglishCounterW(query, path, 0, &mut counter) } == 0).then_some(Counter(counter))
    }

    /// The values as last collected, by name.
    fn values(&self) -> Vec<(String, f64)> {
        // PDH_FMT_NOCAP100 (pdh.h): not cut off at 100.
        const FORMAT: PDH_FMT = PDH_FMT(PDH_FMT_DOUBLE.0 | 0x8000);
        unsafe {
            let (mut size, mut count) = (0u32, 0u32);
            if PdhGetFormattedCounterArrayW(self.0, FORMAT, &mut size, &mut count, None) != PDH_MORE_DATA {
                return Vec::new();
            }
            // The items are followed by their name strings in the same buffer; keep it 8-byte aligned.
            let mut buf = vec![0u64; (size as usize).div_ceil(8)];
            let items = buf.as_mut_ptr() as *mut PDH_FMT_COUNTERVALUE_ITEM_W;
            if PdhGetFormattedCounterArrayW(self.0, FORMAT, &mut size, &mut count, Some(items)) != 0 {
                return Vec::new();
            }
            std::slice::from_raw_parts(items, count as usize)
                .iter()
                .filter(|i| i.FmtValue.CStatus <= 1)
                .map(|i| (i.szName.to_string().unwrap_or_default(), i.FmtValue.Anonymous.doubleValue))
                .collect()
        }
    }
}

/// The counters for the whole card, for when no maker's library gives them.
struct CardCounters {
    engines: Counter,
    own: Counter,
    shared: Counter,
}

/// A graphics card and the memory it can use, in GB.
struct Card {
    /// How the counters name it ("luid_0x00000000_0x0000d1f3").
    name: String,
    /// What it is called ("NVIDIA GeForce RTX 4070 SUPER").
    title: String,
    luid: LUID,
    own: f64,
    shared: f64,
    place: Option<PciPlace>,
}

pub struct WindowsGpu {
    query: PDH_HQUERY,
    game_own: Counter,
    game_shared: Option<Counter>,
    cards: Vec<Card>,
    card: Option<CardCounters>,
}

// The PDH handles are only used from the thread that owns the value.
unsafe impl Send for WindowsGpu {}

impl WindowsGpu {
    /// `whole_card`: read the card's usage, memory and temperature too, not only the game's memory.
    pub fn open(whole_card: bool) -> Option<WindowsGpu> {
        unsafe {
            let mut query = PDH_HQUERY::default();
            if PdhOpenQueryW(PCWSTR::null(), 0, &mut query) != 0 {
                return None;
            }
            let Some(game_own) = Counter::add(query, w!("\\GPU Process Memory(*)\\Dedicated Usage")) else {
                PdhCloseQuery(query);
                return None;
            };
            let game_shared = Counter::add(query, w!("\\GPU Process Memory(*)\\Shared Usage"));
            let mut gpu = WindowsGpu { query, game_own, game_shared, cards: cards(), card: None };
            if whole_card {
                gpu.read_whole_card();
            }
            Some(gpu)
        }
    }

    /// From now on reads the card's usage, memory and temperature too.
    pub fn read_whole_card(&mut self) {
        let add = |path| Counter::add(self.query, path);
        let counters = || {
            Some(CardCounters {
                engines: add(w!("\\GPU Engine(*)\\Utilization Percentage"))?,
                own: add(w!("\\GPU Adapter Memory(*)\\Dedicated Usage"))?,
                shared: add(w!("\\GPU Adapter Memory(*)\\Shared Usage"))?,
            })
        };
        if self.card.is_none() {
            self.card = counters();
        }
    }

    /// The card the game `pid` runs on (without one, the card with the most memory) and the game's memory on it.
    /// Usage is measured between calls.
    pub fn read(&mut self, pid: Option<u32>) -> GpuReadout {
        let mut r = GpuReadout::default();
        if unsafe { PdhCollectQueryData(self.query) } != 0 {
            return r;
        }
        // Names look like "pid_1234_luid_0x00000000_0x0000D1F3_phys_0".
        let prefix = pid.map(|pid| format!("pid_{pid}_"));
        let of_game = |values: Vec<(String, f64)>| -> Vec<(String, f64)> {
            let Some(prefix) = &prefix else { return Vec::new() };
            values.into_iter().filter_map(|(n, v)| Some((n.strip_prefix(prefix.as_str())?.to_ascii_lowercase(), v))).collect()
        };
        let game_own = of_game(self.game_own.values());
        r.vram_game_gb = (!game_own.is_empty()).then(|| game_own.iter().map(|g| g.1).sum::<f64>() / GB);
        let game_shared = of_game(self.game_shared.as_ref().map(Counter::values).unwrap_or_default());
        let own = self.card.as_ref().map(|c| c.own.values());
        // Cards get new names when their driver restarts.
        let known = match (&own, game_card(&self.cards, &game_own, &game_shared)) {
            (Some(own), i) => i.or_else(|| largest(&self.cards)).is_some_and(|i| on_card(own, &self.cards[i].name).is_some()),
            (None, i) => i.is_some() || game_own.is_empty(),
        };
        if !known {
            self.cards = cards();
        }
        let of_game = game_card(&self.cards, &game_own, &game_shared);
        r.card_name = of_game.map(|i| self.cards[i].title.clone());
        r.card = of_game.filter(|_| self.cards.len() > 1).and_then(|i| self.cards[i].place);
        let (Some(c), Some(own)) = (&self.card, own) else { return r };
        let Some(card) = of_game.or_else(|| largest(&self.cards)).map(|i| &self.cards[i]) else { return r };

        r.usage_pct = busiest_engine(&c.engines.values(), &card.name).map(|u| u.round() as u32);
        r.temp_c = temperature(card.luid);
        r.vram_used_gb = on_card(&own, &card.name).map(|v| v / GB);
        r.vram_total_gb = Some(card.own);
        if card.own < OWN_MEMORY {
            let more = |to: &mut Option<f64>, bytes: Option<f64>| *to = to.map(|v| v + bytes.unwrap_or(0.0) / GB);
            more(&mut r.vram_used_gb, on_card(&c.shared.values(), &card.name));
            more(&mut r.vram_game_gb, on_card(&game_shared, &card.name));
            r.vram_total_gb = Some(card.own + card.shared);
        }
        r
    }
}

impl Drop for WindowsGpu {
    fn drop(&mut self) {
        unsafe {
            PdhCloseQuery(self.query);
        }
    }
}

/// The card a program has the most memory on, of its own and shared; None if it has none on any.
fn game_card(cards: &[Card], own: &[(String, f64)], shared: &[(String, f64)]) -> Option<usize> {
    let used = |k: &Card| on_card(own, &k.name).unwrap_or(0.0) + on_card(shared, &k.name).unwrap_or(0.0);
    (0..cards.len()).filter(|&i| used(&cards[i]) > 0.0).max_by(|&a, &b| used(&cards[a]).total_cmp(&used(&cards[b])))
}

fn largest(cards: &[Card]) -> Option<usize> {
    (0..cards.len()).max_by(|&a, &b| cards[a].own.total_cmp(&cards[b].own))
}

/// The sum of the values that belong to a card, None without any.
fn on_card(values: &[(String, f64)], card: &str) -> Option<f64> {
    values.iter().filter(|(n, _)| n.to_ascii_lowercase().starts_with(card)).map(|v| v.1).reduce(|a, b| a + b)
}

/// A card's usage as Task Manager has it: each engine (3D, copy, video…) is as busy as all programs together
/// make it, and the busiest one counts. The names end in "luid_…_phys_0_eng_0_engtype_3D", after the program's.
fn busiest_engine(values: &[(String, f64)], card: &str) -> Option<f64> {
    let mut engines: HashMap<String, f64> = HashMap::new();
    for (name, value) in values {
        let name = name.to_ascii_lowercase();
        if let Some(engine) = name.find("luid_").map(|at| &name[at..]).filter(|e| e.starts_with(card)) {
            *engines.entry(engine.to_string()).or_default() += value;
        }
    }
    engines.into_values().max_by(f64::total_cmp).map(|v| v.clamp(0.0, 100.0))
}

fn cards() -> Vec<Card> {
    let Ok(factory) = (unsafe { CreateDXGIFactory1::<IDXGIFactory1>() }) else { return Vec::new() };
    (0..)
        .map_while(|i| unsafe { factory.EnumAdapters1(i) }.ok())
        .filter_map(|a| unsafe { a.GetDesc1() }.ok())
        .filter(|d| d.Flags & DXGI_ADAPTER_FLAG_SOFTWARE.0 as u32 == 0)
        .map(|d| Card {
            name: format!("luid_0x{:08x}_0x{:08x}_", d.AdapterLuid.HighPart, d.AdapterLuid.LowPart),
            title: String::from_utf16_lossy(&d.Description).trim_end_matches('\0').to_string(),
            luid: d.AdapterLuid,
            own: d.DedicatedVideoMemory as f64 / GB,
            shared: d.SharedSystemMemory as f64 / GB,
            place: place(d.AdapterLuid),
        })
        .collect()
}

/// The cards Windows sees, with the LUID DXGI knows each by, where it is on the PCI bus if Windows says: for a
/// maker's library that knows its cards by that LUID (Intel's), and for the diagnostic (`vendors::diagnose`).
pub fn cards_by_luid() -> Vec<(LUID, String, Option<PciPlace>)> {
    cards().into_iter().map(|c| (c.luid, c.title, c.place)).collect()
}

// The kernel's side of the graphics driver (d3dkmthk.h), where Task Manager has the temperature from.
#[link(name = "gdi32")]
unsafe extern "system" {
    fn D3DKMTOpenAdapterFromLuid(open: *mut OpenAdapter) -> i32;
    fn D3DKMTQueryAdapterInfo(query: *mut QueryAdapter) -> i32;
    fn D3DKMTCloseAdapter(adapter: *const u32) -> i32;
}

/// D3DKMT_OPENADAPTERFROMLUID
#[repr(C)]
struct OpenAdapter {
    luid: LUID,
    adapter: u32,
}

/// D3DKMT_QUERYADAPTERINFO
#[repr(C)]
struct QueryAdapter {
    adapter: u32,
    kind: i32,
    data: *mut core::ffi::c_void,
    size: u32,
}

const KMTQAITYPE_ADAPTERADDRESS: i32 = 6;
const KMTQAITYPE_ADAPTERPERFDATA: i32 = 62;

/// D3DKMT_ADAPTERADDRESS
#[repr(C)]
#[derive(Default)]
#[allow(dead_code)] // fields mirror the C layout; not all are read
struct AdapterAddress {
    bus: u32,
    device: u32,
    function: u32,
}

/// D3DKMT_ADAPTER_PERFDATA; the temperature is in tenths of a degree.
#[repr(C)]
#[derive(Default)]
struct PerfData {
    physical_adapter: u32,
    memory_frequency: u64,
    max_memory_frequency: u64,
    max_memory_frequency_oc: u64,
    memory_bandwidth: u64,
    pcie_bandwidth: u64,
    fan_rpm: u32,
    power: u32,
    temperature: u32,
    power_state_override: u8,
}

/// Asks the driver of a card for `T`, which `kind` stands for.
fn ask<T: Default>(luid: LUID, kind: i32) -> Option<T> {
    unsafe {
        let mut open = OpenAdapter { luid, adapter: 0 };
        if D3DKMTOpenAdapterFromLuid(&mut open) < 0 {
            return None;
        }
        let mut data = T::default();
        let mut query = QueryAdapter { adapter: open.adapter, kind, data: (&raw mut data).cast(), size: std::mem::size_of::<T>() as u32 };
        let status = D3DKMTQueryAdapterInfo(&mut query);
        D3DKMTCloseAdapter(&open.adapter);
        (status >= 0).then_some(data)
    }
}

/// The card's temperature in °C; None where its driver doesn't tell Windows.
fn temperature(luid: LUID) -> Option<u32> {
    let data: PerfData = ask(luid, KMTQAITYPE_ADAPTERPERFDATA)?;
    (data.temperature > 0).then_some((data.temperature + 5) / 10)
}

fn place(luid: LUID) -> Option<PciPlace> {
    ask::<AdapterAddress>(luid, KMTQAITYPE_ADAPTERADDRESS).map(|a| (a.bus, a.device))
}

#[cfg(test)]
mod tests {
    use super::*;
    use proptest::prelude::*;

    proptest! {
        /// Whatever programs keep a card's engines busy, its usage is at least what any one of them causes, at most
        /// 100 %, and another card's work never shows.
        #[test]
        fn usage_covers_every_program_on_its_card_and_no_other(
            work in proptest::collection::vec((0u32..5, 0u32..2, 0u32..4, 0.0f64..100.0), 0..40),
        ) {
            let card = |c: u32| format!("luid_0x00000000_0x0000d1f{c}_");
            let name = |&(pid, c, engine, load): &(u32, u32, u32, f64)| (format!("pid_{pid}_{}phys_0_eng_{engine}_engtype_3D", card(c)), load);
            let all: Vec<_> = work.iter().map(name).collect();
            for c in 0..2 {
                let own: Vec<_> = work.iter().filter(|w| w.1 == c).collect();
                let usage = busiest_engine(&all, &card(c));
                prop_assert_eq!(usage.is_some(), !own.is_empty());
                if let Some(usage) = usage {
                    prop_assert!(usage <= 100.0 && own.iter().all(|w| usage >= w.3));
                    let alone: Vec<_> = own.iter().map(|w| name(w)).collect();
                    prop_assert_eq!(Some(usage), busiest_engine(&alone, &card(c)));
                }
            }
        }
    }
}
