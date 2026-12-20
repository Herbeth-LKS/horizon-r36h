//! The loading screen's picture (R36H port) and the game log it follows: plain CPU drawing into
//! a 640x480 image, no GPU. `~/r36h-horizon/splash` includes this file too, to preview it on a PC.

use alloc::{borrow::ToOwned, string::String, vec, vec::Vec};
use std::fs::File;
use std::io::{Read, Seek, SeekFrom};
use std::path::PathBuf;

pub(super) const W: usize = 640;
pub(super) const H: usize = 480;

// Textos já desenhados (tools/gerar_textos.py): máscaras de 8 bits.
static TITULO: &[u8] = include_bytes!("titulo.a8");
static ETAPAS: [&[u8]; 5] = [
    include_bytes!("etapa0.a8"),
    include_bytes!("etapa1.a8"),
    include_bytes!("etapa2.a8"),
    include_bytes!("etapa3.a8"),
    include_bytes!("etapa4.a8"),
];
static DICA: &[u8] = include_bytes!("dica.a8");

/// A paleta do degradê: turquesa, azul, violeta, rosa, laranja (e volta ao turquesa).
const PALETA: [[f32; 3]; 5] = [
    [62.0, 224.0, 208.0],
    [76.0, 141.0, 255.0],
    [155.0, 107.0, 255.0],
    [255.0, 95.0, 162.0],
    [255.0, 179.0, 71.0],
];

fn paleta(pos: f32) -> [f32; 3] {
    let p = pos.rem_euclid(1.0) * PALETA.len() as f32;
    let i = p.floor() as usize % PALETA.len();
    let j = (i + 1) % PALETA.len();
    let f = p - p.floor();
    // Suaviza a passagem entre as cores.
    let f = f * f * (3.0 - 2.0 * f);
    [0, 1, 2].map(|k| PALETA[i][k] + (PALETA[j][k] - PALETA[i][k]) * f)
}

struct Mascara {
    w: usize,
    h: usize,
    px: &'static [u8],
}

fn mascara(bytes: &'static [u8]) -> Mascara {
    let w = u16::from_le_bytes([bytes[0], bytes[1]]) as usize;
    let h = u16::from_le_bytes([bytes[2], bytes[3]]) as usize;
    Mascara { w, h, px: &bytes[4..4 + w * h] }
}

/// A imagem em inteiros 0xRRGGBB, como o framebuffer de 32 bits.
pub(super) struct Tela {
    pub(super) px: Vec<u32>,
}

fn rgb(c: [f32; 3]) -> u32 {
    let [r, g, b] = c.map(|v| v.clamp(0.0, 255.0) as u32);
    (r << 16) | (g << 8) | b
}

fn separa(p: u32) -> [f32; 3] {
    [((p >> 16) & 255) as f32, ((p >> 8) & 255) as f32, (p & 255) as f32]
}

impl Tela {
    fn mistura(&mut self, x: usize, y: usize, cor: [f32; 3], a: f32) {
        if x >= W || y >= H || a <= 0.0 {
            return;
        }
        let i = y * W + x;
        let fundo = separa(self.px[i]);
        let a = a.min(1.0);
        self.px[i] = rgb([0, 1, 2].map(|k| fundo[k] + (cor[k] - fundo[k]) * a));
    }

    /// Um texto centrado em `cx`, com o topo em `y`; a cor de cada coluna vem de `cor(x)`.
    fn texto(&mut self, m: &Mascara, cx: usize, y: usize, alfa: f32, cor: impl Fn(f32) -> [f32; 3]) {
        let x0 = cx.saturating_sub(m.w / 2);
        for row in 0..m.h {
            for col in 0..m.w {
                let a = m.px[row * m.w + col];
                if a != 0 {
                    let c = cor(col as f32 / m.w.max(1) as f32);
                    self.mistura(x0 + col, y + row, c, a as f32 / 255.0 * alfa);
                }
            }
        }
    }

    /// Um disco com borda suavizada.
    fn disco(&mut self, cx: f32, cy: f32, r: f32, cor: [f32; 3], alfa: f32) {
        let (x0, x1) = ((cx - r - 2.0).max(0.0) as usize, (cx + r + 2.0) as usize);
        let (y0, y1) = ((cy - r - 2.0).max(0.0) as usize, (cy + r + 2.0) as usize);
        for y in y0..=y1 {
            for x in x0..=x1 {
                let d = ((x as f32 + 0.5 - cx).powi(2) + (y as f32 + 0.5 - cy).powi(2)).sqrt();
                let a = (r - d + 0.5).clamp(0.0, 1.0);
                if a > 0.0 {
                    self.mistura(x, y, cor, a * alfa);
                }
            }
        }
    }

    /// Um brilho redondo e difuso (para o halo atrás dos pontos).
    fn brilho(&mut self, cx: f32, cy: f32, r: f32, cor: [f32; 3], alfa: f32) {
        let (x0, x1) = ((cx - r).max(0.0) as usize, (cx + r) as usize);
        let (y0, y1) = ((cy - r).max(0.0) as usize, (cy + r) as usize);
        for y in y0..=y1 {
            for x in x0..=x1 {
                let d = ((x as f32 - cx).powi(2) + (y as f32 - cy).powi(2)).sqrt() / r;
                if d < 1.0 {
                    let a = (1.0 - d).powi(2) * alfa;
                    self.mistura(x, y, cor, a);
                }
            }
        }
    }

    /// Um retângulo de cantos arredondados (raio = metade da altura), preenchido até `ate`
    /// (0..1 da largura) com a cor de `cor(x)`.
    fn barra(&mut self, x0: f32, y0: f32, w: f32, h: f32, ate: f32, alfa: f32, cor: impl Fn(f32) -> [f32; 3]) {
        let r = h / 2.0;
        let fim = x0 + w * ate.clamp(0.0, 1.0);
        for y in y0 as usize..=(y0 + h) as usize {
            for x in x0 as usize..=(x0 + w) as usize {
                let (px, py) = (x as f32 + 0.5, y as f32 + 0.5);
                if px > fim + 0.5 {
                    continue;
                }
                // Distância ao "segmento" central da pílula.
                let qx = px.clamp(x0 + r, (fim - r).max(x0 + r));
                let d = ((px - qx).powi(2) + (py - (y0 + r)).powi(2)).sqrt();
                let a = (r - d + 0.5).clamp(0.0, 1.0);
                if a > 0.0 {
                    self.mistura(x, y, cor((px - x0) / w), a * alfa);
                }
            }
        }
    }
}

/// O fundo: azul-noite em degradê vertical, com um halo violeta e turquesa bem fraco atrás
/// do título. Desenhado uma vez.
pub(super) fn fundo() -> Tela {
    let mut t = Tela { px: vec![0; W * H] };
    for y in 0..H {
        let f = y as f32 / H as f32;
        let base = [10.0 + 8.0 * f, 13.0 + 9.0 * f, 28.0 + 22.0 * f];
        for x in 0..W {
            t.px[y * W + x] = rgb(base);
        }
    }
    t.brilho(250.0, 175.0, 230.0, [120.0, 80.0, 220.0], 0.16);
    t.brilho(400.0, 205.0, 230.0, [40.0, 190.0, 200.0], 0.12);
    // Leve vinheta nas bordas.
    for y in 0..H {
        for x in 0..W {
            let dx = (x as f32 / W as f32 - 0.5) * 2.0;
            let dy = (y as f32 / H as f32 - 0.5) * 2.0;
            let v = ((dx * dx + dy * dy).sqrt() - 0.7).max(0.0) * 0.5;
            if v > 0.0 {
                t.mistura(x, y, [4.0, 5.0, 12.0], v);
            }
        }
    }
    t
}

// Onde cada coisa fica.
const TITULO_Y: usize = 138;
const PONTOS_Y: f32 = 250.0;
const BARRA: (f32, f32, f32, f32) = (190.0, 292.0, 260.0, 5.0);
const ETAPA_Y: usize = 310;
const DICA_Y: usize = 438;
/// As faixas redesenhadas a cada quadro (o resto não muda).
pub(super) const FAIXAS: [(usize, usize); 2] = [(228, 274), (286, 336)];

/// Desenha as partes que mudam: os pontos em onda, a barra e o nome da etapa.
pub(super) fn quadro(t: &mut Tela, base: &Tela, tempo: f32, progresso: f32, etapa: usize) {
    for &(y0, y1) in &FAIXAS {
        t.px[y0 * W..y1 * W].copy_from_slice(&base.px[y0 * W..y1 * W]);
    }
    // Cinco pontos que pulsam em onda, cada um na sua cor, e a paleta desliza devagar.
    let n = 5;
    for i in 0..n {
        let fase = tempo * 3.2 - i as f32 * 0.7;
        let s = (fase.sin() + 1.0) / 2.0;
        let cx = W as f32 / 2.0 + (i as f32 - 2.0) * 26.0;
        let cor = paleta(i as f32 / n as f32 * 0.8 + tempo * 0.05);
        t.brilho(cx, PONTOS_Y, 9.0 + 7.0 * s, cor, 0.25 + 0.35 * s);
        t.disco(cx, PONTOS_Y - 4.0 * s, 3.2 + 2.6 * s, cor, 0.55 + 0.45 * s);
    }
    let (bx, by, bw, bh) = BARRA;
    t.barra(bx, by, bw, bh, 1.0, 1.0, |_| [32.0, 38.0, 70.0]);
    // O preenchimento em degradê com um reflexo que corre por ele.
    let brilho_x = (tempo * 0.6).fract();
    t.barra(bx, by, bw, bh, progresso.max(0.02), 1.0, |x| {
        let c = paleta(x * 0.75 + tempo * 0.03);
        let d = ((x - brilho_x) * 8.0).abs();
        let realce = (1.0 - d).max(0.0) * 0.35;
        c.map(|v| v + (255.0 - v) * realce)
    });
    let m = mascara(ETAPAS[etapa.min(ETAPAS.len() - 1)]);
    t.texto(&m, W / 2, ETAPA_Y, 0.85, |_| [170.0, 180.0, 210.0]);
}

/// O título e a dica, sobre o fundo, uma vez.
pub(super) fn estatico(t: &mut Tela) {
    let m = mascara(TITULO);
    t.texto(&m, W / 2, TITULO_Y, 1.0, |x| {
        let c = paleta(0.02 + x * 0.55);
        // Mais claro que a paleta: o título lê-se branco com reflexo colorido.
        c.map(|v| v + (255.0 - v) * 0.45)
    });
    let d = mascara(DICA);
    t.texto(&d, W / 2, DICA_Y, 0.55, |_| [150.0, 158.0, 190.0]);
}

/// As etapas que o jogo escreve no log, na ordem, com a fração da barra em cada uma (pelos
/// tempos medidos no R36H: o renderizador do mundo é a maior parte).
pub(super) const MARCOS: &[(&str, f32)] = &[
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
pub(super) const PRONTO: &str = "Horizon: first frame after";
/// O jogo vai mostrar uma tela de erro própria (recursos faltando ou danificados) e nunca
/// chegará ao menu: a tela é liberada na hora.
pub(super) const ERROS: &[&str] = &["prepared game files are missing", "prepared game files are damaged"];

pub(super) fn etapa_de(p: f32) -> usize {
    match p {
        p if p < 0.03 => 0,
        p if p < 0.33 => 1,
        p if p < 0.42 => 2,
        p if p < 0.92 => 3,
        _ => 4,
    }
}

pub(super) struct Log {
    pub(super) caminho: PathBuf,
    pub(super) lido: u64,
    pub(super) resto: String,
}

impl Log {
    /// As linhas novas desde a última leitura (o arquivo recriado volta ao começo).
    pub(super) fn linhas(&mut self) -> Vec<String> {
        let Ok(mut f) = File::open(&self.caminho) else {
            return Vec::new();
        };
        let tam = f.metadata().map(|m| m.len()).unwrap_or(0);
        if tam < self.lido {
            self.lido = 0;
            self.resto.clear();
        }
        if tam == self.lido || f.seek(SeekFrom::Start(self.lido)).is_err() {
            return Vec::new();
        }
        let mut novo = Vec::new();
        if f.read_to_end(&mut novo).is_err() {
            return Vec::new();
        }
        self.lido += novo.len() as u64;
        self.resto.push_str(&String::from_utf8_lossy(&novo));
        let mut linhas: Vec<String> = self.resto.split('\n').map(str::to_owned).collect();
        self.resto = linhas.pop().unwrap_or_default();
        linhas
    }
}

