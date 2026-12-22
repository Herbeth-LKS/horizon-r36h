//! The loading screen of the R36H port: shown from the moment the KMS display opens until the
//! game's menu is ready, over the game's own loading frames, which stay hidden meanwhile.
//!
//! The game takes about a minute to reach its menu and its render thread is blocked for most of
//! it, so a thread of its own draws here, with the CPU, into a DRM dumb buffer the display puts
//! on screen. No GPU, framebuffer console or second process is involved: the mode set is the
//! same one a frame uses. `WGPU_KMS_SPLASH_LOG=<latest.log>` turns it on; the bar follows the
//! steps the game writes there.
//!
//! If a start with it never reaches the menu, the next one goes without it: the file
//! `WGPU_KMS_SPLASH_GUARD` names is made at the start and removed by the first frame shown.

use alloc::{format, string::String, string::ToString, sync::Arc};
use core::sync::atomic::{AtomicBool, Ordering};
use std::path::PathBuf;
use std::time::{Duration, Instant};

mod art;
use art::{Log, Canvas, BANDS, H, W};

/// Longest time the game's frames stay hidden: past it the screen goes to the game as it is.
const LIMIT: Duration = Duration::from_secs(180);

/// The mapped buffer on screen: XRGB8888, `pitch` bytes a line.
pub(super) struct Pixels {
    pub(super) mem: *mut u8,
    pub(super) len: usize,
    pub(super) pitch: usize,
    pub(super) width: usize,
    pub(super) height: usize,
}

unsafe impl Send for Pixels {}

impl Pixels {
    /// Copies the picture's rows `y0..y1`, centred; a smaller screen crops it.
    fn copy(&self, t: &Canvas, y0: usize, y1: usize) {
        let (ox, oy) = (self.width.saturating_sub(W) / 2, self.height.saturating_sub(H) / 2);
        let w = W.min(self.width);
        for y in y0..y1.min(H) {
            let start = (y + oy) * self.pitch + ox * 4;
            if y + oy >= self.height || start + w * 4 > self.len {
                break;
            }
            let row = &t.px[y * W..y * W + w];
            // In bounds by the check above, and only this thread writes the mapping.
            unsafe {
                core::ptr::copy_nonoverlapping(row.as_ptr().cast::<u8>(), self.mem.add(start), w * 4);
            }
        }
    }
}

/// What the start asked for: the log to follow and the guard file.
pub(super) struct Config {
    log: PathBuf,
    guard: Option<PathBuf>,
}

/// Whether this start shows the loading screen. One whose last start died behind it does not,
/// once.
pub(super) fn config() -> Option<Config> {
    static TAKEN: AtomicBool = AtomicBool::new(false);
    let path = |name| std::env::var_os(name).filter(|p| !p.is_empty()).map(PathBuf::from);
    let log = path("WGPU_KMS_SPLASH_LOG")?;
    // The first display only: one opened later belongs to a game already running.
    if TAKEN.swap(true, Ordering::Relaxed) {
        return None;
    }
    let guard = path("WGPU_KMS_SPLASH_GUARD");
    if let Some(guard) = &guard {
        if guard.exists() {
            log::warn!("KMS: the last start never left the loading screen; this one goes without it");
            let _ = std::fs::remove_file(guard);
            return None;
        }
        // On the card before anything can hang.
        if let Err(e) = std::fs::File::create(guard).and_then(|f| f.sync_all()) {
            log::warn!("KMS: loading screen guard {}: {e}", guard.display());
        }
    }
    Some(Config { log, guard })
}

/// A loading screen is up: no frame of the game's is seen.
static COVERS: AtomicBool = AtomicBool::new(false);

/// Whether the game's frames are hidden behind a loading screen now.
pub fn covering() -> bool {
    COVERS.load(Ordering::Acquire)
}

/// The loading screen while it runs.
pub(super) struct Splash {
    /// The game may show its frames.
    released: Arc<AtomicBool>,
    stop: Arc<AtomicBool>,
    thread: std::sync::Mutex<Option<std::thread::JoinHandle<()>>>,
    guard: Option<PathBuf>,
}

/// The parts of the picture that never change.
pub(super) struct Background(Canvas);

/// Draws the picture before the first step, for the buffer to hold when it goes on screen.
pub(super) fn first_picture(pixels: &Pixels) -> Background {
    let mut base = art::background();
    art::still(&mut base);
    let mut t = Canvas { px: base.px.clone() };
    art::frame(&mut t, &base, 0.0, 0.0, 0);
    pixels.copy(&t, 0, pixels.height);
    Background(base)
}

impl Splash {
    /// Starts animating `pixels`, already on screen. `unmap` runs when the thread is done.
    pub(super) fn start(
        config: Config,
        pixels: Pixels,
        base: Background,
        unmap: impl FnOnce(Pixels) + Send + 'static,
    ) -> Result<Self, String> {
        let released = Arc::new(AtomicBool::new(false));
        let stop = Arc::new(AtomicBool::new(false));
        let (released2, stop2) = (released.clone(), stop.clone());
        let log = config.log;
        COVERS.store(true, Ordering::Release);
        let thread = std::thread::Builder::new()
            .name("loading screen".to_string())
            .spawn(move || {
                let why = animate(&pixels, &base.0, log, &stop2);
                log::info!("KMS: loading screen done: {why}");
                COVERS.store(false, Ordering::Release);
                released2.store(true, Ordering::Release);
                unmap(pixels);
            })
            .map_err(|e| {
                COVERS.store(false, Ordering::Release);
                format!("loading screen thread: {e}")
            })?;
        Ok(Self {
            released,
            stop,
            thread: std::sync::Mutex::new(Some(thread)),
            guard: config.guard,
        })
    }

    /// Whether the game's frames stay hidden for now.
    pub(super) fn holds(&self) -> bool {
        !self.released.load(Ordering::Acquire)
    }

    /// A frame of the game reached the screen: the start went well.
    pub(super) fn game_shown(&self) {
        if let Some(guard) = &self.guard {
            let _ = std::fs::remove_file(guard);
        }
    }

    /// Ends the animation and waits for its thread.
    pub(super) fn stop(&self) {
        self.stop.store(true, Ordering::Relaxed);
        let thread = self.thread.lock().unwrap_or_else(|e| e.into_inner()).take();
        if let Some(thread) = thread {
            let _ = thread.join();
        }
    }
}

/// Draws 20 frames a second until the menu is ready; returns why it ended.
fn animate(pixels: &Pixels, base: &Canvas, log: PathBuf, stop: &AtomicBool) -> String {
    let mut log = Log { path: log, read: 0, rest: String::new() };
    let mut t = Canvas { px: base.px.clone() };
    let start = Instant::now();
    let (mut step, mut step_at, mut shown) = (0.0f32, Instant::now(), 0.0f32);
    let mut ready: Option<Instant> = None;
    loop {
        let time = start.elapsed().as_secs_f32();
        for line in log.lines() {
            if ready.is_none() && line.contains(art::READY) {
                (step, ready) = (1.0, Some(Instant::now()));
            }
            if art::ERRORS.iter().any(|e| line.contains(e)) {
                return format!("the game shows an error screen ({time:.1} s)");
            }
            for &(text, value) in art::MILESTONES {
                if value > step && line.contains(text) {
                    (step, step_at) = (value, Instant::now());
                }
            }
        }
        // Between two steps the bar creeps on, never past the next one.
        let next = art::MILESTONES.iter().map(|m| m.1).find(|&v| v > step).unwrap_or(1.0);
        let creep = (next - step) * 0.85 * (1.0 - (-step_at.elapsed().as_secs_f32() / 10.0).exp());
        let target = if ready.is_some() { 1.0 } else { step + creep };
        shown += (target - shown) * if ready.is_some() { 0.4 } else { 0.12 };
        art::frame(&mut t, base, time, shown, art::step_of(shown));
        for &(y0, y1) in &BANDS {
            pixels.copy(&t, y0, y1);
        }
        // The bar fills up, then the menu.
        if ready.is_some_and(|at| at.elapsed() > Duration::from_millis(350)) {
            return format!("the menu is ready ({time:.1} s)");
        }
        if stop.load(Ordering::Relaxed) {
            return format!("the display closes ({time:.1} s)");
        }
        if start.elapsed() > LIMIT {
            return format!("time limit ({time:.1} s)");
        }
        std::thread::sleep(Duration::from_millis(50));
    }
}
