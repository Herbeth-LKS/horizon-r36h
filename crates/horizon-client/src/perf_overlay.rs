//! The performance overlay (Horizon's Overlay setting): frames per second,
//! frame, CPU, GPU and wait times, and a graph of recent frame times.
use crate::{
    gfx::NotDrawn,
    graphics::Overlay,
    hud::{HudAtlas, HudBatch, HudGlyphScratch, rgba},
};
use std::cell::RefCell;
use std::collections::VecDeque;
use std::fmt::Write as _;
use std::time::{Duration, Instant};

const HISTORY: usize = 160;
const DIGITS: [&str; 10] = ["0", "1", "2", "3", "4", "5", "6", "7", "8", "9"];

thread_local! {
    static OVERLAY_GLYPH_SCRATCH: RefCell<HudGlyphScratch> = RefCell::new(HudGlyphScratch::new());
}

struct StackStr<const N: usize> {
    buf: [u8; N],
    len: usize,
}
impl<const N: usize> StackStr<N> {
    #[inline]
    fn new() -> Self {
        Self {
            buf: [0; N],
            len: 0,
        }
    }
    #[inline]
    fn as_str(&self) -> &str {
        std::str::from_utf8(&self.buf[..self.len]).unwrap_or("")
    }
}
impl<const N: usize> std::fmt::Write for StackStr<N> {
    #[inline]
    fn write_str(&mut self, s: &str) -> std::fmt::Result {
        let bytes = s.as_bytes();
        let rem = N.saturating_sub(self.len);
        let take = bytes.len().min(rem);
        self.buf[self.len..self.len + take].copy_from_slice(&bytes[..take]);
        self.len += take;
        Ok(())
    }
}

/// When the last frame reached the screen, for timing the counters that describe
/// presented frames. A redraw pass that draws nothing (the swapchain gave it no
/// image) must not advance this clock, so short refusals fold into the next
/// presented frame's interval instead of timing that frame from the last empty
/// pass. A `Suspended`/`Occluded` refusal (a minimized or covered window, for
/// arbitrarily long) instead makes the first restored frame report `None`: the
/// clock advances past the gap without recording it as a frame time. Simulation
/// keeps its own per-pass delta; this clock is only for the frame-time/FPS
/// counters.
#[derive(Clone, Copy, Debug)]
pub struct PresentedClock {
    last_presented: Instant,
    /// A `Suspended`/`Occluded` pass was refused since the last presented frame.
    suspended: bool,
}
impl PresentedClock {
    pub fn new(start: Instant) -> Self {
        Self {
            last_presented: start,
            suspended: false,
        }
    }
    fn elapsed_at(&self, now: Instant) -> Duration {
        now.duration_since(self.last_presented)
    }
    /// A pass presented nothing: remember a `Suspended`/`Occluded` refusal (any
    /// other reason, or none where the renderer could not say, folds into the
    /// next presented frame's interval).
    pub fn on_skipped(&mut self, why: Option<NotDrawn>) {
        if matches!(why, Some(NotDrawn::Suspended | NotDrawn::Occluded)) {
            self.suspended = true;
        }
    }
    /// A pass presented a frame at `now`: advances the clock and returns the
    /// interval since the last presented frame to record for it — `None` when
    /// that interval spans a `Suspended`/`Occluded` refusal, so the gap is not
    /// recorded as a frame time. `export_step` is the synthetic frame step
    /// while exporting, reported instead of the wall interval.
    pub fn on_presented(
        &mut self,
        now: Instant,
        export_step: Option<Duration>,
    ) -> Option<Duration> {
        let elapsed = self.elapsed_at(now);
        self.last_presented = now;
        let suspended = self.suspended;
        self.suspended = false;
        match export_step {
            Some(step) => Some(step),
            None if suspended => None,
            None => Some(elapsed),
        }
    }
}

/// `HORIZON_FPS_ONLY=1`: the overlay's FPS mode is the number alone, small in the corner, for
/// screens as small as the R36H's. The mode with the graph keeps every time.
fn fps_only() -> bool {
    static ONLY: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *ONLY.get_or_init(|| std::env::var("HORIZON_FPS_ONLY").is_ok_and(|v| v == "1"))
}

#[derive(Default)]
pub struct FrameGraph {
    /// Frame, CPU, GPU and wait milliseconds of recent frames, oldest first.
    frames: VecDeque<(f32, f32, f32, f32)>,
    /// The resolution scale Dynamic Resolution has the world at, in percent, while it is on:
    /// the numbers above were measured at a resolution that moves.
    pub dynamic_scale: Option<u32>,
    /// `HORIZON_FRAME_LOG=<seconds>`: a summary of the frames in each interval goes to the log.
    log: FrameLog,
}

/// Frame times gathered for the periodic summary (`HORIZON_FRAME_LOG`).
#[derive(Default)]
struct FrameLog {
    /// The interval, once read from the environment (`Some(None)`: off).
    every: Option<Option<Duration>>,
    since: Option<Instant>,
    frames: Vec<f32>,
    cpu: f32,
    gpu: f32,
    wait: f32,
    /// `HORIZON_FRAME_LOG_SLOW=<ms>`: frames slower than this get a line of their own (100).
    slow: Option<f32>,
    thread: Option<ThreadTimes>,
}

/// What the kernel counts of this thread, read once a frame while `HORIZON_FRAME_LOG_SLOW` is
/// set: a slow frame's line says whether it ran, waited for a core or waited for something else.
struct ThreadTimes {
    /// None where the kernel keeps no such file (the R36H's, as test 43 showed).
    schedstat: Option<std::fs::File>,
    stat: std::fs::File,
    ran_ns: u64,
    queued_ns: u64,
    faults: u64,
    /// Page faults and ticks of CPU of the whole game, for what the other threads did meanwhile.
    others: std::fs::File,
    game_faults: u64,
    game_ticks: u64,
}

/// What a frame took of the kernel's counts (`ThreadTimes`).
struct Since {
    /// Milliseconds run and queued for a core.
    ran: Option<(f32, f32)>,
    faults: u64,
    game_faults: u64,
    /// The whole game's CPU time, in hundredths of a second.
    game_ticks: u64,
}

impl ThreadTimes {
    fn open() -> Option<Self> {
        let mut times = Self {
            schedstat: std::fs::File::open("/proc/thread-self/schedstat").ok(),
            stat: std::fs::File::open("/proc/thread-self/stat").ok()?,
            others: std::fs::File::open("/proc/self/stat").ok()?,
            ran_ns: 0,
            queued_ns: 0,
            faults: 0,
            game_faults: 0,
            game_ticks: 0,
        };
        let read = times.since_last();
        log::info!(
            "frames: slow ones named with this thread's faults ({}) and time in line ({})",
            read.is_some(),
            read.as_ref().is_some_and(|since| since.ran.is_some())
        );
        read.map(|_| times)
    }

    /// What was counted since the last call.
    fn since_last(&mut self) -> Option<Since> {
        let ran = self.schedstat.as_mut().and_then(|file| {
            let text = read_again(file)?;
            let mut words = text.split_whitespace().map(str::parse::<u64>);
            Some((words.next()?.ok()?, words.next()?.ok()?))
        });
        let ran = ran.map(|(ran, queued)| {
            let ms = |now: u64, before: u64| now.saturating_sub(before) as f32 / 1e6;
            let since = (ms(ran, self.ran_ns), ms(queued, self.queued_ns));
            (self.ran_ns, self.queued_ns) = (ran, queued);
            since
        });
        let (faults, _) = faults_and_ticks(&read_again(&mut self.stat)?)?;
        let (game_faults, game_ticks) = faults_and_ticks(&read_again(&mut self.others)?)?;
        let since = Since {
            ran,
            faults: faults.saturating_sub(self.faults),
            game_faults: game_faults.saturating_sub(self.game_faults),
            game_ticks: game_ticks.saturating_sub(self.game_ticks),
        };
        (self.faults, self.game_faults, self.game_ticks) = (faults, game_faults, game_ticks);
        Some(since)
    }
}

fn read_again(file: &mut std::fs::File) -> Option<String> {
    use std::io::{Read, Seek, SeekFrom};
    let mut text = String::new();
    file.seek(SeekFrom::Start(0)).ok()?;
    file.read_to_string(&mut text).ok()?;
    Some(text)
}

/// Major page faults and CPU ticks (user and system) of a `/proc/.../stat` line. The name, in
/// parentheses, may hold spaces.
fn faults_and_ticks(stat: &str) -> Option<(u64, u64)> {
    let fields: Vec<&str> = stat.rsplit_once(')')?.1.split_whitespace().collect();
    let field = |i: usize| fields.get(i)?.parse::<u64>().ok();
    Some((field(9)?, field(11)? + field(12)?))
}

impl FrameLog {
    fn add(&mut self, frame_ms: f32, cpu_ms: f32, gpu_ms: f32, wait_ms: f32) {
        let every = *self.every.get_or_insert_with(|| {
            std::env::var("HORIZON_FRAME_LOG")
                .ok()
                .and_then(|v| v.parse::<f32>().ok())
                .filter(|s| *s > 0.0)
                .map(Duration::from_secs_f32)
        });
        let Some(every) = every else {
            return;
        };
        let now = Instant::now();
        let since = *self.since.get_or_insert(now);
        if self.slow.is_none() {
            let asked = std::env::var("HORIZON_FRAME_LOG_SLOW")
                .ok()
                .and_then(|v| v.parse::<f32>().ok())
                .filter(|ms| *ms > 0.0);
            self.slow = Some(asked.unwrap_or(100.0));
            self.thread = asked.and_then(|_| ThreadTimes::open());
        }
        let thread = self.thread.as_mut().and_then(ThreadTimes::since_last);
        // A long stall on a line of its own, for what the log says around it.
        if frame_ms > self.slow.unwrap_or(100.0) {
            let thread = thread.map_or(String::new(), |since| {
                let ran = since.ran.map_or(String::new(), |(ran, queued)| {
                    format!(" ran {ran:.0} queued {queued:.0},")
                });
                format!(
                    ";{ran} {} major faults here, {} in the game, its CPU {} ms",
                    since.faults,
                    since.game_faults,
                    since.game_ticks * 10
                )
            });
            log::info!(
                "frames: one of {frame_ms:.0} ms (cpu {cpu_ms:.0} gpu {gpu_ms:.0} wait {wait_ms:.0}{thread})"
            );
        }
        self.frames.push(frame_ms);
        self.cpu += cpu_ms;
        self.gpu += gpu_ms;
        self.wait += wait_ms;
        let span = now.duration_since(since);
        if span < every {
            return;
        }
        let n = self.frames.len() as f32;
        self.frames.sort_by(f32::total_cmp);
        let pct = |p: f32| self.frames[((n - 1.0) * p) as usize];
        let slow = self.frames.iter().filter(|&&f| f > 50.0).count();
        log::info!(
            "frames: {:.1} fps over {:.0}s; frame ms median {:.1} p95 {:.1} max {:.1}, {} over 50 ms; \
             mean cpu {:.1} gpu {:.1} wait {:.1}",
            n / span.as_secs_f32(),
            span.as_secs_f32(),
            pct(0.5),
            pct(0.95),
            pct(1.0),
            slow,
            self.cpu / n,
            self.gpu / n,
            self.wait / n,
        );
        self.frames.clear();
        (self.cpu, self.gpu, self.wait) = (0.0, 0.0, 0.0);
        self.since = Some(now);
    }
}
impl FrameGraph {
    /// One presented frame's times. `wait_ms`: the render thread blocked on the GPU or the
    /// display (acquiring, presenting, the submit thread), in the frame but in neither the
    /// CPU's time nor the GPU's. GPU timestamps arrive asynchronously, a frame or more
    /// behind the frame that submits them, so a pass with no fresh sample (`gpu_ms: None`)
    /// repeats the last known GPU time instead of reporting 0; `frame_ms` is the interval
    /// since the last presented frame, so the held value is never paired with the tiny
    /// interval of an empty pass.
    pub fn record(&mut self, frame_ms: f32, cpu_ms: f32, gpu_ms: Option<f32>, wait_ms: f32) {
        let gpu = gpu_ms.unwrap_or_else(|| self.frames.back().map_or(0.0, |f| f.2));
        self.log.add(frame_ms, cpu_ms, gpu, wait_ms);
        if self.frames.len() == HISTORY {
            self.frames.pop_front();
        }
        self.frames.push_back((frame_ms, cpu_ms, gpu, wait_ms));
    }
    pub fn draw(&self, mode: Overlay, batch: &mut HudBatch, atlas: &HudAtlas) {
        if mode == Overlay::Off || self.frames.is_empty() {
            return;
        }
        let mut sum_frame = 0.0f32;
        let mut sum_cpu = 0.0f32;
        let mut sum_gpu = 0.0f32;
        let mut sum_wait = 0.0f32;
        let mut worst = 0.0f32;
        for &(f, c, g, w) in &self.frames {
            sum_frame += f;
            sum_cpu += c;
            sum_gpu += g;
            sum_wait += w;
            worst = worst.max(f);
        }
        let inv_n = 1.0 / self.frames.len() as f32;
        let (frame, cpu, gpu, wait) = (
            sum_frame * inv_n,
            sum_cpu * inv_n,
            sum_gpu * inv_n,
            sum_wait * inv_n,
        );
        if mode == Overlay::Fps && fps_only() {
            let mut fps = StackStr::<16>::new();
            let _ = write!(fps, "{:.0}", 1000.0 / frame.max(0.001));
            let x = batch.width - atlas.font.width(fps.as_str()) - 3.0;
            OVERLAY_GLYPH_SCRATCH.with(|cell| {
                batch.text_with_scratch(
                    atlas,
                    fps.as_str(),
                    x,
                    3.0,
                    rgba(255, 255, 255, 170),
                    true,
                    &mut cell.borrow_mut(),
                );
            });
            return;
        }
        let mut line0 = StackStr::<64>::new();
        match self.dynamic_scale {
            Some(scale) => {
                let _ = write!(line0, "{:.0} fps  res {scale}%", 1000.0 / frame.max(0.001));
            }
            None => {
                let _ = write!(line0, "{:.0} fps", 1000.0 / frame.max(0.001));
            }
        }
        let mut line1 = StackStr::<64>::new();
        let _ = write!(line1, "frame {frame:.1} ms  max {worst:.1}");
        let lines = [line0.as_str(), line1.as_str()];
        // The times on a line of their own, each right-aligned in a slot as wide as the widest
        // two-digit time, so neither they nor the box move as they change.
        let mut cpu_s = StackStr::<16>::new();
        let mut gpu_s = StackStr::<16>::new();
        let mut wait_s = StackStr::<16>::new();
        let _ = write!(cpu_s, "{cpu:.1}");
        let _ = write!(gpu_s, "{gpu:.1}");
        let _ = write!(wait_s, "{wait:.1}");
        let times = [
            ("cpu ", cpu_s.as_str()),
            ("  gpu ", gpu_s.as_str()),
            ("  wait ", wait_s.as_str()),
        ];
        let digit = DIGITS
            .iter()
            .map(|d| atlas.font.width(d))
            .fold(0.0f32, f32::max);
        let min_slot = 3.0 * digit + atlas.font.width(".");
        let time_widths = times.map(|(label, value)| {
            let lw = atlas.font.width(label);
            let vw = atlas.font.width(value);
            (lw, vw, min_slot.max(vw))
        });
        let times_width =
            time_widths.iter().map(|&(lw, _, sw)| lw + sw).sum::<f32>() + atlas.font.width(" ms");
        let rows = lines.len() + 1;
        let width = 120.0f32.max(
            lines
                .iter()
                .map(|l| atlas.font.width(l))
                .fold(times_width, f32::max)
                + 6.0,
        );
        let x = batch.width - width - 2.0;
        let graph = if mode == Overlay::Graph { 42.0 } else { 0.0 };
        batch.fill(
            atlas,
            x,
            2.0,
            width,
            4.0 + rows as f32 * 10.0 + graph,
            rgba(0, 0, 0, 144),
        );
        OVERLAY_GLYPH_SCRATCH.with(|cell| {
            let mut scratch = cell.borrow_mut();
            for (i, &line) in lines.iter().enumerate() {
                let color = if i == 0 {
                    rgba(255, 255, 255, 255)
                } else {
                    rgba(200, 200, 200, 255)
                };
                batch.text_with_scratch(
                    atlas,
                    line,
                    x + 3.0,
                    4.0 + i as f32 * 10.0,
                    color,
                    true,
                    &mut scratch,
                );
            }
            let grey = rgba(200, 200, 200, 255);
            let y = 4.0 + lines.len() as f32 * 10.0;
            let mut tx = x + 3.0;
            for (&(label, value), &(lw, vw, sw)) in times.iter().zip(&time_widths) {
                batch.text_with_scratch(atlas, label, tx, y, grey, true, &mut scratch);
                tx += lw + sw;
                batch.text_with_scratch(atlas, value, tx - vw, y, grey, true, &mut scratch);
            }
            batch.text_with_scratch(atlas, " ms", tx, y, grey, true, &mut scratch);
        });
        if mode != Overlay::Graph {
            return;
        }
        // Bars of frame time on a 0..33 ms scale; lines at 60 and 30 fps.
        let (gy, gh) = (4.0 + rows as f32 * 10.0 + 2.0, 36.0);
        let scale = gh / 33.3;
        let bar = (width - 6.0) / HISTORY as f32;
        for (i, &(ms, cpu, _, _)) in self.frames.iter().enumerate() {
            let height = (ms * scale).min(gh);
            let bx = x + 3.0 + i as f32 * bar;
            let color = if ms > 33.3 {
                rgba(240, 90, 80, 255)
            } else if ms > 16.7 {
                rgba(240, 200, 90, 255)
            } else {
                rgba(110, 210, 120, 255)
            };
            batch.fill(atlas, bx, gy + gh - height, bar.max(1.0), height, color);
            let cpu_height = (cpu * scale).min(height);
            batch.fill(
                atlas,
                bx,
                gy + gh - cpu_height,
                bar.max(1.0),
                cpu_height,
                rgba(80, 140, 230, 200),
            );
        }
        for target in [16.7, 33.3] {
            let ly = gy + gh - target * scale;
            batch.fill(
                atlas,
                x + 3.0,
                ly,
                width - 6.0,
                1.0,
                rgba(255, 255, 255, 90),
            );
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_stat_line_gives_faults_and_ticks() {
        let line = "42 (Render thread) x) R 1 2 3 4 5 6 700 8 91 10 120 13 0 0 20 0";
        assert_eq!(faults_and_ticks(line), Some((91, 133)));
        assert_eq!(faults_and_ticks("42 (x) R 1"), None);
    }

    fn at(start: Instant, ms: u64) -> Instant {
        start + Duration::from_millis(ms)
    }

    #[test]
    fn short_refusals_fold_into_the_next_presented_frame() {
        let start = Instant::now();
        let mut clock = PresentedClock::new(start);
        let shown = |clock: &mut PresentedClock, ms: u64| clock.on_presented(at(start, ms), None);
        assert_eq!(shown(&mut clock, 16), Some(Duration::from_millis(16)));
        // Swapchain refusals present nothing and leave the clock where it was.
        clock.on_skipped(Some(NotDrawn::Outdated));
        clock.on_skipped(Some(NotDrawn::AcquireTimeout));
        clock.on_skipped(None);
        // The next shown frame is timed from the last shown one (32 ms to 48 ms),
        // not from a refused pass in between.
        assert_eq!(shown(&mut clock, 48), Some(Duration::from_millis(32)));
        // While exporting, the synthetic step is reported instead of the interval.
        clock.on_skipped(Some(NotDrawn::Lost));
        assert_eq!(
            clock.on_presented(at(start, 64), Some(Duration::from_millis(33))),
            Some(Duration::from_millis(33))
        );
        assert_eq!(shown(&mut clock, 80), Some(Duration::from_millis(16)));
    }

    #[test]
    fn a_suspended_or_occluded_gap_is_not_recorded_as_a_frame_time() {
        let start = Instant::now();
        let mut clock = PresentedClock::new(start);
        let shown = |clock: &mut PresentedClock, ms: u64| clock.on_presented(at(start, ms), None);
        assert_eq!(shown(&mut clock, 16), Some(Duration::from_millis(16)));
        // Minimized for a minute: the first restored frame records nothing …
        clock.on_skipped(Some(NotDrawn::Suspended));
        assert_eq!(shown(&mut clock, 60_016), None);
        // … the clock still advanced, so the next frame measures cleanly.
        assert_eq!(shown(&mut clock, 60_032), Some(Duration::from_millis(16)));
        // An occluded window in between behaves the same way.
        clock.on_skipped(Some(NotDrawn::Occluded));
        clock.on_skipped(Some(NotDrawn::AcquireTimeout));
        assert_eq!(shown(&mut clock, 120_032), None);
        assert_eq!(shown(&mut clock, 120_048), Some(Duration::from_millis(16)));
    }
}
