//! Moving the world by the display's clock (`HORIZON_DISPLAY_CLOCK=1`), for a display that shows
//! each frame in its turn at a fixed rate (KMS, the R36H port).
//!
//! The game moves the camera and the world by the time between the moments it *begins* two
//! frames. With frames drawn ahead of the display, that is not the time between the moments they
//! are *seen*: after a late frame the next ones are begun in a hurry, 8 ms apart, and shown
//! 16.7 ms apart, so an even row of images carries uneven motion. Here a frame moves the world up
//! to the moment it is due on the screen.
//!
//! Frames waiting for the screen are also old by the time they are seen, controls and all. So a
//! frame is begun only once few enough are on their way (`HORIZON_FRAMES_AHEAD=1..3`): one, or
//! two for a while after a frame came late, as a second one hides the next late frame.
//!
//! What the player sees is measured either way, on or off, and logged with
//! `HORIZON_FRAME_LOG=<seconds>`.
use std::collections::VecDeque;
use std::time::{Duration, Instant};

/// A 60 Hz display's period, until the measured one settles.
const PERIOD: f64 = 1.0 / 60.0;
/// Without a frame shown for this long there is no display clock to follow.
const STALE: Duration = Duration::from_millis(500);
/// A frame not shown after this long is not coming: the count starts again.
const LOST: Duration = Duration::from_secs(1);
/// More frames than this never wait: these are not being shown one by one.
const MOST: usize = 16;
/// Frames in a row on time before trying with one frame ahead again, and the most asked for when
/// that keeps failing.
const CALM: u32 = 120;
const MOST_CALM: u32 = 3600;
/// Late again within this time of lowering: it was too soon.
const TOO_SOON: Duration = Duration::from_secs(5);
/// A step this far from the time the frame was seen for is one the eye can catch.
const UNEVEN: f64 = 0.003;

/// A frame drawn and not seen yet.
struct Drawn {
    /// How far the world had moved in it.
    motion: f64,
    begun: Instant,
}

#[derive(Default)]
struct Seen {
    frames: u32,
    repeated: u32,
    uneven: u32,
    worst: f64,
    delay: f64,
    longest_delay: f64,
    two_ahead: u32,
}

pub struct DisplayClock {
    /// Whether the last frame's limit let it be drawn at the display's rate.
    pub full_rate: bool,
    on: bool,
    /// `HORIZON_FRAMES_AHEAD`, else it adapts.
    fixed: Option<usize>,
    playing: bool,
    drawn: VecDeque<Drawn>,
    /// The last flip, smoothed, and the measured period.
    flip: Option<Instant>,
    period: f64,
    /// When the frame being drawn is due.
    due: Option<Instant>,
    motion: f64,
    begun: Instant,
    last_motion: Option<f64>,
    ahead: usize,
    calm: u32,
    calm_needed: u32,
    lowered: Option<Instant>,
    seen: Seen,
    log_every: Option<Duration>,
    log_since: Instant,
    times: Vec<Instant>,
}

impl DisplayClock {
    pub fn new(now: Instant) -> Self {
        let var = |name| std::env::var(name).ok();
        let on = var("HORIZON_DISPLAY_CLOCK").as_deref() == Some("1");
        let fixed = var("HORIZON_FRAMES_AHEAD")
            .and_then(|v| v.parse::<usize>().ok())
            .map(|n| n.clamp(1, 3));
        if on {
            log::info!("Horizon: the world moves by the display's clock");
        }
        let log_every = var("HORIZON_FRAME_LOG")
            .and_then(|v| v.parse::<f32>().ok())
            .filter(|s| *s > 0.0)
            .map(Duration::from_secs_f32);
        Self::with(now, on, fixed, log_every)
    }

    fn with(now: Instant, on: bool, fixed: Option<usize>, log_every: Option<Duration>) -> Self {
        Self {
            full_rate: false,
            on,
            fixed,
            playing: false,
            drawn: VecDeque::new(),
            flip: None,
            period: PERIOD,
            due: None,
            motion: 0.0,
            begun: now,
            last_motion: None,
            ahead: fixed.unwrap_or(1),
            calm: 0,
            calm_needed: CALM,
            lowered: None,
            seen: Seen::default(),
            log_every,
            log_since: now,
            times: Vec::new(),
        }
    }

    /// Whether there is anything to do: off and not logging, this costs nothing.
    fn idle(&self) -> bool {
        !self.on && self.log_every.is_none()
    }

    /// A frame begins, `wall` after the last one did: how far it moves the world. `playing`: in a
    /// world, at the display's full rate.
    pub fn begin(&mut self, now: Instant, wall: Duration, playing: bool) -> Duration {
        if self.idle() {
            return wall;
        }
        self.take(Duration::ZERO);
        if playing != self.playing {
            self.playing = playing;
            self.last_motion = None;
        }
        let step = self.step(now, wall);
        self.motion += step.as_secs_f64();
        self.begun = now;
        self.log(now);
        step
    }

    fn step(&mut self, now: Instant, wall: Duration) -> Duration {
        let flip = self
            .flip
            .filter(|flip| self.on && self.playing && now.saturating_duration_since(*flip) < STALE);
        let Some(flip) = flip else {
            self.due = None;
            return wall;
        };
        // It is seen after those on their way, and no sooner than the second refresh from now:
        // the one coming is too close.
        let passed = (now.saturating_duration_since(flip).as_secs_f64() / self.period) as usize;
        let refreshes = (self.drawn.len() + 1).max(passed + 2);
        let due = flip + Duration::from_secs_f64(refreshes as f64 * self.period);
        let step = match self.due {
            // Seen sooner than the frame before was thought to be: the world still moves.
            Some(last) => due
                .saturating_duration_since(last)
                .max(Duration::from_secs_f64(self.period / 2.0)),
            None => wall,
        };
        self.due = Some(self.due.map_or(due, |last| last + step));
        step
    }

    /// The frame begun was drawn and goes to the screen.
    pub fn drawn(&mut self) {
        if self.idle() {
            return;
        }
        if self.drawn.len() == MOST {
            self.drawn.clear();
            self.flip = None;
        }
        self.drawn.push_back(Drawn {
            motion: self.motion,
            begun: self.begun,
        });
    }

    /// Waits until few enough frames are on their way to begin another.
    pub fn wait(&mut self) {
        if !self.on || !self.playing {
            return;
        }
        let since = Instant::now();
        while self.drawn.len() > self.ahead {
            if self.flip.is_none_or(|flip| flip.elapsed() > LOST) || since.elapsed() > LOST {
                self.drawn.clear();
                return;
            }
            self.take(Duration::from_millis(100));
        }
    }

    fn take(&mut self, wait: Duration) {
        let mut times = std::mem::take(&mut self.times);
        horizon_client_render::gfx::take_shown(&mut times, wait);
        for at in times.drain(..) {
            self.shown(at);
        }
        self.times = times;
    }

    /// The oldest frame on its way was seen at `at`.
    fn shown(&mut self, at: Instant) {
        let gap = self.flip.map(|flip| at.saturating_duration_since(flip));
        let refreshes = match (self.flip, gap) {
            (Some(flip), Some(gap)) if gap < STALE => {
                let n = (gap.as_secs_f64() / self.period).round().max(1.0);
                // The thread that waits for the flip wakes up a little late, never the same:
                // follow the display, not it.
                let error = gap.as_secs_f64() - n * self.period;
                let smooth = (n * self.period + error * 0.1).max(0.0);
                self.period = (self.period + error * 0.005 / n).clamp(0.0162, 0.0172);
                self.flip = Some(flip + Duration::from_secs_f64(smooth));
                Some(n)
            }
            _ => {
                self.flip = Some(at);
                None
            }
        };
        let Some(frame) = self.drawn.pop_front() else {
            return;
        };
        if !self.playing {
            return;
        }
        if let (Some(refreshes), Some(last)) = (refreshes, self.last_motion) {
            let off = (frame.motion - last - refreshes * self.period).abs();
            let delay = at.saturating_duration_since(frame.begun).as_secs_f64();
            self.seen.frames += 1;
            self.seen.repeated += refreshes as u32 - 1;
            self.seen.uneven += u32::from(off > UNEVEN);
            self.seen.worst = self.seen.worst.max(off);
            self.seen.delay += delay;
            self.seen.longest_delay = self.seen.longest_delay.max(delay);
            self.seen.two_ahead += u32::from(self.ahead > 1);
            self.adapt(at, refreshes > 1.0);
        }
        self.last_motion = Some(frame.motion);
    }

    /// One frame ahead, or two for a while after a `late` one.
    fn adapt(&mut self, now: Instant, late: bool) {
        if !self.on || self.fixed.is_some() {
            return;
        }
        if late {
            if self.ahead == 1 {
                let soon = self
                    .lowered
                    .is_some_and(|at| now.saturating_duration_since(at) < TOO_SOON);
                self.calm_needed = if soon {
                    (self.calm_needed * 2).min(MOST_CALM)
                } else {
                    CALM
                };
                self.ahead = 2;
            }
            self.calm = 0;
            return;
        }
        self.calm += 1;
        if self.ahead == 2 && self.calm >= self.calm_needed {
            (self.ahead, self.calm, self.lowered) = (1, 0, Some(now));
        }
    }

    fn log(&mut self, now: Instant) {
        let Some(every) = self.log_every else { return };
        if now.saturating_duration_since(self.log_since) < every {
            return;
        }
        self.log_since = now;
        let seen = std::mem::take(&mut self.seen);
        if seen.frames < 30 {
            return;
        }
        let n = f64::from(seen.frames);
        log::info!(
            "display: {} frames seen, {} repeats, {} uneven steps ({:.1}%, worst {:.0} ms off); \
             begun to seen {:.0} ms (max {:.0}); two ahead {:.0}%; {:.2} Hz",
            seen.frames,
            seen.repeated,
            seen.uneven,
            f64::from(seen.uneven) * 100.0 / n,
            seen.worst * 1e3,
            seen.delay * 1e3 / n,
            seen.longest_delay * 1e3,
            f64::from(seen.two_ahead) * 100.0 / n,
            1.0 / self.period,
        );
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const T: f64 = PERIOD;

    /// A 60 Hz screen that shows frames in turn, `images` at most drawn or on their way, a game
    /// that takes `work` seconds from beginning a frame to having it ready, in three stages that
    /// run at once (the game, the submit thread, the GPU), so the next begins after a third. Returns what was seen, the first 2 s aside, and the clock.
    fn play(on: bool, images: usize, work: impl Fn(usize) -> f64) -> (Seen, DisplayClock) {
        let start = Instant::now();
        let at = |s: f64| start + Duration::from_secs_f64(s);
        let mut clock = DisplayClock::with(start, on, None, Some(Duration::from_secs(3600)));
        let mut screen: Vec<f64> = Vec::new();
        let (mut told, mut now, mut last) = (0, 0.0f64, 0.0f64);
        for i in 0..1800 {
            if i == 120 {
                clock.seen = Seen::default();
            }
            // An image comes free when the frame after the one it held is seen.
            if i + 1 >= images {
                now = now.max(screen[i + 1 - images]);
            }
            while on && clock.drawn.len() > clock.ahead && told < screen.len() {
                now = now.max(screen[told]);
                clock.shown(at(screen[told]));
                told += 1;
            }
            while told < screen.len() && screen[told] <= now {
                clock.shown(at(screen[told]));
                told += 1;
            }
            clock.begin(at(now), Duration::from_secs_f64(now - last), true);
            last = now;
            clock.drawn();
            let ready = now + work(i);
            let vblank = ((ready / T).floor() + 1.0) * T;
            let next = screen.last().map_or(vblank, |s| vblank.max(s + T));
            screen.push(next);
            // No faster than 120 a second, as the frame limit has it.
            now += (work(i) / 3.0).max(1.0 / 120.0);
        }
        (std::mem::take(&mut clock.seen), clock)
    }

    #[test]
    fn motion_is_even_after_a_late_frame_and_controls_answer_sooner() {
        let work = |i| if i % 150 == 149 { 0.080 } else { 0.022 };
        let (without, _) = play(false, 5, work);
        let (with, _) = play(true, 4, work);
        // Eleven late frames: none is known to be late when it is begun, so each costs two
        // uneven steps, its own and the one that catches up, and no more.
        assert!(with.uneven <= 22, "{}", with.uneven);
        assert!(without.uneven >= 2 * with.uneven, "{} {}", with.uneven, without.uneven);
        assert!(with.delay < without.delay * 0.75, "{} {}", with.delay, without.delay);
    }

    #[test]
    fn a_steady_game_keeps_one_frame_ahead_with_no_repeats() {
        let (seen, clock) = play(true, 4, |_| 0.022);
        assert_eq!((seen.repeated, seen.uneven, clock.ahead), (0, 0, 1));
    }

    /// 40 ms of work does not fit in the two refreshes one frame ahead gives.
    #[test]
    fn a_heavy_scene_keeps_the_rate_with_two_ahead() {
        let (seen, _) = play(true, 4, |_| 0.040);
        assert!(seen.repeated < 25, "{}", seen.repeated);
        assert!(seen.two_ahead * 10 > seen.frames * 9);
    }

    #[test]
    fn the_world_keeps_time_with_the_wall() {
        let (_, clock) = play(true, 4, |i| if i % 90 == 0 { 0.120 } else { 0.020 });
        let wall = clock.begun.duration_since(clock.log_since).as_secs_f64();
        assert!((clock.motion - wall).abs() < 0.15, "{} {wall}", clock.motion);
    }

    #[test]
    fn off_the_world_moves_by_the_wall_clock() {
        let now = Instant::now();
        let mut clock = DisplayClock::with(now, false, None, None);
        let wall = Duration::from_millis(23);
        assert_eq!(clock.begin(now, wall, true), wall);
        let mut clock = DisplayClock::with(now, true, None, None);
        clock.shown(now);
        // Paused, or at the 30 a second of a player away.
        assert_eq!(clock.begin(now, wall, false), wall);
    }
}
