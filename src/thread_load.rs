//! How busy a game's busiest thread really is.
//!
//! Without Reflex markers the only CPU time per frame is the gap between two present calls, and a
//! frame limiter that waits inside the game fills that gap: a game capped at 60 looks like a CPU that
//! can only do 60. The threads' own CPU time leaves the waiting out (a limiter that spins instead of
//! sleeping still counts as work, so this is the most the CPU can need, not the least).
//!
//! Read from Windows' process list, which opens no handle to the game.

use std::collections::{HashMap, VecDeque};
use std::time::{Duration, Instant};

/// How often the list is read (about 3 ms each time), and so how far back the share is measured.
const INTERVAL: Duration = Duration::from_secs(1);

#[link(name = "ntdll")]
unsafe extern "system" {
    fn NtQuerySystemInformation(class: u32, info: *mut core::ffi::c_void, len: u32, needed: *mut u32) -> i32;
}
const SYSTEM_PROCESS_INFORMATION: u32 = 5;
const STATUS_INFO_LENGTH_MISMATCH: i32 = 0xC000_0004_u32 as i32;

/// Thread id -> CPU time so far, in 100 ns units.
type Times = HashMap<u64, u64>;

#[derive(Default)]
pub struct ThreadLoad {
    pid: u32,
    samples: VecDeque<(Instant, Times)>,
    buf: Vec<u64>,
}

impl ThreadLoad {
    /// The share of the last second (0 to 1) the busiest thread of `pid` was running, or `None` until
    /// there are two samples of it. Takes a new sample when one is due.
    pub fn busiest(&mut self, pid: u32) -> Option<f64> {
        if pid != self.pid {
            self.pid = pid;
            self.samples.clear();
        }
        if self.samples.back().is_none_or(|(at, _)| at.elapsed() >= INTERVAL) {
            match thread_times(pid, &mut self.buf) {
                Some(times) => self.samples.push_back((Instant::now(), times)),
                None => self.samples.clear(),
            }
            if self.samples.len() > 2 {
                self.samples.pop_front();
            }
        }
        let ((from, old), (to, new)) = (self.samples.front()?, self.samples.back()?);
        busiest_share(old, new, to.duration_since(*from))
    }
}

fn busiest_share(old: &Times, new: &Times, wall: Duration) -> Option<f64> {
    if wall.is_zero() {
        return None;
    }
    let most = new.iter().filter_map(|(tid, t)| Some(t.saturating_sub(*old.get(tid)?))).max()?;
    Some((most as f64 / 1e7 / wall.as_secs_f64()).min(1.0))
}

/// The CPU time of each thread of `pid`. `None` if the process is gone or Windows refuses the list.
fn thread_times(pid: u32, buf: &mut Vec<u64>) -> Option<Times> {
    // Where the fields are in the 64-bit SYSTEM_PROCESS_INFORMATION and the SYSTEM_THREAD_INFORMATION
    // entries that follow it.
    const PROCESS_SIZE: usize = 256;
    const PROCESS_ID: usize = 80;
    const THREAD_SIZE: usize = 80;
    const THREAD_ID: usize = 48;
    let mut len = 0u32;
    // The list can grow between two calls: a few tries.
    let mut status = STATUS_INFO_LENGTH_MISMATCH;
    for _ in 0..4 {
        status = unsafe { NtQuerySystemInformation(SYSTEM_PROCESS_INFORMATION, buf.as_mut_ptr().cast(), (buf.len() * 8) as u32, &mut len) };
        if status != STATUS_INFO_LENGTH_MISMATCH {
            break;
        }
        buf.resize((len as usize + 65_536) / 8, 0);
    }
    if status < 0 {
        return None;
    }
    let bytes = unsafe { std::slice::from_raw_parts(buf.as_ptr().cast::<u8>(), (len as usize).min(buf.len() * 8)) };
    let u32_at = |o: usize| Some(u32::from_le_bytes(bytes.get(o..o + 4)?.try_into().ok()?));
    let u64_at = |o: usize| Some(u64::from_le_bytes(bytes.get(o..o + 8)?.try_into().ok()?));
    let mut at = 0usize;
    loop {
        if u64_at(at + PROCESS_ID)? == u64::from(pid) {
            return (0..u32_at(at + 4)? as usize)
                .map(|i| {
                    let t = at + PROCESS_SIZE + i * THREAD_SIZE;
                    // Kernel time, then user time.
                    Some((u64_at(t + THREAD_ID)?, u64_at(t)? + u64_at(t + 8)?))
                })
                .collect();
        }
        match u32_at(at)? {
            0 => return None,
            next => at += next as usize,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_busiest_thread_sets_the_share() {
        let old = Times::from([(1, 0), (2, 100)]);
        // Thread 3 started in between: no earlier time to compare with.
        let new = Times::from([(1, 7_900_000), (2, 1_000_100), (3, 9_000_000)]);
        assert_eq!(busiest_share(&old, &new, Duration::from_secs(1)), Some(0.79));
        assert_eq!(busiest_share(&old, &new, Duration::ZERO), None);
    }

    #[test]
    fn a_spinning_thread_shows_in_the_process_list() {
        use windows::Win32::System::Threading::{GetCurrentProcessId, GetCurrentThreadId};
        let (pid, tid) = unsafe { (GetCurrentProcessId(), u64::from(GetCurrentThreadId())) };
        let mut buf = Vec::new();
        let before = thread_times(pid, &mut buf).unwrap()[&tid];
        let start = Instant::now();
        while start.elapsed() < Duration::from_millis(200) {
            std::hint::spin_loop();
        }
        let ran = thread_times(pid, &mut buf).unwrap()[&tid] - before;
        assert!((500_000..3_000_000).contains(&ran), "{ran} x 100 ns for 200 ms of spinning");
        assert!(thread_times(u32::MAX, &mut buf).is_none());
    }
}
