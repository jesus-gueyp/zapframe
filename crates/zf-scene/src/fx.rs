//! Effect layers shared by the validator and the renderer: the particle presets and the limits of
//! the fire and cloth simulations.

use crate::model::{Glass, ParticleKind, Particles, Wind};
use crate::timing::snap_period;

/// Most particle slots one emitter may have (`rate * life_max`, rounded up).
pub const MAX_PARTICLES: u32 = 2048;
/// Smallest and largest fire grid side, in cells.
pub const FIRE_GRID: (u32, u32) = (8, 128);
/// Largest cloth side, in points.
pub const CLOTH_MAX_SIDE: u32 = 16;
/// Fire simulation steps per rendered frame; the step is `1 / (fps * FIRE_STEPS_PER_FRAME)` s.
pub const FIRE_STEPS_PER_FRAME: u32 = 2;

/// Most discs a `bokeh` layer may have.
pub const MAX_BOKEH: u32 = 256;
/// Most cells the bead grid of a `glass` layer may have (one bead at most per cell).
pub const MAX_GLASS_CELLS: u32 = 8192;
/// Most sliding drops a `glass` layer may have per cycle.
pub const MAX_GLASS_DROPS: u32 = 32;
/// Seconds over which a bead shrinks away at the end of its life, before it is reborn.
pub const GLASS_FADE_S: f64 = 1.5;
/// Most a sliding drop's head stretches along its motion (height over width) at full speed; it is
/// round while it hangs or rests.
pub const GLASS_DROP_ASPECT: f64 = 1.6;
/// Most a drop's radius grows over its starting radius by absorbing beads, as a fraction of it.
pub const GLASS_DROP_GROWTH: f64 = 0.5;

/// Seconds after which a glass layer's beads and drops repeat: `cycle_s` (default `duration_s`),
/// snapped to a whole number of cycles per `duration_s` when the clip loops.
pub fn glass_cycle(g: &Glass, duration_s: f64, looped: bool) -> f64 {
    let c = g.cycle_s.unwrap_or(duration_s);
    if looped {
        snap_period(c, duration_s)
    } else {
        c
    }
}

/// A particle emitter with every preset filled in.
#[derive(Debug, Clone, PartialEq)]
pub struct ParticleParams {
    pub rate: f64,
    pub life: [f64; 2],
    pub vx: [f64; 2],
    pub vy: [f64; 2],
    pub gravity: f64,
    pub drag: f64,
    pub wind: Wind,
    pub size: u32,
    pub emissive: bool,
    pub trail: u32,
    pub ground_y: Option<f64>,
}

impl ParticleParams {
    /// Number of particle slots: enough that `rate` particles per second are alive at once.
    pub fn slots(&self) -> u32 {
        let n = (self.rate * self.life[1]).ceil();
        if n.is_finite() && n >= 1.0 {
            n.min(f64::from(u32::MAX)) as u32
        } else {
            1
        }
    }
}

impl Particles {
    /// The preset of `kind` with every set field of the layer on top.
    pub fn params(&self) -> ParticleParams {
        let (rate, life, vx, vy, gravity, drag, size, emissive, trail) = match self.kind {
            ParticleKind::Embers => (
                40.0,
                [1.5, 3.0],
                [-6.0, 6.0],
                [-34.0, -14.0],
                -4.0,
                0.4,
                1,
                true,
                0,
            ),
            ParticleKind::Sparks => (
                25.0,
                [0.4, 1.0],
                [-40.0, 40.0],
                [-90.0, -30.0],
                160.0,
                0.3,
                1,
                true,
                0,
            ),
            ParticleKind::Rain => (
                220.0,
                [0.5, 0.8],
                [-24.0, -16.0],
                [260.0, 320.0],
                0.0,
                0.0,
                1,
                false,
                5,
            ),
            ParticleKind::Snow => (
                60.0,
                [4.0, 7.0],
                [-6.0, 6.0],
                [14.0, 30.0],
                0.0,
                0.3,
                2,
                false,
                0,
            ),
        };
        ParticleParams {
            rate: self.rate_per_s.unwrap_or(rate),
            life: self.life_s.unwrap_or(life),
            vx: self.vx_px_s.unwrap_or(vx),
            vy: self.vy_px_s.unwrap_or(vy),
            gravity: self.gravity_px_s2.unwrap_or(gravity),
            drag: self.drag_per_s.unwrap_or(drag),
            wind: self.wind.clone().unwrap_or_default(),
            size: self.size_px.unwrap_or(size),
            emissive: self.emissive.unwrap_or(emissive),
            trail: self.trail_px.unwrap_or(trail),
            ground_y: self.ground_y,
        }
    }
}
