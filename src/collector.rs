//! Frame data collector: reads Windows event tracing (ETW) and keeps per-process frame statistics.
//!
//! - Presented frames: DXGI and Direct3D 9 present calls, plus DxgKrnl flips from other APIs
//!   (Vulkan, OpenGL). With frame generation the generated frames are presented too, so this counts them.
//! - Real frames: NVIDIA Reflex PC Latency (PCLStats) markers, one simulation start per rendered frame.
//!   Without them, the frame tags of the Intel-PresentMon provider, with which XeSS, FSR and AMD's driver
//!   say which frames they generated, on any maker's card.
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
const NVDD: &str = "ae4f8626-8265-40d1-a70b-11b64240e8e9"; // NVIDIA display driver
const PCL: &str = "0d216f06-82a6-4d49-bc4f-8f38ae56efab"; // PCLStatsTraceLoggingProvider (NVIDIA Reflex)
const DXGK: &str = "802ec45a-1e99-4b83-9920-87c98277ba9d"; // Microsoft-Windows-DxgKrnl
const WIN32K: &str = "8c416c79-d49b-4f01-a467-e56d3aa8234c"; // Microsoft-Windows-Win32k
const DWM: &str = "9e9bba3c-2e38-40cb-99f4-9e8281425164"; // Microsoft-Windows-Dwm-Core
const PMON: &str = "ecaa4712-4644-442f-b94c-a32f6cf8a499"; // Intel-PresentMon (frame types)

// Intel-PresentMon event ids, frame type keyword and frame types (PresentMon's Intel_PresentMon.h).
const PRESENT_FRAME_TYPE: u16 = 1;
const FLIP_FRAME_TYPE: u16 = 2;
const PMON_FRAME_TYPES: u64 = 0x1;
/// Two times this close (100 ns units) are one flip, told twice.
const SAME_FLIP: i64 = TICKS_PER_SEC / 2000;

// Win32k event ids and TokenState values (PresentMon's Microsoft_Windows_Win32k.h)
const TOKEN_COMPOSITION_SURFACE: u16 = 201;
const TOKEN_STATE_CHANGED: u16 = 301;
// Input, as PresentMon follows it: Windows reads a mouse or keyboard, then a process takes the message.
const INPUT_DEVICE_READ: u16 = 73;
const RETRIEVE_INPUT_MESSAGE: u16 = 63;
const WIN32K_EVENTS: &[u16] = &[TOKEN_COMPOSITION_SURFACE, TOKEN_STATE_CHANGED, INPUT_DEVICE_READ, RETRIEVE_INPUT_MESSAGE];
const WIN32K_KEYWORDS: u64 = 0x8000_0004_0000_1000 | 0x0400_0000_40C0_0000;
/// The estimate of input latency goes by so many of the latest inputs, none older than `INPUT_AGE`. It takes a few, and
/// is gone once there was no new one for `INPUT_IDLE`: the player reads, or plays on with a controller.
const INPUT_SAMPLES: usize = 32;
const INPUT_FEWEST: usize = 3;
const INPUT_AGE: i64 = 30 * TICKS_PER_SEC;
const INPUT_IDLE: i64 = 10 * TICKS_PER_SEC;
/// An input answered later than this waited for a loading screen, not for a frame.
const INPUT_LATEST: i64 = TICKS_PER_SEC / 2;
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
const DXGI_PRESENT_TEST: u32 = 0x1;
const DXGI_PRESENT_ALLOW_TEARING: u32 = 0x200;
/// What Present returns when nobody can see the frame: the window is covered or minimised, the desktop
/// is locked, or the display mode is changing (DXGI_STATUS_*, and Direct3D 9's S_PRESENT_OCCLUDED).
const PRESENT_UNSEEN: &[u32] = &[0x087A_0001, 0x087A_0005, 0x087A_0008, 0x0876_0878];
/// NVIDIA display driver: a flip was handed over, with the time the driver means to show it.
const NV_FLIP_REQUEST: u16 = 1;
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
const MMIO_FLIP_MPO3: u16 = 386; // names the present ids the driver reports frame types for
const DXGK_EVENTS: &[u16] = &[
    VSYNC_DPC, DEVICE_START, DEVICE_STOP, DEVICE_DCSTART, CONTEXT_START, CONTEXT_STOP, CONTEXT_DCSTART, MMIO_FLIP,
    BLIT, FLIP, PRESENT_HISTORY_START, DMA_PACKET_START, DMA_PACKET_INFO, QUEUE_PACKET_START, QUEUE_PACKET_STOP,
    QUEUE_PACKET_START_WAIT, FLIP_MPO, MMIO_FLIP_MPO, INDEPENDENT_FLIP, VSYNC_DPC_MPO, HSYNC_DPC_MPO, HWQUEUE_START,
    HWQUEUE_STOP, HWQUEUE_DCSTART, PRESENT_HISTORY_INFO, PRESENT_HISTORY_DETAILED_START, BLIT_CANCEL,
    MMIO_FLIP_MPO3,
];
// Keywords Base | Resource | LongHaul | Present. PresentMon never uses the Performance keyword bit.
const DXGK_KEYWORDS: u64 = 0x0800_0841;
const DXGK_RUNDOWN_KEYWORDS: u64 = 0x840;

const PACKET_MMIOFLIP: u32 = 3;
const PACKET_SOFTWARE: u32 = 7;
const FLIP_IMMEDIATE: u32 = 2;
// FlipEntryStatus values that mean "not on screen yet"
const FLIP_WAIT_VSYNC: u32 = 5;
const FLIP_WAIT_HSYNC: u32 = 15; // a tearing flip: on screen from the next scanline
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
const PC_LATENCY_PING: u32 = 8;
const OUT_OF_BAND_PRESENT_START: u32 = 11;

const TICKS_PER_SEC: i64 = 10_000_000; // event timestamps are in 100 ns units
const TICKS_PER_MS: f64 = 10_000.0;
const WINDOW: i64 = TICKS_PER_SEC; // stats over the last second
/// Below `SLOW_FRAMES` frames a second (a loading screen, shaders compiling) one second holds too few frames
/// to say anything, and at times none: the stats then cover the last `SLOW_FRAMES` frames, up to this long.
const SLOW_WINDOW: i64 = 3 * TICKS_PER_SEC;
const SLOW_FRAMES: usize = 8;
/// Without a frame for this long a game has halted.
pub const HALT: std::time::Duration = std::time::Duration::from_nanos(SLOW_WINDOW as u64 * 100);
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
    chain: u64, // the swap chain presented (0: a kernel flip)
    unseen: bool, // Present said nobody can see the frame, so never reaching the screen is no drop
    generated: bool, // tagged as made by frame generation: no frame of the game's own
    pcl_frame: Option<u64>, // the Reflex frame shown by this present; none for generated frames
    gpu_done: bool, // the frame's GPU work has been added up (see `finish_gpu_frame`)
    // For the frame log:
    stop: Option<i64>, // when the Present call returned
    cpu_busy: Option<f64>,
    gpu_busy: Option<f64>,
    flip_delay: i64, // how long the NVIDIA driver holds the flip back
    pc_latency: Option<f64>,
    anim: Option<f64>,
}

impl Present {
    fn new(pid: u32, chain: u64, start: i64, runtime_present: bool) -> Present {
        Present {
            pid,
            start,
            seq: None,
            mode: Mode::Unknown,
            screen: None,
            ready: None,
            screen_on_queue_done: false,
            runtime_present,
            chain,
            unseen: false,
            generated: false,
            pcl_frame: None,
            gpu_done: false,
            stop: None,
            cpu_busy: None,
            gpu_busy: None,
            flip_delay: 0,
            pc_latency: None,
            anim: None,
        }
    }
}

/// The frames of one swap chain. A process can have several (a launcher or a video in its own window);
/// mixing them would count their frames together and measure from one's present to the other's.
#[derive(Default)]
struct Chain {
    presents: VecDeque<i64>,         // present timestamps
    displayed: VecDeque<i64>,        // screen times
    to_screen: VecDeque<(i64, f64)>, // (screen time, present start -> screen ms)
    present_to_gpu: VecDeque<(i64, f64)>, // (GPU ready time, present start -> GPU work complete ms)
    inputs: VecDeque<(i64, i64)>,   // (present start, input read) of frames not yet on screen
    input_lat: VecDeque<(i64, f64)>, // the latest inputs: (screen time, read -> screen ms)
    gpu_frames: VecDeque<(i64, f64)>, // (time the frame's GPU work was done, its GPU busy ms)
    // CPU busy without Reflex, as PresentMon measures it: the time from one present call returning
    // to the next present call starting.
    cpu_busy: VecDeque<(i64, f64)>, // (present start, ms)
    last_present_stop: Option<i64>,
    stops: VecDeque<i64>,            // present-call return timestamps (the CPU start of the next frame)
    anim: VecDeque<(i64, f64)>,      // (screen time, animation error ms) between displayed real frames
    last_anim: Option<(i64, i64)>,   // (screen time, simulation time) of the last displayed real frame
    sync: Option<(u32, bool)>,       // SyncInterval and allow-tearing flag of the latest DXGI present
    // Frame tags (see `frame_gen_kind`):
    generated: VecDeque<i64>,            // presents tagged as generated
    driver_flips: VecDeque<(i64, bool)>, // (screen time, generated) of flips the driver tagged
    generator: Option<&'static str>,     // whose frame generation tagged the latest generated frame
}

impl Chain {
    /// Presents in the second before `now`.
    fn recent(&self, now: i64) -> usize {
        self.presents.iter().rev().take_while(|&&t| t > now - TICKS_PER_SEC).count()
    }
}

/// A Present call that has not returned yet.
struct OpenCall {
    id: u64,
    /// When the swap chain's previous call returned, put back if this one fails.
    prev_stop: Option<i64>,
}

/// One Reflex frame's markers.
#[derive(Default)]
struct PclFrame {
    t: [Option<i64>; 6],
}

#[derive(Default)]
struct Proc {
    chains: FastMap<u64, Chain>,
    main: u64, // the swap chain that presents most: the one the figures are about
    sim_starts: VecDeque<i64>,       // Reflex simulation-start timestamps (one per real frame)
    frames: BTreeMap<u64, PclFrame>, // open Reflex frames by frame id
    latency: VecDeque<(i64, f64)>,   // (timestamp, simulation start -> present start ms): pipeline depth
    // PC latency as NVIDIA and PresentMon define it: input -> simulation start -> on screen.
    last_input: Option<i64>,         // the latest input the Reflex SDK reported, not yet taken by a frame
    pings: VecDeque<(u64, i64)>,     // (Reflex frame that took an input, the input's time), not yet on screen
    input_to_sim: Option<f64>,       // input -> simulation start ms, averaged (inputs come a few a second)
    pc_latency: VecDeque<(i64, f64)>, // (screen time, ms)
    pcl_pending: Option<u64>,        // Reflex frame whose present marker came, for the next present
    pcl_out_of_band: bool,           // the game marks the presents of frame generation's own thread
    pcl_linked: bool,                // presents of this game can be told from their Reflex frame
    gpu_busy: VecDeque<(i64, i64)>,  // (end, duration) of busy intervals
    gpu_frame: i64,                  // GPU busy time since the last frame's GPU work was done
    gpu_frame_from: i64,             // where the running work starts counting for this frame
    gpu_running: u32,
    gpu_run_start: i64,
    gpu_last_event: i64, // when a GPU packet last started or stopped, to spot a lost stop event
    last_runtime_present: i64,
    runtime: &'static str,      // how this process presents: "DXGI", "D3D9" or "kernel"
    markers: BTreeMap<u32, u64>, // Reflex marker counts by type (diagnostics)
    last_frame: [u64; 6],        // latest FrameID seen per marker 0-5 (diagnostics)
    spans: [VecDeque<(i64, f64)>; 3], // (end timestamp, ms) of simulation, render submit and present spans
    input_seen: i64,                  // the latest input read this process has taken
    input_waiting: Option<i64>,       // an input it took since its last present
    present_tids: VecDeque<(i64, u32)>, // (present start, thread) of runtime presents
    present_stacks: VecDeque<(i64, Vec<u64>)>, // (present start, user-mode return addresses), newest last
}

/// Flips the NVIDIA display driver announced (see `State::nv_flip_request`).
#[derive(Default)]
struct NvFlips {
    last_flip: FastMap<u32, (u64, i64)>, // display head -> its last flip's number and time on screen
    pending: FastMap<u32, i64>,   // thread -> delay of the flip it is about to make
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
    input_read: Option<i64>, // when Windows last read a mouse or keyboard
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
    open_calls: FastMap<u32, OpenCall>, // by thread
    nv: NvFlips,
    /// Present tags waiting for the Present call on their thread: (time, frame type).
    present_tags: FastMap<u32, (i64, u8)>,
    /// By display layer (source << 32 | layer): the present flipped there last, as (driver's present id, present).
    layers: FastMap<u64, (u64, u64)>,
    /// Flip tags that came before the flip they belong to, by layer: (driver's present id, screen time, frame type).
    flip_tags: FastMap<u64, Vec<(u64, i64, u8)>>,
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
    /// The driver's present id of each plane of a flip, as (layer, id).
    FlipPlanes { seq: u32, planes: Vec<(u64, u64)> },
    SyncDpcMpo { seqs: Vec<u32>, multi: bool },
    DeviceStart { adapter: u64, dev: u64 },
    DeviceStop { dev: u64 },
    ContextStart { ctx: u64, dev: u64, ordinal: u32, rundown: bool },
    ContextStop { ctx: u64 },
    HwQueueStart { parent: u64, queue: u64 },
    HwQueueStop { queue: u64 },
    DmaPacketStart { ctx: u64, seq: u32 },
    DmaPacketInfo { ctx: u64, seq: u32, interrupt: Option<u32> },
}

/// The vsync (or hsync) of a display with several planes: the submit sequences of the flips now on
/// screen, and whether more than one plane is in use. Read from the bytes, as every version starts the
/// same: adapter, plane count, an address per plane, source, frame number, flip count, the flips.
fn read_sync_dpc(data: &[u8], pointer: usize) -> Option<DxgkEvent> {
    let u32_at = |o: usize| Some(u32::from_ne_bytes(data.get(o..o + 4)?.try_into().ok()?));
    let u64s_at = |o: usize, n: usize| -> Option<Vec<u64>> {
        let bytes = data.get(o..o.checked_add(n.checked_mul(8)?)?)?;
        Some(bytes.as_chunks::<8>().0.iter().map(|c| u64::from_ne_bytes(*c)).collect())
    };
    let planes = u32_at(pointer)? as usize;
    let addresses = u64s_at(pointer + 4, planes)?;
    let count_at = pointer + 4 + planes * 8 + 8;
    let flips = u64s_at(count_at + 4, u32_at(count_at)? as usize)?;
    Some(DxgkEvent::SyncDpcMpo {
        seqs: flips.into_iter().map(|v| (v >> 32) as u32).filter(|&seq| seq != 0).collect(),
        multi: addresses.iter().filter(|&&a| a != 0).count() > 1,
    })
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

/// The size of a pointer in the event: a 32-bit game's events have short ones.
fn pointer_size(rec: &EventRecord) -> usize {
    if rec.event_flags() & 0x20 != 0 { 4 } else { 8 }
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
    let pointer = pointer_size(rec);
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
    InputRead { ts: i64 },
    InputTaken { pid: u32 },
}

fn read_win32k(rec: &EventRecord, parser: &Parser) -> Option<Win32kEvent> {
    match rec.event_id() {
        INPUT_DEVICE_READ => return Some(Win32kEvent::InputRead { ts: rec.raw_timestamp() }),
        RETRIEVE_INPUT_MESSAGE => return Some(Win32kEvent::InputTaken { pid: rec.process_id() }),
        _ => {}
    }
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
    /// Notes an event's arrival.
    fn arrived(&mut self, ts: i64) {
        self.now = self.now.max(ts);
        self.events += 1;
    }

    /// A Present call of the DXGI or D3D9 runtime started. Measures the CPU busy time since the swap
    /// chain's previous call returned.
    fn runtime_present(&mut self, pid: u32, tid: u32, chain: u64, ts: i64, runtime: &'static str) -> u64 {
        let id = self.new_present(pid, tid, chain, ts, true);
        let p = self.procs.entry(pid).or_default();
        p.last_runtime_present = ts;
        p.runtime = runtime;
        let c = p.chains.entry(chain).or_default();
        let prev_stop = c.last_present_stop.take();
        // A stop more than a second ago is from before a pause (loading, alt-tab): no frame in between.
        // A generated frame takes the CPU no time of the game's.
        let generated = self.presents[&id].generated;
        if let Some(stop) = prev_stop.filter(|&s| !generated && ts >= s && ts - s < TICKS_PER_SEC) {
            let ms = (ts - stop) as f64 / TICKS_PER_MS;
            c.cpu_busy.push_back((ts, ms));
            trim_pairs(&mut c.cpu_busy, ts);
            self.presents.get_mut(&id).unwrap().cpu_busy = Some(ms);
        }
        self.open_calls.insert(tid, OpenCall { id, prev_stop });
        id
    }

    /// The Present call open on this thread returned `result`.
    fn present_returned(&mut self, tid: u32, ts: i64, result: u32) {
        let Some(call) = self.open_calls.remove(&tid) else { return };
        let Some(pres) = self.presents.get_mut(&call.id) else { return };
        let (pid, chain, start) = (pres.pid, pres.chain, pres.start);
        pres.stop = Some(ts);
        pres.unseen = PRESENT_UNSEEN.contains(&result);
        let p = self.procs.entry(pid).or_default();
        let c = p.chains.entry(chain).or_default();
        if result & 0x8000_0000 == 0 {
            // The game's next frame starts where its own last one ended, not a generated one.
            if pres.generated {
                c.last_present_stop = call.prev_stop;
                return;
            }
            c.last_present_stop = Some(ts);
            c.stops.push_back(ts);
            trim(&mut c.stops, ts);
            return;
        }
        // The call failed: there was no frame, and the CPU is still on the one before.
        c.last_present_stop = call.prev_stop;
        c.presents.retain(|&t| t != start);
        c.cpu_busy.retain(|&(t, _)| t != start);
        c.generated.retain(|&t| t != start);
        let frame = pres.pcl_frame;
        p.pcl_pending = p.pcl_pending.or(frame);
        self.presents.remove(&call.id);
        if self.by_thread.get(&tid) == Some(&call.id) {
            self.by_thread.remove(&tid);
        }
    }

    fn new_present(&mut self, pid: u32, tid: u32, chain: u64, ts: i64, runtime_present: bool) -> u64 {
        self.next_id += 1;
        let id = self.next_id;
        let mut present = Present::new(pid, chain, ts, runtime_present);
        self.unsequenced.entry(pid).or_default().push_back(id);
        self.by_thread.insert(tid, id);
        let p = self.procs.entry(pid).or_default();
        present.pcl_frame = p.pcl_pending.take();
        p.pcl_linked |= present.pcl_frame.is_some();
        // A tag from over a second ago was for a present that never came.
        let tag = self.present_tags.remove(&tid).filter(|&(at, _)| ts - at < TICKS_PER_SEC);
        let generator = tag.and_then(|(_, kind)| frame_gen_kind(kind));
        present.generated = generator.is_some();
        self.presents.insert(id, present);
        let c = p.chains.entry(chain).or_default();
        c.presents.push_back(ts);
        trim(&mut c.presents, ts);
        if generator.is_some() {
            c.generator = generator;
            c.generated.push_back(ts);
            trim(&mut c.generated, ts);
        }
        // Another swap chain takes over only when it clearly presents more, so two alike don't alternate.
        if chain != p.main {
            let count = c.recent(ts);
            if count * 4 > p.chains.get(&p.main).map_or(0, |m| m.recent(ts)) * 5 {
                p.main = chain;
            }
        }
        // Only a frame of the game's own, on the swap chain it shows, can answer an input.
        if generator.is_none() && chain == p.main && let Some(read) = p.input_waiting.take() {
            let c = p.chains.entry(chain).or_default();
            c.inputs.push_back((ts, read));
            if c.inputs.len() > 64 {
                c.inputs.pop_front();
            }
        }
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

    /// The latest present with this submit sequence, on screen already or not.
    fn shown_by_seq(&self, seq: u32) -> Option<u64> {
        self.by_seq.get(&seq)?.iter().copied().filter(|id| self.presents.contains_key(id)).max_by_key(|id| self.presents[id].start)
    }

    /// The NVIDIA driver announced its flip number `flip` on a display, to show at `at`. Follows PresentMon:
    /// the delay goes to the next flip of the same thread that does not wait for vsync. With frame
    /// generation the driver is handed several flips at once and spaces them out this way.
    fn nv_flip_request(&mut self, tid: u32, head: u32, flip: u64, at: i64, ts: i64) {
        let (last, shown) = self.nv.last_flip.get(&head).copied().unwrap_or((u64::MAX, 0));
        if flip == last {
            return;
        }
        // Flips of one display can't overtake each other. A flip long due is not what this one waits for.
        let at = at.max(if shown - ts < TICKS_PER_SEC { shown } else { 0 }).max(ts);
        self.nv.last_flip.insert(head, (flip, at));
        self.nv.pending.insert(tid, at - ts);
    }

    /// The delay the NVIDIA driver announced for the flip this thread is making.
    fn take_flip_delay(&mut self, tid: u32) -> i64 {
        let Some(delay) = self.nv.pending.get(&tid).copied() else { return 0 };
        self.nv.pending.clear();
        delay
    }

    fn set_screen(&mut self, id: u64, ts: i64) {
        let Some(p) = self.presents.get_mut(&id) else { return };
        if p.screen.is_some() {
            return;
        }
        p.screen = Some(ts);
        let (pid, start, chain, frame, generated) = (p.pid, p.start, p.chain, p.pcl_frame, p.generated);
        let proc_ = self.procs.entry(pid).or_default();
        let c = proc_.chains.entry(chain).or_default();
        // The simulation start of the frame on screen: the Reflex frame its present was marked with (a
        // generated frame has none). Games whose presents can't be told apart that way: the latest one.
        let sim_of = |f: u64| proc_.frames.get(&f).and_then(|f| f.t[SIMULATION_START as usize]);
        let sim = if proc_.pcl_linked {
            frame.and_then(sim_of)
        } else {
            let before = |q: &VecDeque<i64>| q.iter().copied().filter(|&t| t <= start).max();
            before(&proc_.sim_starts).or_else(|| before(&c.stops))
        };
        let sim = sim.filter(|_| !generated);
        // PC latency. An input whose frame was never shown waits for the next frame that is.
        if let (Some(frame), Some(sim)) = (frame, sim) {
            let mut input = None;
            while proc_.pings.front().is_some_and(|&(f, _)| f <= frame) {
                input = proc_.pings.pop_front().map(|(_, t)| t);
            }
            if let Some(ms) = input.filter(|&t| t <= sim).map(|t| (sim - t) as f64 / TICKS_PER_MS) {
                proc_.input_to_sim = Some(proc_.input_to_sim.map_or(ms, |avg| avg + (ms - avg) * 0.1));
            }
            if let Some(wait) = proc_.input_to_sim {
                let ms = wait + (ts - sim) as f64 / TICKS_PER_MS;
                p.pc_latency = Some(ms);
                proc_.pc_latency.push_back((ts, ms));
                trim_pairs(&mut proc_.pc_latency, ts);
            }
        }
        // Input latency without Reflex, as PresentMon's: from Windows reading the input to the first frame on screen
        // that was presented after the game took it. A frame never shown leaves its input to the next one.
        if !generated {
            let mut input = None;
            while c.inputs.front().is_some_and(|&(at, _)| at <= start) {
                input = c.inputs.pop_front().map(|(_, read)| read);
            }
            if let Some(read) = input.filter(|&read| ts > read && ts - read <= INPUT_LATEST) {
                c.input_lat.push_back((ts, (ts - read) as f64 / TICKS_PER_MS));
                if c.input_lat.len() > INPUT_SAMPLES {
                    c.input_lat.pop_front();
                }
            }
        }
        // Animation error (PresentMon's): between consecutive displayed real frames, the screen time
        // delta minus the simulation time delta. Without Reflex the simulation time is the CPU start (the
        // previous present call returning). A repeated simulation time is a generated frame: skipped.
        if let Some(sim) = sim {
            match c.last_anim {
                Some((_, prev_sim)) if sim == prev_sim => {}
                Some((prev_screen, prev_sim)) if ts > prev_screen && sim > prev_sim => {
                    let err = ((ts - prev_screen) - (sim - prev_sim)) as f64 / TICKS_PER_MS;
                    p.anim = Some(err);
                    c.anim.push_back((ts, err));
                    trim_pairs(&mut c.anim, ts);
                    c.last_anim = Some((ts, sim));
                }
                _ => c.last_anim = Some((ts, sim)),
            }
        }
        c.displayed.push_back(ts);
        trim(&mut c.displayed, ts);
        if ts >= start {
            c.to_screen.push_back((ts, (ts - start) as f64 / TICKS_PER_MS));
            trim_pairs(&mut c.to_screen, ts);
        }
        // Presents that DWM composed into this one are on screen at the same time.
        for dep in self.dependents.remove(&id).unwrap_or_default() {
            self.set_screen(dep, ts);
        }
    }

    // ---- Frame tags ----

    /// The driver says what it flipped on a display layer: its own present id, the screen time, the frame type.
    fn flip_tag(&mut self, layer: u64, present_id: u64, at: i64, kind: u8) {
        match self.layers.get(&layer) {
            Some(&(id, pres)) if id == present_id => self.tagged_flip(pres, at, kind),
            _ => {
                // The tag can come before the flip's own event: kept until that does.
                let waiting = self.flip_tags.entry(layer).or_default();
                waiting.push((present_id, at, kind));
                if waiting.len() > 16 {
                    waiting.remove(0);
                }
            }
        }
    }

    fn flip_planes(&mut self, seq: u32, planes: Vec<(u64, u64)>) {
        let Some(pres) = self.shown_by_seq(seq) else { return };
        for (layer, present_id) in planes {
            self.layers.insert(layer, (present_id, pres));
            for (id, at, kind) in self.flip_tags.remove(&layer).unwrap_or_default() {
                if id == present_id {
                    self.tagged_flip(pres, at, kind);
                }
            }
        }
    }

    /// A frame the driver put on screen for this present: its own, or one it made up.
    fn tagged_flip(&mut self, pres: u64, at: i64, kind: u8) {
        let Some(p) = self.presents.get(&pres) else { return };
        let Some(c) = self.procs.get_mut(&p.pid).and_then(|proc_| proc_.chains.get_mut(&p.chain)) else { return };
        if c.driver_flips.iter().rev().any(|f| (f.0 - at).abs() < SAME_FLIP) {
            return;
        }
        let generator = frame_gen_kind(kind);
        c.generator = generator.or(c.generator);
        c.driver_flips.push_back((at, generator.is_some()));
        trim_pairs(&mut c.driver_flips, at);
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
            Win32kEvent::InputRead { ts } => self.input_read = Some(ts),
            Win32kEvent::InputTaken { pid } => self.input_taken(pid),
        }
    }

    /// The process took an input message: whatever was read last is its, once, for its next present.
    fn input_taken(&mut self, pid: u32) {
        let Some(read) = self.input_read else { return };
        let p = self.procs.entry(pid).or_default();
        if p.input_seen < read {
            p.input_seen = read;
            p.input_waiting = Some(read);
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
        let Some((pid, chain, start, runtime_present)) = self.presents.get_mut(&id).map(|p| {
            p.ready = Some(ts);
            (p.pid, p.chain, p.start, p.runtime_present)
        }) else {
            return;
        };
        // PresentMon's Ms Render Present Latency: Present() call to GPU work complete. Kernel
        // presents (Vulkan/OpenGL) have no Present() call time to measure from.
        if runtime_present && ts >= start {
            let c = self.procs.entry(pid).or_default().chains.entry(chain).or_default();
            c.present_to_gpu.push_back((ts, (ts - start) as f64 / TICKS_PER_MS));
            trim_pairs(&mut c.present_to_gpu, ts);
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
        self.layers.retain(|_, (_, id)| presents.contains_key(id));
        let now = self.now;
        self.present_tags.retain(|_, (at, _)| now - *at < TICKS_PER_SEC);
        self.flip_tags.retain(|_, tags| {
            tags.retain(|t| now - t.1 < TICKS_PER_SEC);
            !tags.is_empty()
        });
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
        self.open_calls.retain(|_, call| presents.contains_key(&call.id));
        for p in self.procs.values_mut() {
            p.chains.retain(|_, c| c.presents.back().is_some_and(|&t| t >= cutoff));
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
            p.gpu_frame_from = ts;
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
            p.gpu_frame += (ts - p.gpu_frame_from).max(0);
            p.gpu_busy.push_back((ts, ts - p.gpu_run_start));
            trim_pairs(&mut p.gpu_busy, ts);
        }
    }

    /// The GPU is done with this present's frame: the process's GPU time since the last frame was done
    /// is this frame's. Work still running is split here, as PresentMon does. Several events can say so,
    /// the first counts.
    fn finish_gpu_frame(&mut self, id: u64, ts: i64) {
        let Some(pres) = self.presents.get_mut(&id).filter(|p| !p.gpu_done) else { return };
        pres.gpu_done = true;
        let Some(p) = self.procs.get_mut(&pres.pid) else { return };
        let mut busy = std::mem::take(&mut p.gpu_frame);
        if p.gpu_running > 0 {
            busy += (ts - p.gpu_frame_from).max(0);
            p.gpu_frame_from = ts;
        }
        if busy > 0 {
            let ms = busy as f64 / TICKS_PER_MS;
            pres.gpu_busy = Some(ms);
            let c = p.chains.entry(pres.chain).or_default();
            c.gpu_frames.push_back((ts, ms));
            trim_pairs(&mut c.gpu_frames, ts);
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
                        let id = self.new_present(pid, tid, 0, ts, false);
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
                if let Some(pres) = self.shown_by_seq(seq) {
                    self.finish_gpu_frame(pres, ts);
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
                    self.finish_gpu_frame(pres, ts);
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
                // Waiting statuses get their screen time from the vsync or hsync event: the flip can come
                // milliseconds before the frame is on screen. Anything else is on screen now.
                let waits = matches!(status, Some(FLIP_WAIT_VSYNC | FLIP_WAIT_HSYNC | FLIP_WAIT_PASSIVE | FLIP_WAIT_POST));
                // The driver may still hold the flip back (see `nv_flip_request`). Taken for a flip of
                // any process, or it would be left for the thread's next one.
                let delay = if waits { 0 } else { self.take_flip_delay(tid) };
                if let Some(pres) = self.present_by_seq(seq) {
                    self.finish_gpu_frame(pres, ts);
                    if !waits {
                        self.presents.get_mut(&pres)?.flip_delay = delay;
                        self.set_screen(pres, ts + delay);
                    }
                }
            }
            DxgkEvent::VsyncDpc { seq } => self.screen_by_seq(seq, ts),
            DxgkEvent::FlipPlanes { seq, planes } => self.flip_planes(seq, planes),
            DxgkEvent::SyncDpcMpo { seqs, multi } => {
                for seq in seqs {
                    // The plain vsync event usually came first and set the screen time already.
                    if multi
                        && let Some(p) = self.shown_by_seq(seq).and_then(|pres| self.presents.get_mut(&pres))
                        && matches!(p.mode, Mode::IndependentFlip | Mode::Composed)
                    {
                        p.mode = Mode::MpoFlip;
                    }
                    self.screen_by_seq(seq, ts);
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
        match marker {
            // This frame took the latest input.
            PC_LATENCY_PING => {
                if let Some(input) = p.last_input.take() {
                    p.pings.push_back((frame, input));
                    if p.pings.len() > 64 {
                        p.pings.pop_front();
                    }
                }
            }
            // With frame generation another thread presents, and marks its presents itself.
            OUT_OF_BAND_PRESENT_START => {
                p.pcl_out_of_band = true;
                p.pcl_pending = Some(frame);
            }
            PRESENT_START if !p.pcl_out_of_band => p.pcl_pending = Some(frame),
            _ => {}
        }
        if marker > PRESENT_END {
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
        if marker == PRESENT_START && let Some(start) = sim_start {
            p.latency.push_back((ts, (ts - start) as f64 / TICKS_PER_MS));
            trim_pairs(&mut p.latency, ts);
        }
        while p.frames.len() > 256 {
            p.frames.pop_first();
        }
    }
}

/// How many presents tell whether frame generation runs, and how old (100 ns units) the last of them must be, so
/// that the markers of its frame are in.
const GENERATING_RUN: usize = 12;
const GENERATING_AGE: i64 = TICKS_PER_SEC / 10;

/// Whether frame generation made some of the last `presents` (sorted), by how many simulation starts (one per real
/// frame) came with them, and since when at the latest. By frames rather than by time, so a hitch changes nothing;
/// None while there are too few, or the count is in between.
fn generating(presents: &[i64], sims: &VecDeque<i64>, now: i64) -> Option<(bool, i64)> {
    let known = &presents[..presents.partition_point(|&t| t <= now - GENERATING_AGE)];
    let run = known.last_chunk::<{ GENERATING_RUN + 1 }>()?;
    let real = sims.iter().filter(|&&t| t > run[0] && t <= run[GENERATING_RUN]).count();
    let on = match real {
        // Queued frames still come out while the game itself hangs. Without any marker for a second there is no
        // telling real frames from others: none are generated, as far as is known.
        0 if sims.iter().any(|&t| t > run[0] - TICKS_PER_SEC) => return None,
        0 | 10.. => false,
        1..=7 => true,
        _ => return None,
    };
    Some((on, run[GENERATING_RUN / 2]))
}

/// Where the stats window starts: a second ago, or earlier while frames are few (see `SLOW_WINDOW`), right
/// after a present, so that whole frames are counted.
fn window_start(presents: &VecDeque<i64>, now: i64) -> i64 {
    let recent = now - WINDOW;
    let start = match presents.iter().rev().nth(SLOW_FRAMES) {
        Some(&before) => before + 1,
        None => presents.front().copied().unwrap_or(recent),
    };
    start.clamp(now - SLOW_WINDOW, recent)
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
    /// Without Reflex, the share of the time (0 to 1) the game's busiest thread was running, once
    /// known (see `Stats::apply_thread_load`).
    pub thread_share: Option<f64>,
    /// "game thread", "render thread", "present" (the slowest parallel span), "serial" (spans summed)
    /// or "present timing" (no Reflex: the gap between present calls).
    pub limiter: String,
    pub sim: f64,
    pub submit: f64,
    pub present: f64,
    pub overlapped: u32,
    pub pairs: u32,
}

/// One present as the frame log writes it. Times are in 100 ns units since 1601, durations in ms.
#[cfg(any(debug_assertions, test))]
pub struct LoggedFrame {
    pub start: i64,
    pub chain: u64,
    pub runtime: &'static str,
    pub mode: &'static str,
    pub screen: Option<i64>,
    pub in_present: Option<f64>,
    pub render_present: Option<f64>,
    pub to_screen: Option<f64>,
    pub flip_delay: f64,
    pub cpu_busy: Option<f64>,
    pub gpu_busy: Option<f64>,
    pub pc_latency: Option<f64>,
    pub anim_error: Option<f64>,
    pub reflex_frame: Option<u64>,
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
    /// Whether frame generation runs right now, and since when at the latest (see `generating`).
    pub generating: Option<(bool, i64)>,
    /// Whose frame generation the frames are tagged with ("XeSS", "FSR" or "AFMF"), while generated ones come.
    pub generator: Option<&'static str>,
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
    /// Input to on screen, ms (games with Reflex), as NVIDIA defines PC latency.
    pub pc_latency_ms: Option<f64>,
    /// The estimate of input latency for games without Reflex: input read to on screen, ms, from the latest inputs (see
    /// `input_estimate`).
    pub input_latency_ms: Option<f64>,
    /// Mean absolute animation error over the last second, ms; None without screen times.
    pub anim_error_ms: Option<f64>,
    /// Presented frames of the last second that never reached the screen (only counted while frames
    /// are being displayed).
    pub dropped: usize,
    /// Windows dropped tracing events in the last seconds: frames are missing from all of this.
    pub lost: bool,
    /// SyncInterval of the game's latest present, and whether it allowed tearing.
    pub sync_interval: Option<u32>,
    pub allow_tearing: bool,
    /// The refresh rate of the game's monitor, where the caller knows it (see `at_refresh`).
    pub refresh_hz: Option<f64>,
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
        self.verdict_after(None)
    }

    /// The same for a reader who sees `shown` now. An answer is left later than it is reached, or a game
    /// that runs on the line between two would go back and forth: "CPU bound" holds until the GPU takes as
    /// long as the CPU, and a cap until the GPU is busy for 85% of a frame.
    pub fn verdict_after(&self, shown: Option<&str>) -> Option<&'static str> {
        let idle = if matches!(shown, Some("vsync" | "frame cap")) { 0.85 } else { 0.75 };
        let over = |bound: &str| if shown == Some(bound) { 1.0 } else { 1.15 };
        let cpu = self.cpu.as_ref()?.ms;
        if self.gpu_ms <= 0.0 {
            return None;
        }
        let frame_ms = match self.real_fps {
            Some(real) if real > 0 => 1000.0 / real as f64,
            _ => self.present_avg_ms,
        };
        // Nothing holds a game under 15 fps on purpose: then it is loading or compiling shaders.
        let gpu_idle = frame_ms > 0.0 && frame_ms < 1000.0 / 15.0 && self.gpu_ms < frame_ms * idle;
        // With vsync on (a sync interval of 1 or more) an idle GPU is the display's pacing: say so. Below the
        // display's own rate something else holds the game, and the rules for a cap apply.
        let vsync = self.sync_interval.is_some_and(|i| i > 0) && !self.allow_tearing && self.at_refresh();
        // With frame generation the rate a limiter holds is the presented one (an external limiter such as
        // RTSS caps what is presented), while the real frames land on round numbers by chance (72 of 144).
        let framegen = self.frame_gen_ratio().is_some_and(|r| r > 1.05);
        let pace_ms = if framegen && self.present_avg_ms > 0.0 { self.present_avg_ms } else { frame_ms };
        Some(if gpu_idle && vsync {
            "vsync"
        } else if gpu_idle && ((cpu < frame_ms * idle && !self.cpu_waits()) || (on_common_cap(1000.0 / pace_ms) && self.held())) {
            "frame cap"
        } else if self.gpu_ms > cpu * over("GPU bound") {
            "GPU bound"
        } else if cpu > self.gpu_ms * over("CPU bound") {
            "CPU bound"
        } else {
            "balanced"
        })
    }

    /// Whether frames are presented as fast as the display takes them: at its refresh rate (every second or third
    /// one with a longer sync interval), or just under it where Reflex holds a game inside the VRR range.
    /// True where the refresh rate is not known.
    fn at_refresh(&self) -> bool {
        let (Some(hz), Some(interval)) = (self.refresh_hz, self.sync_interval.filter(|&i| i > 0)) else { return true };
        if self.present_avg_ms <= 0.0 {
            return true;
        }
        let rate = 1000.0 / self.present_avg_ms;
        let near = |target: f64| (rate - target).abs() <= target * 0.015;
        // Windows leaves the decimals out: it says 59 for a display at 59.94 (60 / 1.001).
        [hz, (hz + 1.0) / 1.001].into_iter().any(|hz| {
            let full = hz / f64::from(interval);
            near(full) || near(full - full * full / 3600.0)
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

    /// Whether something holds the rate: the frames look it, or no thread of the game works all the time.
    fn held(&self) -> bool {
        self.pinned() || self.cpu_waits()
    }

    /// Whether even the game's busiest thread spends a good part of each frame waiting. On its own that
    /// is no proof of a cap: threads that take turns can fill a frame with none of them always busy.
    fn cpu_waits(&self) -> bool {
        self.cpu.as_ref().and_then(|c| c.thread_share).is_some_and(|s| s < 0.85)
    }

    /// Takes the waiting out of the CPU time of a game without Reflex, whose gap between presents also
    /// holds the time a frame limiter sleeps: no frame needs more than its busiest thread ran. The
    /// thread time is an average, so the frames' own times all shrink by the same factor.
    pub fn apply_thread_load(&mut self, share: f64) {
        let Some(c) = self.cpu.as_mut().filter(|c| c.limiter == "present timing") else { return };
        // With tagged generated frames among the presents, the thread's time is per frame of the game's own.
        let frame = match self.real_fps {
            Some(real) if self.generator.is_some() && real > 0 => 1000.0 / real as f64,
            _ => self.present_avg_ms,
        };
        let ran = share * frame;
        if ran <= 0.0 || ran >= c.ms {
            return;
        }
        let k = ran / c.ms;
        c.ms = ran;
        c.thread_share = Some(share);
        for p in &mut self.frame_pts.cpu {
            p.1 *= k;
        }
    }

    /// The frame rate the game is held to, when the verdict is "frame cap" and the rate sits on a
    /// common cap (a refresh rate or a usual limiter setting).
    pub fn cap_fps(&self, verdict: Option<&str>) -> Option<f64> {
        // Vsync is told by the sync interval; a limiter must also look held (see `held`).
        match verdict {
            Some("vsync") => {}
            Some("frame cap") if self.held() => {}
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
        // Of a few frames a second the ratio is chance.
        self.real_fps.filter(|&r| r > 0 && self.presented_fps >= 10).map(|r| self.presented_fps as f64 / r as f64)
    }
}

/// Locks the state; a panic in another thread does not stop the statistics.
fn lock(state: &Mutex<State>) -> MutexGuard<'_, State> {
    state.lock().unwrap_or_else(|e| e.into_inner())
}

/// Whose frame generation a frame type names; None for the game's own frames (and repeats of them).
fn frame_gen_kind(kind: u8) -> Option<&'static str> {
    match kind {
        50 => Some("XeSS"),
        100 => Some("AFMF"),
        101 => Some("FSR"),
        _ => None,
    }
}

/// An Intel-PresentMon frame type event.
#[derive(Debug, PartialEq)]
enum FrameTag {
    /// Sent on the presenting thread right before the Present call of the frame.
    Present { kind: u8 },
    /// Sent by a driver that flips frames itself. `at`: the screen time (performance counter), if it says one.
    Flip { layer: u64, present_id: u64, kind: u8, at: Option<u64> },
}

/// A display layer's key: the video output and the plane on it.
fn layer_key(source: u32, layer: u32) -> u64 {
    u64::from(source) << 32 | u64::from(layer)
}

/// Reads a frame tag from its packed fields; another size or version is not read.
fn read_frame_tag(id: u16, version: u8, data: &[u8]) -> Option<FrameTag> {
    let u32_at = |o: usize| u32::from_ne_bytes(data[o..o + 4].try_into().unwrap());
    let u64_at = |o: usize| u64::from_ne_bytes(data[o..o + 8].try_into().unwrap());
    match (id, version, data.len()) {
        // FrameId, FrameType (and in version 1 the game's frame id).
        (PRESENT_FRAME_TYPE, 0, 5) | (PRESENT_FRAME_TYPE, 1, 9) => Some(FrameTag::Present { kind: data[4] }),
        // VidPnSourceId, LayerIndex, PresentId, FrameType (and in version 1 the screen time).
        (FLIP_FRAME_TYPE, 0, 17) | (FLIP_FRAME_TYPE, 1, 25) => {
            let at = (version == 1).then(|| u64_at(17));
            Some(FrameTag::Flip { layer: layer_key(u32_at(0), u32_at(4)), present_id: u64_at(8), kind: data[16], at })
        }
        _ => None,
    }
}

fn on_frame_tag(state: Arc<Mutex<State>>) -> impl FnMut(&EventRecord, &SchemaLocator) + Send + Sync + 'static {
    move |rec: &EventRecord, _: &SchemaLocator| {
        let Some(tag) = read_frame_tag(rec.event_id(), rec.version(), unsafe { event_user_data(rec) }) else { return };
        let ts = rec.raw_timestamp();
        match tag {
            FrameTag::Present { kind } => {
                let mut s = lock(&state);
                s.arrived(ts);
                s.present_tags.insert(rec.thread_id(), (ts, kind));
            }
            FrameTag::Flip { layer, present_id, kind, at } => {
                // A screen time of zero is a frame made but never shown.
                if at == Some(0) {
                    return;
                }
                let at = at.map_or(ts, from_qpc);
                if (at - ts).abs() > TICKS_PER_SEC {
                    return;
                }
                let mut s = lock(&state);
                s.arrived(ts);
                s.flip_tag(layer, present_id, at, kind);
            }
        }
    }
}

/// A property of an event by name, arrays whole, as its bytes.
fn property(rec: &EventRecord, name: &str) -> Option<Vec<u8>> {
    use windows::Win32::System::Diagnostics::Etw::{PROPERTY_DATA_DESCRIPTOR, TdhGetProperty, TdhGetPropertySize};
    let name: Vec<u16> = name.encode_utf16().chain([0]).collect();
    let which = [PROPERTY_DATA_DESCRIPTOR { PropertyName: name.as_ptr() as u64, ArrayIndex: u32::MAX, Reserved: 0 }];
    let raw = event_record_raw(rec);
    let mut size = 0u32;
    if unsafe { TdhGetPropertySize(raw, None, &which, &mut size) } != 0 {
        return None;
    }
    let mut data = vec![0u8; size as usize];
    (unsafe { TdhGetProperty(raw, None, &which, &mut data) } == 0).then_some(data)
}

/// MMIOFlipMultiPlaneOverlay3: the driver's present id per plane of a flip. Its arrays are as long as the
/// planes, so its fields are asked for by name. Older versions lack them.
fn read_flip_planes(rec: &EventRecord) -> Option<DxgkEvent> {
    if rec.version() < 8 {
        return None;
    }
    let u32s = |b: Vec<u8>| -> Vec<u32> { b.as_chunks::<4>().0.iter().map(|c| u32::from_ne_bytes(*c)).collect() };
    let source = *u32s(property(rec, "VidPnSourceId")?).first()?;
    let seq = *u32s(property(rec, "FlipSubmitSequence")?).first()?;
    let ids = property(rec, "PresentId")?;
    let layers = u32s(property(rec, "LayerIndex")?);
    let planes = ids.as_chunks::<8>().0.iter().zip(layers).map(|(id, layer)| (layer_key(source, layer), u64::from_ne_bytes(*id))).collect();
    Some(DxgkEvent::FlipPlanes { seq, planes })
}

/// Handles present calls: the `starts` and `stops` event ids of one graphics runtime.
fn on_present(state: Arc<Mutex<State>>, starts: &'static [u16], stops: &'static [u16], runtime: &'static str) -> impl FnMut(&EventRecord, &SchemaLocator) + Send + Sync + 'static {
    move |rec: &EventRecord, _: &SchemaLocator| {
        let id = rec.event_id();
        let (start, stop) = (starts.contains(&id), stops.contains(&id));
        if !start && !stop {
            return;
        }
        let ts = rec.raw_timestamp();
        let (pid, tid) = (rec.process_id(), rec.thread_id());
        // Start: the swap chain, the flags and (DXGI) the sync interval. Stop: the result.
        let data = unsafe { event_user_data(rec) };
        let u32_at = |o: usize| data.get(o..o + 4).map(|b| u32::from_ne_bytes(b.try_into().unwrap()));
        if stop {
            let mut s = lock(&state);
            s.arrived(ts);
            s.present_returned(tid, ts, u32_at(0).unwrap_or(0));
            return;
        }
        let pointer = pointer_size(rec);
        let chain = match pointer {
            4 => u32_at(0).map(u64::from),
            _ => data.get(..8).map(|b| u64::from_ne_bytes(b.try_into().unwrap())),
        }
        .unwrap_or(0);
        let flags = u32_at(pointer).unwrap_or(0);
        let stack = present_stack(rec);
        let mut s = lock(&state);
        s.arrived(ts);
        // A test only asks whether the window can be seen: nothing is presented.
        if runtime == "DXGI" && flags & DXGI_PRESENT_TEST != 0 {
            s.open_calls.remove(&tid);
            return;
        }
        s.runtime_present(pid, tid, chain, ts, runtime);
        if runtime == "DXGI" && let Some(interval) = u32_at(pointer + 4) {
            let sync = (interval, flags & DXGI_PRESENT_ALLOW_TEARING != 0);
            s.procs.entry(pid).or_default().chains.entry(chain).or_default().sync = Some(sync);
        }
        let p = s.procs.entry(pid).or_default();
        p.present_tids.push_back((ts, tid));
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
        // "PCLStatsInput", or "ReflexStatsInput" from older versions: the player's input arrived.
        if rec.event_name().ends_with("StatsInput") {
            let mut s = lock(&state);
            s.arrived(rec.raw_timestamp());
            s.procs.entry(rec.process_id()).or_default().last_input = Some(rec.raw_timestamp());
            return;
        }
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

/// The NVIDIA driver's flip announcement: the flip's number, its display, and when it is to show
/// (performance counter). The driver registers no description of the event, so Windows can't name its
/// fields: this is where they are on current drivers. Another size or version is not read.
fn read_flip_request(data: &[u8], version: u8) -> Option<(u64, u32, u64)> {
    if data.len() != 44 || version != 0 {
        return None;
    }
    let u64_at = |o: usize| u64::from_ne_bytes(data[o..o + 8].try_into().unwrap());
    Some((u64_at(0), u32::from_ne_bytes(data[24..28].try_into().unwrap()), u64_at(16)))
}

/// Handles the NVIDIA display driver's flip announcements.
fn on_nv(state: Arc<Mutex<State>>) -> impl FnMut(&EventRecord, &SchemaLocator) + Send + Sync + 'static {
    move |rec: &EventRecord, _: &SchemaLocator| {
        if rec.event_id() != NV_FLIP_REQUEST {
            return;
        }
        let Some((flip, head, at)) = read_flip_request(unsafe { event_user_data(rec) }, rec.version()) else { return };
        let (at, ts) = (from_qpc(at), rec.raw_timestamp());
        // Not a time near the event: a driver that moved its fields. Better no correction than a wrong one.
        if (at - ts).abs() > TICKS_PER_SEC {
            return;
        }
        let mut s = lock(&state);
        s.arrived(ts);
        s.nv_flip_request(rec.thread_id(), head, flip, at, ts);
    }
}

/// A performance counter value as event time (100 ns units since 1601).
fn from_qpc(at: u64) -> i64 {
    use windows::Win32::System::Performance::{QueryPerformanceCounter, QueryPerformanceFrequency};
    use windows::Win32::System::SystemInformation::GetSystemTimePreciseAsFileTime;
    let (mut now, mut freq) = (0i64, 0i64);
    let ft = unsafe {
        let _ = QueryPerformanceCounter(&mut now);
        let _ = QueryPerformanceFrequency(&mut freq);
        GetSystemTimePreciseAsFileTime()
    };
    let system = (((ft.dwHighDateTime as u64) << 32) | ft.dwLowDateTime as u64) as i64;
    system + ((at as i64 - now) as i128 * TICKS_PER_SEC as i128 / freq.max(1) as i128) as i64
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
        } else if id == VSYNC_DPC_MPO || id == HSYNC_DPC_MPO {
            read_sync_dpc(unsafe { event_user_data(rec) }, pointer_size(rec))
        } else if id == MMIO_FLIP_MPO3 {
            // Older versions say nothing that is wanted: no parse error.
            if rec.version() < 8 {
                return;
            }
            read_flip_planes(rec)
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
                Provider::by_guid(PMON)
                    .any(PMON_FRAME_TYPES)
                    .level(4)
                    .add_filter(EventFilter::ByEventIds(vec![PRESENT_FRAME_TYPE, FLIP_FRAME_TYPE]))
                    .add_callback(on_frame_tag(state.clone()))
                    .build(),
            )
            .enable(Provider::by_guid(NVDD).add_filter(EventFilter::ByEventIds(vec![NV_FLIP_REQUEST])).add_callback(on_nv(state.clone())).build())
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

    /// Statistics for one process over the last second (longer while frames are few, see `SLOW_WINDOW`), or None if it has sent no frame events.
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
        st.lost = lost_recently;
        Some(st)
    }

    /// Whether the session lost events in the last 5 s (logged when it happens): long enough to read the
    /// notice, and for the second of statistics it spoiled to pass.
    fn lost_recently(&self, ask: bool) -> bool {
        let mut lost = self.lost.lock().unwrap_or_else(|e| e.into_inner());
        let now_lost = if ask { query_session(&self.session).ok().map(|p| p.EventsLost as u64 + p.RealTimeBuffersLost as u64) } else { None };
        if let Some(now_lost) = now_lost.filter(|&n| n > lost.0) {
            startup_log("collector", &format!("events lost: {} (Windows' session buffers were full)", now_lost - lost.0));
            *lost = (now_lost, Some(std::time::Instant::now()));
        }
        lost.1.is_some_and(|t| t.elapsed() < std::time::Duration::from_secs(5))
    }

    /// The frames `pid` presented after `after`, oldest first, once each has had a second to reach the
    /// screen, for the frame log.
    #[cfg(any(debug_assertions, test))]
    pub fn frames_since(&self, pid: u32, after: i64) -> Vec<LoggedFrame> {
        lock(&self.state).frames_since(pid, after)
    }

    /// Diagnostic lines (event counts, flip statuses, Reflex markers). Resets the per-interval counters.
    pub fn debug_text(&self, pid: u32) -> String {
        let mut s = lock(&self.state);
        s.debug_text(pid)
    }
}

/// The latency of the latest inputs (screen time, ms): the mean of the middle half, so that a few odd ones don't move it.
fn input_estimate(inputs: &VecDeque<(i64, f64)>, now: i64) -> Option<f64> {
    inputs.back().filter(|i| now - i.0 <= INPUT_IDLE)?;
    let mut ms: Vec<f64> = inputs.iter().filter(|i| now - i.0 <= INPUT_AGE).map(|i| i.1).collect();
    if ms.len() < INPUT_FEWEST {
        return None;
    }
    ms.sort_unstable_by(f64::total_cmp);
    let odd = ms.len().div_ceil(4);
    let middle = &ms[odd..ms.len() - odd];
    Some(middle.iter().sum::<f64>() / middle.len() as f64)
}

impl State {
    fn stats(&self, pid: u32, detail: bool) -> Option<Stats> {
        let p = self.procs.get(&pid)?;
        let none = Chain::default();
        let c = p.chains.get(&p.main).unwrap_or(&none);
        let now = self.now;
        let from = window_start(&c.presents, now);
        // A count over the window as a rate; one frame is never rounded down to none.
        let secs = (now - from) as f64 / TICKS_PER_SEC as f64;
        let per_sec = |n: usize| ((n as f64 / secs).round() as usize).max(n.min(1));

        let mut recent: Vec<i64> = c.presents.iter().copied().filter(|&t| t >= from).collect();
        // Events can arrive slightly out of order (they are buffered per processor): the gaps between
        // presents are only right with the times in order.
        recent.sort_unstable();
        let gaps: Vec<f64> = timed_gaps(&recent).iter().map(|g| g.1).collect();
        // Each frame with its time, also when it began before the window: a hitch of over a second must not go
        // missing. A longer halt is no frame.
        let mut ends: Vec<i64> = c.presents.iter().copied().filter(|&t| t >= from - SLOW_WINDOW).collect();
        ends.sort_unstable();
        // Frame tags say outright what is generated; without any, the Reflex markers tell (see `generating`).
        let tagged = c.generated.iter().copied().filter(|&t| t >= from).count();
        let extra = c.driver_flips.iter().filter(|f| f.1 && f.0 >= from).count();
        let first_tagged = c.generated.iter().copied().chain(c.driver_flips.iter().filter(|f| f.1).map(|f| f.0)).filter(|&t| t >= from).min();
        let generating = match first_tagged {
            Some(since) => Some((true, since)),
            None if c.generator.is_some() => Some((false, from)),
            None => generating(&ends, &p.sim_starts, now),
        };
        // Frames on screen: the flips Windows reports, and those only the driver's tags know of.
        let mut on_screen: Vec<i64> = c.displayed.iter().copied().collect();
        on_screen.sort_unstable();
        for &(at, _) in &c.driver_flips {
            let i = on_screen.partition_point(|&t| t <= at - SAME_FLIP);
            if on_screen.get(i).is_none_or(|&t| t >= at + SAME_FLIP) {
                on_screen.insert(i, at);
            }
        }
        let mut present_gaps = timed_gaps(&ends);
        present_gaps.retain(|&(end, ms)| end >= from && ms < SLOW_WINDOW as f64 / TICKS_PER_MS);
        let mut real = p.sim_starts.iter().filter(|&&t| t >= from).count();
        if real == 0 && tagged + extra > 0 {
            real = recent.len() - tagged.min(recent.len());
        }

        let shown: Vec<i64> = on_screen.iter().copied().filter(|&t| t >= from).collect();
        let dgaps: Vec<f64> = shown.windows(2).map(|w| (w[1] - w[0]) as f64 / TICKS_PER_MS).collect();
        // Frame times for the graph: displayed frames over `GRAPH_WINDOW`, or presents if none were displayed.
        let graph_from = now - GRAPH_WINDOW;
        let mut graph_src: Vec<i64> = on_screen.iter().copied().filter(|&t| t >= graph_from).collect();
        if graph_src.len() < 2 {
            graph_src = c.presents.iter().copied().filter(|&t| t >= graph_from).collect();
        }
        graph_src.sort_unstable();
        let frame_times = timed_gaps(&graph_src);
        let mut modes: BTreeMap<Mode, usize> = BTreeMap::new();
        let mut newest_shown: Option<i64> = None;
        let mut undisplayed: Vec<i64> = Vec::new();
        for pr in self.presents.values().filter(|pr| pr.pid == pid && pr.chain == p.main) {
            if pr.start >= from {
                *modes.entry(pr.mode).or_default() += 1;
            }
            if pr.screen.is_some() {
                newest_shown = newest_shown.max(Some(pr.start));
            } else if pr.start >= from && !pr.unseen {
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
            CpuStats { ms, thread_share: None, limiter: limiter.to_string(), sim, submit: part(1), present: part(2), overlapped, pairs }
        });
        // Without Reflex: PresentMon's CPU busy (previous present returned -> this present called).
        // It also counts time an in-game frame limiter sleeps on the CPU (see `apply_thread_load`).
        let busy: Vec<f64> = c.cpu_busy.iter().filter(|&&(t, _)| t >= from).map(|&(_, ms)| ms).collect();
        let cpu = cpu.or_else(|| {
            (!busy.is_empty()).then(|| CpuStats {
                ms: avg(&busy),
                thread_share: None,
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
        let to_screen: Vec<f64> = c.to_screen.iter().filter(|&&(t, _)| t >= from).map(|&(_, ms)| ms).collect();
        let present_to_gpu: Vec<f64> = c.present_to_gpu.iter().filter(|&&(t, _)| t >= from).map(|&(_, ms)| ms).collect();
        let pts = |q: &VecDeque<(i64, f64)>| -> Vec<(i64, f64)> {
            let mut v: Vec<(i64, f64)> = q.iter().copied().filter(|&(t, _)| t >= from).collect();
            v.sort_by_key(|x| x.0);
            v
        };
        let frame_pts = FramePts {
            sim: pts(&p.spans[0]),
            submit: pts(&p.spans[1]),
            scanout: pts(&c.to_screen),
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
                _ => pts(&c.cpu_busy),
            },
            gpu: pts(&c.gpu_frames),
        };
        Some(Stats {
            presented_fps: per_sec(recent.len() + extra),
            present_avg_ms: avg(&gaps),
            present_p99_ms: p99(gaps),
            real_fps: (real > 0).then(|| per_sec(real)),
            generating,
            generator: c.generator.filter(|_| tagged + extra > 0),
            reflex_seen: self.pcl_events > 0,
            displayed_fps: per_sec(shown.len()),
            display_avg_ms: avg(&dgaps),
            display_p99_ms: p99(dgaps),
            modes,
            gpu_busy_pct: busy_ms / (secs * 1000.0) * 100.0,
            gpu_ms,
            cpu,
            latency_ms: (!lat.is_empty()).then(|| avg(&lat)),
            render_present_ms: (!present_to_gpu.is_empty()).then(|| avg(&present_to_gpu)),
            to_screen_ms: (!to_screen.is_empty()).then(|| avg(&to_screen)),
            anim_error_ms: {
                let v: Vec<f64> = c.anim.iter().filter(|&&(t, _)| t >= from).map(|&(_, e)| e.abs()).collect();
                (!v.is_empty()).then(|| avg(&v))
            },
            // Frames of the last second the screen skipped, as PresentMon counts them: never displayed,
            // although a later frame of the game already was. A frame still on its way, or one whose
            // screen time is simply not known yet, is not counted. Only while frames are displayed.
            dropped: match newest_shown {
                Some(newest) if !shown.is_empty() => per_sec(undisplayed.iter().filter(|&&s| s < newest).count()),
                _ => 0,
            },
            refresh_hz: None,
            sync_interval: c.sync.map(|s| s.0),
            allow_tearing: c.sync.is_some_and(|s| s.1),
            lost: false,
            pc_latency_ms: {
                let v: Vec<f64> = p.pc_latency.iter().filter(|&&(t, _)| t >= from).map(|&(_, ms)| ms).collect();
                (!v.is_empty()).then(|| avg(&v))
            },
            input_latency_ms: input_estimate(&c.input_lat, now),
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

    #[cfg(any(debug_assertions, test))]
    fn frames_since(&self, pid: u32, after: i64) -> Vec<LoggedFrame> {
        let ms = |from: i64, to: i64| (to - from) as f64 / TICKS_PER_MS;
        let until = self.now - TICKS_PER_SEC;
        let runtime = self.procs.get(&pid).map_or("", |p| p.runtime);
        let mut frames: Vec<LoggedFrame> = self
            .presents
            .values()
            .filter(|p| p.pid == pid && p.start > after && p.start <= until)
            .map(|p| LoggedFrame {
                start: p.start,
                chain: p.chain,
                runtime,
                mode: p.mode.name(),
                screen: p.screen,
                in_present: p.stop.map(|t| ms(p.start, t)),
                render_present: p.ready.map(|t| ms(p.start, t)),
                to_screen: p.screen.map(|t| ms(p.start, t)),
                flip_delay: p.flip_delay as f64 / TICKS_PER_MS,
                cpu_busy: p.cpu_busy,
                gpu_busy: p.gpu_busy,
                pc_latency: p.pc_latency,
                anim_error: p.anim,
                reflex_frame: p.pcl_frame,
            })
            .collect();
        frames.sort_by_key(|f| f.start);
        frames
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
            .map(|(&pid, p)| (pid, p.chains.get(&p.main).map_or(0, |c| c.presents.iter().filter(|&&t| t >= from).count())))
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
    use proptest::prelude::*;
    fn stats(present_avg_ms: f64, gpu_ms: f64, cpu_ms: f64) -> Stats {
        Stats {
            presented_fps: (1000.0 / present_avg_ms) as usize,
            present_avg_ms,
            present_p99_ms: present_avg_ms,
            real_fps: None,
            generating: None,
            generator: None,
            reflex_seen: false,
            displayed_fps: 0,
            display_avg_ms: 0.0,
            display_p99_ms: 0.0,
            modes: vec![],
            gpu_busy_pct: 0.0,
            gpu_ms,
            cpu: Some(CpuStats {
                ms: cpu_ms,
                thread_share: None,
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
            pc_latency_ms: None,
            input_latency_ms: None,
            anim_error_ms: None,
            dropped: 0,
            sync_interval: None,
            allow_tearing: false,
            refresh_hz: None,
            lost: false,
            frame_times: vec![],
            present_gaps: vec![],
            frame_pts: Default::default(),
            runtime: String::from("DXGI"),
            present_threads: Vec::new(),
            present_stacks: Vec::new(),
            images: Default::default(),
        }
    }

    const MS: i64 = 10_000;


    #[derive(Clone, Debug)]
    enum Event {
        /// A game, one of its threads and one of its swap chains.
        Present(u32, u32, u64),
        Returned(u32, bool),
        Flip(u32, u32),
        /// The flip this many before the latest is ready, or on screen.
        Ready(u32),
        Screen(u32),
        Wait(i64),
        Cleanup,
    }

    fn event() -> impl Strategy<Value = Event> {
        prop_oneof![
            6 => (1..3u32, 0..3u32, 0..2u64).prop_map(|(p, t, c)| Event::Present(p, p * 10 + t, c)),
            5 => (1..3u32, 0..3u32, proptest::bool::weighted(0.1)).prop_map(|(p, t, failed)| Event::Returned(p * 10 + t, failed)),
            5 => (1..3u32, 0..4u32).prop_map(|(p, t)| Event::Flip(p, p * 10 + t)),
            4 => (0..6u32).prop_map(Event::Ready),
            5 => (0..6u32).prop_map(Event::Screen),
            3 => (0..400 * MS).prop_map(Event::Wait),
            1 => (0..12 * TICKS_PER_SEC).prop_map(Event::Wait),
            1 => Just(Event::Cleanup),
        ]
    }

    proptest! {
        #![proptest_config(ProptestConfig { cases: 200, failure_persistence: None, ..Default::default() })]

        /// Whatever order the events come in: every frame is counted once, for its own game and swap chain, a flip
        /// finds the present it belongs to, and nothing is kept that points at a present long gone.
        #[test]
        fn frames_are_counted_once_in_any_order_of_events(events in proptest::collection::vec(event(), 1..150)) {
            let mut s = State::default();
            let (mut now, mut seq) = (100 * TICKS_PER_SEC, 100u32);
            // The frames there were: game, swap chain, start, id. And the calls that have not returned.
            let mut made: Vec<(u32, u64, i64, u64)> = Vec::new();
            let mut open: HashMap<u32, u64> = HashMap::new();
            // When which reached the screen.
            let mut shown: Vec<(u32, u64, i64)> = Vec::new();
            for event in events {
                now += MS / 10;
                s.arrived(now);
                match event {
                    Event::Present(pid, tid, chain) => {
                        let id = s.runtime_present(pid, tid, chain, now, "DXGI");
                        made.push((pid, chain, now, id));
                        open.insert(tid, id);
                    }
                    Event::Returned(tid, failed) => {
                        // One that was let go of long ago has nothing to take back.
                        let known = open.remove(&tid).filter(|id| s.presents.contains_key(id));
                        s.present_returned(tid, now, if failed { 0x887A_0005 } else { 0 });
                        if let Some(id) = known.filter(|_| failed) {
                            made.retain(|m| m.3 != id);
                        }
                    }
                    Event::Flip(pid, tid) => {
                        let want = s.present_for_flip_scan(pid, tid, now);
                        let id = s.present_for_flip(pid, tid, now);
                        prop_assert_eq!(id, want);
                        if let Some(id) = id {
                            seq += 1;
                            s.assign_seq(id, seq);
                        }
                    }
                    Event::Ready(back) => s.set_ready(seq - back, now),
                    Event::Screen(back) => {
                        let id = s.present_by_seq(seq - back);
                        s.screen_by_seq(seq - back, now);
                        if let Some(id) = id {
                            let p = &s.presents[&id];
                            prop_assert_eq!(p.screen, Some(now));
                            shown.push((p.pid, p.chain, now));
                        }
                    }
                    Event::Wait(ticks) => {
                        now += ticks;
                        s.arrived(now);
                    }
                    Event::Cleanup => {
                        s.cleanup();
                        // A swap chain that has not presented for 11 seconds is forgotten, with what it showed.
                        shown.retain(|f| s.procs[&f.0].chains.contains_key(&f.1));
                        let gone = |id: &u64| !s.presents.contains_key(id);
                        prop_assert!(!s.by_thread.values().any(gone) && !s.by_seq.values().flatten().any(gone));
                        prop_assert!(!s.unsequenced.values().flatten().any(gone) && !s.open_calls.values().any(|c| gone(&c.id)));
                    }
                }
                for pid in 1..3 {
                    let Some(p) = s.procs.get(&pid) else { continue };
                    for chain in 0..2 {
                        let of = |from: i64| made.iter().filter(|m| (m.0, m.1) == (pid, chain) && m.2 > from).map(|m| m.2).collect::<Vec<_>>();
                        let from = now - SLOW_WINDOW;
                        let counted: Vec<i64> = p.chains.get(&chain).map_or(vec![], |c| c.presents.iter().copied().filter(|t| *t > from).collect());
                        prop_assert_eq!(counted, of(from), "game {}, swap chain {}", pid, chain);
                        if let Some(c) = p.chains.get(&chain) {
                            let seen: Vec<i64> = c.displayed.iter().copied().filter(|t| *t > from).collect();
                            prop_assert_eq!(seen, shown.iter().filter(|s| (s.0, s.1) == (pid, chain) && s.2 > from).map(|s| s.2).collect::<Vec<_>>());
                        }
                    }
                    let st = s.stats(pid, true).unwrap();
                    let figures = [st.present_avg_ms, st.present_p99_ms, st.display_avg_ms, st.display_p99_ms, st.gpu_ms, st.gpu_busy_pct];
                    let latencies = [st.latency_ms, st.render_present_ms, st.to_screen_ms, st.pc_latency_ms];
                    prop_assert!(figures.into_iter().chain(latencies.into_iter().flatten()).all(|v| v.is_finite() && v >= 0.0), "{:?} {:?}", figures, latencies);
                    prop_assert!(st.present_gaps.iter().all(|g| g.1 > 0.0));
                }
            }
        }

        /// The limit named after any frame stays named while the frames stay the same: no blinking between two.
        #[test]
        fn a_limit_settles_at_once(frame in 2.0..60.0f64, gpu in 0.0..1.2f64, cpu in 0.0..1.2f64, sync in 0..2u32, seen in 0..5usize) {
            let mut st = stats(frame, frame * gpu, frame * cpu);
            st.sync_interval = Some(sync);
            let shown = [None, Some("vsync"), Some("frame cap"), Some("CPU bound"), Some("GPU bound")][seen];
            let next = st.verdict_after(shown);
            prop_assert_eq!(st.verdict_after(next), next, "from {:?}", shown);
        }
    }

    proptest! {
        #![proptest_config(ProptestConfig { failure_persistence: None, ..Default::default() })]

        /// All the time the GPU works goes to the frames, none of it twice, however its work overlaps and runs on past
        /// the end of a frame.
        #[test]
        fn gpu_time_is_shared_out_whole(steps in proptest::collection::vec((0..3u32, 1..20 * MS), 1..150)) {
            let mut s = State::default();
            let (mut now, mut running, mut busy) = (0, 0u32, 0);
            for (what, ticks) in steps {
                now += ticks;
                busy += if running > 0 { ticks } else { 0 };
                match what {
                    0 => { s.gpu_start(Some(42), now); running += 1; }
                    1 => { s.gpu_stop(Some(42), now); running = running.saturating_sub(1); }
                    _ => {
                        let id = s.new_present(42, 1, 0, now, true);
                        s.finish_gpu_frame(id, now);
                        s.finish_gpu_frame(id, now + MS);
                        let given: f64 = s.procs[&42].chains[&0].gpu_frames.iter().map(|f| f.1).sum();
                        prop_assert!((given - busy as f64 / TICKS_PER_MS).abs() < 1e-6, "{} of {} ms", given, busy as f64 / TICKS_PER_MS);
                    }
                }
            }
        }

        /// PC latency is the input's wait for the simulation, and that frame's own way to the screen.
        #[test]
        fn pc_latency_runs_from_the_input_to_the_screen(wait in 0..30 * MS, frames in proptest::collection::vec((5 * MS..80 * MS, any::<bool>()), 1..60)) {
            let mut s = State::default();
            for (n, (way, generated)) in frames.into_iter().enumerate() {
                let t = (n as i64 + 10) * 16 * MS;
                s.procs.entry(42).or_default().last_input = Some(t - wait);
                s.pcl(42, SIMULATION_START, n as u64, t);
                s.pcl(42, PC_LATENCY_PING, n as u64, t);
                s.pcl(42, PRESENT_START, n as u64, t + 5 * MS);
                let id = s.new_present(42, 1, 0, t + 5 * MS, true);
                s.set_screen(id, t + way);
                let got = s.presents[&id].pc_latency.unwrap();
                prop_assert!((got - (wait + way) as f64 / TICKS_PER_MS).abs() < 1e-6, "{}", got);
                if generated {
                    // One of these has no input of its own.
                    let id = s.new_present(42, 1, 0, t + 9 * MS, true);
                    s.set_screen(id, t + way + 4 * MS);
                    prop_assert_eq!(s.presents[&id].pc_latency, None);
                }
            }
        }

        /// Inputs taken at random between frames, some frames never shown: every frame on screen that answers one is
        /// timed from the newest input it could answer, and no input is timed twice.
        #[test]
        fn input_latency_runs_from_the_newest_input_to_the_first_frame_shown(frames in proptest::collection::vec((any::<bool>(), any::<bool>(), MS..15 * MS), 1..80)) {
            let mut s = State::default();
            let mut owed = None;
            let mut want = Vec::new();
            for (n, (input, shown, way)) in frames.into_iter().enumerate() {
                let t = (n as i64 + 10) * 16 * MS;
                if input {
                    s.apply_win32k(Win32kEvent::InputRead { ts: t - 3 * MS });
                    s.apply_win32k(Win32kEvent::InputTaken { pid: 42 });
                    owed = Some(t - 3 * MS);
                }
                // Another message of the same read is no new input.
                s.apply_win32k(Win32kEvent::InputTaken { pid: 42 });
                let id = s.new_present(42, 1, 0, t, true);
                if shown {
                    s.set_screen(id, t + way);
                    if let Some(read) = owed.take().filter(|read| t + way - read <= INPUT_LATEST) {
                        want.push((t + way, (t + way - read) as f64 / TICKS_PER_MS));
                    }
                }
            }
            let got: Vec<(i64, f64)> = s.procs[&42].chains[&0].input_lat.iter().copied().collect();
            let want = &want[want.len().saturating_sub(INPUT_SAMPLES)..];
            prop_assert_eq!(&got[..], want);
        }

        /// However long up to a quarter of the inputs took, the estimate stays among the others, and holds still between
        /// inputs until it goes.
        #[test]
        fn odd_inputs_do_not_move_the_estimate(usual in proptest::collection::vec(5.0..60.0f64, 3..24), odd in proptest::collection::vec(0.0..500.0f64, 0..8), at in any::<proptest::sample::Index>(), still in 0..2 * INPUT_IDLE) {
            let odd = &odd[..odd.len().min(usual.len() / 3)];
            let mut ms = usual.clone();
            let at = at.index(ms.len() + 1);
            ms.splice(at..at, odd.iter().copied());
            let inputs: VecDeque<(i64, f64)> = ms.into_iter().enumerate().map(|(i, ms)| (i as i64 * MS, ms)).collect();
            let last = inputs.back().unwrap().0;
            let shown = input_estimate(&inputs, last).unwrap();
            let (low, high) = usual.iter().fold((f64::MAX, 0.0f64), |(l, h), &v| (l.min(v), h.max(v)));
            prop_assert!(shown >= low - 1e-9 && shown <= high + 1e-9, "{} outside {} to {}", shown, low, high);
            prop_assert_eq!(input_estimate(&inputs, last + still), (still <= INPUT_IDLE).then_some(shown));
        }

        /// Frame generation going on and off, two to four frames for each real one, at any frame rate: once a change is
        /// fifteen frames old, and those are old enough to have their markers, it is seen, and stays seen.
        #[test]
        fn frame_generation_is_seen_within_a_few_frames(real in 5..40i64, runs in proptest::collection::vec((1..5i64, 15..80usize), 1..8)) {
            let (mut presents, mut sims, mut t) = (Vec::new(), VecDeque::new(), 10 * TICKS_PER_SEC);
            for (each, n) in runs {
                let changed = t;
                for _ in 0..n {
                    t += real * MS;
                    sims.push_back(t - 25 * MS);
                    presents.extend((0..each).map(|i| t + i * real * MS / each));
                    if t - changed >= 15 * real * MS + GENERATING_AGE {
                        prop_assert_eq!(generating(&presents, &sims, t).map(|g| g.0), Some(each > 1), "{} for each real one", each);
                    }
                }
            }
        }

        /// The side that clearly fills the frame is the one named, whatever was named before, and a rate that only looks
        /// like a cap is none.
        #[test]
        fn the_busy_side_is_the_limit(frame in 2.0..60.0f64, busy in 0.9..1.0f64, other in 0.05..0.7f64, sync in 0..2u32, seen in 0..5usize) {
            let shown = [None, Some("vsync"), Some("frame cap"), Some("CPU bound"), Some("GPU bound")][seen];
            let mut st = stats(frame, frame * busy, frame * other);
            st.sync_interval = Some(sync);
            prop_assert_eq!(st.verdict_after(shown), Some("GPU bound"));
            prop_assert_eq!(stats(frame, frame * other, frame * busy).verdict_after(shown), Some("CPU bound"));
        }

        /// Frames tagged as generated are told from the game's own at any mix, without a single Reflex marker.
        #[test]
        fn tagged_frames_split_into_real_and_generated(real in 2..30i64, each in 1..5i64, kind in prop_oneof![Just(50u8), Just(101u8)]) {
            let mut s = State::default();
            let start = 100 * TICKS_PER_SEC;
            let frames = 3 * TICKS_PER_SEC / (real * MS);
            for n in 0..frames {
                for i in 0..each {
                    let t = start + n * real * MS + i * real * MS / each;
                    s.arrived(t);
                    s.present_tags.insert(7, (t, if i == 0 { 1 } else { kind }));
                    s.runtime_present(42, 7, 0, t, "DXGI");
                    s.present_returned(7, t + MS / 10, 0);
                }
            }
            let st = s.stats(42, false).unwrap();
            let fps = st.real_fps.map(|r| (st.presented_fps as f64 / r as f64 - each as f64).abs());
            if each == 1 {
                prop_assert_eq!((st.real_fps, st.generator), (None, None));
            } else {
                prop_assert!(fps.is_some_and(|off| off < 0.2), "{:?} of {} for {}", st.real_fps, st.presented_fps, each);
                prop_assert_eq!(st.generator, frame_gen_kind(kind));
                prop_assert_eq!(st.generating.map(|g| g.0), Some(true));
                // The CPU's time is the game's own frames', not the gap to a generated one.
                prop_assert!((st.cpu.unwrap().ms - (real as f64 - 0.1)).abs() < 0.01);
            }
        }

        /// Whatever order the driver's tags, its flip and the vsync come in, and however often a tag is told,
        /// each frame it put on screen counts once.
        #[test]
        fn frames_the_driver_flips_count_once(order in Just(vec![0usize, 1, 2, 3, 4]).prop_shuffle(), frames in 10..60i64) {
            let mut s = State::default();
            let layer = layer_key(0, 0);
            for n in 0..frames {
                let t = 100 * TICKS_PER_SEC + n * 16 * MS;
                s.arrived(t);
                let id = s.runtime_present(42, 7, 0, t, "DXGI");
                s.assign_seq(id, n as u32 + 1);
                let (made_up, own) = (t + 4 * MS, t + 12 * MS);
                for &step in &order {
                    match step {
                        0 => s.flip_planes(n as u32 + 1, vec![(layer, n as u64)]),
                        1 => s.flip_tag(layer, n as u64, made_up, 100),
                        2 => s.flip_tag(layer, n as u64, own, 1),
                        3 => s.flip_tag(layer, n as u64, made_up, 100),
                        _ => s.screen_by_seq(n as u32 + 1, made_up),
                    }
                }
                let c = &s.procs[&42].chains[&0];
                prop_assert_eq!(c.driver_flips.iter().rev().take(2).filter(|f| f.1).count(), 1);
            }
            s.now = 100 * TICKS_PER_SEC + frames * 16 * MS;
            let st = s.stats(42, false).unwrap();
            prop_assert_eq!(st.generator, Some("AFMF"));
            prop_assert_eq!(st.presented_fps, st.real_fps.unwrap() * 2);
            prop_assert!((st.display_avg_ms - 8.0).abs() < 0.01, "{}", st.display_avg_ms);
        }

        /// Only a game that runs at its monitor's rate is said to be held by vsync, also where Windows leaves out the
        /// decimals of that rate.
        #[test]
        fn vsync_is_named_only_at_the_refresh_rate(hz in prop_oneof![Just(59.94), Just(60.0), Just(119.88), Just(143.86), Just(144.0), Just(239.76), Just(240.0)], share in 0.3..1.02f64, seen in 0..5usize) {
            let shown = [None, Some("vsync"), Some("frame cap"), Some("CPU bound"), Some("GPU bound")][seen];
            let frame = 1000.0 / (hz * share);
            let mut st = stats(frame, frame * 0.3, frame * 0.3);
            (st.sync_interval, st.refresh_hz) = (Some(1), Some(f64::trunc(hz)));
            let reflex = hz - hz * hz / 3600.0;
            let off = [hz, reflex].map(|target| (hz * share / target - 1.0).abs()).into_iter().fold(f64::MAX, f64::min);
            let vsync = st.verdict_after(shown) == Some("vsync");
            prop_assert!(vsync || off > 0.0145, "{} of {} Hz is not named", hz * share, hz);
            // A little more is let through for the decimals left out.
            prop_assert!(!vsync || off < 0.035, "{} of {} Hz is named", hz * share, hz);
        }

        /// Events that are cut short or make no sense are not read past their end.
        #[test]
        fn a_broken_event_is_harmless(data in proptest::collection::vec(prop_oneof![Just(0u8), 0..4u8, any::<u8>()], 0..160), version in 0..3u8) {
            let _ = (read_sync_dpc(&data, 8), read_sync_dpc(&data, 4), read_flip_request(&data, version));
            let _ = (read_frame_tag(PRESENT_FRAME_TYPE, version, &data), read_frame_tag(FLIP_FRAME_TYPE, version, &data));
        }
    }
}
