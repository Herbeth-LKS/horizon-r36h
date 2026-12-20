//! A trace of the last GL work, for a driver that hangs inside a GL call (`WGPU_GLES_TRACE=1`).
//!
//! Each step (a queue command, a buffer or texture made, mapped or freed, a fence wait, a
//! present) is noted in a ring of the last [`RING`] before it runs. A watchdog thread checks
//! every second: when a step has been running for [`STALL`] the ring goes to the log and, with
//! `WGPU_GLES_TRACE_FILE`, to that file (synced), naming the call that never returned and what
//! led to it. Off, each step costs one relaxed load.

use alloc::{collections::VecDeque, format, string::String};
use core::sync::atomic::{AtomicBool, AtomicI32, AtomicU64, Ordering};
use std::{
    sync::{Mutex, OnceLock},
    time::{Duration, Instant},
};

const RING: usize = 1500;
const STALL: Duration = Duration::from_secs(8);

struct Trace {
    start: Instant,
    ring: Mutex<VecDeque<String>>,
    /// Milliseconds since `start` of the last step begun.
    last: AtomicU64,
    /// Steps running (nested ones count once each).
    depth: AtomicI32,
    dumped: AtomicBool,
}

fn trace() -> Option<&'static Trace> {
    static TRACE: OnceLock<Option<Trace>> = OnceLock::new();
    TRACE
        .get_or_init(|| {
            if std::env::var("WGPU_GLES_TRACE").as_deref() != Ok("1") {
                return None;
            }
            std::thread::Builder::new()
                .name(String::from("gl-trace watchdog"))
                .spawn(watchdog)
                .ok()?;
            log::info!("GL trace on: the last {RING} GL steps are dumped after a {STALL:?} stall");
            Some(Trace {
                start: Instant::now(),
                ring: Mutex::new(VecDeque::with_capacity(RING)),
                last: AtomicU64::new(0),
                depth: AtomicI32::new(0),
                dumped: AtomicBool::new(false),
            })
        })
        .as_ref()
}

/// A step running until dropped.
pub(super) struct Step(bool);

impl Drop for Step {
    fn drop(&mut self) {
        if self.0 {
            if let Some(t) = trace() {
                t.depth.fetch_sub(1, Ordering::Relaxed);
            }
        }
    }
}

/// Notes a step (`what` runs only with the trace on) and keeps it running until the guard drops.
pub(super) fn step(what: impl FnOnce() -> String) -> Step {
    let Some(t) = trace() else {
        return Step(false);
    };
    let now = t.start.elapsed();
    let thread = std::thread::current();
    let mut line = format!(
        "{:>9.3}s [{}] {}",
        now.as_secs_f64(),
        thread.name().unwrap_or("?"),
        what()
    );
    if line.len() > 700 {
        let mut cut = 700;
        while !line.is_char_boundary(cut) {
            cut -= 1;
        }
        line.truncate(cut);
        line.push_str("...");
    }
    {
        let mut ring = t.ring.lock().unwrap_or_else(|e| e.into_inner());
        if ring.len() == RING {
            ring.pop_front();
        }
        ring.push_back(line);
    }
    t.last.store(now.as_millis() as u64, Ordering::Relaxed);
    t.depth.fetch_add(1, Ordering::Relaxed);
    Step(true)
}

fn watchdog() {
    loop {
        std::thread::sleep(Duration::from_secs(1));
        let Some(t) = trace() else {
            continue;
        };
        let since = t
            .start
            .elapsed()
            .saturating_sub(Duration::from_millis(t.last.load(Ordering::Relaxed)));
        if t.depth.load(Ordering::Relaxed) <= 0 || since < STALL || t.dumped.load(Ordering::Relaxed)
        {
            continue;
        }
        t.dumped.store(true, Ordering::Relaxed);
        let lines: alloc::vec::Vec<String> = t
            .ring
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .iter()
            .cloned()
            .collect();
        let mut text = format!(
            "GL stalled: the last step has run for {:.1}s and not returned. The last {} steps, oldest first:\n",
            since.as_secs_f64(),
            lines.len()
        );
        for line in &lines {
            text.push_str(line);
            text.push('\n');
        }
        log::error!("{text}");
        if let Ok(path) = std::env::var("WGPU_GLES_TRACE_FILE") {
            if let Ok(mut file) = std::fs::File::create(&path) {
                use std::io::Write as _;
                let _ = file.write_all(text.as_bytes());
                let _ = file.sync_all();
            }
        }
    }
}
