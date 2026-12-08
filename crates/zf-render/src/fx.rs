//! Particles, fire and cloth: the CPU half.
//!
//! Particles are a closed form of time, rasterised on the CPU into a per-frame map of palette
//! indices (one `u32` per internal pixel, `NO_PARTICLE` where empty) that the compose pass reads.
//! Fire and cloth are GPU simulations living in the shared `SIM` buffer; this file builds their
//! parameter blocks (word layouts below, mirrored by the constants in `fx.wgsl`) and the cloth's
//! initial state.
//!
//! Fire block (`D` words, floats bit-cast): 0 grid w, 1 grid h, 2 `SIM` index of array 0, 3 fluid
//! step dt, 4 buoyancy, 5 vorticity, 6 cooling per s, 7 smoke dissipation per s, 8 viscosity * dt,
//! 9 fuel centre (cells), 10 fuel half width (cells), 11 fuel strength, 12 jitter, 13 smoke amount,
//! 14 `SIM` index of the heat word, 15 rows of the heat region, 16 noise seed, 17 smoke on,
//! 18 fuel rows, 19 reference temperature of the heat, 20 drag per s, 21 flame minimum
//! temperature, 22 lick, 23 smoke start (px above the fuel base), then the detailed smoke:
//! 24 detail (1 = the smoke density is the fluid's `S`), 25 and 26 its grid, 27 `SIM` index of its two
//! arrays, 28 and 29 px per fluid cell (x, y), 30 turbulence px/s, 31 eddy size px, 32 wind px/s,
//! 33 dissipation per s, 34 extra dissipation at the top, 35 ragged, 36 self-shadow, 37 warm
//! strength (0 without a warm colour), 38 warm radius px, 39..41 warm linear rgb, 42 dither on.
//! The fire owns 12 arrays of `w * h` f32: U V T S, the same four again as scratch
//! (U2 V2 T2 S2), pressure P0 P1, divergence and curl, plus (detail above 1) the density SH and its
//! scratch SH2 on the `detail`-times finer grid.
//!
//! Cloth block: 0 cols, 1 rows, 2 `SIM` index of the first array, 3 dt, 4 spacing, 5 gravity,
//! 6 velocity keep per step, 7 stiffness, 8 pin mode, 9 wind accel, 10 gust, 11 gust Hz, 12 phase,
//! 13 anchor x, 14 anchor y, 15 flutter Hz. The cloth owns 3 arrays of `cols * rows` points of
//! (x, y, z): current, previous and scratch.
//!
//! Global block (`D[9]`): 0 `SIM` index of the step clock, 1 step offset of the clock (i32), 2 step
//! dt, 3 fire count, 4 cloth count, 8.. block offsets of every fire, then of every cloth.

use crate::scene_data::{Mulberry32, push_f};
use zf_scene::{ClothPin, Emitter, FIRE_STEPS_PER_FRAME, Fire, ParticleParams, Particles, snap_hz};

/// Map value of a pixel with no particle.
pub(crate) const NO_PARTICLE: u32 = u32::MAX;
/// Arrays a fire owns in `SIM` (see the module docs) and a cloth's.
pub(crate) const FIRE_ARRAYS: usize = 12;
pub(crate) const CLOTH_ARRAYS: usize = 3;
/// Words of the step clock in `SIM`.
pub(crate) const CLOCK_WORDS: usize = 4;
/// Seconds a clip that does not loop runs its fires and cloths before frame 0, so it starts
/// burning and settled (a loop prewarms one period instead).
pub(crate) const WARMUP_S: f64 = 6.0;
/// Mean temperature of the lower rows that reads as heat 1; a healthy campfire sits near it. A
/// driven light's heat is `clamp(mean_t / HEAT_REF, 0, 3)`.
pub(crate) const HEAT_REF: f64 = 0.18;
/// Fraction of the fire's rows, counted from the bottom, whose heat drives a light.
const HEAT_ROWS: f64 = 0.4;
/// Rows of fuel at the base.
const FUEL_ROWS: u32 = 3;
/// Smoke made per unit of heat lost when the fire has no `smoke` block: the flame's shape must not
/// depend on whether the smoke is drawn.
const SMOKE_AMOUNT: f64 = 0.35;
/// Smoke dissipation per second.
const SMOKE_DISSIPATION: f64 = 1.0;

/// Murmur3 finaliser of three integers: the seed of one particle spawn.
fn mix(seed: u32, slot: u32, cycle: u32) -> u32 {
    let mut h = seed.wrapping_mul(0x9E37_79B1) ^ slot.wrapping_mul(0x85EB_CA6B);
    h ^= cycle.wrapping_mul(0xC2B2_AE35);
    h ^= h >> 16;
    h = h.wrapping_mul(0x85EB_CA6B);
    h ^= h >> 13;
    h = h.wrapping_mul(0xC2B2_AE35);
    h ^ (h >> 16)
}

/// One particle layer: parameters, per-slot phases and where its map lives in `DYN`.
pub(crate) struct ParticlesDyn {
    pub off: usize,
    w: u32,
    h: u32,
    prm: ParticleParams,
    emitter: Emitter,
    /// Palette index per ramp step.
    ramp: Vec<u32>,
    /// Birth phase of every slot, in `[0, cycle)`.
    phase: Vec<f64>,
    /// Seconds between two births of one slot, and (looping) births per period.
    cycle: f64,
    period_cycles: u32,
    seed: u32,
    gust_omega: f64,
}

impl ParticlesDyn {
    /// `period_s` is the loop length when the clip loops. Every slot then repeats each `period_s`:
    /// the cycle becomes `period_s / m` with `m` the whole number of births per period closest to
    /// the preset rate, kept at or above the longest lifetime so a slot never overlaps itself.
    pub fn new(
        l: &Particles,
        ramp: Vec<u32>,
        seed: u32,
        size: (u32, u32),
        off: usize,
        period_s: Option<f64>,
    ) -> Self {
        let prm = l.params();
        let slots = prm.slots();
        let natural = f64::from(slots) / prm.rate;
        let (cycle, period_cycles) = match period_s {
            Some(t) => {
                let max_m = (t / prm.life[1]).floor().max(1.0);
                let m = (t / natural).round().clamp(1.0, max_m);
                (t / m, m as u32)
            }
            None => (natural, 0),
        };
        let phase = (0..slots)
            .map(|i| Mulberry32::new(mix(seed, i, u32::MAX)).next() * cycle)
            .collect();
        let gust_hz = match period_s {
            Some(t) => snap_hz(prm.wind.gust_hz, t),
            None => prm.wind.gust_hz,
        };
        Self {
            off,
            w: size.0,
            h: size.1,
            emitter: l.emitter.clone(),
            ramp,
            phase,
            cycle,
            period_cycles,
            seed,
            gust_omega: std::f64::consts::TAU * gust_hz,
            prm,
        }
    }

    /// Words of the map.
    pub fn words(&self) -> usize {
        (self.w * self.h) as usize
    }

    /// Slots (particles alive at once at most).
    #[cfg(test)]
    pub fn slots(&self) -> usize {
        self.phase.len()
    }

    /// Rasterise the particles alive at time `t` into `map` (palette indices).
    pub fn fill(&self, t: f64, map: &mut [u32]) {
        map.fill(NO_PARTICLE);
        let prm = &self.prm;
        let (w, h) = (i64::from(self.w), i64::from(self.h));
        let mut put = |x: i64, y: i64, v: u32| {
            if x >= 0 && y >= 0 && x < w && y < h {
                map[(y * w + x) as usize] = v;
            }
        };
        for (i, &phase) in self.phase.iter().enumerate() {
            let rel = t - phase;
            let kf = (rel / self.cycle).floor();
            let age = rel - kf * self.cycle;
            let k = kf as i64;
            let birth = phase + kf * self.cycle;
            let kk = if self.period_cycles > 0 {
                k.rem_euclid(i64::from(self.period_cycles))
            } else {
                k
            };
            let mut r = Mulberry32::new(mix(self.seed, i as u32, kk as u32));
            let life = prm.life[0] + (prm.life[1] - prm.life[0]) * r.next();
            let (rx, ry) = (r.next(), r.next());
            let (sx, sy) = match &self.emitter {
                Emitter::Point(e) => (e.x, e.y),
                Emitter::Line(e) => (e.x0 + (e.x1 - e.x0) * rx, e.y0 + (e.y1 - e.y0) * rx),
                Emitter::Rect(e) => (e.x0 + (e.x1 - e.x0) * rx, e.y0 + (e.y1 - e.y0) * ry),
            };
            let vx = prm.vx[0] + (prm.vx[1] - prm.vx[0]) * r.next();
            let vy = prm.vy[0] + (prm.vy[1] - prm.vy[0]) * r.next();
            if age >= life {
                continue;
            }
            let (x, y, vxn, vyn) = self.state(sx, sy, vx, vy, birth, age);
            if prm.ground_y.is_some_and(|g| y >= g) {
                continue;
            }
            let q = age / life;
            let v = self.ramp[((q * self.ramp.len() as f64) as usize).min(self.ramp.len() - 1)];
            let head = (x.floor() as i64, y.floor() as i64);
            let speed = vxn.hypot(vyn);
            if prm.trail > 0 && speed > 1e-6 {
                let (dx, dy) = (vxn / speed, vyn / speed);
                for j in (1..=prm.trail).rev() {
                    let j = f64::from(j);
                    put((x - dx * j).floor() as i64, (y - dy * j).floor() as i64, v);
                }
            }
            for oy in 0..i64::from(prm.size) {
                for ox in 0..i64::from(prm.size) {
                    put(head.0 + ox, head.1 + oy, v);
                }
            }
        }
    }

    /// Position and velocity `age` seconds after a particle born at absolute time `birth` left
    /// `(sx, sy)` with velocity `(vx, vy)`: ballistic under gravity and linear drag (exact), plus the
    /// double integral of the wind acceleration, which drag does not damp.
    fn state(
        &self,
        sx: f64,
        sy: f64,
        vx: f64,
        vy: f64,
        birth: f64,
        age: f64,
    ) -> (f64, f64, f64, f64) {
        let prm = &self.prm;
        let (kd, g) = (prm.drag, prm.gravity);
        let (mut x, y, mut vxn, vyn);
        if kd > 1e-9 {
            let e = (-kd * age).exp();
            let f = (1.0 - e) / kd;
            let vt = g / kd;
            x = sx + vx * f;
            y = sy + (vy - vt) * f + vt * age;
            vxn = vx * e;
            vyn = (vy - vt) * e + vt;
        } else {
            x = sx + vx * age;
            y = sy + vy * age + 0.5 * g * age * age;
            vxn = vx;
            vyn = vy + g * age;
        }
        let wd = &prm.wind;
        if wd.accel_px_s2 != 0.0 {
            let (a, gust, om, ph) = (wd.accel_px_s2, wd.gust, self.gust_omega, wd.phase);
            if gust != 0.0 && om > 1e-9 {
                let c0 = (om * birth + ph).cos();
                let s0 = (om * birth + ph).sin();
                let c1 = (om * (birth + age) + ph).cos();
                let s1 = (om * (birth + age) + ph).sin();
                vxn += a * (age + gust / om * (c0 - c1));
                x += a * (0.5 * age * age + gust / om * (age * c0 - (s1 - s0) / om));
            } else {
                let a = a * (1.0 + gust * ph.sin());
                vxn += a * age;
                x += 0.5 * a * age * age;
            }
        }
        (x, y, vxn, vyn)
    }
}

/// The finer smoke grid of a fire: `[w, h]`, or `None` when its smoke density is the fluid's.
pub(crate) fn smoke_grid(l: &Fire) -> Option<[u32; 2]> {
    let d = l.smoke.as_ref().map_or(1, |s| s.detail);
    (d > 1).then(|| [l.grid[0] * d, l.grid[1] * d])
}

/// `SIM` words of a fire's detailed smoke (two arrays), 0 without it.
pub(crate) fn smoke_words(l: &Fire) -> usize {
    smoke_grid(l).map_or(0, |[w, h]| 2 * (w * h) as usize)
}

/// The parameter block of a fire (module docs) and its heat region, for the fire laid out at
/// `SIM` index `base`; `heat_idx` is the `SIM` word receiving its heat, `smoke_base` the `SIM` index
/// of its detailed smoke and `warm` the linear rgb of the smoke's warm tint.
pub(crate) fn fire_block(
    l: &Fire,
    base: usize,
    heat_idx: usize,
    smoke_base: usize,
    warm: [f32; 3],
    fps: u32,
    seed: u32,
) -> Vec<u32> {
    let [gw, gh] = l.grid;
    let dt = 1.0 / (f64::from(fps) * f64::from(FIRE_STEPS_PER_FRAME));
    let cell_w = (l.x1 - l.x0) / f64::from(gw);
    let mut b = vec![gw, gh, base as u32];
    let rows = ((f64::from(gh) * HEAT_ROWS).round() as u32).max(1);
    for v in [
        dt,
        l.buoyancy,
        l.vorticity,
        l.cooling_per_s,
        SMOKE_DISSIPATION,
        l.viscosity * dt,
        (l.source.x - l.x0) / cell_w,
        l.source.half_width_px / cell_w,
        l.source.strength,
        l.source.jitter,
        l.smoke.as_ref().map_or(SMOKE_AMOUNT, |s| s.amount),
    ] {
        push_f(&mut b, v);
    }
    b.extend([
        heat_idx as u32,
        rows,
        seed,
        u32::from(l.smoke.is_some()),
        FUEL_ROWS,
    ]);
    push_f(&mut b, HEAT_REF);
    push_f(&mut b, l.drag_per_s);
    push_f(&mut b, l.flame_min);
    push_f(&mut b, l.lick);
    push_f(&mut b, l.smoke.as_ref().map_or(0.0, |s| s.start_px));
    let cell_h = (l.y1 - l.y0) / f64::from(gh);
    let [hw, hh] = smoke_grid(l).unwrap_or([0, 0]);
    b.extend([
        l.smoke.as_ref().map_or(1, |s| s.detail),
        hw,
        hh,
        smoke_base as u32,
    ]);
    push_f(&mut b, cell_w);
    push_f(&mut b, cell_h);
    if let Some(s) = &l.smoke {
        for v in [
            s.turbulence_px_s,
            s.turbulence_scale_px,
            s.wind_px_s,
            s.dissipation_per_s,
            s.top_dissipation_per_s,
            s.ragged,
            s.self_shadow,
            if s.warm_color.is_some() {
                s.warm_strength
            } else {
                0.0
            },
            s.warm_px,
            f64::from(warm[0]),
            f64::from(warm[1]),
            f64::from(warm[2]),
        ] {
            push_f(&mut b, v);
        }
        b.push(u32::from(s.dither));
    } else {
        b.extend([0; 13]);
    }
    b
}

/// Everything of one cloth for the GPU: its block and its initial `SIM` words (the flat rest pose
/// as both the current and the previous positions, scratch zero).
pub(crate) struct ClothInit {
    pub block: Vec<u32>,
    pub state: Vec<f32>,
}

pub(crate) fn cloth_block(
    l: &zf_scene::Cloth,
    base: usize,
    substep_dt: f64,
    loop_s: Option<f64>,
) -> ClothInit {
    let wind = l.wind.clone().unwrap_or_default();
    let gust_hz = loop_s.map_or(wind.gust_hz, |t| snap_hz(wind.gust_hz, t));
    let flutter = if gust_hz > 0.0 {
        3.0 * gust_hz
    } else {
        loop_s.map_or(0.8, |t| snap_hz(0.8, t))
    };
    let mut block = vec![l.cols, l.rows, base as u32];
    for v in [
        substep_dt,
        l.spacing_px,
        l.gravity_px_s2,
        (1.0 - l.damping_per_s * substep_dt).max(0.0),
        l.stiffness,
    ] {
        push_f(&mut block, v);
    }
    block.push(match l.pin {
        ClothPin::TopRow => 0,
        ClothPin::LeftColumn => 1,
        ClothPin::TopCorners => 2,
        ClothPin::TopLeft => 3,
        ClothPin::TopRight => 4,
    });
    for v in [
        wind.accel_px_s2,
        wind.gust,
        gust_hz,
        wind.phase,
        l.x,
        l.y,
        flutter,
    ] {
        push_f(&mut block, v);
    }
    let n = (l.cols * l.rows) as usize;
    let mut state = vec![0.0f32; n * 3 * CLOTH_ARRAYS];
    for j in 0..l.rows {
        for i in 0..l.cols {
            let k = (j * l.cols + i) as usize * 3;
            let (x, y) = (
                l.x + f64::from(i) * l.spacing_px,
                l.y + f64::from(j) * l.spacing_px,
            );
            // A tiny fixed z offset breaks the flat pose's symmetry, so gravity can fold the cloth
            // out of its plane (a flat sheet is a stable equilibrium of the planar constraints).
            let z = (f64::from((i * 7 + j * 13) % 11) / 11.0 - 0.5) * 0.4;
            for arr in 0..2 {
                state[arr * n * 3 + k] = x as f32;
                state[arr * n * 3 + k + 1] = y as f32;
                state[arr * n * 3 + k + 2] = z as f32;
            }
        }
    }
    ClothInit { block, state }
}

#[cfg(test)]
mod tests {
    use super::*;
    use zf_scene::{Color, ParticleKind, PointEmitter, Wind};

    fn layer(kind: ParticleKind) -> Particles {
        Particles {
            id: "p".into(),
            kind,
            emitter: Emitter::Point(PointEmitter { x: 50.0, y: 100.0 }),
            ramp: vec![Color::Index(0)],
            rate_per_s: None,
            life_s: None,
            vx_px_s: None,
            vy_px_s: None,
            gravity_px_s2: None,
            drag_per_s: None,
            wind: None,
            size_px: None,
            emissive: None,
            trail_px: None,
            ground_y: None,
            depth: 0.0,
            start_s: None,
            end_s: None,
            fade_s: 0.0,
            opacity: None,
        }
    }

    #[test]
    fn a_loop_repeats_exactly_every_period() {
        let mut l = layer(ParticleKind::Embers);
        l.wind = Some(Wind {
            accel_px_s2: 20.0,
            gust: 0.5,
            gust_hz: 0.3,
            phase: 0.2,
        });
        let p = ParticlesDyn::new(&l, vec![1], 7, (200, 200), 0, Some(10.0));
        let (mut a, mut b) = (vec![0; p.words()], vec![0; p.words()]);
        for t in [0.0, 1.37, 9.99] {
            p.fill(t, &mut a);
            p.fill(t + 10.0, &mut b);
            assert!(a == b, "t = {t}");
            assert!(a.iter().any(|&v| v != NO_PARTICLE));
        }
        assert!(p.slots() >= 100);
    }
}
