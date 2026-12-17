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
//! Needs administrator rights (real-time event tracing): run as admin, or through the background
//! service (see `crate::service`).

use ferrisetw::parser::Parser;
use ferrisetw::native::ExtendedDataItem;
use ferrisetw::provider::{EventFilter, Provider, TraceFlags};
use ferrisetw::schema_locator::SchemaLocator;
use ferrisetw::trace::{stop_trace_by_name, TraceTrait, UserTrace};
use ferrisetw::EventRecord;
use std::collections::{BTreeMap, HashMap, VecDeque};
use std::sync::{Arc, Mutex};


const DXGI: &str = "ca11c036-0102-4a2d-a6ad-f03cfed5d3c9"; // Microsoft-Windows-DXGI
const D3D9: &str = "783aca0a-790e-4d7f-8451-aa850511c6b9"; // Microsoft-Windows-D3D9
const PCL: &str = "0d216f06-82a6-4d49-bc4f-8f38ae56efab"; // PCLStatsTraceLoggingProvider (NVIDIA Reflex)
const DXGK: &str = "802ec45a-1e99-4b83-9920-87c98277ba9d"; // Microsoft-Windows-DxgKrnl

const DXGI_PRESENT_START: u16 = 42;
const DXGI_PRESENT_STOP: u16 = 43;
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
const DXGK_EVENTS: &[u16] = &[
    VSYNC_DPC, DEVICE_START, DEVICE_STOP, DEVICE_DCSTART, CONTEXT_START, CONTEXT_STOP, CONTEXT_DCSTART, MMIO_FLIP,
    BLIT, FLIP, PRESENT_HISTORY_START, DMA_PACKET_START, DMA_PACKET_INFO, QUEUE_PACKET_START, QUEUE_PACKET_STOP,
    QUEUE_PACKET_START_WAIT, FLIP_MPO, MMIO_FLIP_MPO, INDEPENDENT_FLIP, VSYNC_DPC_MPO, HSYNC_DPC_MPO, HWQUEUE_START,
    HWQUEUE_STOP, HWQUEUE_DCSTART,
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
const DMA_COMPLETED: u32 = 1;

// PCLStats markers (values from NVIDIA's public pclstats.h)
const SIMULATION_START: u32 = 0;
const SIMULATION_END: u32 = 1;
const RENDERSUBMIT_START: u32 = 2;
const RENDERSUBMIT_END: u32 = 3;
const PRESENT_START: u32 = 4;
const PRESENT_END: u32 = 5;

const TICKS_PER_SEC: i64 = 10_000_000; // event timestamps are in 100 ns units
const TICKS_PER_MS: f64 = 10_000.0;
const WINDOW: i64 = TICKS_PER_SEC; // stats over the last second
const KEEP: i64 = 11 * TICKS_PER_SEC; // history kept: the 10 s lows window plus a margin
const LOWS_WINDOW: i64 = 10 * TICKS_PER_SEC;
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
            Mode::Composed => "composed by DWM (display time not tracked yet)",
            Mode::ComposedCopy => "composed copy (display time not tracked yet)",
        }
    }
}

struct Present {
    pid: u32,
    start: i64,
    seq: Option<u32>,
    mode: Mode,
    screen: Option<i64>,
    screen_on_queue_done: bool, // legacy flip without a separate flip event: displayed when the packet completes
}

/// One Reflex frame's markers.
#[derive(Default)]
struct PclFrame {
    t: [Option<i64>; 6],
}

#[derive(Default)]
struct Proc {
    presents: VecDeque<i64>,         // present timestamps
    sim_starts: VecDeque<i64>,       // Reflex simulation-start timestamps (one per real frame)
    frames: BTreeMap<u64, PclFrame>, // open Reflex frames by frame id
    latency: VecDeque<(i64, f64)>,   // (timestamp, simulation start -> present start ms): pipeline depth
    displayed: VecDeque<i64>,        // screen times
    to_screen: VecDeque<(i64, f64)>, // (screen time, present start -> screen ms)
    gpu_busy: VecDeque<(i64, i64)>,  // (end, duration) of busy intervals
    gpu_running: u32,
    gpu_run_start: i64,
    last_runtime_present: i64,
    runtime: &'static str,      // how this process presents: "DXGI", "D3D9" or "kernel"
    markers: BTreeMap<u32, u64>, // Reflex marker counts by type (diagnostics)
    last_frame: [u64; 6],        // latest FrameID seen per marker 0-5 (diagnostics)
    spans: [VecDeque<(i64, f64)>; 3], // (end timestamp, ms) of simulation, render submit and present spans
    // CPU busy without Reflex, as PresentMon measures it: the time from one present call returning
    // to the next present call starting.
    cpu_busy: VecDeque<(i64, f64)>, // (present start, ms)
    present_tids: VecDeque<(i64, u32)>, // (present start, thread) of runtime presents
    present_stacks: VecDeque<(i64, Vec<u64>)>, // (present start, user-mode return addresses), newest last
    last_present_stop: Option<i64>,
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
    procs: HashMap<u32, Proc>,
    pcl_events: u64,
    events: u64, // all events received (diagnostics)
    process_end: Option<String>, // set if the event processing thread returned
    // display path
    next_id: u64,
    presents: HashMap<u64, Present>,
    by_thread: HashMap<u32, u64>,
    by_seq: HashMap<u32, Vec<u64>>,
    // GPU path
    devices: HashMap<u64, u64>, // hDevice -> adapter
    contexts: HashMap<u64, Ctx>,
    nodes: HashMap<(u64, u32), VecDeque<Pkt>>,
    // diagnostics
    dxgk_counts: BTreeMap<u16, u64>,
    dxgk_parse_errors: BTreeMap<u16, u64>,
    mpo_status: BTreeMap<(u32, bool), u64>, // (FlipEntryStatusAfterFlip, matched a present) -> count
    mmio_flags: BTreeMap<(u32, bool), u64>, // (MMIOFlip Flags, matched a present) -> count
    last_mpo_seqs: Vec<u32>,                // recent MPO flip submit sequences (diagnostics)
    last_hsync: String,                     // last HSync DPC FlipSubmitSequence bytes (diagnostics)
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
    v.sort_by(|a, b| b.1.cmp(&a.1));
    v.into_iter().map(|(t, _)| t).collect()
}

fn usable_pid(pid: u32) -> Option<u32> {
    (pid != 0 && pid != 4).then_some(pid)
}

impl State {
    /// A present call seen by the DXGI or D3D9 runtime (after `new_present`). Measures the CPU busy
    /// time since the previous present call returned.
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

    fn new_present(&mut self, pid: u32, tid: u32, ts: i64) -> u64 {
        self.next_id += 1;
        let id = self.next_id;
        self.presents.insert(
            id,
            Present { pid, start: ts, seq: None, mode: Mode::Unknown, screen: None, screen_on_queue_done: false },
        );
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
    fn present_for_flip(&self, pid: u32, tid: u32, ts: i64) -> Option<u64> {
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
        proc_.displayed.push_back(ts);
        trim(&mut proc_.displayed, ts);
        if ts >= start {
            proc_.to_screen.push_back((ts, (ts - start) as f64 / TICKS_PER_MS));
            trim_pairs(&mut proc_.to_screen, ts);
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
        self.by_seq.retain(|_, ids| {
            ids.retain(|id| presents.contains_key(id));
            !ids.is_empty()
        });
    }

    // ---- GPU packet queues ----

    fn gpu_start(&mut self, pid: Option<u32>, ts: i64) {
        let Some(pid) = pid else { return };
        let p = self.procs.entry(pid).or_default();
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

    fn dxgk(&mut self, rec: &EventRecord, parser: &Parser) -> Option<()> {
        let id = rec.event_id();
        let ts = rec.raw_timestamp();
        let pid = rec.process_id();
        let tid = rec.thread_id();
        match id {
            // display path
            FLIP | FLIP_MPO => {
                let pres = match self.present_for_flip(pid, tid, ts) {
                    Some(p) => p,
                    // No runtime present (Vulkan, OpenGL): the flip itself is the present.
                    None if self.procs.get(&pid).is_none_or(|p| ts - p.last_runtime_present > TICKS_PER_SEC) => {
                        let id = self.new_present(pid, tid, ts);
                        self.procs.get_mut(&pid).unwrap().runtime = "kernel";
                        id
                    }
                    None => return Some(()),
                };
                let p = self.presents.get_mut(&pres)?;
                if id == FLIP_MPO {
                    p.mode = Mode::MpoFlip;
                } else {
                    p.mode = Mode::LegacyFlip;
                    let mmio = get!(parser, u32, "MMIOFlip").unwrap_or(1);
                    p.screen_on_queue_done = mmio == 0;
                }
            }
            BLIT => {
                if let Some(pres) = self.thread_present(tid) {
                    self.presents.get_mut(&pres)?.mode = Mode::ComposedCopy;
                }
            }
            PRESENT_HISTORY_START => {
                let model = get!(parser, u32, "Model")?;
                if model != MODEL_REDIRECTED_GDI {
                    if let Some(pres) = self.thread_present(tid) {
                        let p = self.presents.get_mut(&pres)?;
                        if p.mode == Mode::Unknown {
                            p.mode = Mode::Composed;
                        }
                    }
                }
            }
            QUEUE_PACKET_START => {
                let packet = get!(parser, u32, "PacketType")?;
                let seq = get!(parser, u32, "SubmitSequence")?;
                let ctx = get!(parser, u64, "hContext")?;
                let present = get!(parser, u32, "bPresent").unwrap_or(0) != 0;
                if packet == PACKET_MMIOFLIP || packet == PACKET_SOFTWARE || present {
                    if let Some(pres) = self.present_for_flip(pid, tid, ts) {
                        self.presents.get_mut(&pres)?.seq = Some(seq);
                        self.by_seq.entry(seq).or_default().push(pres);
                    }
                }
                self.claim_context(ctx, pid);
                if self.contexts.get(&ctx).is_some_and(|c| c.hwqueue) {
                    self.enqueue(ctx, seq, false, ts);
                }
            }
            QUEUE_PACKET_START_WAIT => {
                let ctx = get!(parser, u64, "hContext")?;
                let seq = get!(parser, u32, "SubmitSequence")?;
                self.claim_context(ctx, pid);
                if self.contexts.get(&ctx).is_some_and(|c| c.hwqueue) {
                    self.enqueue(ctx, seq, true, ts);
                }
            }
            QUEUE_PACKET_STOP => {
                let ctx = get!(parser, u64, "hContext")?;
                let seq = get!(parser, u32, "SubmitSequence")?;
                if self.contexts.get(&ctx).is_some_and(|c| c.hwqueue) {
                    self.complete(ctx, seq, ts);
                }
                if let Some(pres) = self.present_by_seq(seq) {
                    if self.presents[&pres].screen_on_queue_done {
                        self.set_screen(pres, ts);
                    }
                }
            }
            MMIO_FLIP => {
                let seq = get!(parser, u32, "FlipSubmitSequence")?;
                let flags = get!(parser, u32, "Flags").unwrap_or(0);
                *self.mmio_flags.entry((flags, self.present_by_seq(seq).is_some())).or_default() += 1;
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
            INDEPENDENT_FLIP => {
                let seq = get!(parser, u32, "SubmitSequence")?;
                if let Some(pres) = self.present_by_seq(seq) {
                    self.presents.get_mut(&pres)?.mode = Mode::IndependentFlip;
                }
            }
            MMIO_FLIP_MPO => {
                let seq = (get!(parser, u64, "FlipSubmitSequence")? >> 32) as u32;
                let status = get!(parser, u32, "FlipEntryStatusAfterFlip");
                let matched = self.present_by_seq(seq).is_some();
                *self.mpo_status.entry((status.unwrap_or(u32::MAX), matched)).or_default() += 1;
                self.last_mpo_seqs.push(seq);
                // Waiting statuses get their screen time from the vsync DPC. Anything else is on screen
                // now: FlipWaitComplete, and FlipWaitHSync (a tearing flip that lands at the next
                // scanline, microseconds after this event).
                if !matches!(status, Some(FLIP_WAIT_VSYNC | FLIP_WAIT_PASSIVE | FLIP_WAIT_POST)) {
                    self.screen_by_seq(seq, ts);
                }
            }
            VSYNC_DPC => {
                let seq = (get!(parser, u64, "FlipFenceId")? >> 32) as u32;
                self.screen_by_seq(seq, ts);
            }
            VSYNC_DPC_MPO | HSYNC_DPC_MPO => {
                let raw: Vec<u8> = get!(parser, Vec<u8>, "FlipSubmitSequence")?;
                let count = get!(parser, u32, "FlipEntryCount").map_or(usize::MAX, |c| c as usize);
                if id == HSYNC_DPC_MPO {
                    self.last_hsync = format!("count {count}, raw {:02x?}", &raw[..raw.len().min(32)]);
                }
                for chunk in raw.chunks_exact(8).take(count) {
                    let v = u64::from_ne_bytes(chunk.try_into().unwrap());
                    let seq = (v >> 32) as u32;
                    if seq != 0 {
                        self.screen_by_seq(seq, ts);
                    }
                }
            }

            // GPU path
            DEVICE_START | DEVICE_DCSTART => {
                let adapter = get!(parser, u64, "pDxgAdapter")?;
                let dev = get!(parser, u64, "hDevice")?;
                self.devices.insert(dev, adapter);
            }
            DEVICE_STOP => {
                let dev = get!(parser, u64, "hDevice")?;
                self.devices.remove(&dev);
            }
            CONTEXT_START | CONTEXT_DCSTART => {
                let ctx = get!(parser, u64, "hContext")?;
                let dev = get!(parser, u64, "hDevice")?;
                let ordinal = get!(parser, u32, "NodeOrdinal")?;
                let adapter = *self.devices.get(&dev)?;
                // Rundown (DCStart) events come from the tracing process, not the context's owner.
                let owner = if id == CONTEXT_DCSTART { None } else { usable_pid(pid) };
                self.contexts.insert(ctx, Ctx { node: (adapter, ordinal), pid: owner, hwqueue: false });
            }
            CONTEXT_STOP => {
                let ctx = get!(parser, u64, "hContext")?;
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
            HWQUEUE_START | HWQUEUE_DCSTART => {
                let parent = get!(parser, u64, "hContext")?;
                let queue = get!(parser, u64, "ParentDxgHwQueue")?;
                let owner = self.contexts.get(&parent).and_then(|c| c.pid);
                // Each hardware queue gets its own node so its sequence ids stay in order.
                // The node key's first half is the parent context, so stopping the parent can find it.
                self.contexts.insert(queue, Ctx { node: (parent, queue as u32 ^ (queue >> 32) as u32), pid: owner, hwqueue: true });
            }
            HWQUEUE_STOP => {
                let queue = get!(parser, u64, "ParentDxgHwQueue")?;
                if let Some(c) = self.contexts.remove(&queue) {
                    self.drop_node(c.node, ts);
                }
            }
            DMA_PACKET_START => {
                let ctx = get!(parser, u64, "hContext")?;
                let seq = get!(parser, u32, "ulQueueSubmitSequence")?;
                if seq != 0 && self.contexts.get(&ctx).is_some_and(|c| !c.hwqueue) {
                    self.enqueue(ctx, seq, false, ts);
                }
            }
            DMA_PACKET_INFO => {
                let ctx = get!(parser, u64, "hContext")?;
                let seq = get!(parser, u32, "ulQueueSubmitSequence")?;
                if get!(parser, u32, "InterruptType").is_some_and(|t| t != DMA_COMPLETED) {
                    return Some(());
                }
                self.complete(ctx, seq, ts);
            }
            _ => {}
        }
        Some(())
    }

    /// Contexts learned from the rundown have no owner; the first packet a process queues on them names it.
    fn claim_context(&mut self, ctx: u64, pid: u32) {
        if let (Some(c), Some(pid)) = (self.contexts.get_mut(&ctx), usable_pid(pid)) {
            if c.pid.is_none() {
                c.pid = Some(pid);
            }
        }
    }

    // ---- Reflex ----

    fn pcl(&mut self, pid: u32, marker: u32, frame: u64, ts: i64) {
        self.pcl_events += 1;
        let p = self.procs.entry(pid).or_default();
        *p.markers.entry(marker).or_default() += 1;
        if marker > PRESENT_END {
            return;
        }
        if marker == SIMULATION_START {
            p.sim_starts.push_back(ts);
            trim(&mut p.sim_starts, ts);
        }
        p.last_frame[marker as usize] = frame;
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
        if let Some((start_marker, slot)) = span {
            if let Some(start) = f.t[start_marker as usize].filter(|&s| ts >= s) {
                let q = &mut p.spans[slot];
                q.push_back((ts, (ts - start) as f64 / TICKS_PER_MS));
                trim_pairs(q, ts);
            }
        }
        if marker == PRESENT_START {
            if let Some(start) = sim_start {
                p.latency.push_back((ts, (ts - start) as f64 / TICKS_PER_MS));
                trim_pairs(&mut p.latency, ts);
            }
        }
        while p.frames.len() > 256 {
            p.frames.pop_first();
        }
    }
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

/// Asks DxgKrnl to report the devices, contexts and hardware queues that already exist
/// (EVENT_CONTROL_CODE_CAPTURE_STATE), as PresentMon does. The session's event id filter still applies.
fn request_dxgk_rundown(session: &str) -> Result<(), String> {
    use windows::core::{GUID, HSTRING};
    use windows::Win32::System::Diagnostics::Etw::{
        ControlTraceW, EnableTraceEx2, CONTROLTRACE_HANDLE, EVENT_CONTROL_CODE_CAPTURE_STATE, EVENT_TRACE_CONTROL_QUERY,
        EVENT_TRACE_PROPERTIES,
    };
    let props_size = std::mem::size_of::<EVENT_TRACE_PROPERTIES>();
    let total = props_size + 2 * 1024 * 2;
    let mut buf = vec![0u64; total.div_ceil(8)];
    let props = buf.as_mut_ptr() as *mut EVENT_TRACE_PROPERTIES;
    unsafe {
        (*props).Wnode.BufferSize = total as u32;
        (*props).LoggerNameOffset = props_size as u32;
        (*props).LogFileNameOffset = (props_size + 2048) as u32;
        let err = ControlTraceW(CONTROLTRACE_HANDLE { Value: 0 }, &HSTRING::from(session), props, EVENT_TRACE_CONTROL_QUERY);
        if err.0 != 0 {
            return Err(format!("query session: error {}", err.0));
        }
        let handle = CONTROLTRACE_HANDLE { Value: (*props).Wnode.Anonymous1.HistoricalContext };
        let guid = GUID::from_u128(0x802ec45a_1e99_4b83_9920_87c98277ba9d);
        let err = EnableTraceEx2(handle, &guid, EVENT_CONTROL_CODE_CAPTURE_STATE.0, 0, DXGK_RUNDOWN_KEYWORDS, 0, 0, None);
        if err.0 != 0 {
            return Err(format!("capture state: error {}", err.0));
        }
    }
    Ok(())
}

pub fn foreground_pid() -> u32 {
    use windows::Win32::UI::WindowsAndMessaging::{GetForegroundWindow, GetWindowThreadProcessId};
    let mut pid = 0u32;
    unsafe {
        let hwnd = GetForegroundWindow();
        GetWindowThreadProcessId(hwnd, Some(&mut pid));
    }
    pid
}

/// The largest visible, non-minimized top-level window of a process.
fn main_window(pid: u32) -> Option<(windows::Win32::Foundation::HWND, windows::Win32::Foundation::RECT)> {
    use windows::core::BOOL;
    use windows::Win32::Foundation::{HWND, LPARAM, RECT};
    use windows::Win32::UI::WindowsAndMessaging::{
        EnumWindows, GetWindowRect, GetWindowThreadProcessId, IsIconic, IsWindowVisible,
    };
    struct Ctx {
        pid: u32,
        best: Option<(HWND, RECT, i64)>,
    }
    unsafe extern "system" fn collect(hwnd: HWND, lparam: LPARAM) -> BOOL {
        unsafe {
            let ctx = &mut *(lparam.0 as *mut Ctx);
            let mut wpid = 0u32;
            GetWindowThreadProcessId(hwnd, Some(&mut wpid));
            if wpid != ctx.pid || !IsWindowVisible(hwnd).as_bool() || IsIconic(hwnd).as_bool() {
                return BOOL(1);
            }
            let mut r = RECT::default();
            if GetWindowRect(hwnd, &mut r).is_err() {
                return BOOL(1);
            }
            let area = (r.right - r.left).max(0) as i64 * (r.bottom - r.top).max(0) as i64;
            if area > 0 && ctx.best.is_none_or(|(_, _, a)| area > a) {
                ctx.best = Some((hwnd, r, area));
            }
        }
        BOOL(1)
    }
    let mut ctx = Ctx { pid, best: None };
    unsafe {
        let _ = EnumWindows(Some(collect), LPARAM(&mut ctx as *mut Ctx as isize));
    }
    ctx.best.map(|(h, r, _)| (h, r))
}

/// The processes that have a visible, non-minimized top-level window, each once.
pub fn visible_window_pids() -> Vec<u32> {
    use windows::core::BOOL;
    use windows::Win32::Foundation::{HWND, LPARAM};
    use windows::Win32::UI::WindowsAndMessaging::{EnumWindows, GetWindowThreadProcessId, IsIconic, IsWindowVisible};
    unsafe extern "system" fn collect(hwnd: HWND, lparam: LPARAM) -> BOOL {
        unsafe {
            let pids = &mut *(lparam.0 as *mut Vec<u32>);
            if IsWindowVisible(hwnd).as_bool() && !IsIconic(hwnd).as_bool() {
                let mut pid = 0u32;
                GetWindowThreadProcessId(hwnd, Some(&mut pid));
                if pid != 0 && !pids.contains(&pid) {
                    pids.push(pid);
                }
            }
        }
        BOOL(1)
    }
    let mut pids = Vec::new();
    unsafe {
        let _ = EnumWindows(Some(collect), LPARAM(&mut pids as *mut Vec<u32> as isize));
    }
    pids
}

/// The in-front check samples the game window at GRID x GRID points; the game counts as in front
/// while at least MIN_SHOWING of them (1/16 of the window) show it.
const GRID: i32 = 8;
const MIN_SHOWING: i32 = 4;

/// Whether the process has a visible, non-minimized top-level window that is in focus or still
/// showing: at least 1/16 of it not covered by other windows. Focus elsewhere (another monitor, or a
/// window over part of the game, such as the settings window) leaves the game visible, so this
/// stays true; a window covering (nearly) the whole game makes it false.
pub fn window_in_front(pid: u32) -> bool {
    use windows::Win32::Foundation::{POINT};
    use windows::Win32::UI::WindowsAndMessaging::{
        GA_ROOT, GetAncestor, GetClassNameW, GetForegroundWindow, GetWindowThreadProcessId,
        WindowFromPoint,
    };
    unsafe fn pid_of(hwnd: windows::Win32::Foundation::HWND) -> u32 {
        let mut pid = 0u32;
        unsafe { GetWindowThreadProcessId(hwnd, Some(&mut pid)) };
        pid
    }
    unsafe {
        let fg = GetForegroundWindow();
        if !fg.0.is_null() && pid_of(fg) == pid {
            return true;
        }
        let Some((_, r)) = main_window(pid) else { return false };
        // What is on top at a grid of points across the game window right now? The game counts as
        // in front while enough of it still shows, so a window over part of it (the settings window,
        // a chat) does not hide the overlay; one covering (nearly) all of it does.
        let shows_game = |p: POINT| -> bool {
            let hit = WindowFromPoint(p);
            if hit.0.is_null() {
                return false;
            }
            let root = GetAncestor(hit, GA_ROOT);
            let at = if !root.0.is_null() { root } else { hit };
            if pid_of(at) == pid {
                return true;
            }
            // The overlay itself is click-through and must not count as covering the game.
            let mut class = [0u16; 64];
            let n = GetClassNameW(at, &mut class).max(0) as usize;
            String::from_utf16_lossy(&class[..n.min(class.len())]) == "KasumiWindow"
        };
        let (w, h) = ((r.right - r.left) as i64, (r.bottom - r.top) as i64);
        let mut showing = 0;
        for row in 0..GRID {
            for col in 0..GRID {
                let p = POINT {
                    x: r.left + ((2 * col + 1) as i64 * w / (2 * GRID) as i64) as i32,
                    y: r.top + ((2 * row + 1) as i64 * h / (2 * GRID) as i64) as i32,
                };
                if shows_game(p) {
                    showing += 1;
                    if showing >= MIN_SHOWING {
                        return true;
                    }
                }
            }
        }
        false
    }
}

/// The area (left, top, right, bottom) the overlay is placed in, on the monitor the process's main
/// window is on: the whole monitor when the window covers it, else the work area (without the
/// taskbar).
pub fn overlay_area(pid: u32) -> Option<(i32, i32, i32, i32)> {
    use windows::Win32::Graphics::Gdi::{GetMonitorInfoW, MONITOR_DEFAULTTONEAREST, MONITORINFO, MonitorFromWindow};
    use windows::Win32::UI::WindowsAndMessaging::GetWindowRect;
    let (hwnd, _) = main_window(pid)?;
    unsafe {
        let mut r = windows::Win32::Foundation::RECT::default();
        if GetWindowRect(hwnd, &mut r).is_err() {
            return None;
        }
        let monitor = MonitorFromWindow(hwnd, MONITOR_DEFAULTTONEAREST);
        let mut info = MONITORINFO { cbSize: std::mem::size_of::<MONITORINFO>() as u32, ..Default::default() };
        if !GetMonitorInfoW(monitor, &mut info).as_bool() {
            return None;
        }
        // A game covering the whole monitor (fullscreen or borderless) hides the taskbar: use the
        // whole monitor then, so the widgets sit at the real screen edges.
        let m = info.rcMonitor;
        let area = if r.left <= m.left && r.top <= m.top && r.right >= m.right && r.bottom >= m.bottom { m } else { info.rcWork };
        Some((area.left, area.top, area.right, area.bottom))
    }
}

/// Whether the process's main window covers its whole monitor (fullscreen or borderless).
pub fn covers_monitor(pid: u32) -> bool {
    use windows::Win32::Graphics::Gdi::{GetMonitorInfoW, MONITOR_DEFAULTTONEAREST, MONITORINFO, MonitorFromWindow};
    let Some((hwnd, r)) = main_window(pid) else { return false };
    unsafe {
        let monitor = MonitorFromWindow(hwnd, MONITOR_DEFAULTTONEAREST);
        let mut info = MONITORINFO { cbSize: std::mem::size_of::<MONITORINFO>() as u32, ..Default::default() };
        if !GetMonitorInfoW(monitor, &mut info).as_bool() {
            return false;
        }
        let m = info.rcMonitor;
        r.left <= m.left && r.top <= m.top && r.right >= m.right && r.bottom >= m.bottom
    }
}

pub fn process_name(pid: u32) -> Option<String> {
    use windows::core::PWSTR;
    use windows::Win32::Foundation::CloseHandle;
    use windows::Win32::System::Threading::{
        OpenProcess, QueryFullProcessImageNameW, PROCESS_NAME_FORMAT, PROCESS_QUERY_LIMITED_INFORMATION,
    };
    unsafe {
        let h = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, false, pid).ok()?;
        let mut buf = [0u16; 260];
        let mut len = buf.len() as u32;
        let ok = QueryFullProcessImageNameW(h, PROCESS_NAME_FORMAT(0), PWSTR(buf.as_mut_ptr()), &mut len).is_ok();
        let _ = CloseHandle(h);
        if !ok {
            return None;
        }
        let path = String::from_utf16_lossy(&buf[..len as usize]);
        path.rsplit('\\').next().map(str::to_string)
    }
}

// ---- Public API ----

/// CPU busy per real frame, from Reflex markers.
#[derive(Clone, Debug, serde::Serialize, serde::Deserialize)]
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

/// One process's frame statistics over the last second.
#[derive(Clone, Debug, serde::Serialize, serde::Deserialize)]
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
    /// Present start -> on screen (GPU render, queued frames, waiting for scanout), ms; None if no
    /// frame was displayed.
    pub to_screen_ms: Option<f64>,
    /// Standard deviation of the displayed frame times over the last second (frame pacing), ms.
    pub display_stddev_ms: f64,
    /// Times between displayed frames over the last 3 s, oldest first (presented frames if none were
    /// displayed). For the frame-time graph.
    pub frame_times_ms: Vec<f64>,
    /// Timestamp (100 ns units since 1601, UTC: the system clock) of the frame before the first entry of
    /// `frame_times_ms`; frame i ends at this plus the sum of the first i + 1 frame times.
    pub frame_times_t0: i64,
    /// How frames reach Windows: "DXGI", "D3D9" or "kernel" (DxgKrnl flips only: Vulkan or OpenGL).
    pub runtime: String,
    /// Frame rate at the 99th / 99.9th percentile frame time over the last 10 s (displayed frames).
    pub low1_fps: Option<f64>,
    pub low01_fps: Option<f64>,
    /// Threads that called present in the last second, most calls first.
    #[serde(default)]
    pub present_threads: Vec<u32>,
    /// User-mode call stacks of recent presents (innermost first), up to 16.
    #[serde(default)]
    pub present_stacks: Vec<Vec<u64>>,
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
        Some(if gpu_idle && (cpu < frame_ms * 0.75 || on_common_cap(1000.0 / frame_ms)) {
            "frame cap"
        } else if self.gpu_ms > cpu * 1.15 {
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
        if self.verdict() != Some("frame cap") {
            return None;
        }
        let fps = match self.real_fps {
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

/// A running ETW session. Dropping it stops the session.
pub struct Collector {
    state: Arc<Mutex<State>>,
    session: String,
    _trace: UserTrace,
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

        let present = |state: Arc<Mutex<State>>, starts: &'static [u16], stops: &'static [u16], runtime: &'static str| {
            move |rec: &EventRecord, _: &SchemaLocator| {
                let id = rec.event_id();
                let (start, stop) = (starts.contains(&id), stops.contains(&id));
                if !start && !stop {
                    return;
                }
                let ts = rec.raw_timestamp();
                let mut s = state.lock().unwrap();
                s.now = s.now.max(ts);
                s.events += 1;
                let pid = rec.process_id();
                if stop {
                    s.procs.entry(pid).or_default().last_present_stop = Some(ts);
                    return;
                }
                s.new_present(pid, rec.thread_id(), ts);
                s.runtime_present(pid, ts, runtime);
                let p = s.procs.entry(pid).or_default();
                p.present_tids.push_back((ts, rec.thread_id()));
                trim_pairs(&mut p.present_tids, ts);
                if let Some(stack) = present_stack(rec) {
                    p.present_stacks.push_back((ts, stack));
                    trim_pairs(&mut p.present_stacks, ts);
                    while p.present_stacks.len() > 32 {
                        p.present_stacks.pop_front();
                    }
                }
            }
        };

        let pcl_state = state.clone();
        let pcl = move |rec: &EventRecord, schemas: &SchemaLocator| {
            let Ok(schema) = schemas.event_schema(rec) else { return };
            let parser = Parser::create(rec, &schema);
            let (Ok(marker), Ok(frame)) = (parser.try_parse::<u32>("Marker"), parser.try_parse::<u64>("FrameID"))
            else {
                return;
            };
            let ts = rec.raw_timestamp();
            let mut s = pcl_state.lock().unwrap();
            s.now = s.now.max(ts);
            s.events += 1;
            s.pcl(rec.process_id(), marker, frame, ts);
        };

        let dxgk_state = state.clone();
        let dxgk = move |rec: &EventRecord, schemas: &SchemaLocator| {
            let mut s = dxgk_state.lock().unwrap();
            s.now = s.now.max(rec.raw_timestamp());
            s.events += 1;
            *s.dxgk_counts.entry(rec.event_id()).or_default() += 1;
            let ok = match schemas.event_schema(rec) {
                Ok(schema) => s.dxgk(rec, &Parser::create(rec, &schema)).is_some(),
                Err(_) => false,
            };
            if !ok {
                *s.dxgk_parse_errors.entry(rec.event_id()).or_default() += 1;
            }
        };

        let trace = UserTrace::new()
            .named(session.to_string())
            .enable(
                Provider::by_guid(DXGI)
                    // Call stacks show which frame generation library presents (see `present_stack`).
                    .trace_flags(TraceFlags::EVENT_ENABLE_PROPERTY_STACK_TRACE)
                    .add_callback(present(state.clone(), &[DXGI_PRESENT_START, DXGI_PRESENT_MPO_START], &[DXGI_PRESENT_STOP, DXGI_PRESENT_MPO_STOP], "DXGI"))
                    .build(),
            )
            .enable(Provider::by_guid(D3D9).add_callback(present(state.clone(), &[D3D9_PRESENT_START], &[D3D9_PRESENT_STOP], "D3D9")).build())
            .enable(Provider::by_guid(PCL).add_callback(pcl).build())
            .enable(
                Provider::by_guid(DXGK)
                    .any(DXGK_KEYWORDS)
                    .level(4)
                    .add_filter(EventFilter::ByEventIds(DXGK_EVENTS.to_vec()))
                    .add_callback(dxgk)
                    .build(),
            )
            .start()
            .map_err(|e| format!("could not start event tracing: {e:?} (needs admin rights or the Performance Log Users group)"))?;
        let (trace, handle) = trace;
        // Process events on our own thread so that, if processing ends, the reason is kept.
        let thread_state = state.clone();
        std::thread::spawn(move || {
            let result = UserTrace::process_from_handle(handle);
            thread_state.lock().unwrap().process_end = Some(format!("{result:?}"));
        });

        // GPU contexts created before this session started are only reported if we ask for a rundown.
        startup_log("collector", "tracing session started, providers enabled");
        let warning = request_dxgk_rundown(session)
            .err()
            .map(|e| format!("GPU context rundown failed ({e}); GPU busy only counts contexts created from now on"));
        startup_log("collector", "GPU context rundown requested");
        Ok((Collector { state, session: session.to_string(), _trace: trace }, warning))
    }

    /// Statistics for one process over the last second, or None if it has sent no frame events.
    pub fn stats(&self, pid: u32) -> Option<Stats> {
        let mut s = self.state.lock().unwrap();
        s.cleanup();
        s.stats(pid)
    }

    /// Diagnostic lines (event counts, flip statuses, Reflex markers). Resets the per-interval counters.
    pub fn debug_text(&self, pid: u32) -> String {
        let mut s = self.state.lock().unwrap();
        s.debug_text(pid)
    }
}

impl State {
    fn stats(&self, pid: u32) -> Option<Stats> {
        let p = self.procs.get(&pid)?;
        let now = self.now;
        let from = now - WINDOW;

        let recent: Vec<i64> = p.presents.iter().copied().filter(|&t| t >= from).collect();
        let gaps: Vec<f64> = recent.windows(2).map(|w| (w[1] - w[0]) as f64 / TICKS_PER_MS).collect();
        let real = p.sim_starts.iter().filter(|&&t| t >= from).count();

        let mut shown: Vec<i64> = p.displayed.iter().copied().filter(|&t| t >= from).collect();
        shown.sort_unstable();
        let dgaps: Vec<f64> = shown.windows(2).map(|w| (w[1] - w[0]) as f64 / TICKS_PER_MS).collect();
        // Frame times for the graph: displayed frames over the last 2 s, or presents if none were displayed.
        let graph_from = now - GRAPH_WINDOW;
        let mut graph_src: Vec<i64> = p.displayed.iter().copied().filter(|&t| t >= graph_from).collect();
        if graph_src.len() < 2 {
            graph_src = p.presents.iter().copied().filter(|&t| t >= graph_from).collect();
        }
        graph_src.sort_unstable();
        let frame_times_ms: Vec<f64> = graph_src.windows(2).map(|w| (w[1] - w[0]) as f64 / TICKS_PER_MS).collect();
        let frame_times_t0 = graph_src.first().copied().unwrap_or(0);
        // 1% and 0.1% lows: the frame rate at the 99th and 99.9th percentile frame time over the last 10 s.
        let lows_from = now - LOWS_WINDOW;
        let mut lows_src: Vec<i64> = p.displayed.iter().copied().filter(|&t| t >= lows_from).collect();
        if lows_src.len() < 2 {
            lows_src = p.presents.iter().copied().filter(|&t| t >= lows_from).collect();
        }
        lows_src.sort_unstable();
        let mut long: Vec<f64> = lows_src.windows(2).map(|w| (w[1] - w[0]) as f64 / TICKS_PER_MS).collect();
        long.sort_by(|a, b| a.total_cmp(b));
        let pct = |q: f64| long.get(((long.len() as f64 * q) as usize).min(long.len().saturating_sub(1))).copied();
        let (low1_fps, low01_fps) = if long.len() >= 20 {
            (pct(0.99).map(|ms| 1000.0 / ms), pct(0.999).map(|ms| 1000.0 / ms))
        } else {
            (None, None)
        };

        let mut modes: BTreeMap<Mode, usize> = BTreeMap::new();
        for pr in self.presents.values().filter(|pr| pr.pid == pid && pr.start >= from) {
            *modes.entry(pr.mode).or_default() += 1;
        }
        let mut modes: Vec<(String, usize)> = modes.into_iter().map(|(m, n)| (m.name().to_string(), n)).collect();
        modes.sort_by(|a, b| b.1.cmp(&a.1));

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
        // Pacing of displayed frames, or of presents while nothing is tracked to the screen.
        let display_stddev_ms = stddev(if dgaps.is_empty() { &gaps } else { &dgaps });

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
            to_screen_ms: (!to_screen.is_empty()).then(|| avg(&to_screen)),
            display_stddev_ms,
            frame_times_ms,
            frame_times_t0,
            runtime: p.runtime.to_string(),
            present_threads: present_threads(&p.present_tids, now),
            present_stacks: p.present_stacks.iter().rev().filter(|(t, _)| *t > now - TICKS_PER_SEC).take(16).map(|(_, s)| s.clone()).collect(),
            low1_fps,
            low01_fps,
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
    /// Why event processing stopped, if it did (it should run until the collector is dropped).
    pub fn processing_ended(&self) -> Option<String> {
        self.state.lock().unwrap().process_end.clone()
    }

    pub fn health(&self) -> (u64, Option<(u32, usize)>) {
        let s = self.state.lock().unwrap();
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
        use windows::core::HSTRING;
        use windows::Win32::System::Diagnostics::Etw::{
            ControlTraceW, CONTROLTRACE_HANDLE, EVENT_TRACE_CONTROL_QUERY, EVENT_TRACE_PROPERTIES,
        };
        let props_size = std::mem::size_of::<EVENT_TRACE_PROPERTIES>();
        let total = props_size + 2 * 1024 * 2;
        let mut buf = vec![0u64; total.div_ceil(8)];
        let props = buf.as_mut_ptr() as *mut EVENT_TRACE_PROPERTIES;
        unsafe {
            (*props).Wnode.BufferSize = total as u32;
            (*props).LoggerNameOffset = props_size as u32;
            (*props).LogFileNameOffset = (props_size + 2048) as u32;
            let err = ControlTraceW(CONTROLTRACE_HANDLE { Value: 0 }, &HSTRING::from(self.session.as_str()), props, EVENT_TRACE_CONTROL_QUERY);
            if err.0 != 0 {
                return format!("session \"{}\": query error {}", self.session, err.0);
            }
            let p = &*props;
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
}

static STARTED: std::sync::OnceLock<std::time::Instant> = std::sync::OnceLock::new();

/// Prints "[tag +1.23 s] step" to stderr, timed from the first call in this process. For finding
/// which startup step is slow.
pub fn startup_log(tag: &str, step: &str) {
    let t0 = *STARTED.get_or_init(std::time::Instant::now);
    eprintln!("[{tag} +{:.2} s] {step}", t0.elapsed().as_secs_f64());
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
            Present { pid: 42, start: 1_000_000, seq: None, mode: Mode::Unknown, screen: None, screen_on_queue_done: false },
        );
        s.set_screen(1, 1_000_000 + 125_000); // 12.5 ms later
        let p = &s.procs[&42];
        assert_eq!(p.displayed.len(), 1);
        assert_eq!(p.to_screen.front().map(|&(_, ms)| ms), Some(12.5));
        // A second screen event for the same present is ignored.
        s.set_screen(1, 2_000_000);
        assert_eq!(s.procs[&42].to_screen.len(), 1);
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
            to_screen_ms: None,
            display_stddev_ms: 0.0,
            frame_times_ms: vec![],
            frame_times_t0: 0,
            runtime: String::from("DXGI"),
            present_threads: Vec::new(),
            present_stacks: Vec::new(),
            low1_fps: None,
            low01_fps: None,
        }
    }

    #[test]
    fn capped_unity_game_is_not_cpu_bound() {
        // Measured in Hollow Knight Silksong: 144 fps cap, GPU 2 ms, CPU busy fills the frame.
        assert_eq!(stats(6.99, 2.2, 6.89).verdict(), Some("frame cap"));
        assert_eq!(stats(6.99, 2.2, 6.89).cap_fps(), Some(144.0));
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
