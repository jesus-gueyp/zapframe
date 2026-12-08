//! CPU side of the renderer: turns a validated [`Scene`] into the word buffer the shader reads, and
//! computes the per-frame values (breath shifts, star levels) that are cheaper and more exact in f64.
//!
//! Word layout of the static buffer `D` (see `render.wgsl`):
//! - header (11 words): internal w, h, scale, palette len, layer count, layers offset, palette offset,
//!   lights block offset (0 when the scene has neither lights nor atmosphere), wave simulation
//!   block offset (0 without a lit water layer), global sim block offset (0 without a fire or
//!   cloth; see `fx.rs`), DYN slot of the scene fade (0 without a `fade`: its level, then its
//!   palette index)
//! - palette: 4 words per colour: linear r, g, b (f32 bits) and the packed sRGB RGBA8 output word
//! - layers: 24 words each, word 0 is the kind (0 sky, 1 stars, 2 disc, 3 silhouette, 4 water,
//!   5 rect, 6 sprite, 7 particles, 8 fire, 9 cloth, 10 bokeh, 11 glass); words 20..22 are common (atmospheric depth, lit flag, occluder flag) and
//!   the rest are kind specific; word 23 holds flags in its low byte and, from bit 8, the DYN slot
//!   of the layer's mask (0 when the layer is always drawn: no time window and no opacity; else
//!   two words `lo`, `hi`: the pixels whose Bayer-8 threshold lies in `lo..hi` show the layer); a
//!   water layer has the simulation block offset (0 when it is not
//!   simulated), the DYN slot of its falling drops (x, y per drop), the drop count and the drop colour,
//!   then words 15..19: Fresnel far and near, the offset of its reflection columns block (0 when
//!   none) and of its splash record (0 when none)
//! - reflection columns block: column count, then 4 words per column: source kind (0 disc layer,
//!   1 point light), index of the source layer or light, half width, sideways distortion
//! - splash record: DYN slot of the particles (x, y per particle), particle count, linear rgb
//! - lights block: 8 header words (light count, atmosphere strength and linear rgb, any shadow
//!   caster, 2 spare) then 12 words per light: kind (0 ambient, 1 directional, 2 point), 3 words
//!   (point: x, y and its height in front of the canvas; directional: unit direction), linear rgb (ambient and directional pre-multiplied
//!   by their strength), radius, shadow factor, casts shadows, DYN slot of the intensity (point
//!   lights; for an ambient or directional light with a time window the slot of its level, else 0), `SIM`
//!   index plus 1 of the heat of the fire that drives the light (0 when none)
//! - simulation block: grid scale, grid w, h, lake height, wave speed, dt, damping, border band
//!   (cells), squash far and near, border damping, lake y0, normal strength, drop count, then
//!   4 words per drop (x, y, radius, strength)
//! - DYN (per frame): word 0 time, word 1 the crossfade slot (`u32::MAX` when none), word 2 its
//!   weight, then the slots the layers and lights point at; a particle layer owns one word per
//!   internal pixel (its rasterised map)
//! - bokeh layer words: 1 disc count, 2 body offset (4 words per disc: radius, linear rgb), 3 DYN
//!   slot (x, y, level per disc), 4 softness; glass layer words: 1..5 pane x0, y0, x1, y1, 5 DYN
//!   slot of its pixel map (see `glass.rs`), 6 tint amount, 7 darken, 8 rim brightness, 9..12 tint
//!   linear rgb, 12 highlight on, 13..16 highlight linear rgb, 16 lens gain, 17 body offset of its
//!   mist and streak record (0 when none: mist linear rgb, mist amount, mist density, streak)
//! - body: stop lists, star lists, silhouette heights and the sprite atlas the layers point into

use crate::fx::{
    CLOCK_WORDS, CLOTH_ARRAYS, FIRE_ARRAYS, ParticlesDyn, WARMUP_S, cloth_block, fire_block,
    smoke_grid, smoke_words,
};
use crate::glass::{BokehDyn, GlassDyn, GlassShape, LightDir};
use std::collections::{HashMap, VecDeque};
use std::f64::consts::TAU;
use zf_scene::{
    Anchor, Canvas, Color, FIRE_STEPS_PER_FRAME, Layer, Light, Normals, Opacity, Scene, SceneFade,
    Water, Window, glass_cycle, sim_substeps, snap_hz, snap_period, snapped_motions,
};

const HEADER_WORDS: usize = 11;
const LAYER_WORDS: usize = 24;
/// Layer word of the atmospheric depth, then the lit flag and the occluder flag.
const W_DEPTH: usize = 20;
const LIGHT_HEADER_WORDS: usize = 8;
const LIGHT_WORDS: usize = 12;
/// A bevelled sprite tilts its normals over this many pixels from the alpha edge.
const BEVEL_WIDTH: u32 = 3;
/// A dome sprite's normals tilt by this much (0 flat, 1 edge-on) at the rim of its ellipsoid.
const DOME_TILT: f64 = 0.9;
/// Cells of the damped band along the edge of the wave grid, and its peak damping.
const SIM_EDGE_CELLS: f64 = 8.0;
const SIM_EDGE_K: f64 = 0.04;
/// Per-frame words before the first layer slot: time, crossfade slot, crossfade weight.
const DYN_FIXED: usize = 3;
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
    rigs: Vec<RigDyn>,
    lights: Vec<LightDyn>,
    particles: Vec<ParticlesDyn>,
    bokehs: Vec<BokehDyn>,
    glasses: Vec<GlassDyn>,
    falling: Vec<FallingDyn>,
    splashes: Vec<SplashDyn>,
    /// Layers with a time window or an opacity: their mask slot, window and opacity.
    masks: Vec<(usize, Window, Option<Opacity>)>,
    /// Ambient and directional lights with a time window: their level slot and window.
    light_levels: Vec<(usize, Window)>,
    /// The scene fade's slot (level, then its palette index), its index and the fade.
    fade: Option<(usize, u32, SceneFade)>,
    canvas: Canvas,
    /// Whether any light casts shadows, so the occluder pass has to run.
    pub has_shadows: bool,
    /// `canvas.loop`: signals are periodic over `period_s` and the last frames crossfade.
    pub looped: bool,
    period_s: f64,
    /// Frames of the loop crossfade (0 when not looping).
    pub blend_frames: u32,
    /// Frames the simulations run before frame 0: one period in a loop, `WARMUP_S` for a clip with
    /// a fire or cloth that does not loop, else none.
    pub warmup_frames: u32,
    /// The stateful simulations (the first water layer's waves when the scene has lights to show
    /// them, fires and cloths), when the scene has any.
    pub sim: Option<SimPlan>,
    /// Whether any fire diffuses its velocity (viscosity above 0).
    pub diffuse: bool,
}

/// Where and when the drops of one water layer fall, for the 1x2 px specks drawn before impact.
struct FallingDyn {
    off: usize,
    /// `(x, y, t_impact, fall_time_s, fall_from_y)` per drop.
    drops: Vec<(f64, f64, f64, f64, f64)>,
}

/// Ballistic splash of one water layer: every drop impact throws `particles` 1 px specks over the
/// upper half circle (SEMANTICS v2), each with a fixed launch velocity.
struct SplashDyn {
    off: usize,
    gravity: f64,
    life: f64,
    /// `(x, y, t_impact)` per drop.
    drops: Vec<(f64, f64, f64)>,
    /// Launch velocity `(vx, vy)` in px/s of every particle, per drop; `vy` points up (negative).
    launch: Vec<Vec<(f64, f64)>>,
}

/// Schedule of the stateful simulations. Simulation step `s` advances them from `s` to `s + 1`
/// sub-steps after frame 0; frame `f` is shown after `f * substeps` steps. Water steps every
/// sub-step, cloth too, fire `FIRE_STEPS_PER_FRAME` times per frame.
pub(crate) struct SimPlan {
    /// Lattice of the lake (0 x 0 when the scene has no simulated water).
    pub gw: u32,
    pub gh: u32,
    /// Sub-steps per frame; even, so frame boundaries always sit on the same ping-pong half.
    pub substeps: u32,
    /// Sub-steps between two fire steps.
    pub fire_every: u32,
    /// Steps in one loop period, 0 when the scene does not loop.
    period_steps: i64,
    /// `(step, drop index)` sorted by step: the drop hits just before that step runs.
    impacts: Vec<(i64, u32)>,
    /// Fires and cloths, and the largest grid of each (the dispatch size covering all of them).
    pub fires: u32,
    pub fire_grid: (u32, u32),
    /// Largest detailed-smoke grid of the fires (0 x 0 when none has one).
    pub smoke_grid: (u32, u32),
    pub cloths: u32,
    pub cloth_grid: (u32, u32),
    /// Words of the shared `SIM` buffer.
    pub words: usize,
    /// `(SIM word index, words)` written after every reset: the cloths' rest poses.
    pub inits: Vec<(usize, Vec<f32>)>,
}

impl SimPlan {
    /// Drops hitting the water before step `step` runs. In a loop the same events fire one period
    /// earlier, for the prewarm (negative steps).
    pub fn impacts_at(&self, step: i64) -> impl Iterator<Item = u32> + '_ {
        let s = if self.period_steps > 0 && step < 0 {
            step + self.period_steps
        } else {
            step
        };
        self.impacts
            .iter()
            .filter(move |(k, _)| *k == s)
            .map(|(_, i)| *i)
    }

    /// Number of drops (one impulse pipeline each).
    pub fn drops(&self) -> usize {
        self.impacts.len()
    }

    /// Bytes of the shared simulation buffer.
    pub fn bytes(&self) -> u64 {
        self.words as u64 * 4
    }

    /// Whether the fire or cloth kernels (and the step clock) run.
    pub fn has_fx(&self) -> bool {
        self.fires + self.cloths > 0
    }
}

/// Flicker of one point light: `I(t) = intensity * (1 + sum amp * sin(2 pi hz t + phase))`.
struct LightDyn {
    off: usize,
    intensity: f64,
    /// Time window, when the light has one: the intensity is multiplied by its level.
    window: Option<Window>,
    /// `(amp, hz, phase)` terms.
    flicker: Vec<(f64, f64, f64)>,
}

struct StarsDyn {
    off: usize,
    min_level: f64,
    /// `(frequency Hz, phase)` per star.
    stars: Vec<(f64, f64)>,
}

/// A sprite instance with a moving rig: its posed raster (and normals) are rebuilt every frame.
struct RigDyn {
    rig: zf_sprite::Rig,
    /// DYN offset of the cells, then (when `normals` is set) the packed normals.
    off: usize,
    normals: Option<Normals>,
    /// Breath on the posed raster: first and last row of the block (composite rows), amplitude,
    /// period.
    breath: Option<(u32, u32, f64, f64)>,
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

pub(crate) fn push_f(v: &mut Vec<u32>, x: f64) {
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
        let has_lights = !scene.lights.is_empty();

        let layers_off = HEADER_WORDS + rgb.len() * 4;
        let body_base = layers_off + scene.layers.len() * LAYER_WORDS;
        let mut body: Vec<u32> = Vec::new();
        let mut layer_words: Vec<u32> = Vec::new();
        let mut stars_dyn = Vec::new();
        let mut sprites_dyn = Vec::new();
        let mut rigs: Vec<RigDyn> = Vec::new();
        let mut breath_rows: Option<(u32, u32, f64, f64)> = None;
        let mut lights_dyn = Vec::new();
        let looped = cv.looped;
        let period = cv.duration_s;
        // Word 0 of the per-frame buffer is the time, then the crossfade slot and weight.
        let mut dyn_len = DYN_FIXED;
        let mut falling = Vec::new();
        let mut splashes = Vec::new();
        let mut particles = Vec::new();
        let mut bokehs = Vec::new();
        let mut glasses = Vec::new();
        let mut sim: Option<SimPlan> = None;
        let mut sim_off = 0usize;
        let mut masks = Vec::new();
        let frames = (cv.duration_s * f64::from(cv.fps)).round() as u32;
        let mut rng = Mulberry32::new(scene.seed);

        // The shared SIM buffer: the lake first (so its offset is 0), then the step clock, then
        // every fire and cloth in layer order.
        let water_first = if has_lights {
            scene
                .layers
                .iter()
                .position(|l| matches!(l, Layer::Water(_)))
        } else {
            None
        };
        let has_fx = scene
            .layers
            .iter()
            .any(|l| matches!(l, Layer::Fire(_) | Layer::Cloth(_)));
        let mut water_block: Option<Vec<u32>> = None;
        if let Some(Layer::Water(w)) = water_first.map(|i| &scene.layers[i]) {
            let (plan, block) = sim_plan(scene, w, frames);
            sim = Some(plan);
            water_block = Some(block);
        } else if has_fx {
            sim = Some(sim_base(scene, frames));
        }
        let mut sim_words = sim.as_ref().map_or(0, |s| 2 * (s.gw * s.gh) as usize);
        let clock_idx = sim_words;
        if has_fx {
            sim_words += CLOCK_WORDS;
        }
        let steps_per_s = sim
            .as_ref()
            .map_or(1.0, |s| f64::from(cv.fps) * f64::from(s.substeps));
        let mut fire_blocks: Vec<u32> = Vec::new();
        let mut cloth_blocks: Vec<u32> = Vec::new();
        let mut fire_heat: HashMap<&str, usize> = HashMap::new();

        for (li, layer) in scene.layers.iter().enumerate() {
            let mut l: Vec<u32> = Vec::with_capacity(LAYER_WORDS);
            // Whether lights shade this layer and whether it blocks them.
            let mut lit = false;
            let mut occludes = false;
            // Whether the lit result is dithered, and the line about which the water mirrors it.
            let mut lit_dither = false;
            let mut reflect: Option<f64> = None;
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
                        let f = if looped { snap_hz(f, period) } else { f };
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
                    // Only the first water layer is simulated, and only when lights show it.
                    let layer_sim_off = match (Some(li) == water_first, water_block.take()) {
                        (true, Some(block)) => {
                            sim_off = body_base + body.len();
                            body.extend(block);
                            sim_off
                        }
                        _ => 0,
                    };
                    l.push(layer_sim_off as u32);
                    let falling_off = dyn_len;
                    l.push(dyn_len as u32);
                    l.push(w.drops.len() as u32);
                    dyn_len += 2 * w.drops.len();
                    push_rgb(&mut l, color(&w.drop_color));
                    push_f(&mut l, w.reflection.fresnel_far);
                    push_f(&mut l, w.reflection.fresnel_near);
                    // Reflection columns: the source is a disc layer or a point light.
                    let mut cols: Vec<u32> = Vec::new();
                    for c in &w.reflection.columns {
                        let layer = scene
                            .layers
                            .iter()
                            .position(|x| matches!(x, Layer::Disc(_)) && x.id() == c.source);
                        let light = scene
                            .lights
                            .iter()
                            .position(|x| matches!(x, Light::Point(_)) && x.id() == c.source);
                        let (kind, index) = match (layer, light) {
                            (Some(i), _) => (0, i),
                            (None, Some(i)) => (1, i),
                            (None, None) => continue,
                        };
                        cols.extend([kind, index as u32]);
                        push_f(&mut cols, c.halfwidth_px);
                        push_f(&mut cols, c.distort_px);
                    }
                    if cols.is_empty() {
                        l.push(0);
                    } else {
                        l.push((body_base + body.len()) as u32);
                        body.push(cols.len() as u32 / 4);
                        body.extend(cols);
                    }
                    match &w.splash {
                        Some(sp) if !w.drops.is_empty() && sp.particles > 0 => {
                            l.push((body_base + body.len()) as u32);
                            body.push(dyn_len as u32);
                            body.push(sp.particles * w.drops.len() as u32);
                            push_rgb(&mut body, color(&sp.color));
                            let launch = (0..w.drops.len())
                                .map(|di| {
                                    let mut r =
                                        Mulberry32::new(scene.seed.wrapping_add(di as u32 + 1));
                                    (0..sp.particles)
                                        .map(|i| {
                                            let ang = std::f64::consts::PI * f64::from(i + 1)
                                                / f64::from(sp.particles + 1);
                                            let speed = sp.speed_px_s[0]
                                                + (sp.speed_px_s[1] - sp.speed_px_s[0]) * r.next();
                                            (ang.cos() * speed, -ang.sin() * speed)
                                        })
                                        .collect()
                                })
                                .collect();
                            splashes.push(SplashDyn {
                                off: dyn_len,
                                gravity: sp.gravity_px_s2,
                                life: sp.life_s,
                                drops: w.drops.iter().map(|d| (d.x, d.y, d.t_impact)).collect(),
                                launch,
                            });
                            dyn_len += 2 * (sp.particles as usize) * w.drops.len();
                        }
                        _ => l.push(0),
                    }
                    falling.push(FallingDyn {
                        off: falling_off,
                        drops: w
                            .drops
                            .iter()
                            .map(|d| (d.x, d.y, d.t_impact, d.fall_time_s, d.fall_from_y))
                            .collect(),
                    });
                    lit = has_lights;
                    lit_dither = w.lit_dither;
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
                    lit = r.lit;
                    occludes = r.occludes_light;
                    lit_dither = r.lit_dither;
                    reflect = r.reflect_base_y;
                }
                Layer::SpriteInstance(s) => {
                    let Some(sprite) = scene.sprites.iter().find(|p| p.id == s.sprite) else {
                        l.push(NO_CELL);
                        layer_words.extend(pad(l));
                        continue;
                    };
                    // Materials, mirror and outline resolve in zf-sprite; a sprite that fails to
                    // expand cannot reach here (the scene is validated) and draws nothing.
                    let expanded = zf_sprite::expand(sprite, &scene.palette).ok();
                    let (cw, ch, pad) = expanded
                        .as_ref()
                        .map_or((0, 0, 0), |e| (e.width, e.height, e.pad));
                    // A moving rig: the posed sprite is rasterised on the CPU every frame into DYN.
                    let rig = expanded.as_ref().and_then(|e| {
                        if (sprite.bones.is_empty() && s.variant_tracks.is_empty())
                            || (s.motions.is_empty()
                                && s.keyframes.is_empty()
                                && s.variant_tracks.is_empty())
                        {
                            return None;
                        }
                        let motions = snapped_motions(&s.motions, looped, period);
                        let clip = zf_sprite::Clip {
                            duration_s: period,
                            fps: f64::from(cv.fps),
                            looped,
                        };
                        let headroom = s
                            .breath
                            .as_ref()
                            .map_or(0, |b| b.amplitude_px.max(0.0).ceil() as usize);
                        zf_sprite::Rig::new(
                            e,
                            sprite,
                            &motions,
                            &s.keyframes,
                            &s.variant_tracks,
                            clip,
                            headroom,
                        )
                        .ok()
                        .filter(zf_sprite::Rig::is_moving)
                    });
                    let canvas = rig.as_ref().map(zf_sprite::Rig::canvas);
                    let (sw, sh) = canvas.map_or((cw, ch), |c| (c.width, c.height));
                    let cells: Vec<u32> = if rig.is_some() {
                        Vec::new()
                    } else {
                        expanded.as_ref().map_or_else(Vec::new, |e| {
                            e.cells.iter().map(|c| c.unwrap_or(NO_CELL)).collect()
                        })
                    };
                    let atlas = if rig.is_some() {
                        dyn_len
                    } else {
                        let at = body_base + body.len();
                        body.extend(&cells);
                        at
                    };
                    // Bevelled normals are packed right after the atlas; 0 means flat. A rig
                    // computes them every frame, after its cells in DYN.
                    let normals_off = match s.normals {
                        _ if rig.is_some() => {
                            if matches!(s.normals, Normals::Flat) || !has_lights {
                                0
                            } else {
                                dyn_len + sw * sh
                            }
                        }
                        Normals::Bevel if has_lights => {
                            let off = body_base + body.len();
                            body.extend(bevel_normals(&cells, sw, sh));
                            off
                        }
                        Normals::Dome if has_lights => {
                            let off = body_base + body.len();
                            body.extend(dome_normals(&cells, sw, sh));
                            off
                        }
                        _ => 0,
                    };
                    let (ox, oy) = match s.anchor {
                        Anchor::TopLeft => (0.0, 0.0),
                        Anchor::BottomLeft => (0.0, -(ch as f64)),
                        Anchor::Center => (-(cw as f64) / 2.0, -(ch as f64) / 2.0),
                    };
                    // The rig's canvas is the composite plus margins; the composite stays put.
                    let (cl, ct) = canvas.map_or((0, 0), |c| (c.left as i32, c.top as i32));
                    let left = (s.x + ox).round() as i32 - cl;
                    let top = (s.y + oy).round() as i32 - ct;
                    l.push(6);
                    l.push(left as u32);
                    l.push(top as u32);
                    l.push(sw as u32);
                    l.push(sh as u32);
                    l.push(atlas as u32);
                    match (&s.breath, &rig) {
                        (Some(b), _) => {
                            // `rows` count the authored grid; the outline shifts them by `pad`. A
                            // range that touches the authored top or bottom row takes the outline
                            // row beyond it, so the outline moves with its edge.
                            let authored_h = ch.saturating_sub(2 * pad) as u32;
                            let first = if b.rows[0] == 0 {
                                0
                            } else {
                                b.rows[0] + pad as u32
                            };
                            let last = if b.rows[1] + 1 >= authored_h {
                                (ch as u32).saturating_sub(1)
                            } else {
                                b.rows[1] + pad as u32
                            };
                            let last = last.min((ch as u32).saturating_sub(1));
                            let shift_period = if looped {
                                snap_period(b.period_s, period)
                            } else {
                                b.period_s
                            };
                            if rig.is_some() {
                                // The rig applies the breath to its posed raster itself.
                                l.extend([0; 4]);
                                breath_rows = Some((first, last, b.amplitude_px, shift_period));
                            } else {
                                l.push(first);
                                l.push(last);
                                l.push(1);
                                l.push(dyn_len as u32);
                                sprites_dyn.push(SpriteDyn {
                                    off: dyn_len,
                                    amplitude: b.amplitude_px,
                                    period: shift_period,
                                });
                                dyn_len += 1;
                            }
                        }
                        (None, _) => l.extend([0; 4]),
                    }
                    l.push(normals_off as u32);
                    match &s.rim {
                        Some(r) if has_lights => {
                            l.push(1);
                            push_rgb(&mut l, color(&r.color).map(|c| c * r.strength as f32));
                        }
                        _ => l.extend([0; 4]),
                    }
                    // Word 15: the atlas and the normals live in DYN (a moving rig).
                    l.push(u32::from(rig.is_some()));
                    if let Some(rig) = rig {
                        let off = dyn_len;
                        dyn_len += sw * sh * if normals_off == 0 { 1 } else { 2 };
                        rigs.push(RigDyn {
                            rig,
                            off,
                            normals: if normals_off == 0 {
                                None
                            } else {
                                Some(s.normals)
                            },
                            breath: breath_rows.take(),
                        });
                    }
                    lit = s.lit.unwrap_or(has_lights);
                    occludes = sprite.occludes_light;
                    lit_dither = s.lit_dither;
                    reflect = s.reflect_base_y;
                }
                Layer::Particles(p) => {
                    let ramp = p.ramp.iter().map(|c| color_idx(c) as u32).collect();
                    let seed = scene.seed ^ (li as u32 + 1).wrapping_mul(0x9E37_79B1);
                    let dynl = ParticlesDyn::new(
                        p,
                        ramp,
                        seed,
                        (cv.internal_w, cv.internal_h),
                        dyn_len,
                        looped.then_some(period),
                    );
                    l.push(7);
                    l.push(dyn_len as u32);
                    dyn_len += dynl.words();
                    lit = has_lights && !p.params().emissive;
                    particles.push(dynl);
                }
                Layer::Fire(f) => {
                    let plan = sim.as_mut().expect("a fire has a simulation plan");
                    let [gw, gh] = f.grid;
                    let base = sim_words;
                    sim_words += FIRE_ARRAYS * (gw * gh) as usize;
                    let heat_idx = sim_words;
                    sim_words += 1;
                    let smoke_base = sim_words;
                    sim_words += smoke_words(f);
                    if let Some([sw, sh]) = smoke_grid(f) {
                        plan.smoke_grid = (plan.smoke_grid.0.max(sw), plan.smoke_grid.1.max(sh));
                    }
                    let warm = f
                        .smoke
                        .as_ref()
                        .and_then(|s| s.warm_color.as_ref())
                        .map_or([0.0; 3], &color);
                    let seed = scene.seed ^ (li as u32 + 1).wrapping_mul(0x9E37_79B1);
                    let block = body_base + body.len();
                    body.extend(fire_block(
                        f, base, heat_idx, smoke_base, warm, cv.fps, seed,
                    ));
                    fire_blocks.push(block as u32);
                    fire_heat.insert(f.id.as_str(), heat_idx);
                    plan.fires += 1;
                    plan.fire_grid = (plan.fire_grid.0.max(gw), plan.fire_grid.1.max(gh));
                    l.push(8);
                    for v in [f.x0, f.y0, f.x1, f.y1] {
                        push_f(&mut l, v);
                    }
                    l.push(block as u32);
                    l.push((body_base + body.len()) as u32);
                    l.push(f.ramp.len() as u32);
                    for c in &f.ramp {
                        push_rgb(&mut body, color(c));
                    }
                    match &f.smoke {
                        Some(sm) => {
                            l.push((body_base + body.len()) as u32);
                            l.push(sm.colors.len() as u32);
                            push_f(&mut l, sm.opacity);
                            for c in &sm.colors {
                                push_rgb(&mut body, color(c));
                            }
                        }
                        None => l.extend([0, 0, 0]),
                    }
                    // Only the smoke is lit; the flame is emissive.
                    lit = has_lights && f.smoke.is_some();
                }
                Layer::Cloth(c) => {
                    let plan = sim.as_mut().expect("a cloth has a simulation plan");
                    let base = sim_words;
                    sim_words += CLOTH_ARRAYS * 3 * (c.cols * c.rows) as usize;
                    let init = cloth_block(c, base, 1.0 / steps_per_s, looped.then_some(period));
                    let block = body_base + body.len();
                    body.extend(init.block);
                    cloth_blocks.push(block as u32);
                    plan.inits.push((base, init.state));
                    plan.cloths += 1;
                    plan.cloth_grid =
                        (plan.cloth_grid.0.max(c.cols), plan.cloth_grid.1.max(c.rows));
                    l.push(9);
                    l.push(block as u32);
                    l.push((body_base + body.len()) as u32);
                    l.push(c.colors.len() as u32);
                    for col in &c.colors {
                        push_rgb(&mut body, color(col));
                    }
                    // Screen box that holds every point the cloth can reach.
                    let span = c.spacing_px * f64::from(c.cols - 1).hypot(f64::from(c.rows - 1));
                    let reach = 2.2 * span + 2.0;
                    for v in [c.x - reach, c.y - reach, c.x + reach, c.y + reach] {
                        push_f(&mut l, v);
                    }
                    lit = c.lit.unwrap_or(has_lights);
                }
                Layer::Bokeh(b) => {
                    let off = body_base + body.len();
                    let (dynl, words) = BokehDyn::new(b, &color, dyn_len, looped.then_some(period));
                    body.extend(words);
                    l.push(10);
                    l.push(b.count);
                    l.push(off as u32);
                    l.push(dyn_len as u32);
                    push_f(&mut l, b.softness);
                    dyn_len += dynl.words();
                    bokehs.push(dynl);
                }
                Layer::Glass(g) => {
                    let light = match g
                        .light
                        .as_deref()
                        .and_then(|id| scene.lights.iter().find(|l| l.id() == id))
                    {
                        Some(Light::Point(p)) => LightDir::Point(p.x, p.y),
                        Some(Light::Directional(d)) => LightDir::Dir(d.dir[0], d.dir[1]),
                        _ => LightDir::Up,
                    };
                    let dynl = GlassDyn::new(
                        g,
                        (cv.internal_w, cv.internal_h),
                        dyn_len,
                        glass_cycle(g, period, looped),
                        g.highlight.is_some(),
                        light,
                    );
                    l.push(11);
                    for v in [g.x0, g.y0, g.x1, g.y1] {
                        push_f(&mut l, v);
                    }
                    l.push(dyn_len as u32);
                    push_f(&mut l, if g.tint.is_some() { g.tint_amount } else { 0.0 });
                    push_f(&mut l, g.darken);
                    push_f(&mut l, g.rim);
                    push_rgb(&mut l, g.tint.as_ref().map_or([0.0; 3], &color));
                    l.push(u32::from(g.highlight.is_some()));
                    push_rgb(&mut l, g.highlight.as_ref().map_or([0.0; 3], &color));
                    push_f(&mut l, g.gain);
                    // Mist and streak record (0 when the pane has neither).
                    let streak = g.drops.as_ref().map_or(0.0, |d| d.streak);
                    if g.mist.is_some() || (streak > 0.0 && g.highlight.is_some()) {
                        l.push((body_base + body.len()) as u32);
                        let m = g.mist.as_ref();
                        push_rgb(&mut body, m.map_or([0.0; 3], |m| color(&m.color)));
                        push_f(&mut body, m.map_or(0.0, |m| m.amount));
                        push_f(&mut body, m.map_or(0.0, |m| m.density));
                        push_f(&mut body, streak);
                    } else {
                        l.push(0);
                    }
                    dyn_len += dynl.words();
                    glasses.push(dynl);
                }
            }
            // Common words, after the kind specific ones.
            l.resize(W_DEPTH - 1, 0);
            push_f(&mut l, reflect.unwrap_or(0.0));
            push_f(&mut l, layer.depth());
            l.push(u32::from(lit));
            l.push(u32::from(occludes));
            // Flags: bit 0 dither the lit result, bit 1 the water reflects this layer; from bit 8
            // the DYN slot of the layer's mask, 0 when the layer is always drawn.
            let mut flags = u32::from(lit_dither) | u32::from(reflect.is_some()) << 1;
            if !layer.always_on(cv.duration_s) {
                flags |= (dyn_len as u32) << 8;
                masks.push((
                    dyn_len,
                    layer.window(cv.duration_s),
                    layer.opacity().cloned(),
                ));
                dyn_len += 2;
            }
            l.push(flags);
            layer_words.extend(pad(l));
        }
        let mut light_levels = Vec::new();
        let lights_off = if has_lights || scene.atmosphere.is_some() {
            let off = body_base + body.len();
            let block = light_block(
                scene,
                &color,
                looped.then_some(period),
                &mut dyn_len,
                (&mut lights_dyn, &mut light_levels),
                &fire_heat,
            );
            body.extend(block);
            off
        } else {
            0
        };

        let warmup_frames = if looped {
            frames
        } else if has_fx {
            (WARMUP_S * f64::from(cv.fps)).round() as u32
        } else {
            0
        };
        // Global sim block: the clock and the block of every fire and cloth (see `fx.rs`).
        let sims_off = match &sim {
            Some(plan) if plan.has_fx() => {
                let off = body_base + body.len();
                let first_step = -i64::from(warmup_frames) * i64::from(plan.substeps);
                body.extend([clock_idx as u32, first_step as i32 as u32]);
                push_f(&mut body, 1.0 / steps_per_s);
                body.extend([plan.fires, plan.cloths, 0, 0, 0]);
                body.extend(&fire_blocks);
                body.extend(&cloth_blocks);
                off
            }
            _ => 0,
        };
        if let Some(plan) = sim.as_mut() {
            plan.words = sim_words;
            plan.fire_every = (plan.substeps / FIRE_STEPS_PER_FRAME).max(1);
        }

        // The scene fade: its level and palette index, per frame.
        let fade = scene.fade.as_ref().map(|f| {
            let off = dyn_len;
            dyn_len += 2;
            (off, color_idx(&f.color) as u32, f.clone())
        });

        let mut words = Vec::with_capacity(body_base + body.len());
        words.extend([
            cv.internal_w,
            cv.internal_h,
            cv.scale,
            rgb.len() as u32,
            scene.layers.len() as u32,
            layers_off as u32,
            HEADER_WORDS as u32,
            lights_off as u32,
            sim_off as u32,
            sims_off as u32,
            fade.as_ref().map_or(0, |f| f.0 as u32),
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
            frames,
            fps: f64::from(cv.fps),
            stars: stars_dyn,
            sprites: sprites_dyn,
            rigs,
            falling,
            splashes,
            masks,
            light_levels,
            fade,
            canvas: cv.clone(),
            particles,
            bokehs,
            glasses,
            looped,
            period_s: period,
            warmup_frames,
            blend_frames: if looped {
                ((cv.loop_crossfade_s * f64::from(cv.fps)).round() as u32)
                    .clamp(1, (frames / 2).max(1))
            } else {
                0
            },
            sim,
            diffuse: scene
                .layers
                .iter()
                .any(|l| matches!(l, Layer::Fire(f) if f.viscosity > 0.0)),
            has_shadows: scene
                .lights
                .iter()
                .any(|l| matches!(l, Light::Point(p) if p.casts_shadows)),
            lights: lights_dyn,
        }
    }

    /// The layer kinds of the scene, bit k for kind k (word 0 of every layer record): the `KINDS`
    /// constant `compose` is built with (see `render.wgsl`).
    pub fn layer_kinds(&self) -> u32 {
        let (count, off) = (self.words[4] as usize, self.words[5] as usize);
        (0..count).fold(0, |m, i| m | 1 << self.words[off + i * LAYER_WORDS].min(31))
    }

    /// The beads and drops of glass layer `id` at time `t` seconds (see `glass_shapes`).
    pub fn glass_shapes(&self, id: &str, t: f64) -> Option<Vec<GlassShape>> {
        self.glasses
            .iter()
            .find(|g| g.id == id)
            .map(|g| g.shapes(t))
    }

    /// Fill the per-frame buffer for frame `n` (negative while a loop prewarms): a pure function of
    /// `n`.
    pub fn fill_dyn(&self, n: i64, out: &mut Vec<u32>) {
        out.clear();
        out.resize(self.dyn_len, 0);
        let t = n as f64 / self.fps;
        out[0] = (t as f32).to_bits();
        // The last `blend_frames` frames of a loop blend toward the prewarm frame one period back.
        let first_blend = i64::from(self.frames) - i64::from(self.blend_frames);
        out[1] = u32::MAX;
        if self.looped && n >= first_blend && n < i64::from(self.frames) {
            let j = (n - first_blend) as u32;
            out[1] = j;
            let w = f64::from(j + 1) / f64::from(self.blend_frames + 1);
            out[2] = (w as f32).to_bits();
        }
        let ks: &[i32] = if self.looped { &[-1, 0, 1] } else { &[0] };
        for layer in &self.falling {
            for (j, &(x, y, t_impact, fall, from)) in layer.drops.iter().enumerate() {
                // A drop that is not in the air keeps the hidden marker (y = i32::MIN).
                let mut pos = (0i32, i32::MIN);
                for k in ks {
                    let tt = t + f64::from(*k) * self.period_s;
                    let t0 = t_impact - fall;
                    if tt >= t0 && tt < t_impact {
                        let q = (tt - t0) / fall;
                        pos = (x.floor() as i32, (from + (y - from) * q * q).floor() as i32);
                    }
                }
                out[layer.off + 2 * j] = pos.0 as u32;
                out[layer.off + 2 * j + 1] = pos.1 as u32;
            }
        }
        for sp in &self.splashes {
            let mut at = sp.off;
            for (di, &(x, y, t_impact)) in sp.drops.iter().enumerate() {
                for &(vx, vy) in &sp.launch[di] {
                    // Hidden marker (y = i32::MIN) unless the particle is in flight.
                    let mut pos = (0i32, i32::MIN);
                    for k in ks {
                        let age = t + f64::from(*k) * self.period_s - t_impact;
                        if age < 0.0 || age > sp.life {
                            continue;
                        }
                        let py = y + vy * age + 0.5 * sp.gravity * age * age;
                        // Back below the spawn height the particle is gone.
                        if py <= y {
                            pos = ((x + vx * age).floor() as i32, py.floor() as i32);
                        }
                    }
                    out[at] = pos.0 as u32;
                    out[at + 1] = pos.1 as u32;
                    at += 2;
                }
            }
        }
        for p in &self.particles {
            p.fill(t, &mut out[p.off..p.off + p.words()]);
        }
        for b in &self.bokehs {
            b.fill(t, &mut out[b.off..b.off + b.words()]);
        }
        for g in &self.glasses {
            g.fill(t, &mut out[g.off..g.off + g.words()]);
        }
        for s in &self.sprites {
            let shift = if s.period > 0.0 {
                (s.amplitude * (0.5 - 0.5 * (TAU * t / s.period).cos())).round() as i32
            } else {
                0
            };
            out[s.off] = shift as u32;
        }
        for r in &self.rigs {
            r.fill(t, out);
        }
        for light in &self.lights {
            let wobble: f64 = light
                .flicker
                .iter()
                .map(|(amp, hz, phase)| amp * (TAU * hz * t + phase).sin())
                .sum();
            let mut level = (light.intensity * (1.0 + wobble)).max(0.0);
            if let Some(w) = &light.window {
                level *= w.level(t, &self.canvas).0;
            }
            out[light.off] = (level as f32).to_bits();
        }
        for (off, w) in &self.light_levels {
            out[*off] = (w.level(t, &self.canvas).0 as f32).to_bits();
        }
        for (off, w, opacity) in &self.masks {
            let m = w.mask(opacity.as_ref(), t, &self.canvas);
            out[*off] = (m.lo as f32).to_bits();
            out[*off + 1] = (m.hi as f32).to_bits();
        }
        if let Some((off, idx, f)) = &self.fade {
            out[*off] = (f.level(t, &self.canvas) as f32).to_bits();
            out[*off + 1] = *idx;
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

/// A schedule with no water: the sub-steps per frame and the loop period, nothing simulated yet.
/// `fire_every` and `words` are filled in once every layer has been placed.
fn sim_base(scene: &Scene, frames: u32) -> SimPlan {
    let cv = &scene.canvas;
    let substeps = sim_substeps(cv.fps);
    SimPlan {
        gw: 0,
        gh: 0,
        substeps,
        fire_every: 1,
        period_steps: if cv.looped {
            i64::from(frames) * i64::from(substeps)
        } else {
            0
        },
        impacts: Vec::new(),
        fires: 0,
        fire_grid: (0, 0),
        smoke_grid: (0, 0),
        cloths: 0,
        cloth_grid: (0, 0),
        words: 0,
        inits: Vec::new(),
    }
}

/// The simulation schedule and its parameter block (see the module docs) for water layer `w`.
fn sim_plan(scene: &Scene, w: &Water, frames: u32) -> (SimPlan, Vec<u32>) {
    let cv = &scene.canvas;
    let gs = w.sim.grid_scale;
    let gw = cv.internal_w * gs;
    let gh = ((w.y1 - w.y0) * f64::from(gs)).ceil() as u32;
    let base = sim_base(scene, frames);
    let (substeps, period_steps) = (base.substeps, base.period_steps);
    let steps_per_s = f64::from(cv.fps) * f64::from(substeps);
    let mut block = vec![gs, gw, gh];
    for v in [
        w.y1 - w.y0,
        w.sim.wave_speed_px_s,
        1.0 / steps_per_s,
        w.sim.damping_per_s,
        SIM_EDGE_CELLS,
        w.sim.squash_far,
        w.sim.squash_near,
        SIM_EDGE_K,
        w.y0,
        w.sim.normal_strength,
    ] {
        push_f(&mut block, v);
    }
    block.push(w.drops.len() as u32);
    let mut impacts = Vec::new();
    for (i, d) in w.drops.iter().enumerate() {
        for v in [d.x, d.y, d.radius_px, d.strength] {
            push_f(&mut block, v);
        }
        // The first step at or after the impact time, so the impact never lands early.
        let x = d.t_impact * steps_per_s;
        let step = if (x - x.round()).abs() < 1e-6 {
            x.round()
        } else {
            x.ceil()
        } as i64;
        impacts.push((
            if period_steps > 0 {
                step.rem_euclid(period_steps)
            } else {
                step
            },
            i as u32,
        ));
    }
    impacts.sort_unstable();
    (
        SimPlan {
            gw,
            gh,
            impacts,
            ..base
        },
        block,
    )
}

fn pad(mut l: Vec<u32>) -> Vec<u32> {
    l.resize(LAYER_WORDS, 0);
    l
}

/// The lights block (see the module docs): atmosphere, then one record per light. Every point
/// light gets a per-frame slot (`dyn_len` grows) holding its flickering intensity.
fn light_block(
    scene: &Scene,
    color: &dyn Fn(&Color) -> [f32; 3],
    loop_s: Option<f64>,
    dyn_len: &mut usize,
    (dyn_lights, levels): (&mut Vec<LightDyn>, &mut Vec<(usize, Window)>),
    fire_heat: &HashMap<&str, usize>,
) -> Vec<u32> {
    let mut b = Vec::new();
    b.push(scene.lights.len() as u32);
    match &scene.atmosphere {
        Some(a) => {
            push_f(&mut b, a.strength);
            push_rgb(&mut b, color(&a.color));
        }
        None => b.extend([0; 4]),
    }
    b.push(u32::from(
        scene
            .lights
            .iter()
            .any(|l| matches!(l, Light::Point(p) if p.casts_shadows)),
    ));
    b.resize(LIGHT_HEADER_WORDS, 0);
    let d = scene.canvas.duration_s;
    for light in &scene.lights {
        let mut l: Vec<u32> = Vec::with_capacity(LIGHT_WORDS);
        let window = (!light.always_on(d)).then(|| light.window(d));
        match light {
            Light::Ambient(a) => {
                l.extend([0, 0, 0, 0]);
                push_rgb(&mut l, color(&a.color).map(|c| c * a.strength as f32));
            }
            Light::Directional(d) => {
                let len = d.dir.iter().map(|c| c * c).sum::<f64>().sqrt();
                l.push(1);
                for c in d.dir {
                    push_f(&mut l, c / len);
                }
                push_rgb(&mut l, color(&d.color).map(|c| c * d.strength as f32));
            }
            Light::Point(p) => {
                l.push(2);
                push_f(&mut l, p.x);
                push_f(&mut l, p.y);
                push_f(&mut l, p.height_px);
                push_rgb(&mut l, color(&p.color));
                push_f(&mut l, p.radius);
                push_f(&mut l, p.shadow_strength);
                l.push(u32::from(p.casts_shadows));
                l.push(*dyn_len as u32);
                dyn_lights.push(LightDyn {
                    off: *dyn_len,
                    intensity: p.intensity,
                    window,
                    flicker: p
                        .flicker
                        .iter()
                        .map(|f| (f.amp, loop_s.map_or(f.hz, |t| snap_hz(f.hz, t)), f.phase))
                        .collect(),
                });
                *dyn_len += 1;
                // A light driven by a fire reads that fire's heat from SIM (index plus 1).
                if let Some(heat) = p.driven_by.as_deref().and_then(|id| fire_heat.get(id)) {
                    l.push(*heat as u32 + 1);
                }
            }
        }
        // An ambient or directional light with a time window reads its level from DYN (word 10).
        if let (false, Some(w)) = (matches!(light, Light::Point(_)), window) {
            l.resize(LIGHT_WORDS, 0);
            l[10] = *dyn_len as u32;
            levels.push((*dyn_len, w));
            *dyn_len += 1;
        }
        l.resize(LIGHT_WORDS, 0);
        b.extend(l);
    }
    b
}

/// Per-pixel normals of a dome sprite, packed like [`bevel_normals`]: every opaque cell tilts away
/// from the centre of the sprite's opaque bounding box as on an ellipsoid whose semi-axes are
/// that box's half width and half height, so the whole silhouette is rounded, not only its edge.
fn dome_normals(cells: &[u32], sw: usize, sh: usize) -> Vec<u32> {
    let (mut x0, mut y0, mut x1, mut y1) = (sw, sh, 0, 0);
    for y in 0..sh {
        for x in 0..sw {
            if cells[y * sw + x] != NO_CELL {
                (x0, y0, x1, y1) = (x0.min(x), y0.min(y), x1.max(x + 1), y1.max(y + 1));
            }
        }
    }
    dome_normals_in(sw, sh, [x0, y0, x1, y1])
}

/// Dome normals for an ellipsoid fitted to the box `[x0, y0, x1, y1)` instead of the cells' own.
fn dome_normals_in(sw: usize, sh: usize, [x0, y0, x1, y1]: [usize; 4]) -> Vec<u32> {
    let cx = (x0 + x1) as f64 / 2.0;
    let cy = (y0 + y1) as f64 / 2.0;
    let rx = ((x1.saturating_sub(x0)) as f64 / 2.0).max(1.0);
    let ry = ((y1.saturating_sub(y0)) as f64 / 2.0).max(1.0);
    let snorm = |v: f64| ((v * 32767.0).round() as i16 as u16) as u32;
    let mut out = Vec::with_capacity(sw * sh);
    for y in 0..sh {
        for x in 0..sw {
            let mut nx = ((x as f64 + 0.5) - cx) / rx * DOME_TILT;
            let mut ny = ((y as f64 + 0.5) - cy) / ry * DOME_TILT;
            let len = nx.hypot(ny);
            if len > DOME_TILT {
                nx *= DOME_TILT / len;
                ny *= DOME_TILT / len;
            }
            out.push(snorm(nx) | snorm(ny) << 16);
        }
    }
    out
}

/// Per-pixel normals of a sprite from its alpha edge, packed as two snorm16 (x low, y high) per
/// cell; z is `sqrt(1 - x^2 - y^2)` in the shader. A height field rises from 0 at the edge to
/// `BEVEL_WIDTH` pixels inside (Manhattan distance to the nearest transparent cell, the border
/// outside the grid counting as transparent); the normal tilts against its gradient.
fn bevel_normals(cells: &[u32], sw: usize, sh: usize) -> Vec<u32> {
    let (pw, ph) = (sw + 2, sh + 2);
    let at = |x: usize, y: usize| (y + 1) * pw + x + 1;
    // Distance field on a grid padded by one transparent cell on every side.
    let mut dist = vec![u32::MAX; pw * ph];
    let mut queue = VecDeque::new();
    for y in 0..ph {
        for x in 0..pw {
            let inside = (1..=sw).contains(&x) && (1..=sh).contains(&y);
            if !inside || cells[(y - 1) * sw + x - 1] == NO_CELL {
                dist[y * pw + x] = 0;
                queue.push_back((x, y));
            }
        }
    }
    while let Some((x, y)) = queue.pop_front() {
        let d = dist[y * pw + x];
        for (nx, ny) in [
            (x.wrapping_sub(1), y),
            (x + 1, y),
            (x, y.wrapping_sub(1)),
            (x, y + 1),
        ] {
            if nx < pw && ny < ph && dist[ny * pw + nx] == u32::MAX {
                dist[ny * pw + nx] = d + 1;
                queue.push_back((nx, ny));
            }
        }
    }
    let height = |x: i64, y: i64| -> f64 {
        if x < 0 || y < 0 || x >= sw as i64 || y >= sh as i64 {
            return 0.0;
        }
        f64::from(dist[at(x as usize, y as usize)].min(BEVEL_WIDTH))
    };
    let snorm = |v: f64| ((v * 32767.0).round() as i16 as u16) as u32;
    let mut out = Vec::with_capacity(sw * sh);
    for y in 0..sh as i64 {
        for x in 0..sw as i64 {
            let gx = (height(x + 1, y) - height(x - 1, y)) / 2.0;
            let gy = (height(x, y + 1) - height(x, y - 1)) / 2.0;
            let len = (gx * gx + gy * gy + 1.0).sqrt();
            out.push(snorm(-gx / len) | snorm(-gy / len) << 16);
        }
    }
    out
}

impl RigDyn {
    /// Write the posed sprite at time `t` (cells, then normals) into the per-frame buffer.
    fn fill(&self, t: f64, out: &mut [u32]) {
        let cv = self.rig.canvas();
        let (w, h) = (cv.width, cv.height);
        let mut cells = self.rig.raster(t);
        if let Some((first, last, amplitude, period)) = self.breath {
            let k = if period > 0.0 {
                (amplitude * (0.5 - 0.5 * (TAU * t / period).cos())).round() as i32
            } else {
                0
            };
            if k > 0 {
                cells = breathe(&cells, w, h, cv.top as i32, first as i32, last as i32, k);
            }
        }
        out[self.off..self.off + w * h].copy_from_slice(&cells);
        match self.normals {
            Some(Normals::Bevel) => {
                out[self.off + w * h..self.off + 2 * w * h]
                    .copy_from_slice(&bevel_normals(&cells, w, h));
            }
            Some(Normals::Dome) => {
                // The ellipsoid of the rest pose, so the shading does not swim with the motion.
                let rest = self.rig.rest_bounds().unwrap_or([0, 0, w, h]);
                out[self.off + w * h..self.off + 2 * w * h]
                    .copy_from_slice(&dome_normals_in(w, h, rest));
            }
            _ => {}
        }
    }
}

/// The shader's breath (`sprite_src`) on a raster: rows `first..=last` of the sprite (counted from
/// the composite's top row, which is row `top` of the raster) shift up by `k`, the row under the
/// lifted block repeats its last row.
fn breathe(cells: &[u32], w: usize, h: usize, top: i32, first: i32, last: i32, k: i32) -> Vec<u32> {
    let mut out = vec![NO_CELL; w * h];
    for y in 0..h as i32 {
        let p = y - top;
        let src = if p >= first - k && p <= last - k {
            p + k
        } else if p > last - k && p <= last {
            last
        } else {
            p
        };
        let sy = src + top;
        if sy >= 0 && (sy as usize) < h {
            let (d, s) = (y as usize * w, sy as usize * w);
            out[d..d + w].copy_from_slice(&cells[s..s + w]);
        }
    }
    out
}
