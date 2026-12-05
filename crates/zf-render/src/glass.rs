//! Bokeh and glass: the CPU half.
//!
//! Both are closed forms of time, so they need no GPU state and any frame `n` (also the negative
//! frames of a loop prewarm) is exact.
//!
//! Bokeh: the discs (position, radius, colour, twinkle and drift phases) are drawn once from the
//! layer's seed. Static words in `D` per disc: radius, linear rgb. Per frame, `DYN` holds three words
//! per disc: x, y and brightness level.
//!
//! Glass: beads and sliding drops are rasterised into a map of one `u32` per internal pixel in
//! `DYN`: 0 where the pane is clear, else `kind << 20 | sample_y << 10 | sample_x` with kind 1 a
//! lens pixel, 2 a rim pixel and 3 a highlight pixel; `sample` is the canvas pixel the lens shows
//! (`centre + (centre - pixel) * refract`). The shader composes the layers before the glass at that
//! pixel, so a bead shows the real scene, refracted.
//!
//! A bead has a final radius, a birth time (it is born, grows and shrinks away once per cycle when it
//! renews, which about a third of the beads do) and the times at which drops pass over it (it
//! vanishes then and regrows after a delay). A drop hangs and grows at its start, then runs down a
//! sine path (a function of y) with a stop-and-go progress curve. Everything repeats every `cycle`.

use crate::scene_data::{Mulberry32, push_f};
use std::f64::consts::TAU;
use zf_scene::{
    Bokeh, GLASS_DROP_ASPECT, GLASS_DROP_GROWTH, GLASS_FADE_S, Glass, snap_hz, snap_period,
};

/// Share of beads that are reborn once per cycle; the rest stay (until a drop clears them).
const RENEW: f64 = 0.35;
/// A drop clears the beads within this many of its radii (sideways) of its path.
const CLEAR_WIDTH: f64 = 0.7;
/// Where on its bead the highlight sits, as a share of the radius toward the light.
const HIGHLIGHT_AT: f64 = 0.55;
/// A rim pixel faces away from the light by at least this (dot of the outward normal and the light).
const RIM_FACING: f64 = -0.15;
/// A bead or drop needs a radius this large for a rim and a highlight.
const DETAIL_RADIUS: f64 = 2.0;
/// Words of the bokeh `DYN` block per disc.
pub(crate) const BOKEH_DYN_WORDS: usize = 3;

fn smoothstep(x: f64) -> f64 {
    let x = x.clamp(0.0, 1.0);
    x * x * (3.0 - 2.0 * x)
}

/// The latest `base + k * period` at or before `t`.
fn last_event(t: f64, base: f64, period: f64) -> f64 {
    t - (t - base).rem_euclid(period)
}

// ---------------------------------------------------------------- bokeh

/// One disc of a bokeh layer.
struct Disc {
    x: f64,
    y: f64,
    level: f64,
    twinkle_hz: f64,
    twinkle_phase: f64,
    drift_phase: f64,
}

/// A bokeh layer: its discs and the per-frame block they fill.
pub(crate) struct BokehDyn {
    pub off: usize,
    discs: Vec<Disc>,
    twinkle_amp: f64,
    drift_amp: f64,
    drift_omega: f64,
}

impl BokehDyn {
    /// `period_s` is the loop length when the clip loops: frequencies and the drift period snap to it.
    /// Returns the layer's static body words (radius and linear rgb per disc) with it.
    pub fn new(
        l: &Bokeh,
        colors: &dyn Fn(&zf_scene::Color) -> [f32; 3],
        off: usize,
        period_s: Option<f64>,
    ) -> (Self, Vec<u32>) {
        let mut rng = Mulberry32::new(l.seed);
        let mut body = Vec::with_capacity(l.count as usize * 4);
        let mut discs = Vec::with_capacity(l.count as usize);
        let lerp = |r: [f64; 2], u: f64| r[0] + (r[1] - r[0]) * u;
        for _ in 0..l.count {
            let x = lerp(l.x_range, rng.next());
            let y = lerp(l.y_range, rng.next());
            let r = lerp(l.radius_px, rng.next());
            let warm_pick = rng.next();
            let color_pick = rng.next();
            let level = lerp(l.brightness, rng.next());
            let hz = l
                .twinkle
                .as_ref()
                .map_or(0.0, |t| lerp(t.hz_range, rng.next()));
            let twinkle_phase = rng.next() * TAU;
            let drift_phase = rng.next() * TAU;
            let warm = match (l.warm.is_empty(), l.cool.is_empty()) {
                (false, true) => true,
                (true, _) => false,
                _ => warm_pick < l.warm_ratio,
            };
            let list = if warm { &l.warm } else { &l.cool };
            let c = &list[((color_pick * list.len() as f64) as usize).min(list.len() - 1)];
            push_f(&mut body, r);
            body.extend(colors(c).map(f32::to_bits));
            discs.push(Disc {
                x,
                y,
                level,
                twinkle_hz: period_s.map_or(hz, |t| snap_hz(hz, t)),
                twinkle_phase,
                drift_phase,
            });
        }
        let period = l.drift.as_ref().map_or(1.0, |d| {
            period_s.map_or(d.period_s, |t| snap_period(d.period_s, t))
        });
        (
            Self {
                off,
                discs,
                twinkle_amp: l.twinkle.as_ref().map_or(0.0, |t| t.amp),
                drift_amp: l.drift.as_ref().map_or(0.0, |d| d.amp_px),
                drift_omega: TAU / period,
            },
            body,
        )
    }

    pub fn words(&self) -> usize {
        self.discs.len() * BOKEH_DYN_WORDS
    }

    /// Position and level of every disc at time `t`.
    pub fn fill(&self, t: f64, out: &mut [u32]) {
        for (d, o) in self
            .discs
            .iter()
            .zip(out.as_chunks_mut::<BOKEH_DYN_WORDS>().0.iter_mut())
        {
            let a = self.drift_omega * t + d.drift_phase;
            let x = d.x + self.drift_amp * a.sin();
            let y = d.y + self.drift_amp * a.cos();
            let wobble = self.twinkle_amp * (TAU * d.twinkle_hz * t + d.twinkle_phase).sin();
            let level = (d.level * (1.0 + wobble)).max(0.0);
            for (w, v) in o.iter_mut().zip([x, y, level]) {
                *w = (v as f32).to_bits();
            }
        }
    }
}

// ---------------------------------------------------------------- glass

/// A bead or a drop at one instant, in internal pixels: an ellipse of radii `rx` and `ry` (equal
/// for a bead) at `(x, y)`.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct GlassShape {
    pub x: f64,
    pub y: f64,
    pub rx: f64,
    pub ry: f64,
    /// A sliding drop (true) or a static bead (false).
    pub drop: bool,
}

struct Bead {
    x: f64,
    y: f64,
    r: f64,
    /// Birth time in `[0, cycle)`; `None` for a bead that is never reborn.
    birth: Option<f64>,
    /// Seconds after a drop clears the bead before it regrows.
    refill: f64,
    /// Times in `[0, cycle)` at which a drop passes over the bead.
    kills: Vec<f64>,
}

struct SlideDrop {
    /// Start of the hang in `[0, cycle)`.
    start: f64,
    hang: f64,
    run: f64,
    x0: f64,
    y0: f64,
    y1: f64,
    r: f64,
    amp: f64,
    lambda: f64,
    phi: f64,
    hold: f64,
    /// Time boundaries of the run's segments in `[0, 1]` and cumulative distance share at each.
    bounds: Vec<f64>,
    dist: Vec<f64>,
}

impl SlideDrop {
    /// Share of the path covered at run fraction `u`: monotone, flat while the drop rests.
    fn progress(&self, u: f64) -> f64 {
        let u = u.clamp(0.0, 1.0);
        let n = self.bounds.len() - 1;
        let k = (0..n).rev().find(|&k| u >= self.bounds[k]).unwrap_or(0);
        let f = (u - self.bounds[k]) / (self.bounds[k + 1] - self.bounds[k]);
        let m = smoothstep((f - self.hold) / (1.0 - self.hold));
        self.dist[k] + (self.dist[k + 1] - self.dist[k]) * m
    }

    /// The run fraction at which the drop first reaches path share `q` (bisection).
    fn when(&self, q: f64) -> f64 {
        let (mut lo, mut hi) = (0.0, 1.0);
        for _ in 0..32 {
            let mid = 0.5 * (lo + hi);
            if self.progress(mid) < q {
                lo = mid;
            } else {
                hi = mid;
            }
        }
        hi
    }

    fn x_at(&self, y: f64) -> f64 {
        self.x0 + self.amp * (TAU * (y - self.y0) / self.lambda + self.phi).sin()
    }

    /// Centre and head radius at `age` seconds after the hang started, or `None` once it left.
    fn at(&self, age: f64) -> Option<(f64, f64, f64)> {
        if age < self.hang {
            let g = smoothstep(age / self.hang);
            return Some((self.x0, self.y0, self.r * g));
        }
        let u = (age - self.hang) / self.run;
        if u >= 1.0 {
            return None;
        }
        let p = self.progress(u);
        let y = self.y0 + (self.y1 - self.y0) * p;
        Some((self.x_at(y), y, self.r * (1.0 + GLASS_DROP_GROWTH * p)))
    }
}

/// Where the light the highlights face is.
#[derive(Clone, Copy)]
pub(crate) enum LightDir {
    /// Straight above the pane.
    Up,
    /// A point light at this canvas position.
    Point(f64, f64),
    /// A directional light, `(x, y)` toward the light.
    Dir(f64, f64),
}

/// One glass layer: its beads and drops, and where its map lives in `DYN`.
pub(crate) struct GlassDyn {
    pub id: String,
    pub off: usize,
    w: u32,
    h: u32,
    rect: [f64; 4],
    cycle: f64,
    refract: f64,
    grow_s: f64,
    highlight: bool,
    light: LightDir,
    beads: Vec<Bead>,
    drops: Vec<SlideDrop>,
}

impl GlassDyn {
    pub fn new(
        l: &Glass,
        size: (u32, u32),
        off: usize,
        cycle: f64,
        highlight: bool,
        light: LightDir,
    ) -> Self {
        let rect = [l.x0, l.y0, l.x1, l.y1];
        let mut beads = Vec::new();
        let b = &l.beads;
        let mut rng = Mulberry32::new(l.seed);
        let cell = (2.0 * b.radius_px[1]).ceil().max(2.0);
        let cols = ((l.x1 - l.x0) / cell).ceil() as u32;
        let rows = ((l.y1 - l.y0) / cell).ceil() as u32;
        for row in 0..rows {
            for col in 0..cols {
                // Every cell draws the same numbers whether or not it holds a bead.
                let (u_has, ux, uy, ur) = (rng.next(), rng.next(), rng.next(), rng.next());
                let (u_birth, u_renew, u_refill) = (rng.next(), rng.next(), rng.next());
                if u_has >= b.density {
                    continue;
                }
                let r = b.radius_px[0] + (b.radius_px[1] - b.radius_px[0]) * ur * ur;
                let span = cell - 2.0 * r;
                beads.push(Bead {
                    x: l.x0 + f64::from(col) * cell + r + ux * span,
                    y: l.y0 + f64::from(row) * cell + r + uy * span,
                    r,
                    birth: (u_renew < RENEW).then_some(u_birth * cycle),
                    refill: l.refill_s * (0.3 + 0.7 * u_refill),
                    kills: Vec::new(),
                });
            }
        }
        let mut drops = Vec::new();
        if let Some(d) = &l.drops {
            let mut rng = Mulberry32::new(l.seed ^ 0xD1B5_4A32);
            let lerp = |r: [f64; 2], u: f64| r[0] + (r[1] - r[0]) * u;
            let (pw, ph) = (l.x1 - l.x0, l.y1 - l.y0);
            let y_end = l.y1 + 2.0 * GLASS_DROP_ASPECT * d.radius_px[1];
            for i in 0..d.count {
                let start = (f64::from(i) + 0.7 * rng.next()) / f64::from(d.count) * cycle;
                let y0 = l.y0 + ph * (0.05 + 0.5 * rng.next());
                let x0 = l.x0 + pw * (0.08 + 0.84 * rng.next());
                let r = lerp(d.radius_px, rng.next());
                let speed = lerp(d.speed_px_s, rng.next());
                let segs = 3 + (rng.next() * 5.0) as usize;
                let times: Vec<f64> = (0..segs).map(|_| 0.5 + rng.next()).collect();
                let gaps: Vec<f64> = (0..segs).map(|_| 0.4 + 1.2 * rng.next()).collect();
                let cum = |v: &[f64]| {
                    let sum: f64 = v.iter().sum();
                    let mut acc = 0.0;
                    let mut out = vec![0.0];
                    for x in v {
                        acc += x / sum;
                        out.push(acc);
                    }
                    *out.last_mut().expect("non-empty") = 1.0;
                    out
                };
                drops.push(SlideDrop {
                    start,
                    hang: d.hang_s,
                    run: (y_end - y0) / speed,
                    x0,
                    y0,
                    y1: y_end,
                    r,
                    amp: d.wobble_px * (0.6 + 0.4 * rng.next()),
                    lambda: 30.0 + 30.0 * rng.next(),
                    phi: rng.next() * TAU,
                    hold: d.stutter,
                    bounds: cum(&times),
                    dist: cum(&gaps),
                });
            }
        }
        // When does a drop pass over each bead?
        for bead in &mut beads {
            for d in &drops {
                let reach = d.r * GLASS_DROP_ASPECT;
                let t = if bead.y <= d.y0 {
                    // Under the hanging drop as it grows.
                    let near = (bead.x - d.x0).abs() <= d.r * CLEAR_WIDTH + 0.5 * bead.r
                        && d.y0 - bead.y <= reach;
                    near.then_some(d.start + 0.7 * d.hang)
                } else if bead.y <= d.y1 {
                    let u = d.when((bead.y - d.y0) / (d.y1 - d.y0));
                    let r_here = d.r * (1.0 + GLASS_DROP_GROWTH * d.progress(u));
                    ((bead.x - d.x_at(bead.y)).abs() <= r_here * CLEAR_WIDTH + 0.5 * bead.r)
                        .then_some(d.start + d.hang + d.run * u)
                } else {
                    None
                };
                if let Some(t) = t {
                    bead.kills.push(t.rem_euclid(cycle));
                }
            }
        }
        Self {
            id: l.id.clone(),
            off,
            w: size.0,
            h: size.1,
            rect,
            cycle,
            refract: l.refract,
            grow_s: b.grow_s,
            highlight,
            light,
            beads,
            drops,
        }
    }

    /// Words of the map.
    pub fn words(&self) -> usize {
        (self.w * self.h) as usize
    }

    /// Radius of bead `b` at time `t`, `None` while it is absent.
    fn bead_radius(&self, b: &Bead, t: f64) -> Option<f64> {
        let p = self.cycle;
        let born = b.birth.map(|c| last_event(t, c, p));
        let cleared = b
            .kills
            .iter()
            .map(|k| last_event(t, *k, p))
            .fold(f64::NEG_INFINITY, f64::max);
        // The moment this life of the bead began: its birth, or the regrowth after a drop.
        let start = match born {
            Some(s) if cleared < s => s,
            _ if cleared > f64::NEG_INFINITY => cleared + b.refill,
            _ => f64::NEG_INFINITY,
        };
        let age = t - start;
        if age <= 0.0 {
            return None;
        }
        let grown = smoothstep(age / self.grow_s);
        let fade = born.map_or(1.0, |s| smoothstep((p - (t - s)) / GLASS_FADE_S));
        let r = b.r * grown * fade;
        (r > 0.0).then_some(r)
    }

    /// Every bead and drop alive at time `t`, beads first.
    pub fn shapes(&self, t: f64) -> Vec<GlassShape> {
        let mut out = Vec::new();
        for b in &self.beads {
            if let Some(r) = self.bead_radius(b, t) {
                out.push(GlassShape {
                    x: b.x,
                    y: b.y,
                    rx: r,
                    ry: r,
                    drop: false,
                });
            }
        }
        for d in &self.drops {
            let age = (t - d.start).rem_euclid(self.cycle);
            if let Some((x, y, r)) = d.at(age) {
                out.push(GlassShape {
                    x,
                    y,
                    rx: r,
                    ry: r * GLASS_DROP_ASPECT,
                    drop: true,
                });
            }
        }
        out
    }

    /// Rasterise the pane at time `t` into `map`.
    pub fn fill(&self, t: f64, map: &mut [u32]) {
        map.fill(0);
        for s in self.shapes(t) {
            self.stamp(map, &s);
        }
    }

    fn light_toward(&self, x: f64, y: f64) -> (f64, f64) {
        let (dx, dy) = match self.light {
            LightDir::Up => (0.0, -1.0),
            LightDir::Point(lx, ly) => (lx - x, ly - y),
            LightDir::Dir(dx, dy) => (dx, dy),
        };
        let len = dx.hypot(dy);
        if len < 1e-9 {
            (0.0, -1.0)
        } else {
            (dx / len, dy / len)
        }
    }

    fn stamp(&self, map: &mut [u32], s: &GlassShape) {
        let [x0, y0, x1, y1] = self.rect;
        let (w, h) = (i64::from(self.w), i64::from(self.h));
        let in_pane = |x: i64, y: i64| {
            x >= 0
                && y >= 0
                && x < w
                && y < h
                && (x as f64) >= x0
                && (x as f64) < x1
                && (y as f64) >= y0
                && (y as f64) < y1
        };
        let (lx, ly) = self.light_toward(s.x, s.y);
        let detail = s.rx.min(s.ry) >= DETAIL_RADIUS;
        let rim_from = 1.0 - 1.0 / s.rx.min(s.ry);
        let word = |sx: i64, sy: i64, kind: u32| kind << 20 | (sy as u32) << 10 | sx as u32;
        for y in (s.y - s.ry).floor() as i64..=(s.y + s.ry).ceil() as i64 {
            for x in (s.x - s.rx).floor() as i64..=(s.x + s.rx).ceil() as i64 {
                if !in_pane(x, y) {
                    continue;
                }
                let (qx, qy) = (x as f64 + 0.5, y as f64 + 0.5);
                let (dx, dy) = ((qx - s.x) / s.rx, (qy - s.y) / s.ry);
                let d2 = dx * dx + dy * dy;
                if d2 > 1.0 {
                    continue;
                }
                let sx = ((s.x + (s.x - qx) * self.refract).floor() as i64).clamp(0, w - 1);
                let sy = ((s.y + (s.y - qy) * self.refract).floor() as i64).clamp(0, h - 1);
                let mut kind = 1;
                if detail && d2.sqrt() > rim_from {
                    let (nx, ny) = (dx / s.rx, dy / s.ry);
                    let n = nx.hypot(ny).max(1e-9);
                    if (nx * lx + ny * ly) / n < RIM_FACING {
                        kind = 2;
                    }
                }
                map[(y * w + x) as usize] = word(sx, sy, kind);
            }
        }
        if self.highlight && detail {
            let hx = (s.x + lx * HIGHLIGHT_AT * s.rx).floor() as i64;
            let hy = (s.y + ly * HIGHLIGHT_AT * s.ry).floor() as i64;
            let dy = (hy as f64 + 0.5 - s.y) / s.ry;
            // A drop's highlight is two pixels wide.
            for hx in hx..hx + if s.rx >= 4.0 { 2 } else { 1 } {
                let dx = (hx as f64 + 0.5 - s.x) / s.rx;
                if in_pane(hx, hy) && dx * dx + dy * dy <= 1.0 {
                    let i = (hy * w + hx) as usize;
                    map[i] = (map[i] & 0xF_FFFF) | 3 << 20;
                }
            }
        }
    }
}
