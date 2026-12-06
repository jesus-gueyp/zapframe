//! Bokeh and glass: the CPU half.
//!
//! Both are closed forms of time, so they need no GPU state and any frame `n` (also the negative
//! frames of a loop prewarm) is exact.
//!
//! Bokeh: the discs (position, radius, colour, twinkle and drift phases) are drawn once from the
//! layer's seed. Static words in `D` per disc: radius, linear rgb. Per frame, `DYN` holds three words
//! per disc: x, y and brightness level.
//!
//! Glass: beads, residual droplets, sliding drops and their trails are rasterised into a map of one
//! `u32` per internal pixel in `DYN`: `aux << 24 | kind << 20 | sample_y << 10 | sample_x`. Kind 0
//! is the bare pane (aux: how clear a drop's trail keeps it of the mist, 255 fully), 1 a lens pixel,
//! 2 a rim pixel, 3 a highlight pixel and 4 a wet streak pixel (aux: its strength); `sample` is the
//! canvas pixel a lens shows (`centre + (centre - pixel) * refract`). The shader composes the layers
//! before the glass at that pixel, so a bead shows the real scene, refracted. A pane without mist or
//! streaks writes no aux, so its words are those of the first glass version.
//!
//! A bead has a final radius, a birth time (it is born, grows and shrinks away once per cycle when it
//! renews, which about a third of the beads do) and the times at which drops absorb it (it vanishes
//! then and regrows after a delay). A drop hangs and grows at its start, then its run is simulated
//! once at construction with a fixed step (accelerating toward a size-dependent terminal speed,
//! stalling at dry spots, jogging sideways, absorbing the beads it touches) and stored as samples;
//! its shape at any time is read from them. Everything repeats every `cycle`, so any frame is exact
//! and independent of the order frames are drawn in.

use crate::scene_data::{Mulberry32, push_f};
use std::f64::consts::TAU;
use zf_scene::{
    Bokeh, GLASS_DROP_ASPECT, GLASS_DROP_GROWTH, GLASS_FADE_S, Glass, snap_hz, snap_period,
};

/// Share of beads that are reborn once per cycle; the rest stay (until a drop clears them).
const RENEW: f64 = 0.35;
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

/// A bead, a residual droplet or a drop at one instant, in internal pixels: an ellipse of radii `rx`
/// and `ry` (equal for a bead) at `(x, y)`. A drop's upper half is a teardrop: it reaches
/// `ry * (1 + 0.7 neck)` above the centre and narrows toward that tip.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct GlassShape {
    pub x: f64,
    pub y: f64,
    pub rx: f64,
    pub ry: f64,
    /// A sliding drop (true) or a static bead or residual droplet (false).
    pub drop: bool,
    /// How far a drop is drawn out into a teardrop, 0 (round, at rest) to 1 (full speed).
    pub neck: f64,
    /// A residual micro-droplet a drop left along its trail.
    pub residue: bool,
}

struct Bead {
    x: f64,
    y: f64,
    r: f64,
    /// Birth time in `[0, cycle)`; `None` for a bead that is never reborn.
    birth: Option<f64>,
    /// Seconds after a drop clears the bead before it regrows.
    refill: f64,
    /// Times in `[0, cycle)` at which a drop absorbs the bead.
    kills: Vec<f64>,
}

/// One sample of a drop's run: centre, radius of the round head of the same area, speed (px/s).
#[derive(Clone, Copy)]
struct Sample {
    x: f64,
    y: f64,
    r: f64,
    v: f64,
}

/// Where and when a drop's centre crossed an internal pixel row: the trail it leaves there.
struct TrailRow {
    y: i64,
    /// Seconds after the drop's hang started.
    t: f64,
    x: f64,
    /// Half width of the clear strip when fresh.
    hw: f64,
}

/// A residual micro-droplet: left `t` seconds after its drop's hang started; it stays until the
/// drop hangs again one cycle later.
struct Residue {
    x: f64,
    y: f64,
    r: f64,
    t: f64,
}

struct SlideDrop {
    /// Start of the hang in `[0, cycle)`.
    start: f64,
    hang: f64,
    x0: f64,
    y0: f64,
    r0: f64,
    /// Speed (px/s) at which the head is fully stretched.
    v_ref: f64,
    /// Seconds between samples of the run.
    dt: f64,
    run: Vec<Sample>,
    rows: Vec<TrailRow>,
    residues: Vec<Residue>,
}

impl SlideDrop {
    /// The shape at `age` seconds after the hang started, or `None` once it left.
    fn at(&self, age: f64) -> Option<GlassShape> {
        let shape = |x, y, r: f64, v: f64| {
            let neck = smoothstep(v / self.v_ref);
            let s = 1.0 + (GLASS_DROP_ASPECT - 1.0) * neck;
            GlassShape {
                x,
                y,
                rx: r / s.sqrt(),
                ry: r * s.sqrt(),
                drop: true,
                neck,
                residue: false,
            }
        };
        if age < self.hang {
            let r = self.r0 * smoothstep(age / self.hang);
            return (r > 0.0).then(|| shape(self.x0, self.y0, r, 0.0));
        }
        let f = (age - self.hang) / self.dt;
        let k = f.floor() as usize;
        if k + 1 >= self.run.len() {
            return None;
        }
        let (a, b) = (self.run[k], self.run[k + 1]);
        let u = f - k as f64;
        let l = |p: f64, q: f64| p + (q - p) * u;
        Some(shape(l(a.x, b.x), l(a.y, b.y), l(a.r, b.r), l(a.v, b.v)))
    }
}

/// Seconds per step of a drop's run simulation.
const SIM_DT: f64 = 1.0 / 240.0;
/// Seconds over which a running drop approaches its terminal speed.
const TAU_RUN: f64 = 0.3;
/// Seconds over which a drop brakes to a stall at a dry spot.
const TAU_STOP: f64 = 0.05;
/// Seconds over which an absorbed bead's centre of mass pulls the head sideways.
const TAU_PULL: f64 = 0.08;
/// Speed burst after absorbing a bead, in terminal speeds per unit of (bead area / head area).
const BURST: f64 = 2.5;
/// Area a running head leaves on the glass per pixel of travel, in units of its radius.
const SHED: f64 = 0.35;
/// The smallest a head shrinks to by shedding, as a share of its starting radius.
const MIN_GROWTH: f64 = 0.8;

/// The motion parameters of one drop, drawn once from the seed.
struct DropPlan {
    start: f64,
    hang: f64,
    x0: f64,
    y0: f64,
    y_end: f64,
    r0: f64,
    /// Average speed over the run, stalls included (px/s).
    avg: f64,
    stutter: f64,
    wobble: f64,
    seed: u32,
}

/// A simulated run: samples every `SIM_DT * scale` s and the beads absorbed (index, seconds after
/// the hang started).
struct Run {
    samples: Vec<Sample>,
    kills: Vec<(usize, f64)>,
}

/// The beads of a pane on their grid: cell index -> bead index.
struct BeadGrid {
    x0: f64,
    y0: f64,
    cell: f64,
    cols: i64,
    rows: i64,
    at: Vec<u32>,
    r_max: f64,
}

impl BeadGrid {
    /// Beads in the cells overlapping the square of half side `reach` around `(x, y)`.
    fn near(&self, x: f64, y: f64, reach: f64, mut f: impl FnMut(usize)) {
        let c0 = (((x - reach - self.x0) / self.cell).floor() as i64).max(0);
        let c1 = (((x + reach - self.x0) / self.cell).floor() as i64).min(self.cols - 1);
        let r0 = (((y - reach - self.y0) / self.cell).floor() as i64).max(0);
        let r1 = (((y + reach - self.y0) / self.cell).floor() as i64).min(self.rows - 1);
        for row in r0..=r1 {
            for col in c0..=c1 {
                let b = self.at[(row * self.cols + col) as usize];
                if b != u32::MAX {
                    f(b as usize);
                }
            }
        }
    }
}

/// Radius of bead `b` at time `t` with period `p` and growth time `grow_s`, `None` while absent.
fn bead_radius(b: &Bead, t: f64, p: f64, grow_s: f64) -> Option<f64> {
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
    let grown = smoothstep(age / grow_s);
    let fade = born.map_or(1.0, |s| smoothstep((p - (t - s)) / GLASS_FADE_S));
    let r = b.r * grown * fade;
    (r > 0.0).then_some(r)
}

/// Simulate a drop's run with every duration multiplied by `scale` (speeds divided by it): pinned
/// until the hang ends, then it accelerates toward a terminal speed proportional to its radius,
/// brakes and rests at dry spots (where its sideways jog changes direction), and absorbs the beads
/// it touches (area added, a speed burst, a pull toward the bead). Deterministic in its inputs.
fn simulate(
    plan: &DropPlan,
    beads: &[Bead],
    grid: &BeadGrid,
    cycle: f64,
    grow_s: f64,
    scale: f64,
) -> Run {
    let mut rng = Mulberry32::new(plan.seed);
    let mut gap = || 18.0 + 50.0 * rng.next();
    let mut rng2 = Mulberry32::new(plan.seed ^ 0x5EED_0F0F);
    let pi = std::f64::consts::PI;
    let dt = SIM_DT * scale;
    let v_base = plan.avg / scale;
    let a_min = pi * (plan.r0 * MIN_GROWTH).powi(2);
    let a_max = pi * (plan.r0 * (1.0 + GLASS_DROP_GROWTH)).powi(2);
    let mut taken = vec![false; beads.len()];
    let mut kills = Vec::new();
    let touch = |taken: &mut Vec<bool>, x: f64, y: f64, r: f64, age: f64, out: &mut Vec<usize>| {
        grid.near(x, y, r + grid.r_max, |i| {
            if taken[i] {
                return;
            }
            let b = &beads[i];
            let Some(rb) = bead_radius(b, plan.start + age, cycle, grow_s) else {
                return;
            };
            if (b.x - x).hypot(b.y - y) <= r + 0.5 * rb {
                taken[i] = true;
                out.push(i);
            }
        });
    };
    // The hang: the growing drop swallows the beads it reaches (no growth beyond its own).
    let mut hit = Vec::new();
    let mut age = 0.0;
    while age < plan.hang {
        let r = plan.r0 * smoothstep(age / plan.hang);
        touch(&mut taken, plan.x0, plan.y0, r, age, &mut hit);
        for i in hit.drain(..) {
            kills.push((i, age));
        }
        age += SIM_DT;
    }
    let stalls = plan.stutter > 0.01;
    let hold_k = plan.stutter / (1.0 - plan.stutter);
    let (mut x, mut y, mut v) = (plan.x0, plan.y0, 0.0);
    let mut area = pi * plan.r0 * plan.r0;
    let mut pull = 0.0;
    let mut dir = if rng2.next() < 0.5 { -1.0 } else { 1.0 };
    let mut slope = plan.wobble * 0.025 * (0.4 + 0.6 * rng2.next());
    let mut next_stall = plan.y0 + gap();
    // None while running, Some(None) while braking, Some(Some(t)) resting until t.
    let mut rest: Option<Option<f64>> = None;
    let mut samples = Vec::new();
    let mut k = 0usize;
    // A drop always leaves: past this many steps it runs at its terminal speed without stalls.
    let limit = (4.0 * cycle / dt) as usize;
    loop {
        let r = (area / pi).sqrt();
        samples.push(Sample { x, y, r, v });
        if y >= plan.y_end {
            break;
        }
        let age = plan.hang + k as f64 * dt;
        touch(&mut taken, x, y, r, age, &mut hit);
        for i in hit.drain(..) {
            let rb = bead_radius(&beads[i], plan.start + age, cycle, grow_s).unwrap_or(0.0);
            let ab = pi * rb * rb;
            v += BURST * v_base * (r / plan.r0) * ab / area;
            pull += (beads[i].x - x) * ab / (area + ab);
            area = (area + ab).min(a_max);
            kills.push((i, age));
        }
        let v_term = v_base * ((area / pi).sqrt() / plan.r0);
        let target = match rest {
            None => {
                if stalls && y >= next_stall && k < limit {
                    rest = Some(None);
                    0.0
                } else {
                    v_term
                }
            }
            Some(None) => {
                if v < 0.02 * v_term {
                    v = 0.0;
                    let hold = hold_k * gap() / v_base * (0.4 + 1.2 * rng2.next());
                    rest = Some(Some(age + hold));
                }
                0.0
            }
            Some(Some(until)) => {
                if age >= until {
                    rest = None;
                    next_stall = y + gap();
                    // The drop leaves the dry spot on a new heading, mostly the other way.
                    if rng2.next() < 0.8 {
                        dir = -dir;
                    }
                    slope = plan.wobble * 0.025 * (0.4 + 0.6 * rng2.next());
                    v_term
                } else {
                    v = 0.0;
                    0.0
                }
            }
        };
        let tau = if target == 0.0 { TAU_STOP } else { TAU_RUN } * scale;
        if !matches!(rest, Some(Some(_))) {
            v += (target - v) * (dt / tau).min(1.0);
        }
        let dy = v * dt;
        let dx = pull * (dt / (TAU_PULL * scale)).min(1.0);
        pull -= dx;
        y += dy;
        x += dir * slope * dy + dx;
        area = (area - SHED * (area / pi).sqrt() * dy).max(a_min);
        k += 1;
    }
    Run { samples, kills }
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
    refill_s: f64,
    highlight: bool,
    mist: bool,
    streak: bool,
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
        let mut at = vec![u32::MAX; (cols * rows) as usize];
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
                at[(row * cols + col) as usize] = beads.len() as u32;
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
        let grid = BeadGrid {
            x0: l.x0,
            y0: l.y0,
            cell,
            cols: i64::from(cols),
            rows: i64::from(rows),
            at,
            r_max: b.radius_px[1],
        };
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
                let u_size = rng.next();
                let r0 = lerp(d.radius_px, u_size);
                // Bigger drops run faster.
                let avg = lerp(d.speed_px_s, 0.7 * u_size + 0.3 * rng.next());
                let plan = DropPlan {
                    start,
                    hang: d.hang_s,
                    x0,
                    y0,
                    y_end,
                    r0,
                    avg,
                    stutter: d.stutter,
                    wobble: d.wobble_px * (0.6 + 0.4 * rng.next()),
                    seed: (rng.next() * 4_294_967_296.0) as u32,
                };
                let res_seed = (rng.next() * 4_294_967_296.0) as u32;
                // Calibrate the time scale so the run takes `distance / avg` seconds: a first run
                // measures it, the second runs at that scale (so absorbed beads are checked at
                // nearly their real times), and its samples are stretched to the exact length.
                let target = (y_end - y0) / avg;
                let first = simulate(&plan, &beads, &grid, cycle, b.grow_s, 1.0);
                let s1 = target / ((first.samples.len() - 1) as f64 * SIM_DT);
                let run = simulate(&plan, &beads, &grid, cycle, b.grow_s, s1);
                let f = target / ((run.samples.len() - 1) as f64 * SIM_DT * s1);
                let dt = SIM_DT * s1 * f;
                let samples: Vec<Sample> = run
                    .samples
                    .iter()
                    .map(|s| Sample { v: s.v / f, ..*s })
                    .collect();
                for (bi, age) in run.kills {
                    let age = if age < plan.hang {
                        age
                    } else {
                        plan.hang + (age - plan.hang) * f
                    };
                    beads[bi].kills.push((start + age).rem_euclid(cycle));
                }
                // The head is fully stretched at three quarters of its starting terminal speed.
                let v_ref = 0.75 * avg / (s1 * f);
                let rows = trail_rows(&samples, plan.hang, dt, d.trail_width, v_ref);
                let residues = residues(&samples, plan.hang, dt, d.residue, res_seed);
                drops.push(SlideDrop {
                    start,
                    hang: plan.hang,
                    x0,
                    y0,
                    r0,
                    v_ref,
                    dt,
                    run: samples,
                    rows,
                    residues,
                });
            }
        }
        let streak = l.drops.as_ref().is_some_and(|d| d.streak > 0.0) && highlight;
        Self {
            id: l.id.clone(),
            off,
            w: size.0,
            h: size.1,
            rect,
            cycle,
            refract: l.refract,
            grow_s: b.grow_s,
            refill_s: l.refill_s,
            highlight,
            mist: l.mist.is_some(),
            streak,
            light,
            beads,
            drops,
        }
    }

    /// Words of the map.
    pub fn words(&self) -> usize {
        (self.w * self.h) as usize
    }

    /// Every bead, residual droplet and drop alive at time `t`, in drawing order (drops last).
    pub fn shapes(&self, t: f64) -> Vec<GlassShape> {
        let mut out = Vec::new();
        for b in &self.beads {
            if let Some(r) = bead_radius(b, t, self.cycle, self.grow_s) {
                out.push(GlassShape {
                    x: b.x,
                    y: b.y,
                    rx: r,
                    ry: r,
                    drop: false,
                    neck: 0.0,
                    residue: false,
                });
            }
        }
        for d in &self.drops {
            let age = (t - d.start).rem_euclid(self.cycle);
            // They shrink away over the last moments before the drop hangs again.
            let fade = smoothstep((self.cycle - age) / GLASS_FADE_S);
            for r in d.residues.iter().filter(|r| r.t <= age) {
                out.push(GlassShape {
                    x: r.x,
                    y: r.y,
                    rx: r.r * fade,
                    ry: r.r * fade,
                    drop: false,
                    neck: 0.0,
                    residue: true,
                });
            }
        }
        for d in &self.drops {
            let age = (t - d.start).rem_euclid(self.cycle);
            out.extend(d.at(age));
        }
        out.retain(|s| s.rx > 0.0);
        out
    }

    /// Rasterise the pane at time `t` into `map`: trails first, then the water on top.
    pub fn fill(&self, t: f64, map: &mut [u32]) {
        map.fill(0);
        if (self.mist || self.streak) && self.refill_s > 0.0 {
            self.trails(t, map);
        }
        for s in self.shapes(t) {
            self.stamp(map, &s);
        }
    }

    /// The clear strips (aux byte of kind 0 pixels: how clear, 255 fully) and wet streaks (kind 4,
    /// aux the streak's strength) of every drop's trail.
    fn trails(&self, t: f64, map: &mut [u32]) {
        let w = i64::from(self.w);
        for d in &self.drops {
            for row in &d.rows {
                let age = (t - d.start - row.t).rem_euclid(self.cycle);
                if age >= self.refill_s {
                    continue;
                }
                let a = age / self.refill_s;
                let at = |x: i64| (row.y * w + x) as usize;
                if self.mist {
                    let hw = (row.hw * (1.0 - 0.5 * a)).max(0.5);
                    let clear = ((1.0 - smoothstep(a)) * 255.0).round() as u32;
                    for x in (row.x - hw).floor() as i64..=(row.x + hw).ceil() as i64 {
                        if (x as f64 + 0.5 - row.x).abs() <= hw && self.in_pane(x, row.y) {
                            let i = at(x);
                            if map[i] >> 20 & 15 == 0 {
                                map[i] = map[i].max(clear << 24);
                            }
                        }
                    }
                }
                if self.streak {
                    let (lx, _) = self.light_toward(row.x, row.y as f64);
                    let x = (row.x + lx * 0.6 * row.hw).floor() as i64;
                    // The sheen dries over the first half of the re-misting.
                    let s = ((1.0 - (2.0 * a).min(1.0)).powi(2) * 255.0).round() as u32;
                    if self.in_pane(x, row.y) {
                        let i = at(x);
                        let old = if map[i] >> 20 & 15 == 4 {
                            map[i] >> 24
                        } else {
                            0
                        };
                        map[i] = 4 << 20 | s.max(old) << 24;
                    }
                }
            }
        }
    }

    fn in_pane(&self, x: i64, y: i64) -> bool {
        let [x0, y0, x1, y1] = self.rect;
        x >= 0
            && y >= 0
            && x < i64::from(self.w)
            && y < i64::from(self.h)
            && (x as f64) >= x0
            && (x as f64) < x1
            && (y as f64) >= y0
            && (y as f64) < y1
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
        let (w, h) = (i64::from(self.w), i64::from(self.h));
        let (lx, ly) = self.light_toward(s.x, s.y);
        let detail = s.rx.min(s.ry) >= DETAIL_RADIUS;
        let rim_from = 1.0 - 1.0 / s.rx.min(s.ry);
        let word = |sx: i64, sy: i64, kind: u32| kind << 20 | (sy as u32) << 10 | sx as u32;
        // Above the centre a drop is a teardrop: taller by `top` and narrowing by `pinch`.
        let top = s.ry * (1.0 + 0.7 * s.neck);
        let pinch = 0.6 * s.neck;
        let sample = |x: i64, y: i64| {
            let (qx, qy) = (x as f64 + 0.5, y as f64 + 0.5);
            let sx = ((s.x + (s.x - qx) * self.refract).floor() as i64).clamp(0, w - 1);
            let sy = ((s.y + (s.y - qy) * self.refract).floor() as i64).clamp(0, h - 1);
            (sx, sy)
        };
        // Normalised offset of a pixel centre: inside the shape when its length is at most 1.
        let norm = |x: i64, y: i64| {
            let (dx, dy) = (x as f64 + 0.5 - s.x, y as f64 + 0.5 - s.y);
            if dy < 0.0 && s.neck > 0.0 {
                let u = dy / top;
                (dx / (s.rx * (1.0 + pinch * u)), u)
            } else {
                (dx / s.rx, dy / s.ry)
            }
        };
        let mut covered = 0usize;
        for y in (s.y - top).floor() as i64..=(s.y + s.ry).ceil() as i64 {
            for x in (s.x - s.rx).floor() as i64..=(s.x + s.rx).ceil() as i64 {
                if !self.in_pane(x, y) {
                    continue;
                }
                let (nx, ny) = norm(x, y);
                let d2 = nx * nx + ny * ny;
                if d2 > 1.0 {
                    continue;
                }
                let (sx, sy) = sample(x, y);
                let mut kind = 1;
                if detail && d2.sqrt() > rim_from {
                    let n = nx.hypot(ny).max(1e-9);
                    if (nx * lx + ny * ly) / n < RIM_FACING {
                        kind = 2;
                    }
                }
                map[(y * w + x) as usize] = word(sx, sy, kind);
                covered += 1;
            }
        }
        if !self.highlight {
            return;
        }
        if s.residue {
            // A residual droplet: one highlight pixel toward the light, or its centre pixel.
            let mut hx = (s.x + lx * 0.5 * s.rx).floor() as i64;
            let mut hy = (s.y + ly * 0.5 * s.ry).floor() as i64;
            let (nx, ny) = norm(hx, hy);
            if nx * nx + ny * ny > 1.0 {
                (hx, hy) = (s.x.floor() as i64, s.y.floor() as i64);
            }
            if covered > 0 && self.in_pane(hx, hy) {
                let (sx, sy) = sample(hx, hy);
                map[(hy * w + hx) as usize] = word(sx, sy, 3);
            }
            return;
        }
        if detail {
            let hx = (s.x + lx * HIGHLIGHT_AT * s.rx).floor() as i64;
            let hy = (s.y + ly * HIGHLIGHT_AT * s.ry).floor() as i64;
            // A drop's highlight is two pixels wide.
            for hx in hx..hx + if s.rx >= 4.0 { 2 } else { 1 } {
                let (nx, ny) = norm(hx, hy);
                if self.in_pane(hx, hy) && nx * nx + ny * ny <= 1.0 {
                    let i = (hy * w + hx) as usize;
                    map[i] = (map[i] & 0xF_FFFF) | 3 << 20;
                }
            }
        }
    }
}

/// The rows a run crosses, from its start point down: when (seconds after the hang started) and
/// where the centre crossed each, and the fresh strip's half width there (`share` of the head's
/// half width).
fn trail_rows(run: &[Sample], hang: f64, dt: f64, share: f64, v_ref: f64) -> Vec<TrailRow> {
    let mut rows = Vec::new();
    let Some(first) = run.first() else {
        return rows;
    };
    let mut k = 0;
    for y in first.y.ceil() as i64.. {
        let yc = y as f64 + 0.5;
        while k + 1 < run.len() && run[k + 1].y < yc {
            k += 1;
        }
        if k + 1 >= run.len() {
            break;
        }
        let (a, b) = (run[k], run[k + 1]);
        let u = if b.y > a.y {
            ((yc - a.y) / (b.y - a.y)).clamp(0.0, 1.0)
        } else {
            0.0
        };
        let r = a.r + (b.r - a.r) * u;
        let v = a.v + (b.v - a.v) * u;
        let s = 1.0 + (GLASS_DROP_ASPECT - 1.0) * smoothstep(v / v_ref);
        rows.push(TrailRow {
            y,
            t: hang + (k as f64 + u) * dt,
            x: a.x + (b.x - a.x) * u,
            hw: share * r / s.sqrt(),
        });
    }
    rows
}

/// The micro-droplets a run leaves: `per_100` per 100 px on average at irregular gaps, plus one
/// where it leaves each stall. Drawn from their own seed, so they never change the motion.
fn residues(run: &[Sample], hang: f64, dt: f64, per_100: f64, seed: u32) -> Vec<Residue> {
    let mut out = Vec::new();
    if per_100 <= 0.0 {
        return out;
    }
    let mut rng = Mulberry32::new(seed);
    let mean = 100.0 / per_100;
    let mut next = mean * (0.3 + 1.4 * rng.next());
    let mut travelled = 0.0;
    let leave = |out: &mut Vec<Residue>, s: &Sample, k: usize, rng: &mut Mulberry32| {
        let (ux, ur) = (rng.next(), rng.next());
        // Behind the head, a little to either side, centred on a pixel.
        let x = (s.x + (ux - 0.5) * 0.8 * s.r).floor() + 0.5;
        let y = (s.y - 0.9 * s.r).floor() + 0.5;
        out.push(Residue {
            x,
            y,
            r: 0.5 + ur,
            t: hang + k as f64 * dt + 0.15,
        });
    };
    for k in 1..run.len() {
        let (a, b) = (&run[k - 1], &run[k]);
        if a.v == 0.0 && b.v > 0.0 {
            leave(&mut out, a, k, &mut rng);
        }
        travelled += b.y - a.y;
        if travelled >= next {
            travelled -= next;
            next = mean * (0.3 + 1.4 * rng.next());
            leave(&mut out, b, k, &mut rng);
        }
    }
    out
}
