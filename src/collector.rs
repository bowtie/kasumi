//! Frame data collector: reads Windows event tracing (ETW) and keeps per-process frame statistics.
//!
//! - Presented frames: DXGI and Direct3D 9 present calls, plus DxgKrnl flips from other APIs
//!   (Vulkan, OpenGL). With frame generation the generated frames are presented too, so this counts them.
//! - Real frames: NVIDIA Reflex PC Latency (PCLStats) markers, one simulation start per rendered frame.
//! - CPU busy per real frame: simulation, render submit and present spans per Reflex frame. The idea of
//!   summing them comes from Special K (no Special K code is used); when the engine runs the game and
//!   render threads in parallel, the slower thread is used instead of the sum.
//! - Displayed frames: when each present actually reached the screen (DxgKrnl flip and vsync events),
//!   like PresentMon's MsBetweenDisplayChange.
//! - GPU busy: time during which at least one of the process's GPU packets was running on any engine.
//!
//! The DxgKrnl event ids, field names and the present -> submit sequence -> flip -> vsync linking, as well
//! as the GPU packet queue model, follow PresentMon (https://github.com/GameTechDev/PresentMon):
//!   Copyright (C) 2017-2026 Intel Corporation
//!   Copyright (c) 2025 NVIDIA CORPORATION & AFFILIATES. All rights reserved
//!   SPDX-License-Identifier: MIT
//! The logic here is a simplified Rust re-implementation, not a copy of its code.
//!
//! Needs administrator rights (real-time event tracing).

use ferrisetw::parser::Parser;
use ferrisetw::native::ExtendedDataItem;
use ferrisetw::provider::{EventFilter, Provider, TraceFlags};
use ferrisetw::schema_locator::SchemaLocator;
use ferrisetw::trace::{stop_trace_by_name, KernelTrace, TraceTrait, UserTrace};
use ferrisetw::EventRecord;
use std::collections::{BTreeMap, HashMap, HashSet, VecDeque};
use std::hash::{BuildHasherDefault, Hasher};
use std::sync::{Arc, Mutex, MutexGuard};
use windows::Win32::System::Diagnostics::Etw::{
    CONTROLTRACE_HANDLE, ControlTraceW, EVENT_TRACE_CONTROL_QUERY, EVENT_TRACE_PROPERTIES, EnableTraceEx2,
};
use windows::core::{GUID, HSTRING};

/// A small multiplicative hasher for the hot maps' integer keys (kernel handles, pids, present ids).
/// The keys come from the OS, not from untrusted input, so HashDoS is not a concern.
#[derive(Default)]
struct FastHasher(u64);

const FAST_MUL: u64 = 0x51_7c_c1_b7_27_22_0a_95;

impl Hasher for FastHasher {
    fn finish(&self) -> u64 {
        self.0
    }

    fn write(&mut self, bytes: &[u8]) {
        let (chunks, rest) = bytes.as_chunks::<8>();
        for chunk in chunks {
            self.write_u64(u64::from_ne_bytes(*chunk));
        }
        if !rest.is_empty() {
            let mut buf = [0u8; 8];
            buf[..rest.len()].copy_from_slice(rest);
            self.write_u64(u64::from_ne_bytes(buf));
        }
    }

    fn write_u32(&mut self, v: u32) {
        self.0 = (self.0.rotate_left(5) ^ u64::from(v)).wrapping_mul(FAST_MUL);
    }

    fn write_u64(&mut self, v: u64) {
        self.0 = (self.0.rotate_left(5) ^ v).wrapping_mul(FAST_MUL);
    }
}

type FastMap<K, V> = HashMap<K, V, BuildHasherDefault<FastHasher>>;

const DXGI: &str = "ca11c036-0102-4a2d-a6ad-f03cfed5d3c9"; // Microsoft-Windows-DXGI
const D3D9: &str = "783aca0a-790e-4d7f-8451-aa850511c6b9"; // Microsoft-Windows-D3D9
const PCL: &str = "0d216f06-82a6-4d49-bc4f-8f38ae56efab"; // PCLStatsTraceLoggingProvider (NVIDIA Reflex)
const DXGK: &str = "802ec45a-1e99-4b83-9920-87c98277ba9d"; // Microsoft-Windows-DxgKrnl
const WIN32K: &str = "8c416c79-d49b-4f01-a467-e56d3aa8234c"; // Microsoft-Windows-Win32k
const DWM: &str = "9e9bba3c-2e38-40cb-99f4-9e8281425164"; // Microsoft-Windows-Dwm-Core

// Win32k event ids and TokenState values (PresentMon's Microsoft_Windows_Win32k.h)
const TOKEN_COMPOSITION_SURFACE: u16 = 201;
const TOKEN_STATE_CHANGED: u16 = 301;
const WIN32K_EVENTS: &[u16] = &[TOKEN_COMPOSITION_SURFACE, TOKEN_STATE_CHANGED];
const WIN32K_KEYWORDS: u64 = 0x8000_0004_0000_1000;
const TOKEN_IN_FRAME: u32 = 3;
const TOKEN_RETIRED: u32 = 5;
const TOKEN_DISCARDED: u32 = 6;

// Dwm-Core event ids (PresentMon's Microsoft_Windows_Dwm_Core.h)
const DWM_GET_PRESENT_HISTORY: u16 = 64;
const DWM_SCHEDULE_PRESENT_START: u16 = 15;
const DWM_FLIP_CHAIN_PENDING: u16 = 69;
const DWM_FLIP_CHAIN_COMPLETE: u16 = 70;
const DWM_FLIP_CHAIN_DIRTY: u16 = 101;
const DWM_EVENTS: &[u16] = &[
    DWM_GET_PRESENT_HISTORY, DWM_SCHEDULE_PRESENT_START, DWM_FLIP_CHAIN_PENDING, DWM_FLIP_CHAIN_COMPLETE,
    DWM_FLIP_CHAIN_DIRTY,
];
const DWM_KEYWORDS: u64 = 0x8000_0000_0000_0081;

const DXGI_PRESENT_START: u16 = 42;
const DXGI_PRESENT_STOP: u16 = 43;
const DXGI_PRESENT_ALLOW_TEARING: u32 = 0x200;
const DXGI_PRESENT_MPO_START: u16 = 55;
const DXGI_PRESENT_MPO_STOP: u16 = 56;
const D3D9_PRESENT_START: u16 = 1;
const D3D9_PRESENT_STOP: u16 = 2;

// DxgKrnl event ids (from PresentMon's Microsoft_Windows_DxgKrnl.h)
const VSYNC_DPC: u16 = 17;
const DEVICE_START: u16 = 27;
const DEVICE_STOP: u16 = 28;
const DEVICE_DCSTART: u16 = 29;
const CONTEXT_START: u16 = 30;
const CONTEXT_STOP: u16 = 31;
const CONTEXT_DCSTART: u16 = 32;
const MMIO_FLIP: u16 = 116;
const BLIT: u16 = 166;
const FLIP: u16 = 168;
const PRESENT_HISTORY_START: u16 = 171;
const PRESENT_HISTORY_INFO: u16 = 172;
const PRESENT_HISTORY_DETAILED_START: u16 = 215;
const DMA_PACKET_START: u16 = 175;
const DMA_PACKET_INFO: u16 = 177;
const QUEUE_PACKET_START: u16 = 178;
const QUEUE_PACKET_STOP: u16 = 180;
const QUEUE_PACKET_START_WAIT: u16 = 244;
const FLIP_MPO: u16 = 252;
const MMIO_FLIP_MPO: u16 = 259;
const INDEPENDENT_FLIP: u16 = 266;
const VSYNC_DPC_MPO: u16 = 273;
const HSYNC_DPC_MPO: u16 = 382;
const HWQUEUE_START: u16 = 422;
const HWQUEUE_STOP: u16 = 423;
const HWQUEUE_DCSTART: u16 = 424;
const BLIT_CANCEL: u16 = 501;
const DXGK_EVENTS: &[u16] = &[
    VSYNC_DPC, DEVICE_START, DEVICE_STOP, DEVICE_DCSTART, CONTEXT_START, CONTEXT_STOP, CONTEXT_DCSTART, MMIO_FLIP,
    BLIT, FLIP, PRESENT_HISTORY_START, DMA_PACKET_START, DMA_PACKET_INFO, QUEUE_PACKET_START, QUEUE_PACKET_STOP,
    QUEUE_PACKET_START_WAIT, FLIP_MPO, MMIO_FLIP_MPO, INDEPENDENT_FLIP, VSYNC_DPC_MPO, HSYNC_DPC_MPO, HWQUEUE_START,
    HWQUEUE_STOP, HWQUEUE_DCSTART, PRESENT_HISTORY_INFO, PRESENT_HISTORY_DETAILED_START, BLIT_CANCEL,
];
// Keywords Base | Resource | LongHaul | Present. PresentMon never uses the Performance keyword bit.
const DXGK_KEYWORDS: u64 = 0x0800_0841;
const DXGK_RUNDOWN_KEYWORDS: u64 = 0x840;

const PACKET_MMIOFLIP: u32 = 3;
const PACKET_SOFTWARE: u32 = 7;
const FLIP_IMMEDIATE: u32 = 2;
// FlipEntryStatus values that mean "not on screen yet"
const FLIP_WAIT_VSYNC: u32 = 5;
const FLIP_WAIT_PASSIVE: u32 = 13;
const FLIP_WAIT_POST: u32 = 14;
const MODEL_REDIRECTED_GDI: u32 = 1;
const MODEL_REDIRECTED_FLIP: u32 = 2;
const MODEL_REDIRECTED_BLT: u32 = 3;
const MODEL_REDIRECTED_VISTABLT: u32 = 4;
const MODEL_REDIRECTED_COMPOSITION: u32 = 7;
const DMA_COMPLETED: u32 = 1;

// PCLStats markers (values from NVIDIA's public pclstats.h)
const SIMULATION_START: u32 = 0;
const SIMULATION_END: u32 = 1;
const RENDERSUBMIT_START: u32 = 2;
const RENDERSUBMIT_END: u32 = 3;
const PRESENT_START: u32 = 4;
const PRESENT_END: u32 = 5;
const INPUT_SAMPLE: u32 = 6;

const TICKS_PER_SEC: i64 = 10_000_000; // event timestamps are in 100 ns units
const TICKS_PER_MS: f64 = 10_000.0;
const WINDOW: i64 = TICKS_PER_SEC; // stats over the last second
const KEEP: i64 = 11 * TICKS_PER_SEC; // history kept
const GRAPH_WINDOW: i64 = 3 * TICKS_PER_SEC; // the overlay shows 2 s, trailing real time a little
const MAX_QUEUED_PACKETS: usize = 1024;

macro_rules! get {
    ($parser:expr, $t:ty, $name:expr) => {
        $parser.try_parse::<$t>($name).ok()
    };
}

#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Debug)]
enum Mode {
    Unknown,
    LegacyFlip,
    IndependentFlip,
    MpoFlip,
    Composed,
    ComposedCopy,
}

impl Mode {
    fn name(self) -> &'static str {
        match self {
            Mode::Unknown => "unknown",
            Mode::LegacyFlip => "fullscreen flip",
            Mode::IndependentFlip => "independent flip",
            Mode::MpoFlip => "MPO flip",
            Mode::Composed => "composed by DWM",
            Mode::ComposedCopy => "composed copy by DWM",
        }
    }
}

struct Present {
    pid: u32,
    start: i64,
    seq: Option<u32>,
    mode: Mode,
    screen: Option<i64>,
    ready: Option<i64>, // when the GPU finished the present's packet
    screen_on_queue_done: bool, // legacy flip without a separate flip event: displayed when the packet completes
    runtime_present: bool, // started by a DXGI/D3D9 Present call, not synthesized from a kernel flip
}

/// One Reflex frame's markers.
#[derive(Default)]
struct PclFrame {
    t: [Option<i64>; 7],
}

#[derive(Default)]
struct Proc {
    presents: VecDeque<i64>,         // present timestamps
    sim_starts: VecDeque<i64>,       // Reflex simulation-start timestamps (one per real frame)
    frames: BTreeMap<u64, PclFrame>, // open Reflex frames by frame id
    latency: VecDeque<(i64, f64)>,   // (timestamp, simulation start -> present start ms): pipeline depth
    displayed: VecDeque<i64>,        // screen times
    to_screen: VecDeque<(i64, f64)>, // (screen time, present start -> screen ms)
    present_to_gpu: VecDeque<(i64, f64)>, // (GPU ready time, present start -> GPU work complete ms)
    gpu_busy: VecDeque<(i64, i64)>,  // (end, duration) of busy intervals
    gpu_running: u32,
    gpu_run_start: i64,
    gpu_last_event: i64, // when a GPU packet last started or stopped, to spot a lost stop event
    last_runtime_present: i64,
    runtime: &'static str,      // how this process presents: "DXGI", "D3D9" or "kernel"
    markers: BTreeMap<u32, u64>, // Reflex marker counts by type (diagnostics)
    last_frame: [u64; 6],        // latest FrameID seen per marker 0-5 (diagnostics)
    spans: [VecDeque<(i64, f64)>; 3], // (end timestamp, ms) of simulation, render submit and present spans
    input_age: VecDeque<(i64, f64)>, // (present start, input sample -> present start ms)
    // CPU busy without Reflex, as PresentMon measures it: the time from one present call returning
    // to the next present call starting.
    cpu_busy: VecDeque<(i64, f64)>, // (present start, ms)
    present_tids: VecDeque<(i64, u32)>, // (present start, thread) of runtime presents
    present_stacks: VecDeque<(i64, Vec<u64>)>, // (present start, user-mode return addresses), newest last
    last_present_stop: Option<i64>,
    stops: VecDeque<i64>,            // present-call return timestamps (the CPU start of the next frame)
    anim: VecDeque<(i64, f64)>,      // (screen time, animation error ms) between displayed real frames
    last_anim: Option<(i64, i64)>,   // (screen time, simulation time) of the last displayed real frame
    sync: Option<(u32, bool)>,       // SyncInterval and allow-tearing flag of the latest DXGI present
}

struct Ctx {
    node: (u64, u32),
    pid: Option<u32>,
    hwqueue: bool,
}

struct Pkt {
    ctx: u64,
    seq: u32,
    pid: Option<u32>,
    done: bool,
}

#[derive(Default)]
struct State {
    now: i64,
    procs: FastMap<u32, Proc>,
    pcl_events: u64,
    events: u64, // all events received (diagnostics)
    /// The images (exe and DLLs) each process has loaded, as (lower-case file name, base, size), from
    /// the kernel's image load events: a game whose anti-cheat stops Kasumi from listing its modules
    /// still shows them here.
    images: HashMap<u32, Arc<Vec<(String, u64, u64)>>>,
    // display path
    next_id: u64,
    presents: FastMap<u64, Present>,
    /// Per process, the presents without a submit sequence yet, oldest first.
    unsequenced: FastMap<u32, VecDeque<u64>>,
    by_thread: FastMap<u32, u64>,
    by_seq: FastMap<u32, Vec<u64>>,
    // GPU path
    devices: FastMap<u64, u64>, // hDevice -> adapter
    contexts: FastMap<u64, Ctx>,
    nodes: FastMap<(u64, u32), VecDeque<Pkt>>,
    // diagnostics
    dxgk_counts: BTreeMap<u16, u64>,
    dxgk_parse_errors: BTreeMap<u16, u64>,
    mpo_status: BTreeMap<(u32, bool), u64>, // (FlipEntryStatusAfterFlip, matched a present) -> count
    mmio_flags: BTreeMap<(u32, bool), u64>, // (MMIOFlip Flags, matched a present) -> count
    last_mpo_seqs: Vec<u32>,                // recent MPO flip submit sequences (diagnostics)
    last_hsync: String,                     // last HSync DPC FlipSubmitSequence bytes (diagnostics)
    // DWM composition path (see `Mode::Composed`), following PresentMon. All keyed by present id.
    win32k_tokens: HashMap<(u64, u64, u64), u64>, // (surface luid, present count, bind id) -> present
    pending_states: HashMap<(u64, u64, u64), Vec<(u32, i64, bool)>>, // token states that came before their surface event
    win32k_seen: HashSet<u64>,                    // presents with Win32k token events
    dxgk_tokens: HashMap<u64, (u64, u32)>,        // DxgKrnl present history token -> (present, model)
    legacy_tokens: HashMap<u64, u64>,             // DWM flip chain token (chain << 32 | serial) -> present
    present_hwnd: HashMap<u64, u64>,              // present -> window of its redirected blit
    last_window: HashMap<u64, u64>,               // window -> its latest present waiting for DWM to pick it up
    waiting_for_dwm: Vec<u64>,                    // presents the next DWM present will display
    dependents: HashMap<u64, Vec<u64>>,           // DWM present -> presents shown by it
    dwm_thread: Option<u32>,                      // the thread DWM presents on
}

fn trim(q: &mut VecDeque<i64>, now: i64) {
    while q.front().is_some_and(|&t| t < now - KEEP) {
        q.pop_front();
    }
}

fn trim_pairs<T>(q: &mut VecDeque<(i64, T)>, now: i64) {
    while q.front().is_some_and(|(t, _)| *t < now - KEEP) {
        q.pop_front();
    }
}

/// The user-mode return addresses of a present event's call stack, innermost first, if ETW sent one.
fn present_stack(rec: &EventRecord) -> Option<Vec<u64>> {
    rec.extended_data().iter().find_map(|e| match e.to_extended_data_item() {
        ExtendedDataItem::StackTrace64(s) => {
            let user: Vec<u64> = s.addresses().iter().copied().filter(|&a| a != 0 && a < 0x8000_0000_0000).collect();
            (!user.is_empty()).then_some(user)
        }
        _ => None,
    })
}

/// Threads that called present in the second before `now`, most calls first.
fn present_threads(q: &VecDeque<(i64, u32)>, now: i64) -> Vec<u32> {
    let mut counts: HashMap<u32, usize> = HashMap::new();
    for &(_, tid) in q.iter().filter(|(t, _)| *t > now - TICKS_PER_SEC) {
        *counts.entry(tid).or_default() += 1;
    }
    let mut v: Vec<(u32, usize)> = counts.into_iter().collect();
    v.sort_by_key(|c| std::cmp::Reverse(c.1));
    v.into_iter().map(|(t, _)| t).collect()
}

/// A numeric field that may be 32 or 64 bits wide.
fn num(parser: &Parser, name: &str) -> Option<u64> {
    get!(parser, u64, name).or_else(|| get!(parser, u32, name).map(u64::from))
}

fn usable_pid(pid: u32) -> Option<u32> {
    (pid != 0 && pid != 4).then_some(pid)
}

/// The fields a DxgKrnl event carries, read before taking the state lock.
#[derive(Debug, PartialEq)]
enum DxgkEvent {
    Flip { mmio: Option<u32> },
    Blit { redirected: bool, hwnd: Option<u64> },
    PresentHistoryStart { model: u32, token: Option<u64>, token_data: u64 },
    PresentHistoryInfo { token: u64 },
    BlitCancel,
    QueuePacketStart { packet: u32, seq: u32, ctx: u64, present: bool },
    QueuePacketStartWait { ctx: u64, seq: u32 },
    QueuePacketStop { ctx: u64, seq: u32 },
    MmioFlip { seq: u32, flags: u32 },
    IndependentFlip { seq: u32 },
    MmioFlipMpo { seq: u32, status: Option<u32> },
    VsyncDpc { seq: u32 },
    VsyncDpcMpo { raw: Vec<u8>, count: usize, multi: bool, hsync: bool },
    DeviceStart { adapter: u64, dev: u64 },
    DeviceStop { dev: u64 },
    ContextStart { ctx: u64, dev: u64, ordinal: u32, rundown: bool },
    ContextStop { ctx: u64 },
    HwQueueStart { parent: u64, queue: u64 },
    HwQueueStop { queue: u64 },
    DmaPacketStart { ctx: u64, seq: u32 },
    DmaPacketInfo { ctx: u64, seq: u32, interrupt: Option<u32> },
}

fn read_dxgk(id: u16, parser: &Parser) -> Option<DxgkEvent> {
    let ev = match id {
        FLIP => DxgkEvent::Flip { mmio: Some(get!(parser, u32, "MMIOFlip").unwrap_or(1)) },
        BLIT => {
            let redirected = get!(parser, u32, "bRedirectedPresent").unwrap_or(1) != 0;
            let hwnd = if redirected { get!(parser, u64, "hwnd").filter(|&h| h != 0) } else { None };
            DxgkEvent::Blit { redirected, hwnd }
        }
        PRESENT_HISTORY_START | PRESENT_HISTORY_DETAILED_START => {
            let model = get!(parser, u32, "Model")?;
            let (token, token_data) = if model == MODEL_REDIRECTED_GDI {
                (None, 0)
            } else {
                (get!(parser, u64, "Token"), get!(parser, u64, "TokenData").unwrap_or(0))
            };
            DxgkEvent::PresentHistoryStart { model, token, token_data }
        }
        PRESENT_HISTORY_INFO => DxgkEvent::PresentHistoryInfo { token: get!(parser, u64, "Token")? },
        QUEUE_PACKET_START => {
            let packet = get!(parser, u32, "PacketType")?;
            let seq = get!(parser, u32, "SubmitSequence")?;
            let ctx = get!(parser, u64, "hContext")?;
            let present = get!(parser, u32, "bPresent").unwrap_or(0) != 0;
            DxgkEvent::QueuePacketStart { packet, seq, ctx, present }
        }
        QUEUE_PACKET_START_WAIT => {
            DxgkEvent::QueuePacketStartWait { ctx: get!(parser, u64, "hContext")?, seq: get!(parser, u32, "SubmitSequence")? }
        }
        QUEUE_PACKET_STOP => DxgkEvent::QueuePacketStop { ctx: get!(parser, u64, "hContext")?, seq: get!(parser, u32, "SubmitSequence")? },
        MMIO_FLIP => {
            let seq = get!(parser, u32, "FlipSubmitSequence")?;
            let flags = get!(parser, u32, "Flags").unwrap_or(0);
            DxgkEvent::MmioFlip { seq, flags }
        }
        INDEPENDENT_FLIP => DxgkEvent::IndependentFlip { seq: get!(parser, u32, "SubmitSequence")? },
        MMIO_FLIP_MPO => {
            let seq = (get!(parser, u64, "FlipSubmitSequence")? >> 32) as u32;
            let status = get!(parser, u32, "FlipEntryStatusAfterFlip");
            DxgkEvent::MmioFlipMpo { seq, status }
        }
        VSYNC_DPC => DxgkEvent::VsyncDpc { seq: (get!(parser, u64, "FlipFenceId")? >> 32) as u32 },
        VSYNC_DPC_MPO | HSYNC_DPC_MPO => {
            let raw: Vec<u8> = get!(parser, Vec<u8>, "FlipSubmitSequence")?;
            let count = get!(parser, u32, "FlipEntryCount").map_or(usize::MAX, |c| c as usize);
            let planes = get!(parser, u32, "PlaneCount").map_or(0, |c| c as usize);
            let multi = get!(parser, Vec<u8>, "PlaneAddress").is_some_and(|a| {
                a.as_chunks::<8>().0.iter().take(planes).skip(1).any(|c| u64::from_ne_bytes(*c) != 0)
            });
            DxgkEvent::VsyncDpcMpo { raw, count, multi, hsync: id == HSYNC_DPC_MPO }
        }
        DEVICE_START | DEVICE_DCSTART => {
            let adapter = get!(parser, u64, "pDxgAdapter")?;
            let dev = get!(parser, u64, "hDevice")?;
            DxgkEvent::DeviceStart { adapter, dev }
        }
        DEVICE_STOP => DxgkEvent::DeviceStop { dev: get!(parser, u64, "hDevice")? },
        CONTEXT_START | CONTEXT_DCSTART => {
            let ctx = get!(parser, u64, "hContext")?;
            let dev = get!(parser, u64, "hDevice")?;
            let ordinal = get!(parser, u32, "NodeOrdinal")?;
            DxgkEvent::ContextStart { ctx, dev, ordinal, rundown: id == CONTEXT_DCSTART }
        }
        CONTEXT_STOP => DxgkEvent::ContextStop { ctx: get!(parser, u64, "hContext")? },
        HWQUEUE_START | HWQUEUE_DCSTART => {
            let parent = get!(parser, u64, "hContext")?;
            let queue = get!(parser, u64, "ParentDxgHwQueue")?;
            DxgkEvent::HwQueueStart { parent, queue }
        }
        HWQUEUE_STOP => DxgkEvent::HwQueueStop { queue: get!(parser, u64, "ParentDxgHwQueue")? },
        DMA_PACKET_START => {
            let ctx = get!(parser, u64, "hContext")?;
            let seq = get!(parser, u32, "ulQueueSubmitSequence")?;
            DxgkEvent::DmaPacketStart { ctx, seq }
        }
        DMA_PACKET_INFO => {
            let ctx = get!(parser, u64, "hContext")?;
            let seq = get!(parser, u32, "ulQueueSubmitSequence")?;
            let interrupt = get!(parser, u32, "InterruptType");
            DxgkEvent::DmaPacketInfo { ctx, seq, interrupt }
        }
        _ => return None,
    };
    Some(ev)
}

/// The payload offsets of the DxgKrnl queue events read without TDH after the first event.
#[derive(Clone, Copy)]
struct HotOffsets {
    ctx: usize,
    seq: usize,
    packet: Option<usize>,
    present: Option<usize>,
}

type HotKey = (u16, u8, bool);

struct HotCache {
    layouts: FastMap<HotKey, Option<HotOffsets>>,
    verify: HashMap<HotKey, u32>,
    #[cfg(debug_assertions)]
    checked: HashMap<HotKey, u32>,
}

impl HotCache {
    fn new() -> Self {
        Self {
            layouts: FastMap::default(),
            verify: HashMap::new(),
            #[cfg(debug_assertions)]
            checked: HashMap::new(),
        }
    }

    fn key(rec: &EventRecord, id: u16) -> HotKey {
        (id, rec.version(), rec.event_flags() & 0x20 != 0)
    }

    fn layout(&mut self, rec: &EventRecord, id: u16) -> Option<HotOffsets> {
        let key = Self::key(rec, id);
        if let Some(&layout) = self.layouts.get(&key) {
            return layout;
        }
        let layout = unsafe { schema_hot_offsets(rec, id) };
        self.layouts.insert(key, layout);
        layout
    }

    /// Reads a queue event at its fixed offsets, or with `slow` (the schema's own parser) where they are
    /// not known. The first events of each layout are read both ways: a difference turns its offsets off.
    fn read(&mut self, rec: &EventRecord, id: u16, slow: impl Fn() -> Option<DxgkEvent>) -> Option<DxgkEvent> {
        let Some(ev) = self.layout(rec, id).and_then(|o| read_hot(rec, id, o)) else { return slow() };
        let key = Self::key(rec, id);
        let verified = self.verify.entry(key).or_default();
        if *verified < 16 {
            *verified += 1;
            let parsed = slow();
            if Some(&ev) != parsed.as_ref() {
                self.layouts.insert(key, None);
                log_hot_mismatch(id, rec.version());
                return parsed;
            }
        }
        #[cfg(debug_assertions)]
        {
            let checked = self.checked.entry(key).or_default();
            if *checked < 1_000 {
                *checked += 1;
                debug_assert_eq!(Some(&ev), slow().as_ref(), "fixed-offset DxgKrnl reader differs from Parser for id {id} v{}", rec.version());
            }
        }
        Some(ev)
    }
}

const HOT_DXGK: &[u16] = &[QUEUE_PACKET_START, QUEUE_PACKET_STOP, QUEUE_PACKET_START_WAIT];

/// `EventRecord` is `#[repr(transparent)]` over Windows' `EVENT_RECORD`, so the raw pointer exposes
/// the payload without going through a schema.
fn event_record_raw(rec: &EventRecord) -> *const windows::Win32::System::Diagnostics::Etw::EVENT_RECORD {
    rec as *const EventRecord as *const _
}

unsafe fn event_user_data(rec: &EventRecord) -> &[u8] {
    let raw = event_record_raw(rec);
    unsafe {
        let len = (*raw).UserDataLength as usize;
        if len == 0 || (*raw).UserData.is_null() {
            return &[];
        }
        std::slice::from_raw_parts((*raw).UserData as *const u8, len)
    }
}

/// Reads the wanted fields of a hot DxgKrnl event at cached offsets; None falls back to `Parser`.
fn read_hot(rec: &EventRecord, id: u16, o: HotOffsets) -> Option<DxgkEvent> {
    let data = unsafe { event_user_data(rec) };
    let u32_at = |off: usize| data.get(off..off + 4).map(|b| u32::from_ne_bytes(b.try_into().unwrap()));
    let u64_at = |off: usize| data.get(off..off + 8).map(|b| u64::from_ne_bytes(b.try_into().unwrap()));
    match id {
        QUEUE_PACKET_START => {
            let packet = u32_at(o.packet?)?;
            let seq = u32_at(o.seq)?;
            let ctx = u64_at(o.ctx)?;
            let present = match o.present {
                Some(off) => u32_at(off)? != 0,
                None => false,
            };
            Some(DxgkEvent::QueuePacketStart { packet, seq, ctx, present })
        }
        QUEUE_PACKET_STOP => Some(DxgkEvent::QueuePacketStop { ctx: u64_at(o.ctx)?, seq: u32_at(o.seq)? }),
        QUEUE_PACKET_START_WAIT => Some(DxgkEvent::QueuePacketStartWait { ctx: u64_at(o.ctx)?, seq: u32_at(o.seq)? }),
        _ => None,
    }
}

/// Reads a schema's property layout once and computes the payload offsets of the wanted fields.
/// Returns None for variable-length or structured layouts, which stay on the TDH parser path.
unsafe fn schema_hot_offsets(rec: &EventRecord, id: u16) -> Option<HotOffsets> {
    use windows::Win32::Foundation::ERROR_INSUFFICIENT_BUFFER;
    use windows::Win32::System::Diagnostics::Etw::{
        EVENT_PROPERTY_INFO, TRACE_EVENT_INFO, TdhGetEventInformation,
    };
    let raw = event_record_raw(rec);
    let mut size = 0u32;
    if unsafe { TdhGetEventInformation(raw, None, None, &mut size) } != ERROR_INSUFFICIENT_BUFFER.0 || size == 0 {
        return None;
    }
    let mut buf = vec![0u64; (size as usize).div_ceil(8)];
    if unsafe { TdhGetEventInformation(raw, None, Some(buf.as_mut_ptr() as *mut TRACE_EVENT_INFO), &mut size) } != 0 {
        return None;
    }
    let bytes = (size as usize).min(buf.len() * 8);
    let base = buf.as_ptr() as usize;
    let info = unsafe { &*(buf.as_ptr() as *const TRACE_EVENT_INFO) };
    let count = info.TopLevelPropertyCount as usize;
    let array = std::ptr::addr_of!(info.EventPropertyInfoArray) as *const EVENT_PROPERTY_INFO;
    let array_off = array as usize - base;
    if array_off + count * std::mem::size_of::<EVENT_PROPERTY_INFO>() > bytes {
        return None;
    }
    let name_at = |off: u32| -> Option<String> {
        if off == 0 || base + off as usize >= base + bytes {
            return None;
        }
        let start = base + off as usize;
        let limit = (base + bytes - start) / 2;
        let units = unsafe { std::slice::from_raw_parts(start as *const u16, limit) };
        let len = units.iter().position(|&c| c == 0)?;
        Some(String::from_utf16_lossy(&units[..len]))
    };
    // PROPERTY_STRUCT, PARAM_LENGTH, PARAM_COUNT, HAS_CUSTOM_SCHEMA: layout not fixed without TDH.
    const VARIABLE_FLAGS: u32 = 0x1 | 0x2 | 0x4 | 0x80;
    let pointer = if rec.event_flags() & 0x20 != 0 { 4 } else { 8 };
    let mut off = 0usize;
    let (mut ctx, mut seq, mut packet, mut present) = (None, None, None, None);
    for i in 0..count {
        let p = unsafe { &*array.add(i) };
        if (p.Flags.0 as u32) & VARIABLE_FLAGS != 0 {
            return None;
        }
        let name = name_at(p.NameOffset)?;
        let in_type = unsafe { p.Anonymous1.nonStructType.InType } as u16;
        let length = unsafe { p.Anonymous3.length } as usize;
        let count = unsafe { p.Anonymous2.count } as usize;
        let elem = if in_type == 16 {
            pointer
        } else if length > 0 {
            length
        } else {
            match in_type {
                3 | 4 => 1,
                5 | 6 => 2,
                7 | 8 | 11 | 13 => 4,
                9 | 10 | 12 | 16 | 17 => 8,
                15 | 18 => 16,
                _ => return None,
            }
        };
        let size = elem.checked_mul(count.max(1))?;
        match name.as_str() {
            "hContext" if size == 8 => ctx = Some(off),
            "SubmitSequence" if size == 4 => seq = Some(off),
            "PacketType" if size == 4 => packet = Some(off),
            "bPresent" if size == 4 => present = Some(off),
            _ => {}
        }
        off = off.checked_add(size)?;
    }
    match id {
        QUEUE_PACKET_START if ctx.is_some() && seq.is_some() && packet.is_some() => {
            Some(HotOffsets { ctx: ctx?, seq: seq?, packet, present })
        }
        QUEUE_PACKET_STOP | QUEUE_PACKET_START_WAIT if ctx.is_some() && seq.is_some() => {
            Some(HotOffsets { ctx: ctx?, seq: seq?, packet: None, present: None })
        }
        _ => None,
    }
}

enum Win32kEvent {
    TokenSurface { tid: u32, key: (u64, u64, u64) },
    TokenStateChanged { key: (u64, u64, u64), state: u32, indep: bool, ts: i64 },
}

fn read_win32k(rec: &EventRecord, parser: &Parser) -> Option<Win32kEvent> {
    let key = (num(parser, "CompositionSurfaceLuid")?, num(parser, "PresentCount")?, num(parser, "BindId")?);
    match rec.event_id() {
        TOKEN_COMPOSITION_SURFACE => Some(Win32kEvent::TokenSurface { tid: rec.thread_id(), key }),
        TOKEN_STATE_CHANGED => {
            let state = get!(parser, u32, "NewState")?;
            let indep = get!(parser, u32, "IndependentFlip").is_some_and(|v| v != 0)
                || get!(parser, bool, "IndependentFlip").unwrap_or(false);
            Some(Win32kEvent::TokenStateChanged { key, state, indep, ts: rec.raw_timestamp() })
        }
        _ => None,
    }
}

enum DwmEvent {
    GetPresentHistory,
    SchedulePresentStart { tid: u32 },
    FlipChain { token: u64, hwnd: u64 },
}

fn read_dwm(rec: &EventRecord, parser: &Parser) -> Option<DwmEvent> {
    match rec.event_id() {
        DWM_GET_PRESENT_HISTORY => Some(DwmEvent::GetPresentHistory),
        DWM_SCHEDULE_PRESENT_START => Some(DwmEvent::SchedulePresentStart { tid: rec.thread_id() }),
        DWM_FLIP_CHAIN_PENDING | DWM_FLIP_CHAIN_COMPLETE | DWM_FLIP_CHAIN_DIRTY => {
            let chain = get!(parser, u32, "ulFlipChain")? as u64;
            let serial = get!(parser, u32, "ulSerialNumber")? as u64;
            Some(DwmEvent::FlipChain { token: chain << 32 | serial, hwnd: get!(parser, u64, "hwnd")? })
        }
        _ => None,
    }
}

impl State {
    /// A present call seen by the DXGI or D3D9 runtime (after `new_present`). Measures the CPU busy
    /// time since the previous present call returned.
    /// Notes an event's arrival.
    fn arrived(&mut self, ts: i64) {
        self.now = self.now.max(ts);
        self.events += 1;
    }

    fn runtime_present(&mut self, pid: u32, ts: i64, runtime: &'static str) {
        let p = self.procs.entry(pid).or_default();
        p.last_runtime_present = ts;
        p.runtime = runtime;
        // A stop more than a second ago is from before a pause (loading, alt-tab): no frame in between.
        if let Some(stop) = p.last_present_stop.take().filter(|&s| ts >= s && ts - s < TICKS_PER_SEC) {
            p.cpu_busy.push_back((ts, (ts - stop) as f64 / TICKS_PER_MS));
            trim_pairs(&mut p.cpu_busy, ts);
        }
    }

    fn new_present(&mut self, pid: u32, tid: u32, ts: i64, runtime_present: bool) -> u64 {
        self.next_id += 1;
        let id = self.next_id;
        self.presents.insert(
            id,
            Present {
                pid,
                start: ts,
                seq: None,
                mode: Mode::Unknown,
                screen: None,
                ready: None,
                screen_on_queue_done: false,
                runtime_present,
            },
        );
        self.unsequenced.entry(pid).or_default().push_back(id);
        self.by_thread.insert(tid, id);
        let p = self.procs.entry(pid).or_default();
        p.presents.push_back(ts);
        trim(&mut p.presents, ts);
        id
    }

    /// The present a DxgKrnl event on this thread belongs to: the latest one started on the thread.
    fn thread_present(&self, tid: u32) -> Option<u64> {
        self.by_thread.get(&tid).copied().filter(|id| self.presents.contains_key(id))
    }

    /// Present waiting for a flip event: the thread's present, else the process's oldest recent one
    /// without a submit sequence (for runtimes that submit flips from another thread).
    fn present_for_flip(&mut self, pid: u32, tid: u32, ts: i64) -> Option<u64> {
        if let Some(id) = self.thread_present(tid).filter(|id| self.presents[id].seq.is_none()) {
            return Some(id);
        }
        let cutoff = ts - TICKS_PER_SEC / 5;
        let presents = &self.presents;
        let q = self.unsequenced.get_mut(&pid)?;
        q.retain(|id| presents.get(id).is_some_and(|p| p.seq.is_none() && p.start > cutoff));
        let oldest = q.iter().copied().min_by_key(|id| presents[id].start);
        if q.is_empty() {
            self.unsequenced.remove(&pid);
        }
        oldest
    }

    /// Gives a present its submit sequence and takes it out of the per-process index.
    fn assign_seq(&mut self, id: u64, seq: u32) {
        let Some(pid) = self.presents.get_mut(&id).map(|p| {
            p.seq = Some(seq);
            p.pid
        }) else { return };
        self.by_seq.entry(seq).or_default().push(id);
        let Some(q) = self.unsequenced.get_mut(&pid) else { return };
        if q.front() == Some(&id) {
            q.pop_front();
        } else {
            q.retain(|&x| x != id);
        }
        if q.is_empty() {
            self.unsequenced.remove(&pid);
        }
    }

    /// The same answer by scanning every present: what the test holds the index against.
    #[cfg(test)]
    fn present_for_flip_scan(&self, pid: u32, tid: u32, ts: i64) -> Option<u64> {
        if let Some(id) = self.thread_present(tid).filter(|id| self.presents[id].seq.is_none()) {
            return Some(id);
        }
        self.presents
            .iter()
            .filter(|(_, p)| p.pid == pid && p.seq.is_none() && ts - p.start < TICKS_PER_SEC / 5)
            .min_by_key(|(_, p)| p.start)
            .map(|(&id, _)| id)
    }

    fn present_by_seq(&self, seq: u32) -> Option<u64> {
        self.by_seq
            .get(&seq)?
            .iter()
            .filter(|id| self.presents.get(id).is_some_and(|p| p.screen.is_none()))
            .min_by_key(|id| self.presents[id].start)
            .copied()
    }

    fn set_screen(&mut self, id: u64, ts: i64) {
        let Some(p) = self.presents.get_mut(&id) else { return };
        if p.screen.is_some() {
            return;
        }
        p.screen = Some(ts);
        let (pid, start) = (p.pid, p.start);
        let proc_ = self.procs.entry(pid).or_default();
        // Animation error (PresentMon's): between consecutive displayed real frames, the screen time
        // delta minus the simulation time delta. The simulation time is the Reflex simulation start of the
        // frame, else the CPU start (the previous present call returning). A repeated simulation time is a
        // generated frame: skipped.
        let sim = proc_
            .sim_starts
            .iter()
            .copied()
            .filter(|&t| t <= start)
            .max()
            .or_else(|| proc_.stops.iter().copied().filter(|&t| t <= start).max());
        if let Some(sim) = sim {
            match proc_.last_anim {
                Some((_, prev_sim)) if sim == prev_sim => {}
                Some((prev_screen, prev_sim)) if ts > prev_screen && sim > prev_sim => {
                    let err = ((ts - prev_screen) - (sim - prev_sim)) as f64 / TICKS_PER_MS;
                    proc_.anim.push_back((ts, err));
                    trim_pairs(&mut proc_.anim, ts);
                    proc_.last_anim = Some((ts, sim));
                }
                _ => proc_.last_anim = Some((ts, sim)),
            }
        }
        proc_.displayed.push_back(ts);
        trim(&mut proc_.displayed, ts);
        if ts >= start {
            proc_.to_screen.push_back((ts, (ts - start) as f64 / TICKS_PER_MS));
            trim_pairs(&mut proc_.to_screen, ts);
        }
        // Presents that DWM composed into this one are on screen at the same time.
        for dep in self.dependents.remove(&id).unwrap_or_default() {
            self.set_screen(dep, ts);
        }
    }

    // ---- DWM composition ----

    fn wait_for_dwm(&mut self, pres: u64) {
        if !self.waiting_for_dwm.contains(&pres) {
            self.waiting_for_dwm.push(pres);
        }
    }

    /// The DWM thread just submitted a flip (`parent`): everything it was waiting to compose is shown by it.
    fn attach_dependents(&mut self, parent: u64) {
        let waiting = std::mem::take(&mut self.waiting_for_dwm);
        let screen = self.presents.get(&parent).and_then(|p| p.screen);
        let waiting: Vec<u64> =
            waiting.into_iter().filter(|&d| d != parent && self.presents.contains_key(&d)).collect();
        for dep in waiting {
            match screen {
                Some(ts) => self.set_screen(dep, ts),
                None => self.dependents.entry(parent).or_default().push(dep),
            }
        }
    }

    /// DxgKrnl PresentHistory_Start: how the present reaches the screen.
    fn present_history(&mut self, pres: u64, token: Option<u64>, model: u32, token_data: u64) {
        let Some(p) = self.presents.get_mut(&pres) else { return };
        match model {
            MODEL_REDIRECTED_BLT | MODEL_REDIRECTED_VISTABLT => p.mode = Mode::ComposedCopy,
            _ if p.mode == Mode::Unknown => p.mode = Mode::Composed,
            _ => {}
        }
        if let Some(t) = token {
            self.dxgk_tokens.insert(t, (pres, model));
        }
        if model == MODEL_REDIRECTED_VISTABLT {
            if token_data == 0 {
                self.wait_for_dwm(pres);
            } else {
                self.legacy_tokens.insert(token_data, pres);
            }
        }
    }

    /// DxgKrnl PresentHistory_Info: the present's GPU work is done and DWM can take it.
    fn present_history_info(&mut self, token: u64) {
        let Some((pres, model)) = self.dxgk_tokens.remove(&token) else { return };
        let Some(mode) = self.presents.get(&pres).map(|p| p.mode) else { return };
        if model == MODEL_REDIRECTED_COMPOSITION
            || (model == MODEL_REDIRECTED_FLIP && mode == Mode::Composed && !self.win32k_seen.contains(&pres))
        {
            self.wait_for_dwm(pres);
        } else if model == MODEL_REDIRECTED_BLT && let Some(&hwnd) = self.present_hwnd.get(&pres) {
            self.last_window.insert(hwnd, pres);
        }
    }

    /// DWM started to collect the windows' present history: the copies it can see are composed next.
    fn dwm_get_present_history(&mut self) {
        for (_, pres) in std::mem::take(&mut self.last_window) {
            if self.presents.get(&pres).is_some_and(|p| p.mode == Mode::ComposedCopy) {
                self.wait_for_dwm(pres);
            }
        }
    }

    fn dwm_flip_chain(&mut self, token: u64, hwnd: u64) {
        if let Some(pres) = self.legacy_tokens.remove(&token) {
            self.last_window.insert(hwnd, pres);
        }
    }

    /// Win32k TokenCompositionSurfaceObject_Info, on the presenting thread: a flip-model present that
    /// DWM composes.
    fn token_surface(&mut self, tid: u32, key: (u64, u64, u64)) {
        let Some(pres) = self.thread_present(tid) else { return };
        self.win32k_seen.insert(pres);
        if let Some(p) = self.presents.get_mut(&pres) && p.mode == Mode::Unknown {
            p.mode = Mode::Composed;
        }
        self.win32k_tokens.insert(key, pres);
        // States may have been delivered before this event (Windows can deliver events out of order).
        let mut early = self.pending_states.remove(&key).unwrap_or_default();
        early.sort_by_key(|&(_, ts, _)| ts);
        for (state, ts, indep) in early {
            self.token_state(key, state, indep, ts);
        }
    }

    /// Win32k TokenStateChanged_Info. Retired is the moment the frame was on screen.
    fn token_state(&mut self, key: (u64, u64, u64), state: u32, indep: bool, ts: i64) {
        let Some(&pres) = self.win32k_tokens.get(&key) else {
            if self.pending_states.len() > 256 {
                self.pending_states.clear();
            }
            self.pending_states.entry(key).or_default().push((state, ts, indep));
            return;
        };
        match state {
            TOKEN_IN_FRAME if indep => {
                if let Some(p) = self.presents.get_mut(&pres).filter(|p| p.mode == Mode::Composed) {
                    p.mode = Mode::IndependentFlip;
                }
            }
            TOKEN_RETIRED => {
                // Flips DxgKrnl tracks give their own screen time.
                let skip = self.presents.get(&pres).is_none_or(|p| match p.mode {
                    Mode::LegacyFlip | Mode::MpoFlip => true,
                    Mode::IndependentFlip => p.seq.is_some(),
                    _ => false,
                });
                if !skip {
                    self.set_screen(pres, ts);
                }
            }
            TOKEN_DISCARDED => {
                self.win32k_tokens.remove(&key);
            }
            _ => {}
        }
    }

    fn apply_win32k(&mut self, ev: Win32kEvent) {
        match ev {
            Win32kEvent::TokenSurface { tid, key } => self.token_surface(tid, key),
            Win32kEvent::TokenStateChanged { key, state, indep, ts } => self.token_state(key, state, indep, ts),
        }
    }

    fn apply_dwm(&mut self, ev: DwmEvent) {
        match ev {
            DwmEvent::GetPresentHistory => self.dwm_get_present_history(),
            DwmEvent::SchedulePresentStart { tid } => self.dwm_thread = Some(tid),
            DwmEvent::FlipChain { token, hwnd } => self.dwm_flip_chain(token, hwnd),
        }
    }

    /// The GPU finished the packet of the present with this submit sequence.
    fn set_ready(&mut self, seq: u32, ts: i64) {
        let Some(ids) = self.by_seq.get(&seq) else { return };
        let Some(id) = ids
            .iter()
            .filter(|id| self.presents.get(id).is_some_and(|p| p.ready.is_none()))
            .min_by_key(|id| self.presents[id].start)
            .copied()
        else {
            return;
        };
        let Some((pid, start, runtime_present)) = self.presents.get_mut(&id).map(|p| {
            p.ready = Some(ts);
            (p.pid, p.start, p.runtime_present)
        }) else {
            return;
        };
        // PresentMon's Ms Render Present Latency: Present() call to GPU work complete. Kernel
        // presents (Vulkan/OpenGL) have no Present() call time to measure from.
        if runtime_present && ts >= start {
            let p = self.procs.entry(pid).or_default();
            p.present_to_gpu.push_back((ts, (ts - start) as f64 / TICKS_PER_MS));
            trim_pairs(&mut p.present_to_gpu, ts);
        }
    }

    fn screen_by_seq(&mut self, seq: u32, ts: i64) {
        if let Some(id) = self.present_by_seq(seq) {
            self.set_screen(id, ts);
        }
    }

    fn cleanup(&mut self) {
        let cutoff = self.now - KEEP;
        self.presents.retain(|_, p| p.start >= cutoff);
        let presents = &self.presents;
        self.by_thread.retain(|_, id| presents.contains_key(id));
        self.win32k_tokens.retain(|_, id| presents.contains_key(id));
        self.win32k_seen.retain(|id| presents.contains_key(id));
        self.dxgk_tokens.retain(|_, (id, _)| presents.contains_key(id));
        self.legacy_tokens.retain(|_, id| presents.contains_key(id));
        self.present_hwnd.retain(|id, _| presents.contains_key(id));
        self.last_window.retain(|_, id| presents.contains_key(id));
        self.waiting_for_dwm.retain(|id| presents.contains_key(id));
        self.dependents.retain(|id, _| presents.contains_key(id));
        if self.pending_states.len() > 64 {
            self.pending_states.clear();
        }
        self.by_seq.retain(|_, ids| {
            ids.retain(|id| presents.contains_key(id));
            !ids.is_empty()
        });
        self.unsequenced.retain(|_, ids| {
            ids.retain(|id| presents.get(id).is_some_and(|p| p.seq.is_none()));
            !ids.is_empty()
        });
        // A GPU packet whose stop event was lost would count as busy forever. Packets that are
        // really running keep producing start and stop events, so a long silence means it is stuck.
        let now = self.now;
        for p in self.procs.values_mut() {
            if p.gpu_running > 0 && now - p.gpu_last_event > 2 * TICKS_PER_SEC {
                p.gpu_running = 0;
            }
        }
    }

    // ---- GPU packet queues ----

    fn gpu_start(&mut self, pid: Option<u32>, ts: i64) {
        let Some(pid) = pid else { return };
        let p = self.procs.entry(pid).or_default();
        p.gpu_last_event = ts;
        p.gpu_running += 1;
        if p.gpu_running == 1 {
            p.gpu_run_start = ts;
        }
    }

    fn gpu_stop(&mut self, pid: Option<u32>, ts: i64) {
        let Some(pid) = pid else { return };
        let p = self.procs.entry(pid).or_default();
        if p.gpu_running == 0 {
            return;
        }
        p.gpu_last_event = ts;
        p.gpu_running -= 1;
        if p.gpu_running == 0 && ts > p.gpu_run_start {
            p.gpu_busy.push_back((ts, ts - p.gpu_run_start));
            trim_pairs(&mut p.gpu_busy, ts);
        }
    }

    fn enqueue(&mut self, ctx: u64, seq: u32, wait: bool, ts: i64) {
        let Some(c) = self.contexts.get(&ctx) else { return };
        let node = c.node;
        let pid = if wait { None } else { c.pid };
        let q = self.nodes.entry(node).or_default();
        q.push_back(Pkt { ctx, seq, pid, done: false });
        let len = q.len();
        if len == 1 {
            self.gpu_start(pid, ts);
        } else if len > MAX_QUEUED_PACKETS {
            self.retire_front(node, ts);
        }
    }

    fn complete(&mut self, ctx: u64, seq: u32, ts: i64) {
        let Some(c) = self.contexts.get(&ctx) else { return };
        let node = c.node;
        self.set_ready(seq, ts);
        let Some(q) = self.nodes.get_mut(&node) else { return };
        let Some(idx) = q.iter().position(|k| k.ctx == ctx && k.seq == seq) else { return };
        if idx == 0 {
            self.retire_front(node, ts);
        } else {
            q[idx].done = true; // finished out of order; retired without time when it reaches the front
        }
    }

    fn retire_front(&mut self, node: (u64, u32), ts: i64) {
        let Some(q) = self.nodes.get_mut(&node) else { return };
        let Some(front) = q.pop_front() else { return };
        self.gpu_stop(front.pid, ts);
        loop {
            let q = self.nodes.get_mut(&node).unwrap();
            match q.front() {
                Some(k) if k.done => {
                    q.pop_front();
                }
                Some(k) => {
                    let pid = k.pid;
                    self.gpu_start(pid, ts);
                    break;
                }
                None => break,
            }
        }
    }

    fn drop_node(&mut self, node: (u64, u32), ts: i64) {
        while self.nodes.get(&node).is_some_and(|q| !q.is_empty()) {
            self.retire_front(node, ts);
        }
        self.nodes.remove(&node);
    }

    // ---- DxgKrnl ----

    fn apply_dxgk(&mut self, ev: DxgkEvent, pid: u32, tid: u32, ts: i64) -> Option<()> {
        match ev {
            // display path
            DxgkEvent::Flip { mmio } => {
                let pres = match self.present_for_flip(pid, tid, ts) {
                    Some(p) => p,
                    // No runtime present (Vulkan, OpenGL): the flip itself is the present.
                    None if self.procs.get(&pid).is_none_or(|p| ts - p.last_runtime_present > TICKS_PER_SEC) => {
                        let id = self.new_present(pid, tid, ts, false);
                        self.procs.get_mut(&pid).unwrap().runtime = "kernel";
                        id
                    }
                    None => return Some(()),
                };
                if self.dwm_thread == Some(tid) {
                    self.attach_dependents(pres);
                }
                let p = self.presents.get_mut(&pres)?;
                // Both are a hardware flip until something says more, as PresentMon has it: an
                // independent flip event, or a vsync on several planes (MPO).
                p.mode = Mode::LegacyFlip;
                if let Some(mmio) = mmio {
                    p.screen_on_queue_done = mmio == 0;
                }
            }
            DxgkEvent::Blit { redirected, hwnd } => {
                if let Some(pres) = self.thread_present(tid) {
                    let p = self.presents.get_mut(&pres)?;
                    if redirected {
                        p.mode = Mode::ComposedCopy;
                        if let Some(hwnd) = hwnd {
                            self.present_hwnd.insert(pres, hwnd);
                        }
                    } else {
                        // A copy straight to the front buffer: on screen when its packet completes.
                        p.mode = Mode::LegacyFlip;
                        p.screen_on_queue_done = true;
                    }
                }
            }
            DxgkEvent::PresentHistoryStart { model, token, token_data } => {
                if model != MODEL_REDIRECTED_GDI && let Some(pres) = self.thread_present(tid) {
                    self.present_history(pres, token, model, token_data);
                }
            }
            DxgkEvent::PresentHistoryInfo { token } => self.present_history_info(token),
            DxgkEvent::BlitCancel => {
                if let Some(pres) = self.thread_present(tid) {
                    self.last_window.retain(|_, &mut id| id != pres);
                    self.waiting_for_dwm.retain(|&id| id != pres);
                }
            }
            DxgkEvent::QueuePacketStart { packet, seq, ctx, present } => {
                if (packet == PACKET_MMIOFLIP || packet == PACKET_SOFTWARE || present)
                    && let Some(pres) = self.present_for_flip(pid, tid, ts)
                {
                    self.assign_seq(pres, seq);
                }
                self.claim_context(ctx, pid);
                if self.contexts.get(&ctx).is_some_and(|c| c.hwqueue) {
                    self.enqueue(ctx, seq, false, ts);
                }
            }
            DxgkEvent::QueuePacketStartWait { ctx, seq } => {
                self.claim_context(ctx, pid);
                if self.contexts.get(&ctx).is_some_and(|c| c.hwqueue) {
                    self.enqueue(ctx, seq, true, ts);
                }
            }
            DxgkEvent::QueuePacketStop { ctx, seq } => {
                if self.contexts.get(&ctx).is_some_and(|c| c.hwqueue) {
                    self.complete(ctx, seq, ts);
                }
                if let Some(pres) = self.present_by_seq(seq) && self.presents[&pres].screen_on_queue_done {
                    self.set_screen(pres, ts);
                }
            }
            DxgkEvent::MmioFlip { seq, flags } => {
                if cfg!(debug_assertions) {
                    *self.mmio_flags.entry((flags, self.present_by_seq(seq).is_some())).or_default() += 1;
                }
                if let Some(pres) = self.present_by_seq(seq) {
                    let p = self.presents.get_mut(&pres)?;
                    if p.mode == Mode::Composed || p.mode == Mode::Unknown {
                        p.mode = Mode::IndependentFlip;
                    }
                    if flags & FLIP_IMMEDIATE != 0 {
                        self.set_screen(pres, ts);
                    }
                }
            }
            DxgkEvent::IndependentFlip { seq } => {
                // MPO is only known later, at the vsync (see VSYNC_DPC_MPO), so this comes first.
                if let Some(pres) = self.present_by_seq(seq) {
                    let p = self.presents.get_mut(&pres)?;
                    if p.mode != Mode::MpoFlip {
                        p.mode = Mode::IndependentFlip;
                    }
                }
            }
            DxgkEvent::MmioFlipMpo { seq, status } => {
                if cfg!(debug_assertions) {
                    let matched = self.present_by_seq(seq).is_some();
                    *self.mpo_status.entry((status.unwrap_or(u32::MAX), matched)).or_default() += 1;
                }
                // Every flip goes out through this path on current Windows, overlay plane or not, so it
                // says nothing about MPO: that is decided at the vsync, as PresentMon does.
                if cfg!(debug_assertions) && self.last_mpo_seqs.len() < 256 {
                    self.last_mpo_seqs.push(seq);
                }
                // Waiting statuses get their screen time from the vsync DPC. Anything else is on screen
                // now: FlipWaitComplete, and FlipWaitHSync (a tearing flip that lands at the next
                // scanline, microseconds after this event).
                if !matches!(status, Some(FLIP_WAIT_VSYNC | FLIP_WAIT_PASSIVE | FLIP_WAIT_POST)) {
                    self.screen_by_seq(seq, ts);
                }
            }
            DxgkEvent::VsyncDpc { seq } => self.screen_by_seq(seq, ts),
            DxgkEvent::VsyncDpcMpo { raw, count, multi, hsync } => {
                if cfg!(debug_assertions) && hsync {
                    self.last_hsync = format!("count {count}, raw {:02x?}", &raw[..raw.len().min(32)]);
                }
                for chunk in raw.as_chunks::<8>().0.iter().take(count) {
                    let v = u64::from_ne_bytes(*chunk);
                    let seq = (v >> 32) as u32;
                    if seq != 0 {
                        if multi
                            && let Some(p) = self.present_by_seq(seq).and_then(|pres| self.presents.get_mut(&pres))
                            && matches!(p.mode, Mode::IndependentFlip | Mode::Composed)
                        {
                            p.mode = Mode::MpoFlip;
                        }
                        self.screen_by_seq(seq, ts);
                    }
                }
            }

            // GPU path
            DxgkEvent::DeviceStart { adapter, dev } => {
                self.devices.insert(dev, adapter);
            }
            DxgkEvent::DeviceStop { dev } => {
                self.devices.remove(&dev);
            }
            DxgkEvent::ContextStart { ctx, dev, ordinal, rundown } => {
                let adapter = *self.devices.get(&dev)?;
                // Rundown (DCStart) events come from the tracing process, not the context's owner.
                let owner = if rundown { None } else { usable_pid(pid) };
                self.contexts.insert(ctx, Ctx { node: (adapter, ordinal), pid: owner, hwqueue: false });
            }
            DxgkEvent::ContextStop { ctx } => {
                self.contexts.remove(&ctx);
                let children: Vec<u64> = self
                    .contexts
                    .iter()
                    .filter(|(_, c)| c.hwqueue && c.node.0 == ctx)
                    .map(|(&k, _)| k)
                    .collect();
                for k in children {
                    let c = self.contexts.remove(&k).unwrap();
                    self.drop_node(c.node, ts);
                }
            }
            DxgkEvent::HwQueueStart { parent, queue } => {
                let owner = self.contexts.get(&parent).and_then(|c| c.pid);
                // Each hardware queue gets its own node so its sequence ids stay in order.
                // The node key's first half is the parent context, so stopping the parent can find it.
                self.contexts.insert(queue, Ctx { node: (parent, queue as u32 ^ (queue >> 32) as u32), pid: owner, hwqueue: true });
            }
            DxgkEvent::HwQueueStop { queue } => {
                if let Some(c) = self.contexts.remove(&queue) {
                    self.drop_node(c.node, ts);
                }
            }
            DxgkEvent::DmaPacketStart { ctx, seq } => {
                if seq != 0 && self.contexts.get(&ctx).is_some_and(|c| !c.hwqueue) {
                    self.enqueue(ctx, seq, false, ts);
                }
            }
            DxgkEvent::DmaPacketInfo { ctx, seq, interrupt } => {
                if interrupt.is_some_and(|t| t != DMA_COMPLETED) {
                    return Some(());
                }
                self.complete(ctx, seq, ts);
            }
        }
        Some(())
    }

    /// Contexts learned from the rundown have no owner; the first packet a process queues on them names it.
    fn claim_context(&mut self, ctx: u64, pid: u32) {
        if let (Some(c), Some(pid)) = (self.contexts.get_mut(&ctx), usable_pid(pid)) && c.pid.is_none() {
            c.pid = Some(pid);
        }
    }

    // ---- Reflex ----

    fn pcl(&mut self, pid: u32, marker: u32, frame: u64, ts: i64) {
        self.pcl_events += 1;
        let p = self.procs.entry(pid).or_default();
        if cfg!(debug_assertions) {
            *p.markers.entry(marker).or_default() += 1;
        }
        if marker > INPUT_SAMPLE {
            return;
        }
        if marker == INPUT_SAMPLE {
            p.frames.entry(frame).or_default().t[INPUT_SAMPLE as usize] = Some(ts);
            return;
        }
        if marker == SIMULATION_START {
            p.sim_starts.push_back(ts);
            trim(&mut p.sim_starts, ts);
        }
        if cfg!(debug_assertions) {
            p.last_frame[marker as usize] = frame;
        }
        let f = p.frames.entry(frame).or_default();
        f.t[marker as usize] = Some(ts);
        let sim_start = f.t[SIMULATION_START as usize];
        // Each span (simulation, render submit, present) is measured on its own when its end marker
        // arrives. The markers come from different game threads, so ETW can deliver them out of order;
        // waiting for a whole frame and then judging it complete loses spans.
        let span = match marker {
            SIMULATION_END => Some((SIMULATION_START, 0)),
            RENDERSUBMIT_END => Some((RENDERSUBMIT_START, 1)),
            PRESENT_END => Some((PRESENT_START, 2)),
            _ => None,
        };
        if let Some((start_marker, slot)) = span && let Some(start) = f.t[start_marker as usize].filter(|&s| ts >= s) {
            let q = &mut p.spans[slot];
            q.push_back((ts, (ts - start) as f64 / TICKS_PER_MS));
            trim_pairs(q, ts);
        }
        if marker == PRESENT_START && let Some(input) = f.t[INPUT_SAMPLE as usize].filter(|&i| ts >= i) {
            p.input_age.push_back((ts, (ts - input) as f64 / TICKS_PER_MS));
            trim_pairs(&mut p.input_age, ts);
        }
        if marker == PRESENT_START && let Some(start) = sim_start {
            p.latency.push_back((ts, (ts - start) as f64 / TICKS_PER_MS));
            trim_pairs(&mut p.latency, ts);
        }
        while p.frames.len() > 256 {
            p.frames.pop_first();
        }
    }
}

/// The gaps between consecutive (sorted) times, each as (the later time, ms).
fn timed_gaps(times: &[i64]) -> Vec<(i64, f64)> {
    times.windows(2).map(|w| (w[1], (w[1] - w[0]) as f64 / TICKS_PER_MS)).collect()
}

fn avg(v: &[f64]) -> f64 {
    if v.is_empty() { 0.0 } else { v.iter().sum::<f64>() / v.len() as f64 }
}

/// Frame rates that games cap at: refresh rates, and the usual limiter settings.
const COMMON_CAPS: &[f64] = &[
    30.0, 40.0, 45.0, 48.0, 50.0, 60.0, 72.0, 75.0, 90.0, 100.0, 120.0, 144.0, 160.0, 165.0, 170.0, 175.0,
    180.0, 200.0, 240.0, 280.0, 300.0, 360.0, 480.0, 500.0, 540.0,
];

/// Whether a frame rate is within 1.5% of a common cap (a CPU- or GPU-bound game rarely sits there).
fn on_common_cap(fps: f64) -> bool {
    common_cap(fps).is_some()
}

/// The common cap `fps` sits on (within 1.5%), if any.
fn common_cap(fps: f64) -> Option<f64> {
    COMMON_CAPS.iter().copied().find(|&cap| (fps - cap).abs() <= cap * 0.015)
}

fn stddev(v: &[f64]) -> f64 {
    if v.len() < 2 {
        return 0.0;
    }
    let mean = avg(v);
    (v.iter().map(|x| (x - mean).powi(2)).sum::<f64>() / v.len() as f64).sqrt()
}

fn p99(mut v: Vec<f64>) -> f64 {
    v.sort_by(|a, b| a.total_cmp(b));
    v.get(((v.len() as f64) * 0.99) as usize).or(v.last()).copied().unwrap_or(0.0)
}

/// Windows' figures for a running tracing session (buffers, events written and lost), or the error code.
fn query_session(session: &str) -> Result<EVENT_TRACE_PROPERTIES, u32> {
    let props_size = std::mem::size_of::<EVENT_TRACE_PROPERTIES>();
    // Windows writes the session's and its log file's name behind the properties.
    const NAME_BYTES: usize = 1024 * 2;
    let total = props_size + 2 * NAME_BYTES;
    let mut buf = vec![0u64; total.div_ceil(8)];
    let props = buf.as_mut_ptr() as *mut EVENT_TRACE_PROPERTIES;
    unsafe {
        (*props).Wnode.BufferSize = total as u32;
        (*props).LoggerNameOffset = props_size as u32;
        (*props).LogFileNameOffset = (props_size + NAME_BYTES) as u32;
        let err = ControlTraceW(CONTROLTRACE_HANDLE { Value: 0 }, &HSTRING::from(session), props, EVENT_TRACE_CONTROL_QUERY);
        if err.0 == 0 { Ok(*props) } else { Err(err.0) }
    }
}

/// The handle of a running tracing session, for changing what it collects.
fn session_handle(session: &str) -> Result<CONTROLTRACE_HANDLE, String> {
    let props = query_session(session).map_err(|e| format!("query session: error {e}"))?;
    Ok(CONTROLTRACE_HANDLE { Value: unsafe { props.Wnode.Anonymous1.HistoricalContext } })
}

/// Turns the call stack walk on the DXGI present events on or off in the running session, keeping the
/// same event id filter, level and keywords as at the start. For measuring what the walks cost the game.
pub fn set_present_stacks(session: &str, on: bool) -> Result<(), String> {
    use windows::Win32::System::Diagnostics::Etw::{
        ENABLE_TRACE_PARAMETERS, ENABLE_TRACE_PARAMETERS_VERSION_2, EVENT_CONTROL_CODE_ENABLE_PROVIDER,
        EVENT_ENABLE_PROPERTY_STACK_TRACE, EVENT_FILTER_DESCRIPTOR, EVENT_FILTER_TYPE_EVENT_ID,
    };
    let handle = session_handle(session)?;
    // EVENT_FILTER_EVENT_ID: FilterIn, reserved, count, then the ids.
    let ids = [DXGI_PRESENT_START, DXGI_PRESENT_STOP, DXGI_PRESENT_MPO_START, DXGI_PRESENT_MPO_STOP];
    let mut filter = vec![1u8, 0];
    filter.extend((ids.len() as u16).to_le_bytes());
    for id in ids {
        filter.extend(id.to_le_bytes());
    }
    let mut desc = EVENT_FILTER_DESCRIPTOR { Ptr: filter.as_ptr() as u64, Size: filter.len() as u32, Type: EVENT_FILTER_TYPE_EVENT_ID };
    let params = ENABLE_TRACE_PARAMETERS {
        Version: ENABLE_TRACE_PARAMETERS_VERSION_2,
        EnableProperty: if on { EVENT_ENABLE_PROPERTY_STACK_TRACE } else { 0 },
        EnableFilterDesc: &mut desc,
        FilterDescCount: 1,
        ..Default::default()
    };
    let guid = GUID::from_u128(0xca11c036_0102_4a2d_a6ad_f03cfed5d3c9);
    let err = unsafe { EnableTraceEx2(handle, &guid, EVENT_CONTROL_CODE_ENABLE_PROVIDER.0, 5, 0, 0, 0, Some(&params)) };
    if err.0 == 0 { Ok(()) } else { Err(format!("enable provider: error {}", err.0)) }
}

/// Asks DxgKrnl to report the devices, contexts and hardware queues that already exist
/// (EVENT_CONTROL_CODE_CAPTURE_STATE), as PresentMon does. The session's event id filter still applies.
fn request_dxgk_rundown(session: &str) -> Result<(), String> {
    use windows::Win32::System::Diagnostics::Etw::EVENT_CONTROL_CODE_CAPTURE_STATE;
    let handle = session_handle(session)?;
    let guid = GUID::from_u128(0x802ec45a_1e99_4b83_9920_87c98277ba9d);
    let err = unsafe { EnableTraceEx2(handle, &guid, EVENT_CONTROL_CODE_CAPTURE_STATE.0, 0, DXGK_RUNDOWN_KEYWORDS, 0, 0, None) };
    if err.0 == 0 { Ok(()) } else { Err(format!("capture state: error {}", err.0)) }
}

// ---- Public API ----

/// CPU busy per real frame, from Reflex markers.
#[derive(Clone, Debug)]
pub struct CpuStats {
    pub ms: f64,
    /// "game thread", "render thread", "present" (the slowest parallel span) or "serial" (spans summed).
    pub limiter: String,
    pub sim: f64,
    pub submit: f64,
    pub present: f64,
    pub overlapped: u32,
    pub pairs: u32,
}

/// Per-frame stage times, each (time, ms), oldest first.
#[derive(Clone, Debug, Default)]
pub struct FramePts {
    pub sim: Vec<(i64, f64)>,
    pub submit: Vec<(i64, f64)>,
    pub scanout: Vec<(i64, f64)>,
    pub cpu: Vec<(i64, f64)>,
    pub gpu: Vec<(i64, f64)>,
}

/// One process's frame statistics over the last second.
#[derive(Clone, Debug)]
pub struct Stats {
    pub presented_fps: usize,
    pub present_avg_ms: f64,
    pub present_p99_ms: f64,
    /// Real (rendered) frames from Reflex markers; None if this process sends none.
    pub real_fps: Option<usize>,
    /// Whether any process has sent Reflex markers since the start.
    pub reflex_seen: bool,
    pub displayed_fps: usize,
    pub display_avg_ms: f64,
    pub display_p99_ms: f64,
    /// Present modes in the last second, most frequent first.
    pub modes: Vec<(String, usize)>,
    pub gpu_busy_pct: f64,
    /// GPU busy ms per real frame (or per presented frame without Reflex).
    pub gpu_ms: f64,
    pub cpu: Option<CpuStats>,
    /// Simulation start -> present start (pipeline latency), ms.
    pub latency_ms: Option<f64>,
    /// Present call -> GPU work complete (PresentMon's Ms Render Present Latency), ms; None for
    /// kernel-synthesized presents or ones with no GPU completion event.
    pub render_present_ms: Option<f64>,
    /// Present start -> on screen (GPU render, queued frames, waiting for scanout), ms; None if no
    /// frame was displayed.
    pub to_screen_ms: Option<f64>,
    /// Input sample to the end of the frame, ms (games that send Reflex input markers).
    pub input_age_ms: Option<f64>,
    /// Mean absolute animation error over the last second, ms; None without screen times.
    pub anim_error_ms: Option<f64>,
    /// Presented frames of the last second that never reached the screen (only counted while frames
    /// are being displayed).
    pub dropped: usize,
    /// SyncInterval of the game's latest present, and whether it allowed tearing.
    pub sync_interval: Option<u32>,
    pub allow_tearing: bool,
    /// Displayed frames over the last 3 s, oldest first (presented frames if none were displayed), as
    /// (when the frame ended, ms since the one before). For the frame-time graph. Times are the events'
    /// own (100 ns units since 1601, UTC: the system clock), so a frame has the same one every tick.
    pub frame_times: Vec<(i64, f64)>,
    /// Presents over the last second, the same way (what Special K's frame pacing measures).
    pub present_gaps: Vec<(i64, f64)>,
    /// One point per frame over the last second: (time, ms) of simulation, render submit, scanout,
    /// CPU busy and GPU busy, for the latency graph.
    pub frame_pts: FramePts,
    /// How frames reach Windows: "DXGI", "D3D9" or "kernel" (DxgKrnl flips only: Vulkan or OpenGL).
    pub runtime: String,
    /// Threads that called present in the last second, most calls first.
    pub present_threads: Vec<u32>,
    /// User-mode call stacks of recent presents (innermost first), up to 16.
    pub present_stacks: Vec<Vec<u64>>,
    /// The images the process has loaded, as (lower-case file name, base, size), from the kernel's
    /// image load events; empty when that trace isn't running.
    pub images: Arc<Vec<(String, u64, u64)>>,
}

impl Stats {
    /// "frame cap" when a limiter or vsync sets the pace: neither CPU nor GPU is busy for 75% of a
    /// frame, or the GPU is not and the frame rate sits on a common cap. (Engines like Unity wait for
    /// their cap before calling present, so the CPU busy time then fills the whole frame.) Else "GPU
    /// bound" if GPU ms > CPU ms x 1.15, "CPU bound" for the reverse, else "balanced".
    pub fn verdict(&self) -> Option<&'static str> {
        let cpu = self.cpu.as_ref()?.ms;
        if self.gpu_ms <= 0.0 {
            return None;
        }
        let frame_ms = match self.real_fps {
            Some(real) if real > 0 => 1000.0 / real as f64,
            _ => self.present_avg_ms,
        };
        let gpu_idle = frame_ms > 0.0 && self.gpu_ms < frame_ms * 0.75;
        // With vsync on (a sync interval of 1 or more) an idle GPU is the display's pacing: say so.
        let vsync = self.sync_interval.is_some_and(|i| i > 0) && !self.allow_tearing;
        // With frame generation the rate a limiter holds is the presented one (an external limiter such as
        // RTSS caps what is presented), while the real frames land on round numbers by chance (72 of 144).
        let framegen = self.frame_gen_ratio().is_some_and(|r| r > 1.05);
        let pace_ms = if framegen && self.present_avg_ms > 0.0 { self.present_avg_ms } else { frame_ms };
        Some(if gpu_idle && vsync {
            "vsync"
        } else if gpu_idle && (cpu < frame_ms * 0.75 || (on_common_cap(1000.0 / pace_ms) && self.pinned())) {
            "frame cap"
        } else if self.gpu_ms > cpu * 1.15 {
            "GPU bound"
        } else if cpu > self.gpu_ms * 1.15 {
            "CPU bound"
        } else {
            "balanced"
        })
    }

    /// Whether the last second's present gaps look held by a limiter: steady, and almost none shorter than
    /// the typical one (a ceiling). A rate that merely lands near a round number says nothing: a game
    /// that keeps going above it, or varies freely around it, has no cap there.
    fn pinned(&self) -> bool {
        let mut gaps: Vec<f64> = self.present_gaps.iter().map(|g| g.1).filter(|g| *g > 0.0).collect();
        if gaps.len() < 20 {
            return false;
        }
        let mean = avg(&gaps);
        gaps.sort_by(f64::total_cmp);
        let fast_end = gaps[gaps.len() / 50];
        stddev(&gaps) <= mean * 0.06 && fast_end >= mean * 0.9
    }

    /// Special K's rule alone: "GPU bound" if GPU ms > CPU ms x 1.15, "CPU bound" for the reverse,
    /// else "balanced" (no frame cap check).
    pub fn bound(&self) -> Option<&'static str> {
        let cpu = self.cpu.as_ref()?.ms;
        if self.gpu_ms <= 0.0 {
            return None;
        }
        Some(if self.gpu_ms > cpu * 1.15 {
            "GPU bound"
        } else if cpu > self.gpu_ms * 1.15 {
            "CPU bound"
        } else {
            "balanced"
        })
    }

    /// The frame rate the game is held to, when the verdict is "frame cap" and the rate sits on a
    /// common cap (a refresh rate or a usual limiter setting).
    pub fn cap_fps(&self) -> Option<f64> {
        // Vsync is told by the sync interval; a limiter must also look held (see `pinned`).
        match self.verdict() {
            Some("vsync") => {}
            Some("frame cap") if self.pinned() => {}
            _ => return None,
        }
        let framegen = self.frame_gen_ratio().is_some_and(|r| r > 1.05);
        let fps = match self.real_fps.filter(|_| !framegen) {
            Some(real) if real > 0 => real as f64,
            _ if self.present_avg_ms > 0.0 => 1000.0 / self.present_avg_ms,
            _ => return None,
        };
        common_cap(fps)
    }

    pub fn frame_gen_ratio(&self) -> Option<f64> {
        self.real_fps.filter(|&r| r > 0).map(|r| self.presented_fps as f64 / r as f64)
    }
}

/// Locks the state; a panic in another thread does not stop the statistics.
fn lock(state: &Mutex<State>) -> MutexGuard<'_, State> {
    state.lock().unwrap_or_else(|e| e.into_inner())
}

/// Handles present calls: the `starts` and `stops` event ids of one graphics runtime.
fn on_present(state: Arc<Mutex<State>>, starts: &'static [u16], stops: &'static [u16], runtime: &'static str) -> impl FnMut(&EventRecord, &SchemaLocator) + Send + Sync + 'static {
    move |rec: &EventRecord, schemas: &SchemaLocator| {
        let id = rec.event_id();
        let (start, stop) = (starts.contains(&id), stops.contains(&id));
        if !start && !stop {
            return;
        }
        let ts = rec.raw_timestamp();
        // Read the event's own fields before taking the lock: the schema lookup is slow, and
        // every other event waits behind the lock.
        let sync = if start && runtime == "DXGI" {
            schemas.event_schema(rec).ok().and_then(|schema| {
                let parser = Parser::create(rec, &schema);
                let interval = get!(parser, u32, "SyncInterval")?;
                let tearing = get!(parser, u32, "Flags").is_some_and(|f| f & DXGI_PRESENT_ALLOW_TEARING != 0);
                Some((interval, tearing))
            })
        } else {
            None
        };
        let stack = if start { present_stack(rec) } else { None };
        let mut s = lock(&state);
        s.arrived(ts);
        let pid = rec.process_id();
        if stop {
            let p = s.procs.entry(pid).or_default();
            p.last_present_stop = Some(ts);
            p.stops.push_back(ts);
            trim(&mut p.stops, ts);
            return;
        }
        s.new_present(pid, rec.thread_id(), ts, true);
        s.runtime_present(pid, ts, runtime);
        if let Some(sync) = sync {
            s.procs.entry(pid).or_default().sync = Some(sync);
        }
        let p = s.procs.entry(pid).or_default();
        p.present_tids.push_back((ts, rec.thread_id()));
        trim_pairs(&mut p.present_tids, ts);
        if let Some(stack) = stack {
            p.present_stacks.push_back((ts, stack));
            trim_pairs(&mut p.present_stacks, ts);
            while p.present_stacks.len() > 32 {
                p.present_stacks.pop_front();
            }
        }
    }
}

/// Handles Reflex markers.
fn on_pcl(state: Arc<Mutex<State>>) -> impl FnMut(&EventRecord, &SchemaLocator) + Send + Sync + 'static {
    move |rec: &EventRecord, schemas: &SchemaLocator| {
        let Ok(schema) = schemas.event_schema(rec) else { return };
        let parser = Parser::create(rec, &schema);
        let (Ok(marker), Ok(frame)) = (parser.try_parse::<u32>("Marker"), parser.try_parse::<u64>("FrameID"))
        else {
            return;
        };
        let ts = rec.raw_timestamp();
        let mut s = lock(&state);
        s.arrived(ts);
        s.pcl(rec.process_id(), marker, frame, ts);
    }
}

/// Handles the graphics kernel's events: flips, blits, queue packets and vertical blanks.
fn on_dxgk(state: Arc<Mutex<State>>) -> impl FnMut(&EventRecord, &SchemaLocator) + Send + Sync + 'static {
    let mut hot = HotCache::new();
    move |rec: &EventRecord, schemas: &SchemaLocator| {
        let id = rec.event_id();
        let slow = || match schemas.event_schema(rec) {
            Ok(schema) => read_dxgk(id, &Parser::create(rec, &schema)),
            Err(_) => None,
        };
        let ev = if id == FLIP_MPO {
            Some(DxgkEvent::Flip { mmio: None })
        } else if id == BLIT_CANCEL {
            Some(DxgkEvent::BlitCancel)
        } else if HOT_DXGK.contains(&id) {
            hot.read(rec, id, slow)
        } else {
            slow()
        };
        let (ts, pid, tid) = (rec.raw_timestamp(), rec.process_id(), rec.thread_id());
        let mut s = lock(&state);
        s.arrived(ts);
        if cfg!(debug_assertions) {
            *s.dxgk_counts.entry(id).or_default() += 1;
        }
        let ok = ev.is_some_and(|ev| s.apply_dxgk(ev, pid, tid, ts).is_some());
        if cfg!(debug_assertions) && !ok {
            *s.dxgk_parse_errors.entry(id).or_default() += 1;
        }
    }
}

/// Handles composition token events (see `Mode::Composed`).
fn on_win32k(state: Arc<Mutex<State>>) -> impl FnMut(&EventRecord, &SchemaLocator) + Send + Sync + 'static {
    move |rec: &EventRecord, schemas: &SchemaLocator| {
        let ev = schemas.event_schema(rec).ok().and_then(|schema| read_win32k(rec, &Parser::create(rec, &schema)));
        let mut s = lock(&state);
        s.arrived(rec.raw_timestamp());
        if let Some(ev) = ev {
            s.apply_win32k(ev);
        }
    }
}

/// Handles the desktop compositor's events.
fn on_dwm(state: Arc<Mutex<State>>) -> impl FnMut(&EventRecord, &SchemaLocator) + Send + Sync + 'static {
    move |rec: &EventRecord, schemas: &SchemaLocator| {
        let id = rec.event_id();
        let ev = if id == DWM_GET_PRESENT_HISTORY || id == DWM_SCHEDULE_PRESENT_START {
            Some(if id == DWM_GET_PRESENT_HISTORY {
                DwmEvent::GetPresentHistory
            } else {
                DwmEvent::SchedulePresentStart { tid: rec.thread_id() }
            })
        } else {
            match schemas.event_schema(rec) {
                Ok(schema) => read_dwm(rec, &Parser::create(rec, &schema)),
                Err(_) => None,
            }
        };
        let mut s = lock(&state);
        s.arrived(rec.raw_timestamp());
        if let Some(ev) = ev {
            s.apply_dwm(ev);
        }
    }
}

/// A running ETW session. Dropping it stops the session.
pub struct Collector {
    state: Arc<Mutex<State>>,
    session: String,
    _trace: UserTrace,
    /// The kernel trace of image loads, when it could start (another tool may hold it).
    _images: Option<KernelTrace>,
    /// Events Windows has thrown away (session buffers full), and when that count last grew.
    lost: Mutex<(u64, Option<std::time::Instant>)>,
    /// When the loss count was last asked for, and when the state was last cleaned up: both are
    /// slow enough (a system call, ten maps) to do about once a second, not on every 33 ms tick.
    checked: Mutex<(Option<std::time::Instant>, Option<std::time::Instant>)>,
}

impl Collector {
    /// Starts the real-time session (needs admin rights or the Performance Log Users group). A rundown failure only means
    /// GPU contexts that existed before the start are not counted; it is returned as a warning.
    /// `session` names the ETW session; a leftover session with that name is stopped first.
    pub fn start(session: &str) -> Result<(Collector, Option<String>), String> {
        // A session left over from a run that was killed would block the new one.
        startup_log("collector", "stopping any leftover session");
        let _ = stop_trace_by_name(session);
        startup_log("collector", "starting the tracing session");
        let state = Arc::new(Mutex::new(State::default()));

        let (trace, handle) = UserTrace::new()
            .named(session.to_string())
            // Room for bursts: with Windows' default of a few small buffers, a short stall of the thread
            // that reads events (the overlay drawing, say) made Windows drop flip events, and frames
            // then looked undisplayed ("dropped"). 64 KB buffers still fill within tens of ms, so
            // events keep arriving promptly; up to 512 of them (32 MB) ride out a stall.
            .set_trace_properties(ferrisetw::trace::TraceProperties {
                buffer_size: 64,
                min_buffer: 64,
                max_buffer: 512,
                ..Default::default()
            })
            .enable(
                Provider::by_guid(DXGI)
                    // Call stacks show which frame generation library presents (see `present_stack`).
                    .trace_flags(TraceFlags::EVENT_ENABLE_PROPERTY_STACK_TRACE)
                    // Only the present events are wanted (and so only they get a stack walk, inside
                    // every game and browser on the system).
                    .add_filter(EventFilter::ByEventIds(vec![DXGI_PRESENT_START, DXGI_PRESENT_STOP, DXGI_PRESENT_MPO_START, DXGI_PRESENT_MPO_STOP]))
                    .add_callback(on_present(state.clone(), &[DXGI_PRESENT_START, DXGI_PRESENT_MPO_START], &[DXGI_PRESENT_STOP, DXGI_PRESENT_MPO_STOP], "DXGI"))
                    .build(),
            )
            .enable(Provider::by_guid(D3D9).add_filter(EventFilter::ByEventIds(vec![D3D9_PRESENT_START, D3D9_PRESENT_STOP])).add_callback(on_present(state.clone(), &[D3D9_PRESENT_START], &[D3D9_PRESENT_STOP], "D3D9")).build())
            .enable(Provider::by_guid(PCL).add_callback(on_pcl(state.clone())).build())
            .enable(
                Provider::by_guid(DXGK)
                    .any(DXGK_KEYWORDS)
                    .level(4)
                    .add_filter(EventFilter::ByEventIds(DXGK_EVENTS.to_vec()))
                    .add_callback(on_dxgk(state.clone()))
                    .build(),
            )
            .enable(
                Provider::by_guid(WIN32K)
                    .any(WIN32K_KEYWORDS)
                    .level(4)
                    .add_filter(EventFilter::ByEventIds(WIN32K_EVENTS.to_vec()))
                    .add_callback(on_win32k(state.clone()))
                    .build(),
            )
            .enable(
                Provider::by_guid(DWM)
                    .any(DWM_KEYWORDS)
                    .level(5)
                    .add_filter(EventFilter::ByEventIds(DWM_EVENTS.to_vec()))
                    .add_callback(on_dwm(state.clone()))
                    .build(),
            )
            .start()
            .map_err(|e| format!("could not start event tracing: {e:?} (needs admin rights or the Performance Log Users group)"))?;
        // Process events on our own thread; it runs until the collector is dropped.
        std::thread::spawn(move || {
            crate::thread_cpu::name_current("etw consumer");
            let _ = UserTrace::process_from_handle(handle);
        });

        // GPU contexts created before this session started are only reported if we ask for a rundown.
        startup_log("collector", "tracing session started, providers enabled");
        let warning = request_dxgk_rundown(session)
            .err()
            .map(|e| format!("GPU context rundown failed ({e}); GPU busy only counts contexts created from now on"));
        startup_log("collector", "GPU context rundown requested");
        // Which images each process loads, from the kernel: names frame generation (and the
        // graphics API) for games whose anti-cheat won't let their modules be listed. Images
        // loaded before the start come in its rundown. Optional: another tool may hold the trace.
        let images = start_image_trace(session, state.clone());
        startup_log("collector", if images.is_some() { "image load trace started" } else { "image load trace unavailable" });
        Ok((Collector { state, session: session.to_string(), _trace: trace, _images: images, lost: Mutex::new((0, None)), checked: Mutex::new((None, None)) }, warning))
    }

    /// Statistics for one process over the last second, or None if it has sent no frame events.
    /// `detail` adds the present threads and stacks, which are only needed for API and frame
    /// generation detection (about once a second, not every tick).
    pub fn stats(&self, pid: u32, detail: bool) -> Option<Stats> {
        let (ask_lost, clean) = {
            let mut c = self.checked.lock().unwrap_or_else(|e| e.into_inner());
            let due = |t: &mut Option<std::time::Instant>| {
                let due = t.is_none_or(|t| t.elapsed() >= std::time::Duration::from_secs(1));
                if due {
                    *t = Some(std::time::Instant::now());
                }
                due
            };
            (due(&mut c.0), due(&mut c.1))
        };
        let lost_recently = self.lost_recently(ask_lost);
        let mut s = lock(&self.state);
        if clean {
            s.cleanup();
        }
        let mut st = s.stats(pid, detail)?;
        // While Windows is throwing events away, flip events go missing and frames look undisplayed:
        // no dropped-frame count then, rather than a wrong one.
        if lost_recently {
            st.dropped = 0;
        }
        Some(st)
    }

    /// Whether the session lost events in the last 2 s (logged when it happens).
    fn lost_recently(&self, ask: bool) -> bool {
        let mut lost = self.lost.lock().unwrap_or_else(|e| e.into_inner());
        let now_lost = if ask { query_session(&self.session).ok().map(|p| p.EventsLost as u64 + p.RealTimeBuffersLost as u64) } else { None };
        if let Some(now_lost) = now_lost.filter(|&n| n > lost.0) {
            startup_log("collector", &format!("events lost: {} (Windows' session buffers were full)", now_lost - lost.0));
            *lost = (now_lost, Some(std::time::Instant::now()));
        }
        lost.1.is_some_and(|t| t.elapsed() < std::time::Duration::from_secs(2))
    }

    /// Diagnostic lines (event counts, flip statuses, Reflex markers). Resets the per-interval counters.
    pub fn debug_text(&self, pid: u32) -> String {
        let mut s = lock(&self.state);
        s.debug_text(pid)
    }
}

impl State {
    fn stats(&self, pid: u32, detail: bool) -> Option<Stats> {
        let p = self.procs.get(&pid)?;
        let now = self.now;
        let from = now - WINDOW;

        let mut recent: Vec<i64> = p.presents.iter().copied().filter(|&t| t >= from).collect();
        // Events can arrive slightly out of order (they are buffered per processor): the gaps between
        // presents are only right with the times in order.
        recent.sort_unstable();
        let present_gaps = timed_gaps(&recent);
        let gaps: Vec<f64> = present_gaps.iter().map(|g| g.1).collect();
        let real = p.sim_starts.iter().filter(|&&t| t >= from).count();

        let mut shown: Vec<i64> = p.displayed.iter().copied().filter(|&t| t >= from).collect();
        shown.sort_unstable();
        let dgaps: Vec<f64> = shown.windows(2).map(|w| (w[1] - w[0]) as f64 / TICKS_PER_MS).collect();
        // Frame times for the graph: displayed frames over `GRAPH_WINDOW`, or presents if none were displayed.
        let graph_from = now - GRAPH_WINDOW;
        let mut graph_src: Vec<i64> = p.displayed.iter().copied().filter(|&t| t >= graph_from).collect();
        if graph_src.len() < 2 {
            graph_src = p.presents.iter().copied().filter(|&t| t >= graph_from).collect();
        }
        graph_src.sort_unstable();
        let frame_times = timed_gaps(&graph_src);
        let mut modes: BTreeMap<Mode, usize> = BTreeMap::new();
        let mut newest_shown: Option<i64> = None;
        let mut undisplayed: Vec<i64> = Vec::new();
        for pr in self.presents.values().filter(|pr| pr.pid == pid) {
            if pr.start >= from {
                *modes.entry(pr.mode).or_default() += 1;
            }
            if pr.screen.is_some() {
                newest_shown = newest_shown.max(Some(pr.start));
            } else if pr.start >= from {
                undisplayed.push(pr.start);
            }
        }
        let mut modes: Vec<(String, usize)> = modes.into_iter().map(|(m, n)| (m.name().to_string(), n)).collect();
        modes.sort_by_key(|m| std::cmp::Reverse(m.1));

        let mut busy: i64 = p.gpu_busy.iter().filter(|&&(end, _)| end > from).map(|&(end, d)| d.min(end - from)).sum();
        if p.gpu_running > 0 {
            busy += now - p.gpu_run_start.max(from);
        }
        let busy_ms = busy as f64 / TICKS_PER_MS;
        let frames = if real > 0 { real } else { recent.len() };
        let gpu_ms = if frames > 0 { busy_ms / frames as f64 } else { 0.0 };

        let span_avg: Vec<Option<f64>> = p
            .spans
            .iter()
            .map(|q| {
                let v: Vec<f64> = q.iter().filter(|&&(t, _)| t >= from).map(|&(_, ms)| ms).collect();
                (!v.is_empty()).then(|| avg(&v))
            })
            .collect();
        let cpu = span_avg[0].map(|sim| {
            let part = |i: usize| span_avg[i].unwrap_or(0.0);
            // Engines like Unreal simulate frame N+1 on the game thread while the render thread
            // submits frame N. Then the spans run in parallel and the slower thread sets the pace;
            // adding them would count the same wall time twice. Pipelined = the next frame's
            // simulation starts before this frame's render submit ends.
            let frames: Vec<&PclFrame> = p.frames.values().collect();
            let (mut pairs, mut overlapped) = (0u32, 0u32);
            for w in frames.windows(2) {
                if let (Some(submit_end), Some(next_sim)) =
                    (w[0].t[RENDERSUBMIT_END as usize], w[1].t[SIMULATION_START as usize])
                {
                    pairs += 1;
                    overlapped += (next_sim < submit_end) as u32;
                }
            }
            // In a pipelined engine (Unreal: game thread, render thread, RHI thread) the simulation, render
            // submit and present spans run on different threads at the same time, so the slowest one sets
            // the pace. Verified: at 138 real fps (7.2 ms) the spans were sim 5.4, submit 7.2, present 2.9.
            let (ms, limiter) = if pairs > 0 && overlapped * 2 > pairs {
                let (submit, present) = (part(1), part(2));
                if sim >= submit && sim >= present {
                    (sim, "game thread")
                } else if submit >= present {
                    (submit, "render thread")
                } else {
                    (present, "present")
                }
            } else {
                (sim + part(1) + part(2), "serial")
            };
            CpuStats { ms, limiter: limiter.to_string(), sim, submit: part(1), present: part(2), overlapped, pairs }
        });
        // Without Reflex: PresentMon's CPU busy (previous present returned -> this present called).
        // It also counts time an in-game frame limiter sleeps on the CPU.
        let busy: Vec<f64> = p.cpu_busy.iter().filter(|&&(t, _)| t >= from).map(|&(_, ms)| ms).collect();
        let cpu = cpu.or_else(|| {
            (!busy.is_empty()).then(|| CpuStats {
                ms: avg(&busy),
                limiter: String::from("present timing"),
                sim: 0.0,
                submit: 0.0,
                present: 0.0,
                overlapped: 0,
                pairs: 0,
            })
        });
        let mut lat: Vec<f64> = p.latency.iter().filter(|&&(t, _)| t >= from).map(|&(_, ms)| ms).collect();
        if lat.is_empty() {
            // Frame start -> present start, where the frame starts when the previous present returned.
            lat = busy;
        }
        let to_screen: Vec<f64> = p.to_screen.iter().filter(|&&(t, _)| t >= from).map(|&(_, ms)| ms).collect();
        let present_to_gpu: Vec<f64> = p.present_to_gpu.iter().filter(|&&(t, _)| t >= from).map(|&(_, ms)| ms).collect();
        let pts = |q: &VecDeque<(i64, f64)>| -> Vec<(i64, f64)> {
            let mut v: Vec<(i64, f64)> = q.iter().copied().filter(|&(t, _)| t >= from).collect();
            v.sort_by_key(|x| x.0);
            v
        };
        let frame_pts = FramePts {
            sim: pts(&p.spans[0]),
            submit: pts(&p.spans[1]),
            scanout: pts(&p.to_screen),
            cpu: match cpu.as_ref().map(|c| c.limiter.as_str()) {
                Some("game thread") => pts(&p.spans[0]),
                Some("render thread") => pts(&p.spans[1]),
                Some("present") => pts(&p.spans[2]),
                Some("serial") => {
                    // The three spans of a frame added up, matched newest first.
                    let (a, b, c) = (pts(&p.spans[0]), pts(&p.spans[1]), pts(&p.spans[2]));
                    let n = a.len().min(b.len()).min(c.len());
                    (0..n).rev().map(|k| (a[a.len() - 1 - k].0, a[a.len() - 1 - k].1 + b[b.len() - 1 - k].1 + c[c.len() - 1 - k].1)).collect()
                }
                _ => pts(&p.cpu_busy),
            },
            // GPU busy per frame: the busy runs that end between one present and the next, summed, so a
            // frame's work is never split by a time slice.
            gpu: {
                // Busy time between two presents: the busy intervals sorted by end with running totals,
                // so each pair costs two searches, not a pass over the whole queue.
                let mut busy: Vec<(i64, i64)> = p.gpu_busy.iter().copied().collect();
                busy.sort_unstable_by_key(|b| b.0);
                let mut total = 0i64;
                let prefix: Vec<i64> = busy.iter().map(|b| { total += b.1; total }).collect();
                let upto = |t: i64| match busy.partition_point(|b| b.0 <= t) {
                    0 => 0,
                    n => prefix[n - 1],
                };
                recent
                    .windows(2)
                    .map(|w| (w[1], (upto(w[1]) - upto(w[0])) as f64 / TICKS_PER_MS))
                    .filter(|&(_, ms)| ms > 0.0)
                    .collect()
            },
        };
        Some(Stats {
            presented_fps: recent.len(),
            present_avg_ms: avg(&gaps),
            present_p99_ms: p99(gaps),
            real_fps: (real > 0).then_some(real),
            reflex_seen: self.pcl_events > 0,
            displayed_fps: shown.len(),
            display_avg_ms: avg(&dgaps),
            display_p99_ms: p99(dgaps),
            modes,
            gpu_busy_pct: busy_ms / (WINDOW as f64 / TICKS_PER_MS) * 100.0,
            gpu_ms,
            cpu,
            latency_ms: (!lat.is_empty()).then(|| avg(&lat)),
            render_present_ms: (!present_to_gpu.is_empty()).then(|| avg(&present_to_gpu)),
            to_screen_ms: (!to_screen.is_empty()).then(|| avg(&to_screen)),
            anim_error_ms: {
                let v: Vec<f64> = p.anim.iter().filter(|&&(t, _)| t >= from).map(|&(_, e)| e.abs()).collect();
                (!v.is_empty()).then(|| avg(&v))
            },
            // Frames of the last second the screen skipped, as PresentMon counts them: never displayed,
            // although a later frame of the game already was. A frame still on its way, or one whose
            // screen time is simply not known yet, is not counted. Only while frames are displayed.
            dropped: match newest_shown {
                Some(newest) if !shown.is_empty() => undisplayed.iter().filter(|&&s| s < newest).count(),
                _ => 0,
            },
            sync_interval: p.sync.map(|s| s.0),
            allow_tearing: p.sync.is_some_and(|s| s.1),
            input_age_ms: {
                let v: Vec<f64> = p.input_age.iter().filter(|&&(t, _)| t >= from).map(|&(_, ms)| ms).collect();
                // To the end of the frame: the time to present start, then on to the screen.
                (!v.is_empty()).then(|| avg(&v) + if to_screen.is_empty() { 0.0 } else { avg(&to_screen) })
            },
            frame_times,
            present_gaps,
            frame_pts,
            runtime: p.runtime.to_string(),
            present_threads: if detail { present_threads(&p.present_tids, now) } else { Vec::new() },
            present_stacks: if detail {
                p.present_stacks.iter().rev().filter(|(t, _)| *t > now - TICKS_PER_SEC).take(16).map(|(_, s)| s.clone()).collect()
            } else {
                Vec::new()
            },
            images: self.images.get(&pid).map(Arc::clone).unwrap_or_default(),
        })
    }

    fn debug_text(&mut self, pid: u32) -> String {
        let from = self.now - WINDOW;
        let mut text = String::new();
        let counts: Vec<String> = self.dxgk_counts.iter().map(|(id, n)| format!("{id}:{n}")).collect();
        let errs: Vec<String> = self.dxgk_parse_errors.iter().map(|(id, n)| format!("{id}:{n}")).collect();
        text += &format!(
            "  [debug] DxgKrnl events by id {} | unparsed {} | contexts {} | presents tracked {}\n",
            counts.join(" "),
            if errs.is_empty() { "none".into() } else { errs.join(" ") },
            self.contexts.len(),
            self.presents.len()
        );
        let fmt = |m: &BTreeMap<(u32, bool), u64>| {
            m.iter().map(|((v, hit), n)| format!("{v}{}:{n}", if *hit { "" } else { "?" })).collect::<Vec<_>>().join(" ")
        };
        let in_window: Vec<&Present> = self.presents.values().filter(|p| p.pid == pid && p.start >= from).collect();
        text += &format!(
            "  [debug] MPO flip status {} | MMIO flip flags {} (? = no present matched) | this process, last second: presents {}, linked to a flip {}, on screen {}\n",
            fmt(&self.mpo_status),
            fmt(&self.mmio_flags),
            in_window.len(),
            in_window.iter().filter(|p| p.seq.is_some()).count(),
            in_window.iter().filter(|p| p.screen.is_some()).count()
        );
        self.mpo_status.clear();
        self.mmio_flags.clear();
        self.last_mpo_seqs.clear();
        self.last_hsync.clear();
        if let Some(p) = self.procs.get(&pid).filter(|p| !p.markers.is_empty()) {
            let m: Vec<String> = p.markers.iter().map(|(k, n)| format!("{k}:{n}")).collect();
            text += &format!(
                "  [debug] Reflex markers by type {} | latest FrameID per marker 0-5 {:?}\n",
                m.join(" "),
                p.last_frame
            );
        }
        text
    }
}

impl Collector {
    /// Total events received since the start, and how many presents the busiest process made in the
    /// last second (with its pid). For telling "no events at all" from "events, but not for this window".
    pub fn health(&self) -> (u64, Option<(u32, usize)>) {
        let s = lock(&self.state);
        let from = s.now - WINDOW;
        let busiest = s
            .procs
            .iter()
            .map(|(&pid, p)| (pid, p.presents.iter().filter(|&&t| t >= from).count()))
            .filter(|&(_, n)| n > 0)
            .max_by_key(|&(_, n)| n);
        (s.events, busiest)
    }
}

impl Collector {
    /// What Windows reports about this tracing session: buffers, events written and lost. For telling
    /// "the session collects nothing" from "it collects but nothing is delivered to us".
    pub fn session_report(&self) -> String {
        let p = match query_session(&self.session) {
            Ok(p) => p,
            Err(err) => return format!("session \"{}\": query error {err}", self.session),
        };
        let (events, _) = self.health();
        format!(
            "session \"{}\": events received {events} | buffers {} (free {}) written {} | events lost {} | real-time buffers lost {} | log buffers lost {} | flush timer {} s | mode 0x{:x}",
            self.session,
            p.NumberOfBuffers,
            p.FreeBuffers,
            p.BuffersWritten,
            p.EventsLost,
            p.RealTimeBuffersLost,
            p.LogBuffersLost,
            p.FlushTimer,
            p.LogFileMode
        )
    }
}

/// The kernel trace's session name beside `session`.
fn image_session(session: &str) -> String {
    format!("{session} images")
}

/// Starts a kernel trace of image loads and process ends that keeps `State::images`, or None if
/// it can't start.
fn start_image_trace(session: &str, state: Arc<Mutex<State>>) -> Option<KernelTrace> {
    use ferrisetw::parser::Pointer;
    use ferrisetw::provider::kernel_providers::{IMAGE_LOAD_PROVIDER, PROCESS_PROVIDER};
    let name = image_session(session);
    let _ = stop_trace_by_name(&name);
    let image_state = state.clone();
    let on_image = move |rec: &EventRecord, schemas: &SchemaLocator| {
        // Load (10) and the rundown of what was loaded before the start (3); unload (2).
        let op = rec.opcode();
        if !matches!(op, 2 | 3 | 10) {
            return;
        }
        let Ok(schema) = schemas.event_schema(rec) else { return };
        let parser = Parser::create(rec, &schema);
        let (Some(pid), Some(base), Some(size), Some(file)) = (
            get!(parser, u32, "ProcessId"),
            get!(parser, Pointer, "ImageBase"),
            get!(parser, Pointer, "ImageSize"),
            get!(parser, String, "FileName"),
        ) else {
            return;
        };
        let file = file.rsplit(['\\', '/']).next().unwrap_or(&file).to_lowercase();
        let (base, size) = (*base as u64, *size as u64);
        let mut s = lock(&image_state);
        let list = Arc::make_mut(s.images.entry(pid).or_default());
        list.retain(|&(_, b, _)| b != base);
        if op != 2 {
            list.push((file, base, size));
        }
    };
    let on_process = move |rec: &EventRecord, schemas: &SchemaLocator| {
        // A process ended (2): its images go with it.
        if rec.opcode() != 2 {
            return;
        }
        let Ok(schema) = schemas.event_schema(rec) else { return };
        if let Some(pid) = get!(Parser::create(rec, &schema), u32, "ProcessId") {
            let mut s = lock(&state);
            s.images.remove(&pid);
            // A reused pid starts clean instead of inheriting this process's counters.
            s.procs.remove(&pid);
        }
    };
    let (trace, handle) = KernelTrace::new()
        .named(name)
        .enable(Provider::kernel(&IMAGE_LOAD_PROVIDER).add_callback(on_image).build())
        .enable(Provider::kernel(&PROCESS_PROVIDER).add_callback(on_process).build())
        .start()
        .map_err(|e| startup_log("collector", &format!("image load trace: {e:?}")))
        .ok()?;
    std::thread::spawn(move || {
        crate::thread_cpu::name_current("etw image trace");
        let _ = KernelTrace::process_from_handle(handle);
    });
    Some(trace)
}

static CTRL_C_SESSION: std::sync::OnceLock<String> = std::sync::OnceLock::new();

/// Stops the named ETW session when the console program is ended with Ctrl+C, Ctrl+Break or by
/// closing its window. Without this the session outlives the process: it keeps the providers on and
/// drops events, and leftover sessions were found to break event delivery for later runs.
pub fn stop_session_on_console_exit(session: &str) {
    use windows::core::BOOL;
    use windows::Win32::System::Console::SetConsoleCtrlHandler;
    unsafe extern "system" fn handler(_ctrl_type: u32) -> BOOL {
        if let Some(name) = CTRL_C_SESSION.get() {
            let _ = stop_trace_by_name(name);
            let _ = stop_trace_by_name(&image_session(name));
        }
        std::process::exit(130);
    }
    let _ = CTRL_C_SESSION.set(session.to_string());
    unsafe {
        let _ = SetConsoleCtrlHandler(Some(handler), true);
    }
}

/// Stops a session by name (for a parent process cleaning up after a child it had to terminate).
pub fn stop_session(session: &str) {
    let _ = stop_trace_by_name(session);
    let _ = stop_trace_by_name(&image_session(session));
}

static STARTED: std::sync::OnceLock<std::time::Instant> = std::sync::OnceLock::new();

/// Prints "[tag +1.23 s] step" to stderr, timed from the first call in this process. For finding
/// which startup step is slow. Development builds only.
pub fn startup_log(tag: &str, step: &str) {
    if !cfg!(debug_assertions) {
        return;
    }
    write_startup_log(tag, step);
}

fn write_startup_log(tag: &str, step: &str) {
    let t0 = *STARTED.get_or_init(std::time::Instant::now);
    let line = format!("[{tag} +{:.2} s] {step}", t0.elapsed().as_secs_f64());
    eprintln!("{line}");
    // Also in a file: the overlay and the settings window run without a console, so their stderr
    // goes nowhere.
    use std::io::Write as _;
    if let Ok(mut f) = std::fs::OpenOptions::new().create(true).append(true).open(std::env::temp_dir().join("kasumi-startup.log")) {
        let _ = writeln!(f, "{} pid {} {line}", std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(0, |d| d.as_millis() % 100_000), std::process::id());
    }
}

fn log_hot_mismatch(id: u16, version: u8) {
    write_startup_log("collector", &format!("DxgKrnl fixed-offset reader disabled for id {id} v{version}: Parser mismatch"));
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn stddev_of_even_pacing_is_zero() {
        assert_eq!(stddev(&[16.7, 16.7, 16.7]), 0.0);
        assert_eq!(stddev(&[16.7]), 0.0);
    }

    #[test]
    fn stddev_grows_with_uneven_pacing() {
        // Alternating 10 / 20 ms frames: mean 15, every frame 5 ms off.
        let sd = stddev(&[10.0, 20.0, 10.0, 20.0]);
        assert!((sd - 5.0).abs() < 1e-9, "{sd}");
    }

    #[test]
    fn screen_time_is_measured_from_present_start() {
        let mut s = State::default();
        s.presents.insert(
            1,
            Present {
                pid: 42,
                start: 1_000_000,
                seq: None,
                mode: Mode::Unknown,
                screen: None,
                ready: None,
                screen_on_queue_done: false,
                runtime_present: true,
            },
        );
        s.set_screen(1, 1_000_000 + 125_000); // 12.5 ms later
        let p = &s.procs[&42];
        assert_eq!(p.displayed.len(), 1);
        assert_eq!(p.to_screen.front().map(|&(_, ms)| ms), Some(12.5));
        // A second screen event for the same present is ignored.
        s.set_screen(1, 2_000_000);
        assert_eq!(s.procs[&42].to_screen.len(), 1);
    }

    #[test]
    fn render_present_latency_is_measured_from_the_present_call() {
        let mut s = State::default();
        let start = 10 * TICKS_PER_SEC;
        s.now = start + TICKS_PER_SEC / 2;
        let id = s.new_present(42, 7, start, true);
        s.assign_seq(id, 9);
        s.set_ready(9, start + 32_500); // 3.25 ms
        let st = s.stats(42, false).unwrap();
        assert!((st.render_present_ms.unwrap() - 3.25).abs() < 1e-9);
        // A kernel-synthesized present has no Present() call time to measure from.
        let kernel = s.new_present(42, 8, start + 1000, false);
        s.assign_seq(kernel, 10);
        s.set_ready(10, start + 1000 + 500_000); // 50 ms
        let st = s.stats(42, false).unwrap();
        assert!((st.render_present_ms.unwrap() - 3.25).abs() < 1e-9);
    }

    fn present(s: &mut State, id: u64, pid: u32, tid: u32, start: i64) {
        s.presents.insert(
            id,
            Present {
                pid,
                start,
                seq: None,
                mode: Mode::Unknown,
                screen: None,
                ready: None,
                screen_on_queue_done: false,
                runtime_present: true,
            },
        );
        s.by_thread.insert(tid, id);
    }
    #[test]
    fn modes_and_dropped_come_from_one_pass_over_presents() {
        let mut s = State::default();
        s.now = 100 * TICKS_PER_SEC;
        let from = s.now - WINDOW;
        s.procs.entry(42).or_default();
        s.procs.entry(7).or_default();
        present(&mut s, 1, 42, 1, from - 1000);
        s.presents.get_mut(&1).unwrap().mode = Mode::IndependentFlip;
        present(&mut s, 2, 42, 1, from + 1000);
        s.presents.get_mut(&2).unwrap().mode = Mode::IndependentFlip;
        s.set_screen(2, from + 5000);
        present(&mut s, 3, 42, 1, from + 2000);
        s.presents.get_mut(&3).unwrap().mode = Mode::Composed;
        present(&mut s, 5, 42, 1, from + 2500);
        s.presents.get_mut(&5).unwrap().mode = Mode::Composed;
        present(&mut s, 4, 42, 1, from + 3000);
        s.presents.get_mut(&4).unwrap().mode = Mode::IndependentFlip;
        s.set_screen(4, from + 4000);
        present(&mut s, 6, 42, 1, from + 3500);
        s.presents.get_mut(&6).unwrap().mode = Mode::Composed;
        present(&mut s, 7, 7, 2, from + 1500);
        s.presents.get_mut(&7).unwrap().mode = Mode::MpoFlip;
        s.set_screen(7, from + 4500);
        present(&mut s, 8, 7, 2, from + 1600);

        let st = s.stats(42, false).unwrap();
        assert_eq!(st.modes, vec![("composed by DWM".to_string(), 3), ("independent flip".to_string(), 2)]);
        // 5 and 3 were never shown although present 4 (start 3000) already was; 6 is still in flight.
        assert_eq!(st.dropped, 2);
    }

    #[test]
    fn present_for_flip_index_matches_the_full_scan() {
        let mut s = State::default();
        s.now = 10 * TICKS_PER_SEC;
        let old = s.new_present(42, 1, s.now - TICKS_PER_SEC / 5 - 1, true);
        let recent = s.new_present(42, 2, s.now - 1000, true);
        let sequenced = s.new_present(42, 3, s.now - 500, true);
        s.assign_seq(sequenced, 77);
        s.new_present(7, 4, s.now - TICKS_PER_SEC / 5 - 1, true);
        s.new_present(7, 5, s.now - 100, true);
        s.new_present(99, 6, s.now - 100, true);
        assert_eq!(s.present_for_flip(42, 999, s.now), Some(recent), "thread miss takes the oldest recent unsequenced");
        assert_eq!(s.present_for_flip(7, 999, s.now), Some(5));
        assert_eq!(s.present_for_flip(42, 3, s.now), Some(recent), "a sequenced thread present falls to the index");
        assert_eq!(s.present_for_flip(99, 999, s.now), Some(6));
        assert_eq!(s.present_for_flip(42, 999, s.now), s.present_for_flip_scan(42, 999, s.now));
        assert!(s.presents.contains_key(&old), "the index only filters old presents; cleanup drops them later");
    }

    #[test]
    fn retired_token_is_the_screen_time_of_a_composed_present() {
        let mut s = State::default();
        present(&mut s, 1, 42, 7, 1_000_000);
        let key = (1, 2, 3);
        // The states can arrive before the surface event.
        s.token_state(key, TOKEN_RETIRED, false, 1_200_000);
        s.token_surface(7, key);
        assert_eq!(s.presents[&1].mode, Mode::Composed);
        assert_eq!(s.presents[&1].screen, Some(1_200_000));
        assert_eq!(s.procs[&42].to_screen.front().map(|&(_, ms)| ms), Some(20.0));
    }

    #[test]
    fn independent_flip_token_marks_the_mode_and_keeps_flip_screen_time() {
        let mut s = State::default();
        present(&mut s, 1, 42, 7, 0);
        s.token_surface(7, (1, 1, 1));
        s.token_state((1, 1, 1), TOKEN_IN_FRAME, true, 10);
        assert_eq!(s.presents[&1].mode, Mode::IndependentFlip);
        s.presents.get_mut(&1).unwrap().seq = Some(9); // linked to a DxgKrnl flip: that gives the time
        s.token_state((1, 1, 1), TOKEN_RETIRED, false, 500);
        assert_eq!(s.presents[&1].screen, None);
    }

    #[test]
    fn dwm_flip_shows_copied_presents_as_dependents() {
        let mut s = State::default();
        present(&mut s, 1, 42, 7, 1_000_000); // the game
        present(&mut s, 2, 99, 8, 1_100_000); // DWM's own present
        s.dwm_thread = Some(8);
        s.present_history(1, Some(5), MODEL_REDIRECTED_VISTABLT, 0xAB_0000_0001);
        assert_eq!(s.presents[&1].mode, Mode::ComposedCopy);
        s.dwm_flip_chain(0xAB_0000_0001, 77);
        s.dwm_get_present_history();
        assert_eq!(s.waiting_for_dwm, vec![1]);
        s.attach_dependents(2);
        assert_eq!(s.presents[&1].screen, None);
        s.set_screen(2, 1_300_000);
        assert_eq!(s.presents[&1].screen, Some(1_300_000));
        assert_eq!(s.procs[&42].displayed.len(), 1);
    }

    fn stats(present_avg_ms: f64, gpu_ms: f64, cpu_ms: f64) -> Stats {
        Stats {
            presented_fps: (1000.0 / present_avg_ms) as usize,
            present_avg_ms,
            present_p99_ms: present_avg_ms,
            real_fps: None,
            reflex_seen: false,
            displayed_fps: 0,
            display_avg_ms: 0.0,
            display_p99_ms: 0.0,
            modes: vec![],
            gpu_busy_pct: 0.0,
            gpu_ms,
            cpu: Some(CpuStats {
                ms: cpu_ms,
                limiter: String::from("present timing"),
                sim: 0.0,
                submit: 0.0,
                present: 0.0,
                overlapped: 0,
                pairs: 0,
            }),
            latency_ms: None,
            render_present_ms: None,
            to_screen_ms: None,
            input_age_ms: None,
            anim_error_ms: None,
            dropped: 0,
            sync_interval: None,
            allow_tearing: false,
            frame_times: vec![],
            present_gaps: vec![],
            frame_pts: Default::default(),
            runtime: String::from("DXGI"),
            present_threads: Vec::new(),
            present_stacks: Vec::new(),
            images: Default::default(),
        }
    }

    #[test]
    fn capped_unity_game_is_not_cpu_bound() {
        // Measured in Hollow Knight Silksong: 144 fps cap, GPU 2 ms, CPU busy fills the frame.
        let mut st = stats(6.99, 2.2, 6.89);
        st.present_gaps = (0..140).map(|i| (i, 6.99 + if i % 2 == 0 { 0.05 } else { -0.05 })).collect();
        assert_eq!(st.verdict(), Some("frame cap"));
        assert_eq!(st.cap_fps(), Some(144.0));
    }

    #[test]
    fn a_round_rate_alone_is_no_cap() {
        // 144 fps on average but loose, with frames far faster than the average: nothing holds it there.
        let mut st = stats(6.99, 2.2, 6.89);
        st.present_gaps = (0..140).map(|i| (i, if i % 2 == 0 { 4.5 } else { 9.5 })).collect();
        assert_eq!(st.verdict(), Some("CPU bound"));
        assert_eq!(st.cap_fps(), None);
        // No gaps to judge by: the same.
        assert_eq!(stats(6.99, 2.2, 6.89).verdict(), Some("CPU bound"));
    }

    #[test]
    fn frame_generation_is_never_a_frame_cap() {
        // 144 presented from 72 real frames: the real rate sits on a common cap by chance, the CPU is the limit.
        let mut st = stats(6.94, 3.0, 13.0);
        st.real_fps = Some(72);
        assert_eq!(st.verdict(), Some("CPU bound"));
        assert_eq!(st.cap_fps(), None);
    }

    #[test]
    fn an_external_limiter_on_presented_frames_is_a_cap_with_frame_generation() {
        // RTSS at 60 over DLSS frame generation: 30 real frames, 60 presented in an even 16.7 ms rhythm.
        let mut st = stats(16.67, 10.4, 33.2);
        st.real_fps = Some(30);
        st.present_gaps = (0..60).map(|i| (i, 16.67 + if i % 2 == 0 { 0.1 } else { -0.1 })).collect();
        assert_eq!(st.verdict(), Some("frame cap"));
        assert_eq!(st.cap_fps(), Some(60.0));
    }

    #[test]
    fn vsync_is_named_when_the_sync_interval_says_so() {
        let mut st = stats(6.99, 2.2, 3.0);
        st.sync_interval = Some(1);
        assert_eq!(st.verdict(), Some("vsync"));
        assert_eq!(st.cap_fps(), Some(144.0));
        st.allow_tearing = true;
        assert_eq!(st.verdict(), Some("frame cap"));
    }

    #[test]
    fn uncapped_games_get_a_bound_verdict() {
        // 97 fps is no common cap: the busy side sets the pace.
        assert_eq!(stats(10.3, 4.0, 10.1).verdict(), Some("CPU bound"));
        assert_eq!(stats(10.3, 10.1, 4.0).verdict(), Some("GPU bound"));
        // A GPU-bound game at a cap-like rate stays GPU bound: its GPU is busy.
        assert_eq!(stats(6.99, 6.8, 3.0).verdict(), Some("GPU bound"));
        // Neither side busy: a limiter.
        assert_eq!(stats(10.3, 3.0, 4.0).verdict(), Some("frame cap"));
        // ...but 97 fps is no known cap, so there is no target to show.
        assert_eq!(stats(10.3, 3.0, 4.0).cap_fps(), None);
        assert_eq!(stats(10.3, 4.0, 10.1).cap_fps(), None);
    }
}
