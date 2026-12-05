//! CPU side of the renderer: turns a validated [`Scene`] into the word buffer the shader reads, and
//! computes the per-frame values (breath shifts, star levels) that are cheaper and more exact in f64.
//!
//! Word layout of the static buffer `D` (see `render.wgsl`):
//! - header (8 words): internal w, h, scale, palette len, layer count, layers offset, palette offset
//! - palette: 4 words per colour: linear r, g, b (f32 bits) and the packed sRGB RGBA8 output word
//! - layers: 16 words each, word 0 is the kind (0 sky, 1 stars, 2 disc, 3 silhouette, 4 water,
//!   5 rect, 6 sprite) and the rest are kind specific
//! - body: stop lists, star lists, silhouette heights and the sprite atlas the layers point into

use std::f64::consts::TAU;
use zf_scene::{Anchor, Color, Layer, Scene};

const HEADER_WORDS: usize = 8;
const LAYER_WORDS: usize = 16;
/// Atlas value of a transparent sprite cell.
const NO_CELL: u32 = u32::MAX;

/// Everything the GPU needs, plus what the CPU recomputes every frame.
pub(crate) struct SceneData {
    /// Static buffer words.
    pub words: Vec<u32>,
    /// Length in words of the per-frame buffer.
    pub dyn_len: usize,
    pub width: u32,
    pub height: u32,
    pub scale: u32,
    pub pal_len: u32,
    pub frames: u32,
    fps: f64,
    stars: Vec<StarsDyn>,
    sprites: Vec<SpriteDyn>,
}

struct StarsDyn {
    off: usize,
    min_level: f64,
    /// `(frequency Hz, phase)` per star.
    stars: Vec<(f64, f64)>,
}

struct SpriteDyn {
    off: usize,
    amplitude: f64,
    period: f64,
}

/// mulberry32 as specified in SEMANTICS.md, returning a value in `[0, 1)`.
pub(crate) struct Mulberry32(u32);

impl Mulberry32 {
    pub fn new(seed: u32) -> Self {
        Self(seed)
    }

    pub fn next(&mut self) -> f64 {
        self.0 = self.0.wrapping_add(0x6D2B_79F5);
        let a = self.0;
        let mut t = (a ^ (a >> 15)).wrapping_mul(1 | a);
        t ^= t.wrapping_add((t ^ (t >> 7)).wrapping_mul(61 | t));
        f64::from(t ^ (t >> 14)) / 4_294_967_296.0
    }
}

fn parse_hex(s: &str) -> [u8; 3] {
    let h = s.trim_start_matches('#');
    let v = u32::from_str_radix(h, 16).unwrap_or(0);
    [(v >> 16) as u8, (v >> 8) as u8, v as u8]
}

fn srgb_to_linear(c: u8) -> f32 {
    let c = f64::from(c) / 255.0;
    let l = if c <= 0.04045 {
        c / 12.92
    } else {
        ((c + 0.055) / 1.055).powf(2.4)
    };
    l as f32
}

fn push_f(v: &mut Vec<u32>, x: f64) {
    v.push((x as f32).to_bits());
}

fn push_rgb(v: &mut Vec<u32>, c: [f32; 3]) {
    v.extend(c.iter().map(|x| x.to_bits()));
}

impl SceneData {
    /// `scene` must have passed `zf_scene::validate`.
    pub fn build(scene: &Scene) -> Self {
        let cv = &scene.canvas;
        let rgb: Vec<[u8; 3]> = scene.palette.iter().map(|h| parse_hex(h)).collect();
        let lin = |i: usize| rgb[i].map(srgb_to_linear);
        let color_idx = |c: &Color| match c {
            Color::Index(i) => *i as usize,
            Color::Hex(h) => {
                let want = parse_hex(h);
                rgb.iter().position(|p| *p == want).unwrap_or(0)
            }
        };
        let color = |c: &Color| lin(color_idx(c));

        let layers_off = HEADER_WORDS + rgb.len() * 4;
        let body_base = layers_off + scene.layers.len() * LAYER_WORDS;
        let mut body: Vec<u32> = Vec::new();
        let mut layer_words: Vec<u32> = Vec::new();
        let mut stars_dyn = Vec::new();
        let mut sprites_dyn = Vec::new();
        // Word 0 of the per-frame buffer is the time; dynamic slots follow.
        let mut dyn_len = 1usize;
        let mut rng = Mulberry32::new(scene.seed);

        for layer in &scene.layers {
            let mut l: Vec<u32> = Vec::with_capacity(LAYER_WORDS);
            match layer {
                Layer::SkyGradient(s) => {
                    let off = body_base + body.len();
                    for stop in &s.gradient {
                        push_f(&mut body, stop.y);
                        push_rgb(&mut body, color(&stop.color));
                    }
                    l.push(0);
                    push_f(&mut l, s.y0);
                    push_f(&mut l, s.y1);
                    l.push(off as u32);
                    l.push(s.gradient.len() as u32);
                    l.push(u32::from(s.dither == zf_scene::Dither::Bayer4));
                }
                Layer::Stars(s) => {
                    let off = body_base + body.len();
                    let mut list = Vec::with_capacity(s.count as usize);
                    for _ in 0..s.count {
                        let x = (s.x_range[0] + rng.next() * (s.x_range[1] - s.x_range[0])).floor();
                        let y = (s.y_range[0] + rng.next() * (s.y_range[1] - s.y_range[0])).floor();
                        let f = s.twinkle_hz_range[0]
                            + rng.next() * (s.twinkle_hz_range[1] - s.twinkle_hz_range[0]);
                        let phi = rng.next() * TAU;
                        // A star outside the canvas never matches a pixel.
                        body.push(if x < 0.0 { u32::MAX } else { x as u32 });
                        body.push(if y < 0.0 { u32::MAX } else { y as u32 });
                        body.push(0);
                        body.push(0);
                        list.push((f, phi));
                    }
                    l.push(1);
                    l.push(s.count);
                    l.push(off as u32);
                    push_rgb(&mut l, color(&s.color));
                    l.push(dyn_len as u32);
                    stars_dyn.push(StarsDyn {
                        off: dyn_len,
                        min_level: s.min_level,
                        stars: list,
                    });
                    dyn_len += s.count as usize;
                }
                Layer::Disc(d) => {
                    l.push(2);
                    push_f(&mut l, d.x);
                    push_f(&mut l, d.y);
                    push_f(&mut l, d.r);
                    push_rgb(&mut l, color(&d.color));
                    match &d.halo {
                        Some(h) => {
                            push_f(&mut l, h.r);
                            push_rgb(&mut l, color(&h.color));
                            push_f(&mut l, h.strength);
                        }
                        None => l.extend([0; 5]),
                    }
                }
                Layer::Silhouette(s) => {
                    let off = body_base + body.len();
                    let seg = s.segment_w.max(1);
                    let cols = cv.internal_w.div_ceil(seg);
                    let mut r = Mulberry32::new(s.seed);
                    let span = f64::from(s.max_h.saturating_sub(s.min_h) + 1);
                    for _ in 0..cols {
                        body.push(s.min_h + (r.next() * span).floor() as u32);
                    }
                    l.push(3);
                    push_f(&mut l, s.base_y);
                    l.push(seg);
                    l.push(off as u32);
                    l.push(cols);
                    push_rgb(&mut l, color(&s.color));
                }
                Layer::Water(w) => {
                    l.push(4);
                    push_f(&mut l, w.y0);
                    push_f(&mut l, w.y1);
                    push_rgb(&mut l, color(&w.color_far));
                    push_rgb(&mut l, color(&w.color_near));
                }
                Layer::Rect(r) => {
                    l.push(5);
                    for v in [r.x0, r.y0, r.x1, r.y1] {
                        push_f(&mut l, v);
                    }
                    push_rgb(&mut l, color(&r.color));
                    match &r.edge_color {
                        Some(c) => {
                            l.push(1);
                            push_rgb(&mut l, color(c));
                        }
                        None => l.extend([0; 4]),
                    }
                    match &r.gaps {
                        Some(g) => {
                            l.push(g.every_px);
                            push_rgb(&mut l, color(&g.color));
                        }
                        None => l.extend([0; 4]),
                    }
                }
                Layer::SpriteInstance(s) => {
                    let Some(sprite) = scene.sprites.iter().find(|p| p.id == s.sprite) else {
                        l.push(NO_CELL);
                        layer_words.extend(pad(l));
                        continue;
                    };
                    let rows: Vec<Vec<char>> =
                        sprite.grid.iter().map(|r| r.chars().collect()).collect();
                    let (sw, sh) = (rows.first().map_or(0, Vec::len), rows.len());
                    let atlas = body_base + body.len();
                    for row in &rows {
                        for ch in row {
                            let cell = sprite
                                .legend
                                .get(&ch.to_string())
                                .copied()
                                .flatten()
                                .unwrap_or(NO_CELL);
                            body.push(cell);
                        }
                    }
                    let (ox, oy) = match s.anchor {
                        Anchor::TopLeft => (0.0, 0.0),
                        Anchor::BottomLeft => (0.0, -(sh as f64)),
                        Anchor::Center => (-(sw as f64) / 2.0, -(sh as f64) / 2.0),
                    };
                    let left = (s.x + ox).round() as i32;
                    let top = (s.y + oy).round() as i32;
                    l.push(6);
                    l.push(left as u32);
                    l.push(top as u32);
                    l.push(sw as u32);
                    l.push(sh as u32);
                    l.push(atlas as u32);
                    match &s.breath {
                        Some(b) => {
                            l.push(b.rows[0]);
                            l.push(b.rows[1].min((sh as u32).saturating_sub(1)));
                            l.push(1);
                            l.push(dyn_len as u32);
                            sprites_dyn.push(SpriteDyn {
                                off: dyn_len,
                                amplitude: b.amplitude_px,
                                period: b.period_s,
                            });
                            dyn_len += 1;
                        }
                        None => l.extend([0; 4]),
                    }
                }
            }
            layer_words.extend(pad(l));
        }

        let mut words = Vec::with_capacity(body_base + body.len());
        words.extend([
            cv.internal_w,
            cv.internal_h,
            cv.scale,
            rgb.len() as u32,
            scene.layers.len() as u32,
            layers_off as u32,
            HEADER_WORDS as u32,
            0,
        ]);
        for (i, c) in rgb.iter().enumerate() {
            push_rgb(&mut words, lin(i));
            words
                .push(u32::from(c[0]) | u32::from(c[1]) << 8 | u32::from(c[2]) << 16 | 0xFF00_0000);
        }
        words.extend(layer_words);
        words.extend(body);

        Self {
            words,
            dyn_len,
            width: cv.internal_w,
            height: cv.internal_h,
            scale: cv.scale,
            pal_len: rgb.len() as u32,
            frames: (cv.duration_s * f64::from(cv.fps)).round() as u32,
            fps: f64::from(cv.fps),
            stars: stars_dyn,
            sprites: sprites_dyn,
        }
    }

    /// Fill the per-frame buffer for frame `n`: a pure function of `n`.
    pub fn fill_dyn(&self, n: u32, out: &mut Vec<u32>) {
        out.clear();
        out.resize(self.dyn_len, 0);
        let t = f64::from(n) / self.fps;
        out[0] = (t as f32).to_bits();
        for s in &self.sprites {
            let shift = if s.period > 0.0 {
                (s.amplitude * (0.5 - 0.5 * (TAU * t / s.period).cos())).round() as i32
            } else {
                0
            };
            out[s.off] = shift as u32;
        }
        for layer in &self.stars {
            for (j, (f, phi)) in layer.stars.iter().enumerate() {
                let level = layer.min_level
                    + (1.0 - layer.min_level) * (0.5 + 0.5 * (TAU * f * t + phi).sin());
                out[layer.off + j] = (level as f32).to_bits();
            }
        }
    }
}

fn pad(mut l: Vec<u32>) -> Vec<u32> {
    l.resize(LAYER_WORDS, 0);
    l
}
