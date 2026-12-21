//! GPU time of each pass and of each frame, from fences (`WGPU_GLES_GPU_TIME=N`: a log line every
//! N seconds, or none with 0). Off by default; Linux (EGL) only.
//!
//! Timer queries are no use on the Mali blob of the R36H (it lists `GL_EXT_disjoint_timer_query`
//! but answers almost none, and those with 0), and its kernel keeps no time for fences. So at the
//! end of each pass the queue puts an EGL fence in the command stream, and a thread of its own
//! waits for the fences in order, noting when each one signals. A pass's GPU time runs from when
//! the GPU could start it (the previous fence signalled, or later, its commands were recorded) to
//! its own fence; when its commands came after the previous fence, the GPU sat idle in between,
//! waiting for the CPU, and that time is counted apart.
//!
//! The fences add no flush: the driver sends the work when it would anyway (a flush per pass made
//! the Mali keep each piece's memory and ran the console out of it while a world loaded, test 33).
//! A fence holds the driver's memory for its work until destroyed, so at most `MAX_WAITING` wait
//! at once; passes past that go untimed.
//!
//! A frame is the passes between two presents; its GPU time, the sum of theirs, is handed to the
//! renderer by `take_frame_times`.

use alloc::{string::String, vec::Vec};
use std::{
    sync::{mpsc, Mutex, OnceLock},
    time::{Duration, Instant},
};

/// Seconds between log lines (0: none), or `None` when off.
pub(super) fn every() -> Option<u32> {
    static EVERY: OnceLock<Option<u32>> = OnceLock::new();
    *EVERY.get_or_init(|| {
        let every = std::env::var("WGPU_GLES_GPU_TIME")
            .ok()
            .and_then(|v| v.parse::<u32>().ok());
        match every {
            Some(0) => log::info!("GL: timing each pass and frame on the GPU, with fences"),
            Some(n) => log::info!(
                "GL: timing each pass and frame on the GPU, with fences, a line every {n} s"
            ),
            None => {}
        }
        every
    })
}

/// Whether passes are timed (`WGPU_GLES_GPU_TIME` set).
pub fn on() -> bool {
    every().is_some()
}

/// Pass times measured so far.
static RESULTS: core::sync::atomic::AtomicU64 = core::sync::atomic::AtomicU64::new(0);

/// How many pass times have been measured so far.
pub fn results() -> u64 {
    RESULTS.load(core::sync::atomic::Ordering::Relaxed)
}

/// Frames presented so far: the frame a pass belongs to.
static FRAME: core::sync::atomic::AtomicU64 = core::sync::atomic::AtomicU64::new(0);

/// A frame was presented: later passes belong to the next.
pub(super) fn presented() {
    if on() {
        FRAME.fetch_add(1, core::sync::atomic::Ordering::Relaxed);
    }
}

/// Frames' GPU times (ms) measured since the last call, oldest first.
pub fn take_frame_times(out: &mut Vec<f32>) {
    if on() {
        out.extend(FRAMES.lock().unwrap().drain(..));
    }
}

static FRAMES: Mutex<Vec<f32>> = Mutex::new(Vec::new());

/// Fences sent to the clock thread and not yet waited for.
static WAITING: core::sync::atomic::AtomicUsize = core::sync::atomic::AtomicUsize::new(0);
const MAX_WAITING: usize = 32;

/// The label of the pass open now.
static OPEN: Mutex<Option<String>> = Mutex::new(None);

/// A pass begins.
pub(super) fn begin(label: &str) {
    *OPEN.lock().unwrap() =
        Some(String::from(if label.is_empty() { "(no label)" } else { label }));
}

/// The pass ends: fence it.
pub(super) unsafe fn end(gl: &glow::Context, context: &super::AdapterContext) {
    let label = OPEN
        .lock()
        .unwrap()
        .take()
        .unwrap_or_else(|| String::from("(no label)"));
    unsafe { fence(gl, context, label) };
}

/// A submit ends: fence what came after its last pass (copies).
pub(super) unsafe fn submitted(gl: &glow::Context, context: &super::AdapterContext) {
    if on() {
        unsafe { fence(gl, context, String::from("(after the passes)")) };
    }
}

#[cfg_attr(not(target_os = "linux"), allow(dead_code))]
struct Fenced {
    label: String,
    frame: u64,
    sync: usize,
    /// When its commands were recorded: the earliest the GPU could start them.
    flushed: Instant,
}

#[cfg(target_os = "linux")]
mod egl_fence {
    pub(super) type Ptr = *mut core::ffi::c_void;
    pub(super) const EGL_SYNC_FENCE_KHR: u32 = 0x30F9;
    pub(super) const EGL_NONE: i32 = 0x3038;
    pub(super) const EGL_CONDITION_SATISFIED_KHR: i32 = 0x30F6;

    #[derive(Clone, Copy)]
    pub(super) struct Functions {
        pub display: usize,
        pub create: unsafe extern "system" fn(Ptr, u32, *const i32) -> Ptr,
        pub destroy: unsafe extern "system" fn(Ptr, Ptr) -> u32,
        pub wait: unsafe extern "system" fn(Ptr, Ptr, i32, u64) -> i32,
    }
}

#[cfg(target_os = "linux")]
unsafe fn fence(gl: &glow::Context, context: &super::AdapterContext, label: String) {
    use egl_fence::*;
    static FUNCTIONS: OnceLock<Option<(Functions, Mutex<mpsc::Sender<Fenced>>)>> =
        OnceLock::new();
    let Some((f, sender)) = FUNCTIONS.get_or_init(|| {
        let (Some(egl), Some(display)) = (context.egl_instance(), context.raw_display()) else {
            log::warn!("GL: no EGL display: GPU timing is off");
            return None;
        };
        let get = |name: &str| egl.get_proc_address(name);
        let (Some(create), Some(destroy), Some(wait)) = (
            get("eglCreateSyncKHR"),
            get("eglDestroySyncKHR"),
            get("eglClientWaitSyncKHR"),
        ) else {
            log::warn!("GL: no EGL_KHR_fence_sync: GPU timing is off");
            return None;
        };
        let f = unsafe {
            Functions {
                display: display.as_ptr() as usize,
                create: core::mem::transmute::<extern "system" fn(), _>(create),
                destroy: core::mem::transmute::<extern "system" fn(), _>(destroy),
                wait: core::mem::transmute::<extern "system" fn(), _>(wait),
            }
        };
        let (sender, receiver) = mpsc::channel();
        let spawned = std::thread::Builder::new()
            .name("GPU clock".into())
            .spawn(move || clock(f, receiver));
        if let Err(e) = spawned {
            log::warn!("GL: no thread for GPU timing ({e}): timing is off");
            return None;
        }
        Some((f, Mutex::new(sender)))
    }) else {
        return;
    };
    let _ = gl;
    if WAITING.load(core::sync::atomic::Ordering::Relaxed) >= MAX_WAITING {
        return;
    }
    let sync = unsafe { (f.create)(f.display as Ptr, EGL_SYNC_FENCE_KHR, [EGL_NONE].as_ptr()) };
    if sync.is_null() {
        return;
    }
    WAITING.fetch_add(1, core::sync::atomic::Ordering::Relaxed);
    let fenced = Fenced {
        label,
        frame: FRAME.load(core::sync::atomic::Ordering::Relaxed),
        sync: sync as usize,
        flushed: Instant::now(),
    };
    if let Err(mpsc::SendError(lost)) = sender.lock().unwrap().send(fenced) {
        unsafe { (f.destroy)(f.display as Ptr, lost.sync as Ptr) };
        WAITING.fetch_sub(1, core::sync::atomic::Ordering::Relaxed);
    }
}

#[cfg(not(target_os = "linux"))]
unsafe fn fence(_gl: &glow::Context, _context: &super::AdapterContext, _label: String) {}

#[cfg(target_os = "linux")]
struct Pass {
    label: String,
    count: u32,
    total: Duration,
    max: Duration,
}

/// The GPU clock thread: waits for each fence in order and adds up what it measures.
#[cfg(target_os = "linux")]
fn clock(f: egl_fence::Functions, receiver: mpsc::Receiver<Fenced>) {
    use egl_fence::*;
    let every = every().unwrap_or(0);
    let mut passes: Vec<Pass> = Vec::new();
    let mut last_signal: Option<Instant> = None;
    // The frame being summed: its number and GPU time so far.
    let mut summing: Option<(u64, Duration)> = None;
    let (mut busy, mut idle, mut late) = (Duration::ZERO, Duration::ZERO, 0u32);
    let mut since = Instant::now();
    while let Ok(fenced) = receiver.recv() {
        let result = unsafe { (f.wait)(f.display as Ptr, fenced.sync as Ptr, 0, 1_000_000_000) };
        let signalled = Instant::now();
        unsafe { (f.destroy)(f.display as Ptr, fenced.sync as Ptr) };
        WAITING.fetch_sub(1, core::sync::atomic::Ordering::Relaxed);
        if result != EGL_CONDITION_SATISFIED_KHR {
            late += 1;
            last_signal = None;
            continue;
        }
        // The GPU could start this pass once the previous one was done and its commands were
        // there; before that, if its commands came later, it waited for the CPU.
        let start = match last_signal {
            Some(previous) if previous > fenced.flushed => previous,
            Some(previous) => {
                idle += fenced.flushed - previous;
                fenced.flushed
            }
            None => fenced.flushed,
        };
        let time = signalled.saturating_duration_since(start);
        last_signal = Some(signalled);
        busy += time;
        RESULTS.fetch_add(1, core::sync::atomic::Ordering::Relaxed);
        match summing {
            Some((frame, total)) if frame != fenced.frame => {
                let mut frames = FRAMES.lock().unwrap();
                if frames.len() < 240 {
                    frames.push(total.as_secs_f32() * 1000.0);
                }
                summing = Some((fenced.frame, time));
            }
            Some((frame, total)) => summing = Some((frame, total + time)),
            None => summing = Some((fenced.frame, time)),
        }
        match passes.iter_mut().find(|p| p.label == fenced.label) {
            Some(p) => {
                p.count += 1;
                p.total += time;
                p.max = p.max.max(time);
            }
            None => passes.push(Pass {
                label: fenced.label,
                count: 1,
                total: time,
                max: time,
            }),
        }
        if every == 0 {
            passes.clear();
            (busy, idle, late) = (Duration::ZERO, Duration::ZERO, 0);
            continue;
        }
        let secs = since.elapsed().as_secs_f64();
        if secs < every as f64 {
            continue;
        }
        since = Instant::now();
        passes.sort_by(|a, b| b.total.cmp(&a.total));
        let ms_per_s = |d: Duration| d.as_secs_f64() * 1000.0 / secs;
        let mut line = alloc::format!(
            "GL GPU time over {secs:.0} s: busy {:.0} ms per second, idle waiting for the CPU {:.0}",
            ms_per_s(busy),
            ms_per_s(idle)
        );
        for p in passes.iter().take(12) {
            line += &alloc::format!(
                "; {} {:.2} ms x {:.0}/s (max {:.1})",
                p.label,
                p.total.as_secs_f64() * 1000.0 / p.count as f64,
                p.count as f64 / secs,
                p.max.as_secs_f64() * 1000.0
            );
        }
        if late > 0 {
            line += &alloc::format!("; {late} fences not signalled in 1 s");
        }
        log::info!("{line}");
        passes.clear();
        (busy, idle, late) = (Duration::ZERO, Duration::ZERO, 0);
    }
}
