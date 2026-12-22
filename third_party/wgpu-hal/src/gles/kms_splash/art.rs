//! The loading screen's picture (R36H port) and the game log it follows: plain CPU drawing into
//! a 640x480 image, no GPU.

use alloc::{borrow::ToOwned, string::String, vec, vec::Vec};
use std::fs::File;
use std::io::{Read, Seek, SeekFrom};
use std::path::PathBuf;

pub(super) const W: usize = 640;
pub(super) const H: usize = 480;

// Texts already drawn (Inter font): 8-bit masks, after a u16 width and a u16 height.
static TITLE: &[u8] = include_bytes!("title.a8");
static STEPS: [&[u8]; 5] = [
    include_bytes!("step0.a8"),
    include_bytes!("step1.a8"),
    include_bytes!("step2.a8"),
    include_bytes!("step3.a8"),
    include_bytes!("step4.a8"),
];
static HINT: &[u8] = include_bytes!("hint.a8");

/// The gradient's palette: turquoise, blue, violet, pink, orange (and back to turquoise).
const PALETTE: [[f32; 3]; 5] = [
    [62.0, 224.0, 208.0],
    [76.0, 141.0, 255.0],
    [155.0, 107.0, 255.0],
    [255.0, 95.0, 162.0],
    [255.0, 179.0, 71.0],
];

fn palette(pos: f32) -> [f32; 3] {
    let p = pos.rem_euclid(1.0) * PALETTE.len() as f32;
    let i = p.floor() as usize % PALETTE.len();
    let j = (i + 1) % PALETTE.len();
    let f = p - p.floor();
    // Smooths the way from one colour to the next.
    let f = f * f * (3.0 - 2.0 * f);
    [0, 1, 2].map(|k| PALETTE[i][k] + (PALETTE[j][k] - PALETTE[i][k]) * f)
}

struct Mask {
    w: usize,
    h: usize,
    px: &'static [u8],
}

fn mask(bytes: &'static [u8]) -> Mask {
    let w = u16::from_le_bytes([bytes[0], bytes[1]]) as usize;
    let h = u16::from_le_bytes([bytes[2], bytes[3]]) as usize;
    Mask { w, h, px: &bytes[4..4 + w * h] }
}

/// The image as 0xRRGGBB integers, like the 32-bit framebuffer.
pub(super) struct Canvas {
    pub(super) px: Vec<u32>,
}

fn rgb(c: [f32; 3]) -> u32 {
    let [r, g, b] = c.map(|v| v.clamp(0.0, 255.0) as u32);
    (r << 16) | (g << 8) | b
}

fn split_rgb(p: u32) -> [f32; 3] {
    [((p >> 16) & 255) as f32, ((p >> 8) & 255) as f32, (p & 255) as f32]
}

impl Canvas {
    fn blend(&mut self, x: usize, y: usize, color: [f32; 3], a: f32) {
        if x >= W || y >= H || a <= 0.0 {
            return;
        }
        let i = y * W + x;
        let background = split_rgb(self.px[i]);
        let a = a.min(1.0);
        self.px[i] = rgb([0, 1, 2].map(|k| background[k] + (color[k] - background[k]) * a));
    }

    /// A text centred on `cx`, its top at `y`; each column's colour comes from `color(x)`.
    fn text(&mut self, m: &Mask, cx: usize, y: usize, alpha: f32, color: impl Fn(f32) -> [f32; 3]) {
        let x0 = cx.saturating_sub(m.w / 2);
        for row in 0..m.h {
            for col in 0..m.w {
                let a = m.px[row * m.w + col];
                if a != 0 {
                    let c = color(col as f32 / m.w.max(1) as f32);
                    self.blend(x0 + col, y + row, c, a as f32 / 255.0 * alpha);
                }
            }
        }
    }

    /// A disc with a smoothed edge.
    fn disc(&mut self, cx: f32, cy: f32, r: f32, color: [f32; 3], alpha: f32) {
        let (x0, x1) = ((cx - r - 2.0).max(0.0) as usize, (cx + r + 2.0) as usize);
        let (y0, y1) = ((cy - r - 2.0).max(0.0) as usize, (cy + r + 2.0) as usize);
        for y in y0..=y1 {
            for x in x0..=x1 {
                let d = ((x as f32 + 0.5 - cx).powi(2) + (y as f32 + 0.5 - cy).powi(2)).sqrt();
                let a = (r - d + 0.5).clamp(0.0, 1.0);
                if a > 0.0 {
                    self.blend(x, y, color, a * alpha);
                }
            }
        }
    }

    /// A round, diffuse glow (for the halo behind the dots).
    fn glow(&mut self, cx: f32, cy: f32, r: f32, color: [f32; 3], alpha: f32) {
        let (x0, x1) = ((cx - r).max(0.0) as usize, (cx + r) as usize);
        let (y0, y1) = ((cy - r).max(0.0) as usize, (cy + r) as usize);
        for y in y0..=y1 {
            for x in x0..=x1 {
                let d = ((x as f32 - cx).powi(2) + (y as f32 - cy).powi(2)).sqrt() / r;
                if d < 1.0 {
                    let a = (1.0 - d).powi(2) * alpha;
                    self.blend(x, y, color, a);
                }
            }
        }
    }

    /// A rectangle with rounded corners (radius = half the height), filled up to `until`
    /// (0..1 of the width) with the colour of `color(x)`.
    fn bar(&mut self, x0: f32, y0: f32, w: f32, h: f32, until: f32, alpha: f32, color: impl Fn(f32) -> [f32; 3]) {
        let r = h / 2.0;
        let end = x0 + w * until.clamp(0.0, 1.0);
        for y in y0 as usize..=(y0 + h) as usize {
            for x in x0 as usize..=(x0 + w) as usize {
                let (px, py) = (x as f32 + 0.5, y as f32 + 0.5);
                if px > end + 0.5 {
                    continue;
                }
                // Distance to the pill's central segment.
                let qx = px.clamp(x0 + r, (end - r).max(x0 + r));
                let d = ((px - qx).powi(2) + (py - (y0 + r)).powi(2)).sqrt();
                let a = (r - d + 0.5).clamp(0.0, 1.0);
                if a > 0.0 {
                    self.blend(x, y, color((px - x0) / w), a * alpha);
                }
            }
        }
    }
}

/// The background: a vertical night-blue gradient, with a very faint violet and turquoise halo
/// behind the title. Drawn once.
pub(super) fn background() -> Canvas {
    let mut t = Canvas { px: vec![0; W * H] };
    for y in 0..H {
        let f = y as f32 / H as f32;
        let base = [10.0 + 8.0 * f, 13.0 + 9.0 * f, 28.0 + 22.0 * f];
        for x in 0..W {
            t.px[y * W + x] = rgb(base);
        }
    }
    t.glow(250.0, 175.0, 230.0, [120.0, 80.0, 220.0], 0.16);
    t.glow(400.0, 205.0, 230.0, [40.0, 190.0, 200.0], 0.12);
    // A light vignette at the edges.
    for y in 0..H {
        for x in 0..W {
            let dx = (x as f32 / W as f32 - 0.5) * 2.0;
            let dy = (y as f32 / H as f32 - 0.5) * 2.0;
            let v = ((dx * dx + dy * dy).sqrt() - 0.7).max(0.0) * 0.5;
            if v > 0.0 {
                t.blend(x, y, [4.0, 5.0, 12.0], v);
            }
        }
    }
    t
}

// Where each thing goes.
const TITLE_Y: usize = 138;
const DOTS_Y: f32 = 250.0;
const BAR: (f32, f32, f32, f32) = (190.0, 292.0, 260.0, 5.0);
const STEP_Y: usize = 310;
const HINT_Y: usize = 438;
/// The bands drawn again each frame (the rest does not change).
pub(super) const BANDS: [(usize, usize); 2] = [(228, 274), (286, 336)];

/// Draws the parts that change: the wave of dots, the bar and the name of the step.
pub(super) fn frame(t: &mut Canvas, base: &Canvas, time: f32, progress: f32, step: usize) {
    for &(y0, y1) in &BANDS {
        t.px[y0 * W..y1 * W].copy_from_slice(&base.px[y0 * W..y1 * W]);
    }
    // Five dots pulsing in a wave, each in its colour, while the palette slides slowly.
    let n = 5;
    for i in 0..n {
        let phase = time * 3.2 - i as f32 * 0.7;
        let s = (phase.sin() + 1.0) / 2.0;
        let cx = W as f32 / 2.0 + (i as f32 - 2.0) * 26.0;
        let color = palette(i as f32 / n as f32 * 0.8 + time * 0.05);
        t.glow(cx, DOTS_Y, 9.0 + 7.0 * s, color, 0.25 + 0.35 * s);
        t.disc(cx, DOTS_Y - 4.0 * s, 3.2 + 2.6 * s, color, 0.55 + 0.45 * s);
    }
    let (bx, by, bw, bh) = BAR;
    t.bar(bx, by, bw, bh, 1.0, 1.0, |_| [32.0, 38.0, 70.0]);
    // The gradient fill, with a highlight running along it.
    let glow_x = (time * 0.6).fract();
    t.bar(bx, by, bw, bh, progress.max(0.02), 1.0, |x| {
        let c = palette(x * 0.75 + time * 0.03);
        let d = ((x - glow_x) * 8.0).abs();
        let highlight = (1.0 - d).max(0.0) * 0.35;
        c.map(|v| v + (255.0 - v) * highlight)
    });
    let m = mask(STEPS[step.min(STEPS.len() - 1)]);
    t.text(&m, W / 2, STEP_Y, 0.85, |_| [170.0, 180.0, 210.0]);
}

/// The title and the hint, over the background, once.
pub(super) fn still(t: &mut Canvas) {
    let m = mask(TITLE);
    t.text(&m, W / 2, TITLE_Y, 1.0, |x| {
        let c = palette(0.02 + x * 0.55);
        // Lighter than the palette: the title reads as white with a coloured sheen.
        c.map(|v| v + (255.0 - v) * 0.45)
    });
    let d = mask(HINT);
    t.text(&d, W / 2, HINT_Y, 0.55, |_| [150.0, 158.0, 190.0]);
}

/// The steps the game writes to its log, in order, with the bar's fraction at each (from times
/// measured on the R36H: the world's renderer is most of it).
pub(super) const MILESTONES: &[(&str, f32)] = &[
    ("asking OpenGL for a graphics device", 0.03),
    ("creating the pipelines", 0.06),
    ("UI bundle ready", 0.14),
    ("load core tables", 0.20),
    ("core-ready", 0.25),
    ("rest-ready", 0.33),
    ("pipelines ready", 0.38),
    ("loading screen shown", 0.42),
    ("block textures in", 0.55),
    ("rebuilt on the same device", 0.80),
    ("world renderer ready", 0.92),
    ("startup handoff", 0.96),
];
pub(super) const READY: &str = "Horizon: first frame after";
/// The game is about to show its own error screen (missing or damaged files) and will never
/// reach the menu: the screen is handed over at once.
pub(super) const ERRORS: &[&str] = &["prepared game files are missing", "prepared game files are damaged"];

pub(super) fn step_of(p: f32) -> usize {
    match p {
        p if p < 0.03 => 0,
        p if p < 0.33 => 1,
        p if p < 0.42 => 2,
        p if p < 0.92 => 3,
        _ => 4,
    }
}

pub(super) struct Log {
    pub(super) path: PathBuf,
    pub(super) read: u64,
    pub(super) rest: String,
}

impl Log {
    /// The new lines since the last read (a file made again starts over).
    pub(super) fn lines(&mut self) -> Vec<String> {
        let Ok(mut f) = File::open(&self.path) else {
            return Vec::new();
        };
        let len = f.metadata().map(|m| m.len()).unwrap_or(0);
        if len < self.read {
            self.read = 0;
            self.rest.clear();
        }
        if len == self.read || f.seek(SeekFrom::Start(self.read)).is_err() {
            return Vec::new();
        }
        let mut new = Vec::new();
        if f.read_to_end(&mut new).is_err() {
            return Vec::new();
        }
        self.read += new.len() as u64;
        self.rest.push_str(&String::from_utf8_lossy(&new));
        let mut lines: Vec<String> = self.rest.split('\n').map(str::to_owned).collect();
        self.rest = lines.pop().unwrap_or_default();
        lines
    }
}

