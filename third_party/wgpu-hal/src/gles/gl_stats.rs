//! Where the GL backend spends a frame's time, for tuning on slow devices
//! (`WGPU_GLES_STATS=<seconds>`): the parts of a present (blit, `eglSwapBuffers`, the KMS page
//! flip and the wait for the previous one) and of queue submissions (their time, draw calls and
//! uploads), summed and logged once per interval, per frame. Off, each sample is one relaxed load.

use core::sync::atomic::{AtomicU64, Ordering};
use std::{
    sync::{Mutex, OnceLock},
    time::{Duration, Instant},
};

#[derive(Clone, Copy)]
pub(super) enum Part {
    /// The whole present, from making the surface current to the page flip queued.
    Present,
    /// Making the window surface current and blitting the frame into it.
    Blit,
    SwapBuffers,
    /// Locking the GBM buffer, the mode set or page flip.
    Kms,
    /// Waiting for the previous page flip to land (the display's vblank).
    FlipWait,
    /// Queue submissions: running the recorded GL commands.
    Submit,
    /// Inside submissions: draw and dispatch calls.
    CmdDraw,
    /// Inside submissions: buffer and texture copies and clears of buffers.
    CmdCopy,
    /// Inside submissions: framebuffer setup, attachment clears and invalidation.
    CmdPass,
    /// Inside submissions: everything else (programs, bindings, vertex state...).
    CmdState,
    /// Mapping, unmapping and flushing buffers (staging writes), outside submissions.
    Map,
    /// Creating and destroying buffers.
    Buffers,
    /// `glFinish` before the swap (`WGPU_GLES_FINISH_BEFORE_SWAP=1`): the GPU's own time.
    Finish,
    /// Waiting for a free image, with every one drawn to or on its way to the screen.
    ImageWait,
    /// The presenting thread waiting for a frame's GPU work: in parallel with the rest.
    FenceWait,
}

const PARTS: usize = 15;
const NAMES: [&str; PARTS] = [
    "present", "blit", "swap", "kms", "flip wait", "submit", "draw", "copy", "pass", "state",
    "map", "buffers", "gpu finish", "image wait", "fence wait",
];

/// Whether the present waits for the GPU (`glFinish`) before the swap, to time the GPU apart.
pub(super) fn finish_before_swap() -> bool {
    static ON: OnceLock<bool> = OnceLock::new();
    *ON.get_or_init(|| std::env::var("WGPU_GLES_FINISH_BEFORE_SWAP").as_deref() == Ok("1"))
}

#[derive(Clone, Copy)]
pub(super) enum Count {
    Draws,
    Uploads,
}

static NANOS: [AtomicU64; PARTS] = [const { AtomicU64::new(0) }; PARTS];
static COUNTS: [AtomicU64; 2] = [const { AtomicU64::new(0) }; 2];
static FRAMES: AtomicU64 = AtomicU64::new(0);

fn every() -> Option<Duration> {
    static EVERY: OnceLock<Option<Duration>> = OnceLock::new();
    *EVERY.get_or_init(|| {
        std::env::var("WGPU_GLES_STATS")
            .ok()
            .and_then(|v| v.parse::<f32>().ok())
            .filter(|s| *s > 0.0)
            .map(Duration::from_secs_f32)
    })
}

/// Times a part until dropped.
pub(super) struct Timer(Option<(Part, Instant)>);

impl Drop for Timer {
    fn drop(&mut self) {
        if let Some((part, start)) = self.0 {
            NANOS[part as usize].fetch_add(start.elapsed().as_nanos() as u64, Ordering::Relaxed);
        }
    }
}

pub(super) fn time(part: Part) -> Timer {
    Timer(every().map(|_| (part, Instant::now())))
}

/// Logs a command that held the CPU for more than `SLOW`, with the last copies between buffers
/// before it: a driver may put a copy's cost on the draw that follows it.
pub(super) struct Slow<'a>(Option<(&'a super::Command, Instant)>);

const SLOW: Duration = Duration::from_millis(30);

pub(super) fn slow(command: &super::Command) -> Slow<'_> {
    Slow(every().map(|_| (command, Instant::now())))
}

impl Drop for Slow<'_> {
    fn drop(&mut self) {
        static COPIES: Mutex<std::collections::VecDeque<(Instant, alloc::string::String)>> =
            Mutex::new(std::collections::VecDeque::new());
        let Some((command, start)) = self.0 else {
            return;
        };
        let took = start.elapsed();
        let mut copies = COPIES.lock().unwrap_or_else(|e| e.into_inner());
        if took >= SLOW {
            let mut what = alloc::format!("{command:?}");
            what.truncate(what.floor_char_boundary(220));
            let mut line = alloc::format!("slow GL command: {:.0} ms in {what}", took.as_secs_f64() * 1e3);
            for (at, copy) in copies.iter() {
                let ago = start.saturating_duration_since(*at).as_secs_f64() * 1e3;
                line.push_str(&alloc::format!("; {ago:.0} ms before: {copy}"));
            }
            log::info!("{line}");
        }
        if let super::Command::CopyBufferToBuffer { dst, copy, .. } = command {
            if copies.len() == 4 {
                copies.pop_front();
            }
            copies.push_back((
                start,
                alloc::format!(
                    "{} bytes into {:?} at {}{}",
                    copy.size,
                    dst.raw.map(|b| b.0.get()),
                    copy.dst_offset,
                    if dst.streamed { " (terrain)" } else { "" }
                ),
            ));
        }
    }
}

pub(super) fn count(what: Count, n: u64) {
    if every().is_some() {
        COUNTS[what as usize].fetch_add(n, Ordering::Relaxed);
    }
}

/// A frame was presented: logs the summary once the interval has passed.
pub(super) fn frame() {
    let Some(every) = every() else {
        return;
    };
    FRAMES.fetch_add(1, Ordering::Relaxed);
    static SINCE: Mutex<Option<Instant>> = Mutex::new(None);
    let mut since = SINCE.lock().unwrap_or_else(|e| e.into_inner());
    let now = Instant::now();
    let start = *since.get_or_insert(now);
    if now.duration_since(start) < every {
        return;
    }
    *since = Some(now);
    let frames = FRAMES.swap(0, Ordering::Relaxed).max(1) as f64;
    let mut line = alloc::format!(
        "GL per frame over {:.0}s ({} frames):",
        now.duration_since(start).as_secs_f64(),
        frames
    );
    for (i, name) in NAMES.iter().enumerate() {
        let ms = NANOS[i].swap(0, Ordering::Relaxed) as f64 / 1e6 / frames;
        line.push_str(&alloc::format!(" {name} {ms:.1} ms,"));
    }
    let draws = COUNTS[Count::Draws as usize].swap(0, Ordering::Relaxed) as f64 / frames;
    let uploads = COUNTS[Count::Uploads as usize].swap(0, Ordering::Relaxed) as f64 / frames;
    line.push_str(&alloc::format!(" {draws:.0} draws, {uploads:.1} texture uploads"));
    log::info!("{line}");
}
