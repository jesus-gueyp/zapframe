//! Typed scene model. Doc comments here end up in the JSON Schema agents read.

use schemars::JsonSchema;
use serde::{Deserialize, Serialize};

pub use zf_sprite::{
    Axis, Bob, Bone, ColorRef, Ease, Follow, Key, Material, Mirror, Motion, Outline, Part, Sprite,
    Sway, Track, Twitch, Variant, VariantKey, VariantTrack, WeightShift,
};

/// A complete scene: canvas, palette, layers drawn back to front, lights and sprites.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct Scene {
    /// Scene format version. Must be 0.
    pub version: u32,
    /// Kebab-case scene name, 1 to 64 characters (`a-z`, `0-9`, `-`), e.g. `lake-drop`.
    pub name: String,
    /// Internal resolution, frame rate and duration.
    pub canvas: Canvas,
    /// Seed of every random sequence in the scene (u32).
    pub seed: u32,
    /// 2 to 64 colours as `#rrggbb`. Every pixel of every frame is one of these colours.
    pub palette: Vec<String>,
    /// Layers drawn back to front. Each one has a `type` and a unique `id`.
    pub layers: Vec<Layer>,
    /// Lights applied to every `rect` with `lit: true` and to every lit `sprite_instance`. A scene
    /// without lights renders every layer flat, exactly as before lights existed.
    #[serde(default)]
    pub lights: Vec<Light>,
    /// Atmospheric perspective: layers with `depth > 0` fade toward this colour. Optional.
    #[serde(default)]
    pub atmosphere: Option<Atmosphere>,
    /// Pixel-art sprites that `sprite_instance` layers refer to by id.
    #[serde(default)]
    pub sprites: Vec<Sprite>,
    /// Text overlays drawn by HyperFrames above the pixel art (1080x1920 output coordinates).
    #[serde(default)]
    pub overlays: Vec<Overlay>,
    /// The soundtrack: music, ambience, cues, event sounds and voice. A scene without it exports
    /// with no audio track.
    #[serde(default)]
    pub audio: Option<crate::audio::Audio>,
    /// Fade of the whole frame from and to a palette colour (fade in from black, fade out to
    /// black). Optional.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub fade: Option<crate::timeline::SceneFade>,
}

/// Atmospheric perspective: a colour that deep layers fade toward, mixed in linear light.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct Atmosphere {
    /// Colour of the haze.
    pub color: Color,
    /// Mix factor at `depth` 1, 0 to 1. A layer mixes by `strength * depth`.
    pub strength: f64,
}

/// Internal render size, upscale factor and timing. Output is always 1080x1920.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct Canvas {
    /// Internal width in pixels. `internal_w * scale` must be 1080.
    pub internal_w: u32,
    /// Internal height in pixels. `internal_h * scale` must be 1920.
    pub internal_h: u32,
    /// Integer nearest-neighbour upscale factor: 4 (270x480), 3 (360x640) or 2 (540x960).
    pub scale: u32,
    /// Frames per second: 30 or 60.
    pub fps: u32,
    /// Clip length in seconds, from 5 to 90.
    pub duration_s: f64,
    /// Perfect loop: the last frame flows into the first. Flicker, twinkle and breath frequencies
    /// snap to multiples of `1 / duration_s` (each snap is a `scene.loop.snapped` warning), water
    /// drops repeat every `duration_s`, simulations prewarm one period before frame 0 and the final
    /// `loop_crossfade_s` blends toward that prewarm in linear light. Needs `duration_s * fps` to
    /// be a whole number. Defaults to false.
    #[serde(default, rename = "loop")]
    pub looped: bool,
    /// Length of the loop crossfade in seconds, above 0 and at most `duration_s / 2`. Only used
    /// with `loop`. Defaults to 0.5.
    #[serde(default = "default_loop_crossfade")]
    pub loop_crossfade_s: f64,
}

fn default_loop_crossfade() -> f64 {
    0.5
}

/// A colour: an index into `palette` (integer) or a `#rrggbb` string that is in the palette.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(untagged)]
pub enum Color {
    /// Index into the palette, starting at 0.
    Index(u32),
    /// Hex colour `#rrggbb`; must match a palette entry.
    Hex(String),
}

/// One layer, drawn over the layers before it. The `type` field selects the variant.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum Layer {
    /// Vertical colour gradient, usually the sky.
    SkyGradient(SkyGradient),
    /// Twinkling single-pixel stars.
    Stars(Stars),
    /// Filled disc (moon, sun) with an optional additive halo.
    Disc(Disc),
    /// Randomised column silhouette (treeline, skyline).
    Silhouette(Silhouette),
    /// Simulated water surface with reflections, drops and splashes.
    Water(Water),
    /// Axis-aligned rectangle (dock planks, posts, lantern body).
    Rect(Rect),
    /// Placed instance of a sprite from `sprites`.
    SpriteInstance(SpriteInstance),
    /// Emitter of embers, sparks, rain or snow: closed-form ballistic particles.
    Particles(Particles),
    /// Stable-fluids fire and smoke on a small grid over a rectangle of the canvas.
    Fire(Fire),
    /// Verlet cloth (a flag, a cape) pinned to the canvas and moved by gravity and wind.
    Cloth(Cloth),
    /// Out-of-focus city lights: soft dithered additive discs.
    Bokeh(Bokeh),
    /// A window pane with water on it: beads that refract what is behind, and sliding drops.
    Glass(Glass),
}

impl Layer {
    /// The layer's unique id.
    pub fn id(&self) -> &str {
        match self {
            Layer::SkyGradient(l) => &l.id,
            Layer::Stars(l) => &l.id,
            Layer::Disc(l) => &l.id,
            Layer::Silhouette(l) => &l.id,
            Layer::Water(l) => &l.id,
            Layer::Rect(l) => &l.id,
            Layer::SpriteInstance(l) => &l.id,
            Layer::Particles(l) => &l.id,
            Layer::Fire(l) => &l.id,
            Layer::Cloth(l) => &l.id,
            Layer::Bokeh(l) => &l.id,
            Layer::Glass(l) => &l.id,
        }
    }

    /// The layer's atmospheric depth, 0 to 1.
    pub fn depth(&self) -> f64 {
        match self {
            Layer::SkyGradient(l) => l.depth,
            Layer::Stars(l) => l.depth,
            Layer::Disc(l) => l.depth,
            Layer::Silhouette(l) => l.depth,
            Layer::Water(l) => l.depth,
            Layer::Rect(l) => l.depth,
            Layer::SpriteInstance(l) => l.depth,
            Layer::Particles(l) => l.depth,
            Layer::Fire(l) => l.depth,
            Layer::Cloth(l) => l.depth,
            Layer::Bokeh(l) => l.depth,
            // A glass pane is transparent: it has no haze of its own.
            Layer::Glass(_) => 0.0,
        }
    }
}

/// Dithering applied when quantizing a gradient to the palette.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum Dither {
    /// Nearest palette colour, no dithering.
    None,
    /// Ordered 4x4 Bayer dithering in screen space.
    Bayer4,
}

/// One colour stop of a gradient.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct GradientStop {
    /// Internal y coordinate of the stop.
    pub y: f64,
    /// Colour at `y`.
    pub color: Color,
}

/// `sky_gradient` layer: vertical gradient between `y0` and `y1` through the stops.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct SkyGradient {
    /// Unique layer id.
    pub id: String,
    /// Top edge (internal pixels).
    pub y0: f64,
    /// Bottom edge (internal pixels).
    pub y1: f64,
    /// Colour stops, ordered by `y`.
    pub gradient: Vec<GradientStop>,
    /// Quantization dithering. Defaults to `none`.
    #[serde(default = "default_dither")]
    pub dither: Dither,
    /// Atmospheric depth, 0 (near, the default) to 1 (far). After lighting, the layer's colour
    /// moves toward the scene `atmosphere` colour by `atmosphere.strength * depth`. Additive
    /// layers (`stars`, a disc `halo`) fade by the same factor instead.
    #[serde(default)]
    pub depth: f64,
    /// Second at which the layer appears, 0 or more and below `end_s`. Defaults to 0 (the clip
    /// start). The layer is hidden outside `start_s..end_s`; with `canvas.loop` the window is read
    /// modulo `duration_s`. A hidden layer keeps simulating (water, fire, cloth and particles run
    /// the whole clip), so it shows up already warmed up and the loop stays perfect.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub start_s: Option<f64>,
    /// Second at which the layer disappears (exclusive), above `start_s` and at most
    /// `canvas.duration_s`. Defaults to the clip end.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub end_s: Option<f64>,
    /// Seconds over which the layer dissolves in after `start_s` and out before `end_s`, as a
    /// world-stable Bayer-8 dither (each pixel shows the layer or what is behind it, so every pixel
    /// stays a palette colour). Only a bound inside the clip fades; at most half the window.
    /// A layer fading out and another fading in over the same seconds dissolve into each other
    /// pixel for pixel. Defaults to 0 (a cut).
    #[serde(default, skip_serializing_if = "crate::timeline::is_zero")]
    pub fade_s: f64,
    /// Opacity 0 to 1, or keyframes `[{"t": 0, "v": 0}, {"t": 2, "v": 1, "ease": "ease_in_out"}]`
    /// (interpolated like rig keyframes: held outside the keys, wrapped with `canvas.loop`). Drawn
    /// as a world-stable Bayer-8 dither of the layer over what is behind it, times the window fade.
    /// Defaults to 1.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub opacity: Option<crate::timeline::Opacity>,
}

fn default_dither() -> Dither {
    Dither::None
}

/// `stars` layer: `count` random 1 px stars that twinkle.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct Stars {
    /// Unique layer id.
    pub id: String,
    /// Number of stars.
    pub count: u32,
    /// `[min, max]` x range stars are placed in (internal pixels).
    pub x_range: [f64; 2],
    /// `[min, max]` y range stars are placed in (internal pixels).
    pub y_range: [f64; 2],
    /// `[min, max]` twinkle frequency in Hz.
    pub twinkle_hz_range: [f64; 2],
    /// Lowest brightness level of a star, 0 to 1.
    pub min_level: f64,
    /// Star colour at full brightness.
    pub color: Color,
    /// Atmospheric depth, 0 (near, the default) to 1 (far). After lighting, the layer's colour
    /// moves toward the scene `atmosphere` colour by `atmosphere.strength * depth`. Additive
    /// layers (`stars`, a disc `halo`) fade by the same factor instead.
    #[serde(default)]
    pub depth: f64,
    /// Second at which the layer appears, 0 or more and below `end_s`. Defaults to 0 (the clip
    /// start). The layer is hidden outside `start_s..end_s`; with `canvas.loop` the window is read
    /// modulo `duration_s`. A hidden layer keeps simulating (water, fire, cloth and particles run
    /// the whole clip), so it shows up already warmed up and the loop stays perfect.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub start_s: Option<f64>,
    /// Second at which the layer disappears (exclusive), above `start_s` and at most
    /// `canvas.duration_s`. Defaults to the clip end.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub end_s: Option<f64>,
    /// Seconds over which the layer dissolves in after `start_s` and out before `end_s`, as a
    /// world-stable Bayer-8 dither (each pixel shows the layer or what is behind it, so every pixel
    /// stays a palette colour). Only a bound inside the clip fades; at most half the window.
    /// A layer fading out and another fading in over the same seconds dissolve into each other
    /// pixel for pixel. Defaults to 0 (a cut).
    #[serde(default, skip_serializing_if = "crate::timeline::is_zero")]
    pub fade_s: f64,
    /// Opacity 0 to 1, or keyframes `[{"t": 0, "v": 0}, {"t": 2, "v": 1, "ease": "ease_in_out"}]`
    /// (interpolated like rig keyframes: held outside the keys, wrapped with `canvas.loop`). Drawn
    /// as a world-stable Bayer-8 dither of the layer over what is behind it, times the window fade.
    /// Defaults to 1.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub opacity: Option<crate::timeline::Opacity>,
}

/// Additive glow around a disc.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct Halo {
    /// Halo radius in pixels.
    pub r: f64,
    /// Halo colour.
    pub color: Color,
    /// Peak strength, 0 to 1; falls off as `(1 - d/r)^2`.
    pub strength: f64,
}

/// `disc` layer: filled circle, e.g. a moon.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct Disc {
    /// Unique layer id. Water reflection columns can use it as `source`.
    pub id: String,
    /// Centre x (internal pixels).
    pub x: f64,
    /// Centre y (internal pixels).
    pub y: f64,
    /// Radius in pixels.
    pub r: f64,
    /// Fill colour.
    pub color: Color,
    /// Optional glow.
    #[serde(default)]
    pub halo: Option<Halo>,
    /// Atmospheric depth, 0 (near, the default) to 1 (far). After lighting, the layer's colour
    /// moves toward the scene `atmosphere` colour by `atmosphere.strength * depth`. Additive
    /// layers (`stars`, a disc `halo`) fade by the same factor instead.
    #[serde(default)]
    pub depth: f64,
    /// Second at which the layer appears, 0 or more and below `end_s`. Defaults to 0 (the clip
    /// start). The layer is hidden outside `start_s..end_s`; with `canvas.loop` the window is read
    /// modulo `duration_s`. A hidden layer keeps simulating (water, fire, cloth and particles run
    /// the whole clip), so it shows up already warmed up and the loop stays perfect.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub start_s: Option<f64>,
    /// Second at which the layer disappears (exclusive), above `start_s` and at most
    /// `canvas.duration_s`. Defaults to the clip end.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub end_s: Option<f64>,
    /// Seconds over which the layer dissolves in after `start_s` and out before `end_s`, as a
    /// world-stable Bayer-8 dither (each pixel shows the layer or what is behind it, so every pixel
    /// stays a palette colour). Only a bound inside the clip fades; at most half the window.
    /// A layer fading out and another fading in over the same seconds dissolve into each other
    /// pixel for pixel. Defaults to 0 (a cut).
    #[serde(default, skip_serializing_if = "crate::timeline::is_zero")]
    pub fade_s: f64,
    /// Opacity 0 to 1, or keyframes `[{"t": 0, "v": 0}, {"t": 2, "v": 1, "ease": "ease_in_out"}]`
    /// (interpolated like rig keyframes: held outside the keys, wrapped with `canvas.loop`). Drawn
    /// as a world-stable Bayer-8 dither of the layer over what is behind it, times the window fade.
    /// Defaults to 1.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub opacity: Option<crate::timeline::Opacity>,
}

/// `silhouette` layer: side-by-side columns of random height standing on `base_y`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct Silhouette {
    /// Unique layer id.
    pub id: String,
    /// Fill colour.
    pub color: Color,
    /// y of the bottom of every column.
    pub base_y: f64,
    /// Seed of the height profile, independent of the scene seed.
    pub seed: u32,
    /// Minimum column height in pixels.
    pub min_h: u32,
    /// Maximum column height in pixels.
    pub max_h: u32,
    /// Column width in pixels.
    pub segment_w: u32,
    /// Atmospheric depth, 0 (near, the default) to 1 (far). After lighting, the layer's colour
    /// moves toward the scene `atmosphere` colour by `atmosphere.strength * depth`. Additive
    /// layers (`stars`, a disc `halo`) fade by the same factor instead.
    #[serde(default)]
    pub depth: f64,
    /// Second at which the layer appears, 0 or more and below `end_s`. Defaults to 0 (the clip
    /// start). The layer is hidden outside `start_s..end_s`; with `canvas.loop` the window is read
    /// modulo `duration_s`. A hidden layer keeps simulating (water, fire, cloth and particles run
    /// the whole clip), so it shows up already warmed up and the loop stays perfect.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub start_s: Option<f64>,
    /// Second at which the layer disappears (exclusive), above `start_s` and at most
    /// `canvas.duration_s`. Defaults to the clip end.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub end_s: Option<f64>,
    /// Seconds over which the layer dissolves in after `start_s` and out before `end_s`, as a
    /// world-stable Bayer-8 dither (each pixel shows the layer or what is behind it, so every pixel
    /// stays a palette colour). Only a bound inside the clip fades; at most half the window.
    /// A layer fading out and another fading in over the same seconds dissolve into each other
    /// pixel for pixel. Defaults to 0 (a cut).
    #[serde(default, skip_serializing_if = "crate::timeline::is_zero")]
    pub fade_s: f64,
    /// Opacity 0 to 1, or keyframes `[{"t": 0, "v": 0}, {"t": 2, "v": 1, "ease": "ease_in_out"}]`
    /// (interpolated like rig keyframes: held outside the keys, wrapped with `canvas.loop`). Drawn
    /// as a world-stable Bayer-8 dither of the layer over what is behind it, times the window fade.
    /// Defaults to 1.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub opacity: Option<crate::timeline::Opacity>,
}

/// Wave simulation parameters of a water layer.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct WaterSim {
    /// Simulation lattice cells per pixel.
    pub grid_scale: u32,
    /// Wave speed in pixels per second.
    pub wave_speed_px_s: f64,
    /// Damping per second.
    pub damping_per_s: f64,
    /// Vertical squash of waves at the far (top) edge.
    pub squash_far: f64,
    /// Vertical squash of waves at the near (bottom) edge.
    pub squash_near: f64,
    /// Scale of the height gradient used as surface normal.
    pub normal_strength: f64,
}

/// A vertical bright streak mirroring a light source on the water.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct ReflectionColumn {
    /// Id of a `disc` layer or a `point` light whose x and colour are mirrored. A disc is not
    /// mirrored as a disc: its reflection is drawn as glitter slivers inside the column.
    pub source: String,
    /// Half width of the streak in pixels at the far edge; narrows to 0 at the near edge.
    pub halfwidth_px: f64,
    /// How far ripples shift the streak sideways, in pixels.
    pub distort_px: f64,
}

/// Sky reflection settings of a water layer.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct Reflection {
    /// Reflection strength at the far edge, 0 to 1.
    pub fresnel_far: f64,
    /// Reflection strength at the near edge, 0 to 1.
    pub fresnel_near: f64,
    /// Streaks mirroring light sources.
    #[serde(default)]
    pub columns: Vec<ReflectionColumn>,
}

/// A drop that falls onto the water and makes ripples.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct WaterDrop {
    /// Impact x (internal pixels).
    pub x: f64,
    /// Impact y (internal pixels).
    pub y: f64,
    /// Time of impact in seconds.
    pub t_impact: f64,
    /// y the drop starts falling from.
    pub fall_from_y: f64,
    /// Fall duration in seconds.
    pub fall_time_s: f64,
    /// Ripple radius in pixels.
    pub radius_px: f64,
    /// Ripple depth, 0 to 1.
    pub strength: f64,
}

/// Particles thrown up by every drop impact.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct Splash {
    /// Particles per impact.
    pub particles: u32,
    /// `[min, max]` launch speed in pixels per second.
    pub speed_px_s: [f64; 2],
    /// Gravity in pixels per second squared.
    pub gravity_px_s2: f64,
    /// Particle lifetime in seconds.
    pub life_s: f64,
    /// Particle colour.
    pub color: Color,
}

/// `water` layer: simulated surface between `y0` and `y1`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct Water {
    /// Unique layer id.
    pub id: String,
    /// Top edge (internal pixels).
    pub y0: f64,
    /// Bottom edge (internal pixels).
    pub y1: f64,
    /// Base colour at the top edge.
    pub color_far: Color,
    /// Base colour at the bottom edge.
    pub color_near: Color,
    /// Wave simulation.
    pub sim: WaterSim,
    /// Reflection settings.
    pub reflection: Reflection,
    /// Drops, each with its impact time.
    #[serde(default)]
    pub drops: Vec<WaterDrop>,
    /// Colour of falling drops.
    pub drop_color: Color,
    /// Splash particles, if any.
    #[serde(default)]
    pub splash: Option<Splash>,
    /// Dither the lit result: the lit colour is quantised by ordered dithering (a Bayer 4x4 in
    /// world space) between the two nearest palette colours instead of the single nearest one, so a
    /// light falloff reads as a smooth dithered gradient rather than concentric bands. Defaults to
    /// false. Only has an effect in a scene with lights.
    #[serde(default)]
    pub lit_dither: bool,
    /// Atmospheric depth, 0 (near, the default) to 1 (far). After lighting, the layer's colour
    /// moves toward the scene `atmosphere` colour by `atmosphere.strength * depth`. Additive
    /// layers (`stars`, a disc `halo`) fade by the same factor instead.
    #[serde(default)]
    pub depth: f64,
    /// Second at which the layer appears, 0 or more and below `end_s`. Defaults to 0 (the clip
    /// start). The layer is hidden outside `start_s..end_s`; with `canvas.loop` the window is read
    /// modulo `duration_s`. A hidden layer keeps simulating (water, fire, cloth and particles run
    /// the whole clip), so it shows up already warmed up and the loop stays perfect.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub start_s: Option<f64>,
    /// Second at which the layer disappears (exclusive), above `start_s` and at most
    /// `canvas.duration_s`. Defaults to the clip end.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub end_s: Option<f64>,
    /// Seconds over which the layer dissolves in after `start_s` and out before `end_s`, as a
    /// world-stable Bayer-8 dither (each pixel shows the layer or what is behind it, so every pixel
    /// stays a palette colour). Only a bound inside the clip fades; at most half the window.
    /// A layer fading out and another fading in over the same seconds dissolve into each other
    /// pixel for pixel. Defaults to 0 (a cut).
    #[serde(default, skip_serializing_if = "crate::timeline::is_zero")]
    pub fade_s: f64,
    /// Opacity 0 to 1, or keyframes `[{"t": 0, "v": 0}, {"t": 2, "v": 1, "ease": "ease_in_out"}]`
    /// (interpolated like rig keyframes: held outside the keys, wrapped with `canvas.loop`). Drawn
    /// as a world-stable Bayer-8 dither of the layer over what is behind it, times the window fade.
    /// Defaults to 1.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub opacity: Option<crate::timeline::Opacity>,
}

/// Evenly spaced 1 px gaps drawn inside a rect (plank seams).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct RectGaps {
    /// Distance between gap columns in pixels.
    pub every_px: u32,
    /// Gap colour.
    pub color: Color,
}

/// `rect` layer: filled rectangle covering `x0..x1`, `y0..y1`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct Rect {
    /// Unique layer id.
    pub id: String,
    /// Left edge (internal pixels).
    pub x0: f64,
    /// Top edge (internal pixels).
    pub y0: f64,
    /// Right edge, exclusive.
    pub x1: f64,
    /// Bottom edge, exclusive.
    pub y1: f64,
    /// Fill colour.
    pub color: Color,
    /// Colour of the top row, if different.
    #[serde(default)]
    pub edge_color: Option<Color>,
    /// Vertical gap columns, if any.
    #[serde(default)]
    pub gaps: Option<RectGaps>,
    /// Whether lights affect this rect. Defaults to false (emissive).
    #[serde(default)]
    pub lit: bool,
    /// Whether this rect blocks shadow-casting lights. Defaults to false.
    #[serde(default)]
    pub occludes_light: bool,
    /// Dither the lit result: the lit colour is quantised by ordered dithering (a Bayer 4x4 in
    /// world space) between the two nearest palette colours instead of the single nearest one, so a
    /// light falloff reads as a smooth dithered gradient rather than concentric bands. Defaults to
    /// false. Only has an effect in a scene with lights.
    #[serde(default)]
    pub lit_dither: bool,
    /// y (internal pixels) where this object meets the water. When set, the first `water` layer
    /// mirrors the lit object about that line into its reflection, displaced by the ripple normal
    /// and mixed in by the Fresnel factor. Leave unset for an object the water should not reflect.
    #[serde(default)]
    pub reflect_base_y: Option<f64>,
    /// Atmospheric depth, 0 (near, the default) to 1 (far). After lighting, the layer's colour
    /// moves toward the scene `atmosphere` colour by `atmosphere.strength * depth`. Additive
    /// layers (`stars`, a disc `halo`) fade by the same factor instead.
    #[serde(default)]
    pub depth: f64,
    /// Second at which the layer appears, 0 or more and below `end_s`. Defaults to 0 (the clip
    /// start). The layer is hidden outside `start_s..end_s`; with `canvas.loop` the window is read
    /// modulo `duration_s`. A hidden layer keeps simulating (water, fire, cloth and particles run
    /// the whole clip), so it shows up already warmed up and the loop stays perfect.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub start_s: Option<f64>,
    /// Second at which the layer disappears (exclusive), above `start_s` and at most
    /// `canvas.duration_s`. Defaults to the clip end.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub end_s: Option<f64>,
    /// Seconds over which the layer dissolves in after `start_s` and out before `end_s`, as a
    /// world-stable Bayer-8 dither (each pixel shows the layer or what is behind it, so every pixel
    /// stays a palette colour). Only a bound inside the clip fades; at most half the window.
    /// A layer fading out and another fading in over the same seconds dissolve into each other
    /// pixel for pixel. Defaults to 0 (a cut).
    #[serde(default, skip_serializing_if = "crate::timeline::is_zero")]
    pub fade_s: f64,
    /// Opacity 0 to 1, or keyframes `[{"t": 0, "v": 0}, {"t": 2, "v": 1, "ease": "ease_in_out"}]`
    /// (interpolated like rig keyframes: held outside the keys, wrapped with `canvas.loop`). Drawn
    /// as a world-stable Bayer-8 dither of the layer over what is behind it, times the window fade.
    /// Defaults to 1.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub opacity: Option<crate::timeline::Opacity>,
}

/// Which point of the sprite grid sits on the instance position.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum Anchor {
    /// Top-left cell of the grid.
    TopLeft,
    /// Bottom-left cell of the grid.
    BottomLeft,
    /// Centre of the grid.
    Center,
}

/// Breathing motion: a block of rows moves up and down.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct Breath {
    /// Inclusive `[first, last]` rows that move, counted in the rows the author wrote (the
    /// sprite's `grid`, or the composite of its `parts`): an `outline`'s extra top row is not
    /// counted, and a range touching the first or last authored row also moves the outline row
    /// beyond it.
    pub rows: [u32; 2],
    /// Maximum displacement in pixels.
    pub amplitude_px: f64,
    /// Seconds per breath.
    pub period_s: f64,
    /// Motion curve. Only `sine` exists in v0 (the default).
    #[serde(default = "default_shape")]
    pub shape: BreathShape,
}

fn default_shape() -> BreathShape {
    BreathShape::Sine
}

/// Motion curve of a breath.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum BreathShape {
    /// Smooth sine motion.
    Sine,
}

/// `sprite_instance` layer: places a sprite on the canvas.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct SpriteInstance {
    /// Unique layer id.
    pub id: String,
    /// Id of an entry of the scene's `sprites`.
    pub sprite: String,
    /// Anchor x (internal pixels).
    pub x: f64,
    /// Anchor y (internal pixels).
    pub y: f64,
    /// Which grid point sits on (x, y). Defaults to `bottom_left`.
    #[serde(default = "default_anchor")]
    pub anchor: Anchor,
    /// Optional breathing animation. It composes with the rig: the rows of the posed sprite move.
    #[serde(default)]
    pub breath: Option<Breath>,
    /// Procedural motions on the sprite's `bones` (sway, bob, twitch, follow, weight_shift); the
    /// ones on the same bone add up. The sprite needs `bones`. With `canvas.loop` the periods
    /// snap to the clip like `breath.period_s`. See "Rig and motion" in the scene semantics.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub motions: Vec<Motion>,
    /// Keyframe tracks on the sprite's `bones`, added to the motions. With `canvas.loop` a track
    /// wraps from its last key to its first.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub keyframes: Vec<Track>,
    /// Which variant of a part's `variants` is shown over time (blink, lick), one track per part.
    /// Step-wise, no interpolation; the part needs no bone. With `canvas.loop` the last key holds
    /// across the clip's end until the first key. See "Rig and motion" in the scene semantics.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub variant_tracks: Vec<VariantTrack>,
    /// Whether lights affect this sprite. Defaults to true when the scene has any light.
    #[serde(default)]
    pub lit: Option<bool>,
    /// Per-pixel normals used by lights. Defaults to `flat`.
    #[serde(default)]
    pub normals: Normals,
    /// Optional rim light on the sprite's edge pixels, from point lights.
    #[serde(default)]
    pub rim: Option<Rim>,
    /// Dither the lit result: the lit colour is quantised by ordered dithering (a Bayer 4x4 in
    /// world space) between the two nearest palette colours instead of the single nearest one, so a
    /// light falloff reads as a smooth dithered gradient rather than concentric bands. Defaults to
    /// false. Only has an effect in a scene with lights.
    #[serde(default)]
    pub lit_dither: bool,
    /// y (internal pixels) where this object meets the water. When set, the first `water` layer
    /// mirrors the lit object about that line into its reflection, displaced by the ripple normal
    /// and mixed in by the Fresnel factor. Leave unset for an object the water should not reflect.
    #[serde(default)]
    pub reflect_base_y: Option<f64>,
    /// Atmospheric depth, 0 (near, the default) to 1 (far). After lighting, the layer's colour
    /// moves toward the scene `atmosphere` colour by `atmosphere.strength * depth`. Additive
    /// layers (`stars`, a disc `halo`) fade by the same factor instead.
    #[serde(default)]
    pub depth: f64,
    /// Second at which the layer appears, 0 or more and below `end_s`. Defaults to 0 (the clip
    /// start). The layer is hidden outside `start_s..end_s`; with `canvas.loop` the window is read
    /// modulo `duration_s`. A hidden layer keeps simulating (water, fire, cloth and particles run
    /// the whole clip), so it shows up already warmed up and the loop stays perfect.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub start_s: Option<f64>,
    /// Second at which the layer disappears (exclusive), above `start_s` and at most
    /// `canvas.duration_s`. Defaults to the clip end.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub end_s: Option<f64>,
    /// Seconds over which the layer dissolves in after `start_s` and out before `end_s`, as a
    /// world-stable Bayer-8 dither (each pixel shows the layer or what is behind it, so every pixel
    /// stays a palette colour). Only a bound inside the clip fades; at most half the window.
    /// A layer fading out and another fading in over the same seconds dissolve into each other
    /// pixel for pixel. Defaults to 0 (a cut).
    #[serde(default, skip_serializing_if = "crate::timeline::is_zero")]
    pub fade_s: f64,
    /// Opacity 0 to 1, or keyframes `[{"t": 0, "v": 0}, {"t": 2, "v": 1, "ease": "ease_in_out"}]`
    /// (interpolated like rig keyframes: held outside the keys, wrapped with `canvas.loop`). Drawn
    /// as a world-stable Bayer-8 dither of the layer over what is behind it, times the window fade.
    /// Defaults to 1.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub opacity: Option<crate::timeline::Opacity>,
}

/// How a sprite's per-pixel normals are derived.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum Normals {
    /// Every pixel faces the viewer, normal `(0, 0, 1)`.
    #[default]
    Flat,
    /// Pixels near the sprite's alpha edge tilt outward, up to 3 px deep, like a rounded bevel.
    Bevel,
    /// Rounded across the whole silhouette: the normals follow an ellipsoid fitted to the sprite's
    /// opaque cells, so one side faces left and the other right, whatever the sprite's size.
    Dome,
}

/// Rim light of a sprite instance: edge pixels facing a point light glow.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct Rim {
    /// Rim colour.
    pub color: Color,
    /// Strength, 0 to 1. Added as `color * strength * max(0, edge_normal . to_light) * falloff`.
    pub strength: f64,
}

fn default_anchor() -> Anchor {
    Anchor::BottomLeft
}

/// A light. The `type` field selects the variant.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum Light {
    /// Uniform light on every lit surface.
    Ambient(Ambient),
    /// Parallel light with a direction; lights a surface by `max(0, normal . dir)`.
    Directional(Directional),
    /// Light with a position and falloff, optionally flickering and casting shadows.
    Point(Point),
}

impl Light {
    /// The light's unique id.
    pub fn id(&self) -> &str {
        match self {
            Light::Ambient(l) => &l.id,
            Light::Directional(l) => &l.id,
            Light::Point(l) => &l.id,
        }
    }
}

/// `ambient` light.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct Ambient {
    /// Unique light id.
    pub id: String,
    /// Light colour.
    pub color: Color,
    /// Strength, 0 to 1.
    pub strength: f64,
    /// Second at which the light switches on, 0 or more and below `end_s`. Defaults to 0. Outside
    /// `start_s..end_s` the light is off (read modulo `duration_s` with `canvas.loop`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub start_s: Option<f64>,
    /// Second at which the light switches off (exclusive), at most `canvas.duration_s`. Defaults to
    /// the clip end.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub end_s: Option<f64>,
    /// Seconds over which the light ramps up after `start_s` and down before `end_s` (its
    /// strength or intensity times a linear ramp). Only a bound inside the clip ramps; at most half
    /// the window. Defaults to 0 (a switch).
    #[serde(default, skip_serializing_if = "crate::timeline::is_zero")]
    pub fade_s: f64,
}

/// `directional` light.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct Directional {
    /// Unique light id.
    pub id: String,
    /// Direction towards the light `[x, y, z]`, z pointing at the viewer.
    pub dir: [f64; 3],
    /// Light colour.
    pub color: Color,
    /// Strength, 0 to 1.
    pub strength: f64,
    /// Second at which the light switches on, 0 or more and below `end_s`. Defaults to 0. Outside
    /// `start_s..end_s` the light is off (read modulo `duration_s` with `canvas.loop`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub start_s: Option<f64>,
    /// Second at which the light switches off (exclusive), at most `canvas.duration_s`. Defaults to
    /// the clip end.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub end_s: Option<f64>,
    /// Seconds over which the light ramps up after `start_s` and down before `end_s` (its
    /// strength or intensity times a linear ramp). Only a bound inside the clip ramps; at most half
    /// the window. Defaults to 0 (a switch).
    #[serde(default, skip_serializing_if = "crate::timeline::is_zero")]
    pub fade_s: f64,
}

/// Sinusoidal intensity modulation of a point light.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct Flicker {
    /// Amplitude relative to the intensity.
    pub amp: f64,
    /// Frequency in Hz, 0 or more.
    pub hz: f64,
    /// Phase in radians.
    pub phase: f64,
}

/// `point` light.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct Point {
    /// Unique light id. Water reflection columns can use it as `source`.
    pub id: String,
    /// Position x (internal pixels).
    pub x: f64,
    /// Position y (internal pixels).
    pub y: f64,
    /// Light colour.
    pub color: Color,
    /// Falloff radius in pixels, greater than 0. The light reaches a surface pixel at distance `d`
    /// as `color * intensity * (1 - d/radius)^2 * max(0, n . L)`, where `L` points from the pixel
    /// to the light, which floats 12 px in front of the canvas so that flat surfaces are lit.
    pub radius: f64,
    /// Intensity multiplier, 0 or more.
    pub intensity: f64,
    /// Flicker terms summed onto the intensity.
    #[serde(default)]
    pub flicker: Vec<Flicker>,
    /// Whether `occludes_light` shapes block this light. A shadowed pixel is found by marching
    /// 1 px at a time toward the light. Defaults to false.
    #[serde(default)]
    pub casts_shadows: bool,
    /// Fraction of the light that remains inside a shadow, 0 (black) to 1 (no shadow). Only used
    /// with `casts_shadows`. Defaults to 0.15.
    #[serde(default = "default_shadow_strength")]
    pub shadow_strength: f64,
    /// Height of the light in front of the canvas, in pixels. A flat surface at distance `d` is lit
    /// by `n.L = height / sqrt(d^2 + height^2)`, so a taller light reaches flat surfaces (and a
    /// sprite's flat faces) much further away. Defaults to 12.
    #[serde(default = "default_light_height")]
    pub height_px: f64,
    /// Id of a `fire` layer that drives this light. The light's intensity each frame becomes
    /// `intensity * (1 + flicker) * heat`, where `heat` is the fire simulation's normalised heat in
    /// its lower region, computed on the GPU the same frame (about 1 for a healthy fire, 0 for a
    /// dead one). Optional.
    #[serde(default)]
    pub driven_by: Option<String>,
    /// Second at which the light switches on, 0 or more and below `end_s`. Defaults to 0. Outside
    /// `start_s..end_s` the light is off (read modulo `duration_s` with `canvas.loop`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub start_s: Option<f64>,
    /// Second at which the light switches off (exclusive), at most `canvas.duration_s`. Defaults to
    /// the clip end.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub end_s: Option<f64>,
    /// Seconds over which the light ramps up after `start_s` and down before `end_s` (its
    /// strength or intensity times a linear ramp). Only a bound inside the clip ramps; at most half
    /// the window. Defaults to 0 (a switch).
    #[serde(default, skip_serializing_if = "crate::timeline::is_zero")]
    pub fade_s: f64,
}

fn default_light_height() -> f64 {
    12.0
}

fn default_shadow_strength() -> f64 {
    0.15
}

/// One overlay, composited over the finished pixel art. The `type` field selects the variant.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum Overlay {
    /// Wrapped, centred text in the bundled pixel font.
    Text(TextOverlay),
    /// A hook title: big outlined text on a backing box that enters with an animation.
    Hook(HookOverlay),
}

impl Overlay {
    /// The overlay's unique id.
    pub fn id(&self) -> &str {
        match self {
            Overlay::Text(o) => &o.id,
            Overlay::Hook(o) => &o.id,
        }
    }
}

/// How a `hook` overlay enters.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum Entrance {
    /// Scales up from nothing with a small overshoot.
    #[default]
    Pop,
    /// Drops in from twice its size and lands with a short shake.
    Slam,
    /// Letters appear one by one.
    Typewriter,
    /// Slides in from the left edge.
    Slide,
}

impl Entrance {
    pub const ALL: [Entrance; 4] = [
        Entrance::Pop,
        Entrance::Slam,
        Entrance::Typewriter,
        Entrance::Slide,
    ];

    pub fn name(self) -> &'static str {
        match self {
            Entrance::Pop => "pop",
            Entrance::Slam => "slam",
            Entrance::Typewriter => "typewriter",
            Entrance::Slide => "slide",
        }
    }
}

/// `hook` overlay: the title that has to stop the scroll in the first seconds. Coordinates are in
/// the 1080x1920 output; the text wraps inside the same 840 px column as `text`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct HookOverlay {
    /// Unique id across layers and overlays.
    pub id: String,
    /// Text to show; must not be empty.
    pub text: String,
    /// Output y of the block's centre, 0 to 1920.
    pub y_px: f64,
    /// Font size in output pixels, 48 to 160.
    pub size_px: u32,
    /// Text colour as `#rrggbb` (need not be in the palette).
    pub color: String,
    /// Hard pixel outline colour as `#rrggbb`. Defaults to black.
    #[serde(default = "default_outline")]
    pub outline: String,
    /// Backing box colour as `#rrggbb`, or `null` for no box. Defaults to black.
    #[serde(default = "default_backing")]
    pub backing: Option<String>,
    /// Backing box opacity from 0 to 1. Defaults to 0.6.
    #[serde(default = "default_backing_opacity")]
    pub backing_opacity: f64,
    /// Entrance animation. Defaults to `pop`.
    #[serde(default)]
    pub entrance: Entrance,
    /// Time the entrance starts (seconds).
    pub start_s: f64,
    /// Time the hook has finished fading out (seconds); `start_s < end_s <= duration_s`.
    pub end_s: f64,
}

fn default_outline() -> String {
    "#000000".to_string()
}

#[allow(clippy::unnecessary_wraps)]
fn default_backing() -> Option<String> {
    Some("#000000".to_string())
}

fn default_backing_opacity() -> f64 {
    0.6
}

/// `text` overlay. Coordinates are in the 1080x1920 output, not the internal canvas. The text wraps
/// inside an 840 px column (120 px side margins).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct TextOverlay {
    /// Unique id across layers and overlays.
    pub id: String,
    /// Text to show; must not be empty.
    pub text: String,
    /// Output y of the text block's centre, 0 to 1920.
    pub y_px: f64,
    /// Font size in output pixels, 24 to 120.
    pub size_px: u32,
    /// Text colour as `#rrggbb`. Overlays sit above the pixel art, so any hex value is allowed: it
    /// does NOT have to be in the palette.
    pub color: String,
    /// Opacity from 0 to 1. Defaults to 1.
    #[serde(default = "default_opacity")]
    pub opacity: f64,
    /// Soft drop shadow behind the text. Defaults to true.
    #[serde(default = "default_shadow")]
    pub shadow: bool,
    /// Time the text starts fading in (seconds).
    pub start_s: f64,
    /// Time the text has finished fading out (seconds); `start_s < end_s <= duration_s`.
    pub end_s: f64,
}

fn default_opacity() -> f64 {
    1.0
}

fn default_shadow() -> bool {
    true
}

/// Wind acting on particles and cloth: an acceleration along x with an optional sine gust.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct Wind {
    /// Steady acceleration along x in pixels per second squared; negative blows left. Defaults to 0.
    #[serde(default)]
    pub accel_px_s2: f64,
    /// Gust amplitude as a fraction of `accel_px_s2`: the acceleration is
    /// `accel * (1 + gust * sin(2 pi gust_hz t + phase))`. Defaults to 0.
    #[serde(default)]
    pub gust: f64,
    /// Gust frequency in Hz, 0 or more. In a loop it snaps to the nearest multiple of
    /// `1 / duration_s` (a `scene.loop.snapped` warning). Defaults to 0.
    #[serde(default)]
    pub gust_hz: f64,
    /// Gust phase in radians. Defaults to 0.
    #[serde(default)]
    pub phase: f64,
}

/// What a particle emitter throws; each kind fills every optional field with a preset.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum ParticleKind {
    /// Slow glowing specks that drift up and flicker out (rate 40, life 1.5 to 3 s, rising 14 to 34 px/s).
    Embers,
    /// Fast short-lived specks that arc and fall (rate 25, life 0.4 to 1 s, gravity 160).
    Sparks,
    /// Streaks falling fast and slanting left (rate 220, life 0.5 to 0.8 s, 260 to 320 px/s, 5 px trail).
    Rain,
    /// Flakes drifting down and swaying (rate 60, life 4 to 7 s, 14 to 30 px/s, 2 px).
    Snow,
}

/// Where new particles appear. The `shape` field selects the variant.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(tag = "shape", rename_all = "snake_case")]
pub enum Emitter {
    /// Every particle starts at one point.
    Point(PointEmitter),
    /// Particles start at random points of a line segment.
    Line(LineEmitter),
    /// Particles start at random points of a rectangle.
    Rect(RectEmitter),
}

/// `point` emitter.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct PointEmitter {
    /// x (internal pixels).
    pub x: f64,
    /// y (internal pixels).
    pub y: f64,
}

/// `line` emitter from `(x0, y0)` to `(x1, y1)`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct LineEmitter {
    /// Start x.
    pub x0: f64,
    /// Start y.
    pub y0: f64,
    /// End x.
    pub x1: f64,
    /// End y.
    pub y1: f64,
}

/// `rect` emitter covering `x0..x1`, `y0..y1`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct RectEmitter {
    /// Left edge.
    pub x0: f64,
    /// Top edge.
    pub y0: f64,
    /// Right edge.
    pub x1: f64,
    /// Bottom edge.
    pub y1: f64,
}

/// `particles` layer. Particle `i` of the emitter lives on a fixed cycle, so its state is a closed
/// form of time: no GPU state, exact random access to any frame and, in a loop, a period that fits
/// `duration_s`. Only `kind`, `emitter` and `ramp` are required; every other field overrides the
/// preset of `kind`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct Particles {
    /// Unique layer id.
    pub id: String,
    /// Preset: `embers`, `sparks`, `rain` or `snow`.
    pub kind: ParticleKind,
    /// Where particles are born.
    pub emitter: Emitter,
    /// Palette colours over a particle's life, from birth to death (1 to 8 colours). The colour at
    /// life fraction `q` is `ramp[floor(q * len)]`.
    pub ramp: Vec<Color>,
    /// Particles born per second. Overrides the preset. `rate * life_max` must stay at or below
    /// 2048 (`scene.particles.count`).
    #[serde(default)]
    pub rate_per_s: Option<f64>,
    /// `[min, max]` lifetime in seconds. Overrides the preset.
    #[serde(default)]
    pub life_s: Option<[f64; 2]>,
    /// `[min, max]` initial x velocity in pixels per second. Overrides the preset.
    #[serde(default)]
    pub vx_px_s: Option<[f64; 2]>,
    /// `[min, max]` initial y velocity in pixels per second (negative is up). Overrides the preset.
    #[serde(default)]
    pub vy_px_s: Option<[f64; 2]>,
    /// Gravity in pixels per second squared (negative rises). Overrides the preset.
    #[serde(default)]
    pub gravity_px_s2: Option<f64>,
    /// Linear drag per second on the initial velocity and gravity, 0 or more. Overrides the preset.
    #[serde(default)]
    pub drag_per_s: Option<f64>,
    /// Wind: an acceleration along x that drag does not damp. Overrides the preset (none).
    #[serde(default)]
    pub wind: Option<Wind>,
    /// Particle size in pixels, 1 or 2. Overrides the preset.
    #[serde(default)]
    pub size_px: Option<u32>,
    /// Whether particles ignore the lights (true) or are lit like a flat surface (false).
    /// Overrides the preset: true for embers and sparks, false for rain and snow.
    #[serde(default)]
    pub emissive: Option<bool>,
    /// Length of the streak behind each particle, in pixels along its velocity. Overrides the
    /// preset (5 for rain, 0 otherwise).
    #[serde(default)]
    pub trail_px: Option<u32>,
    /// A particle that falls to this y dies there. Optional.
    #[serde(default)]
    pub ground_y: Option<f64>,
    /// Atmospheric depth, 0 (near, the default) to 1 (far). After lighting, the layer's colour
    /// moves toward the scene `atmosphere` colour by `atmosphere.strength * depth`.
    #[serde(default)]
    pub depth: f64,
    /// Second at which the layer appears, 0 or more and below `end_s`. Defaults to 0 (the clip
    /// start). The layer is hidden outside `start_s..end_s`; with `canvas.loop` the window is read
    /// modulo `duration_s`. A hidden layer keeps simulating (water, fire, cloth and particles run
    /// the whole clip), so it shows up already warmed up and the loop stays perfect.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub start_s: Option<f64>,
    /// Second at which the layer disappears (exclusive), above `start_s` and at most
    /// `canvas.duration_s`. Defaults to the clip end.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub end_s: Option<f64>,
    /// Seconds over which the layer dissolves in after `start_s` and out before `end_s`, as a
    /// world-stable Bayer-8 dither (each pixel shows the layer or what is behind it, so every pixel
    /// stays a palette colour). Only a bound inside the clip fades; at most half the window.
    /// A layer fading out and another fading in over the same seconds dissolve into each other
    /// pixel for pixel. Defaults to 0 (a cut).
    #[serde(default, skip_serializing_if = "crate::timeline::is_zero")]
    pub fade_s: f64,
    /// Opacity 0 to 1, or keyframes `[{"t": 0, "v": 0}, {"t": 2, "v": 1, "ease": "ease_in_out"}]`
    /// (interpolated like rig keyframes: held outside the keys, wrapped with `canvas.loop`). Drawn
    /// as a world-stable Bayer-8 dither of the layer over what is behind it, times the window fade.
    /// Defaults to 1.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub opacity: Option<crate::timeline::Opacity>,
}

/// Where a fire's fuel burns: a strip at the base of its region.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct FuelSource {
    /// Centre x of the fuel strip (internal pixels, inside the fire's region).
    pub x: f64,
    /// Half width of the strip in pixels.
    pub half_width_px: f64,
    /// Fuel temperature, 0 (dead fire) to 2. About 1 burns like a campfire.
    pub strength: f64,
    /// Deterministic noise on the fuel and its sideways wobble, 0 (steady) to 1. Defaults to 0.5.
    #[serde(default = "default_jitter")]
    pub jitter: f64,
}

fn default_jitter() -> f64 {
    0.5
}

/// Smoke of a fire: it forms where the flame cools and rises, lit by the scene lights.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct Smoke {
    /// Palette colours by smoke density, thin to dense (1 to 6 colours).
    pub colors: Vec<Color>,
    /// Highest opacity over the background, 0 to 1. Defaults to 0.75.
    #[serde(default = "default_smoke_opacity")]
    pub opacity: f64,
    /// Smoke made per unit of heat lost, 0 or more. Defaults to 0.35.
    #[serde(default = "default_smoke_amount")]
    pub amount: f64,
    /// Pixels above the bottom of the fire's region (its fuel base) below which no smoke shows;
    /// the smoke fades in over the next half of that distance. A plume that starts above the
    /// flame reads as smoke, one that hugs the flame's foot muddies it. 0, the default, shows
    /// smoke everywhere it forms.
    #[serde(default)]
    pub start_px: f64,
    /// Resolution of the smoke density relative to the fluid grid, 1 to 4. Above 1 the density
    /// lives on its own finer grid (`detail` times the cells each way), advected by the fluid
    /// velocity plus `turbulence_px_s`, so it keeps wisps and holes the fluid grid cannot. 1, the
    /// default, keeps the density on the fluid grid and ignores the other fields below.
    #[serde(default = "default_smoke_detail")]
    pub detail: u32,
    /// Speed in px/s of the curl-noise turbulence that curls the plume into wisps (it grows with
    /// height above the fuel), 0 to 400. Needs `detail` above 1. Defaults to 0.
    #[serde(default)]
    pub turbulence_px_s: f64,
    /// Size in px of the largest turbulent eddies, 2 or more. Defaults to 14.
    #[serde(default = "default_smoke_scale")]
    pub turbulence_scale_px: f64,
    /// Sideways drift in px/s (positive to the right) that grows from nothing at the fuel base to
    /// its full value at the top of the region, -400 to 400. Defaults to 0.
    #[serde(default)]
    pub wind_px_s: f64,
    /// Smoke density lost per second as a fraction, 0 or more. Defaults to 1.
    #[serde(default = "default_smoke_dissipation")]
    pub dissipation_per_s: f64,
    /// Extra dissipation per second reached at the top of the region and growing with the square of
    /// the height above the fuel, 0 or more: the plume thins out as it rises. Defaults to 0.
    #[serde(default)]
    pub top_dissipation_per_s: f64,
    /// Raggedness, 0 to 1: noise that eats holes and ragged edges into the density (and breaks the
    /// puffs it is born in). Defaults to 0.
    #[serde(default)]
    pub ragged: f64,
    /// Self-shadow, 0 to 1: how much the density between a pixel and the directional light darkens
    /// it, so the top of the plume is lighter than its underside. Defaults to 0.
    #[serde(default)]
    pub self_shadow: f64,
    /// Warm tint of the smoke near the flame (the fire's glow on it); with `warm_px` and
    /// `warm_strength`. No tint when absent.
    #[serde(default)]
    pub warm_color: Option<Color>,
    /// Distance in px from the fuel over which the warm tint fades out, above 0. Defaults to 50.
    #[serde(default = "default_smoke_warm_px")]
    pub warm_px: f64,
    /// Strongest mix toward `warm_color`, 0 to 1. Defaults to 0.3.
    #[serde(default = "default_smoke_warm_strength")]
    pub warm_strength: f64,
    /// Ordered dithering (Bayer 8, world-stable) of the smoke's coverage and shade between the
    /// palette colours, so it fades into the background without flat bands. Defaults to false.
    #[serde(default)]
    pub dither: bool,
}

fn default_smoke_detail() -> u32 {
    1
}

fn default_smoke_scale() -> f64 {
    14.0
}

fn default_smoke_dissipation() -> f64 {
    1.0
}

fn default_smoke_warm_px() -> f64 {
    50.0
}

fn default_smoke_warm_strength() -> f64 {
    0.3
}

fn default_smoke_opacity() -> f64 {
    0.75
}

fn default_smoke_amount() -> f64 {
    0.35
}

/// `fire` layer: a stable-fluids (Stam) simulation of velocity, temperature and smoke density on a
/// `grid` of cells over the rectangle `x0..x1`, `y0..y1`. Each frame runs 2 steps: fuel and noise
/// at the base, buoyancy, vorticity confinement and drag, semi-Lagrangian advection, 2 Jacobi
/// diffusion iterations, a 16-iteration Jacobi pressure projection (open on top and on the sides,
/// closed below), then temperature and smoke advection with cooling. Temperature maps to `ramp`,
/// smoke density to `smoke`. Make the region taller than the flame so the smoke has room to rise.
/// A clip that does not loop starts with the fire already burning: the simulation runs 6 s
/// before frame 0.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct Fire {
    /// Unique layer id. A point light can name it in `driven_by`.
    pub id: String,
    /// Left edge of the region (internal pixels).
    pub x0: f64,
    /// Top edge of the region.
    pub y0: f64,
    /// Right edge of the region.
    pub x1: f64,
    /// Bottom edge of the region; the fuel burns just above it.
    pub y1: f64,
    /// Simulation cells `[width, height]`, each 8 to 128. Defaults to `[64, 96]`.
    #[serde(default = "default_fire_grid")]
    pub grid: [u32; 2],
    /// Fuel strip at the base.
    pub source: FuelSource,
    /// Palette colours by temperature, cool to hot (2 to 8 colours); a cell shows
    /// `ramp[floor(t * len)]` once its temperature is above 0.08.
    pub ramp: Vec<Color>,
    /// Smoke, if any.
    #[serde(default)]
    pub smoke: Option<Smoke>,
    /// Upward acceleration per unit of temperature in cells per second squared. Defaults to 60.
    #[serde(default = "default_buoyancy")]
    pub buoyancy: f64,
    /// Vorticity confinement strength, 0 or more. Defaults to 2.
    #[serde(default = "default_vorticity")]
    pub vorticity: f64,
    /// Temperature lost per second, as a fraction, 0 or more. Defaults to 2.2.
    #[serde(default = "default_cooling")]
    pub cooling_per_s: f64,
    /// Air drag: the fraction of velocity lost per second, 0 or more. It bounds the plume's speed so
    /// the flame reaches its steady shape within a second or two. Defaults to 1.5.
    #[serde(default = "default_fire_drag")]
    pub drag_per_s: f64,
    /// Velocity diffusion in cells squared per second, 0 or more. Defaults to 0.4.
    #[serde(default = "default_viscosity")]
    pub viscosity: f64,
    /// Temperature below which a cell shows no flame, 0 to 1. The `ramp` still spreads over
    /// temperatures 0 to 1, so raising this drops the coolest ramp colours: the flame ends at a
    /// hotter, sharper edge instead of fading into a long dark fringe. Defaults to 0.08.
    #[serde(default = "default_flame_min")]
    pub flame_min: f64,
    /// Licking tongues, 0 to 2: how far a scrolling noise tears the flame's outline (it moves the
    /// temperature each pixel reads by up to `lick / 2`, fading to nothing where there is no heat
    /// and weaker in the hot core, so the tips break into tongues while the core stays solid). 0, the default, draws the smooth field.
    #[serde(default)]
    pub lick: f64,
    /// Atmospheric depth, 0 (near, the default) to 1 (far).
    #[serde(default)]
    pub depth: f64,
    /// Second at which the layer appears, 0 or more and below `end_s`. Defaults to 0 (the clip
    /// start). The layer is hidden outside `start_s..end_s`; with `canvas.loop` the window is read
    /// modulo `duration_s`. A hidden layer keeps simulating (water, fire, cloth and particles run
    /// the whole clip), so it shows up already warmed up and the loop stays perfect.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub start_s: Option<f64>,
    /// Second at which the layer disappears (exclusive), above `start_s` and at most
    /// `canvas.duration_s`. Defaults to the clip end.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub end_s: Option<f64>,
    /// Seconds over which the layer dissolves in after `start_s` and out before `end_s`, as a
    /// world-stable Bayer-8 dither (each pixel shows the layer or what is behind it, so every pixel
    /// stays a palette colour). Only a bound inside the clip fades; at most half the window.
    /// A layer fading out and another fading in over the same seconds dissolve into each other
    /// pixel for pixel. Defaults to 0 (a cut).
    #[serde(default, skip_serializing_if = "crate::timeline::is_zero")]
    pub fade_s: f64,
    /// Opacity 0 to 1, or keyframes `[{"t": 0, "v": 0}, {"t": 2, "v": 1, "ease": "ease_in_out"}]`
    /// (interpolated like rig keyframes: held outside the keys, wrapped with `canvas.loop`). Drawn
    /// as a world-stable Bayer-8 dither of the layer over what is behind it, times the window fade.
    /// Defaults to 1.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub opacity: Option<crate::timeline::Opacity>,
}

fn default_flame_min() -> f64 {
    0.08
}

fn default_fire_grid() -> [u32; 2] {
    [64, 96]
}

fn default_buoyancy() -> f64 {
    60.0
}

fn default_vorticity() -> f64 {
    2.0
}

fn default_cooling() -> f64 {
    2.2
}

fn default_fire_drag() -> f64 {
    1.5
}

fn default_viscosity() -> f64 {
    0.4
}

/// Which points of a cloth are nailed to the canvas.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum ClothPin {
    /// The whole top row: a banner or curtain.
    TopRow,
    /// The whole left column: a flag on a pole.
    LeftColumn,
    /// Top-left and top-right points: a cape on the shoulders, a sagging cloth.
    TopCorners,
    /// Only the top-left point.
    TopLeft,
    /// Only the top-right point.
    TopRight,
}

/// `cloth` layer: a grid of Verlet points joined by structural and shear distance constraints,
/// laid flat at rest from `(x, y)` to the right and down. It moves in 3D (z toward the viewer): wind
/// pushes along x and ripples along z, the quad normals come from the points' 3D positions and
/// the picture is the x-y projection, lit by the scene lights on whichever side faces the viewer.
/// Each of the sim's substeps per frame integrates, then relaxes the constraints 4 times (Jacobi).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct Cloth {
    /// Unique layer id.
    pub id: String,
    /// x of the top-left point at rest (internal pixels).
    pub x: f64,
    /// y of the top-left point at rest.
    pub y: f64,
    /// Points across, 2 to 16.
    pub cols: u32,
    /// Points down, 2 to 16.
    pub rows: u32,
    /// Distance between neighbouring points at rest, in pixels.
    pub spacing_px: f64,
    /// Which points are pinned.
    pub pin: ClothPin,
    /// Palette colours, one band per row group from top to bottom (1 to 8 colours).
    pub colors: Vec<Color>,
    /// Gravity in pixels per second squared. Defaults to 260.
    #[serde(default = "default_cloth_gravity")]
    pub gravity_px_s2: f64,
    /// Velocity damping per second, 0 or more. Defaults to 0.8.
    #[serde(default = "default_cloth_damping")]
    pub damping_per_s: f64,
    /// Constraint stiffness, above 0 up to 1. Defaults to 0.45.
    #[serde(default = "default_cloth_stiffness")]
    pub stiffness: f64,
    /// Wind along x (z ripples follow it). Optional.
    #[serde(default)]
    pub wind: Option<Wind>,
    /// Whether lights affect the cloth. Defaults to true when the scene has any light.
    #[serde(default)]
    pub lit: Option<bool>,
    /// Atmospheric depth, 0 (near, the default) to 1 (far).
    #[serde(default)]
    pub depth: f64,
    /// Second at which the layer appears, 0 or more and below `end_s`. Defaults to 0 (the clip
    /// start). The layer is hidden outside `start_s..end_s`; with `canvas.loop` the window is read
    /// modulo `duration_s`. A hidden layer keeps simulating (water, fire, cloth and particles run
    /// the whole clip), so it shows up already warmed up and the loop stays perfect.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub start_s: Option<f64>,
    /// Second at which the layer disappears (exclusive), above `start_s` and at most
    /// `canvas.duration_s`. Defaults to the clip end.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub end_s: Option<f64>,
    /// Seconds over which the layer dissolves in after `start_s` and out before `end_s`, as a
    /// world-stable Bayer-8 dither (each pixel shows the layer or what is behind it, so every pixel
    /// stays a palette colour). Only a bound inside the clip fades; at most half the window.
    /// A layer fading out and another fading in over the same seconds dissolve into each other
    /// pixel for pixel. Defaults to 0 (a cut).
    #[serde(default, skip_serializing_if = "crate::timeline::is_zero")]
    pub fade_s: f64,
    /// Opacity 0 to 1, or keyframes `[{"t": 0, "v": 0}, {"t": 2, "v": 1, "ease": "ease_in_out"}]`
    /// (interpolated like rig keyframes: held outside the keys, wrapped with `canvas.loop`). Drawn
    /// as a world-stable Bayer-8 dither of the layer over what is behind it, times the window fade.
    /// Defaults to 1.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub opacity: Option<crate::timeline::Opacity>,
}

fn default_cloth_gravity() -> f64 {
    260.0
}

fn default_cloth_damping() -> f64 {
    0.8
}

fn default_cloth_stiffness() -> f64 {
    0.45
}

/// Slow brightness flicker of the discs of a `bokeh` layer.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct BokehTwinkle {
    /// Depth of the flicker as a fraction of a disc's brightness, 0 to 1: the level is
    /// `brightness * (1 + amp * sin(2 pi hz t + phase))`.
    pub amp: f64,
    /// `[min, max]` frequency in Hz, each disc draws its own (0 or more). In a loop each snaps to a
    /// multiple of `1 / duration_s` (a `scene.loop.snapped` warning).
    pub hz_range: [f64; 2],
}

/// Slow circular drift of the discs of a `bokeh` layer.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct BokehDrift {
    /// Radius of each disc's circular drift in pixels, 0 to 32.
    pub amp_px: f64,
    /// Seconds per turn, above 0. In a loop it snaps so that a whole number of turns fits
    /// `duration_s` (a `scene.loop.snapped` warning).
    pub period_s: f64,
}

/// `bokeh` layer: `count` out-of-focus lights (a city seen through a lens that is not in focus).
/// Each disc has a position, radius, colour and brightness drawn from `seed`. A disc is solid in its
/// centre and fades toward its edge by ordered dithering (a Bayer 8x8 threshold fixed to the
/// canvas, so the pattern never crawls); there is no blur filter. Every disc adds its colour to what
/// is behind it in linear light, so overlapping discs add up. Optional twinkle and drift are
/// closed forms of time, periodic over `duration_s` in a loop.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct Bokeh {
    /// Unique layer id.
    pub id: String,
    /// Seed of the discs, independent of the scene seed.
    pub seed: u32,
    /// Number of discs, 1 to 256.
    pub count: u32,
    /// `[min, max]` x range disc centres are placed in (internal pixels).
    pub x_range: [f64; 2],
    /// `[min, max]` y range disc centres are placed in (internal pixels).
    pub y_range: [f64; 2],
    /// `[min, max]` disc radius in pixels, each at least 1.
    pub radius_px: [f64; 2],
    /// Warm colours (street lamps, windows); each disc takes one when it is warm. 0 to 8 colours.
    #[serde(default)]
    pub warm: Vec<Color>,
    /// Cool colours (signs, neon); each disc takes one when it is cool. 0 to 8 colours; `warm` and
    /// `cool` together need at least one.
    #[serde(default)]
    pub cool: Vec<Color>,
    /// Share of discs that are warm, 0 to 1. Defaults to 0.6. A disc whose list is empty uses the
    /// other list.
    #[serde(default = "default_warm_ratio")]
    pub warm_ratio: f64,
    /// `[min, max]` brightness multiplier of a disc's colour, each 0 to 2. Defaults to `[0.5, 1]`.
    #[serde(default = "default_bokeh_brightness")]
    pub brightness: [f64; 2],
    /// Fraction of the radius, above 0 up to 1, over which a disc fades from solid to nothing.
    /// Defaults to 0.45.
    #[serde(default = "default_bokeh_softness")]
    pub softness: f64,
    /// Twinkle, if any.
    #[serde(default)]
    pub twinkle: Option<BokehTwinkle>,
    /// Drift, if any.
    #[serde(default)]
    pub drift: Option<BokehDrift>,
    /// Atmospheric depth, 0 (near, the default) to 1 (far). The additive discs fade by
    /// `atmosphere.strength * depth`.
    #[serde(default)]
    pub depth: f64,
    /// Second at which the layer appears, 0 or more and below `end_s`. Defaults to 0 (the clip
    /// start). The layer is hidden outside `start_s..end_s`; with `canvas.loop` the window is read
    /// modulo `duration_s`. A hidden layer keeps simulating (water, fire, cloth and particles run
    /// the whole clip), so it shows up already warmed up and the loop stays perfect.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub start_s: Option<f64>,
    /// Second at which the layer disappears (exclusive), above `start_s` and at most
    /// `canvas.duration_s`. Defaults to the clip end.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub end_s: Option<f64>,
    /// Seconds over which the layer dissolves in after `start_s` and out before `end_s`, as a
    /// world-stable Bayer-8 dither (each pixel shows the layer or what is behind it, so every pixel
    /// stays a palette colour). Only a bound inside the clip fades; at most half the window.
    /// A layer fading out and another fading in over the same seconds dissolve into each other
    /// pixel for pixel. Defaults to 0 (a cut).
    #[serde(default, skip_serializing_if = "crate::timeline::is_zero")]
    pub fade_s: f64,
    /// Opacity 0 to 1, or keyframes `[{"t": 0, "v": 0}, {"t": 2, "v": 1, "ease": "ease_in_out"}]`
    /// (interpolated like rig keyframes: held outside the keys, wrapped with `canvas.loop`). Drawn
    /// as a world-stable Bayer-8 dither of the layer over what is behind it, times the window fade.
    /// Defaults to 1.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub opacity: Option<crate::timeline::Opacity>,
}

fn default_warm_ratio() -> f64 {
    0.6
}

fn default_bokeh_brightness() -> [f64; 2] {
    [0.5, 1.0]
}

fn default_bokeh_softness() -> f64 {
    0.45
}

/// The static beads of a `glass` layer.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct GlassBeads {
    /// Chance that a cell of the bead grid holds a bead, 0 to 1. The grid has one cell of
    /// `2 * radius_px[1]` pixels per bead at most, so it also bounds how many beads the pane has
    /// (at most 8192 cells).
    pub density: f64,
    /// `[min, max]` bead radius in pixels, each at least 1. Sizes are skewed to the small end
    /// (`min + (max - min) * u^2`).
    pub radius_px: [f64; 2],
    /// Seconds a new bead takes to grow to its radius. Defaults to 3.
    #[serde(default = "default_bead_grow")]
    pub grow_s: f64,
}

fn default_bead_grow() -> f64 {
    3.0
}

/// The sliding drops of a `glass` layer.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct GlassDrops {
    /// Drops per cycle, 0 to 32. Their start times are spread evenly over the cycle with some
    /// jitter, so several run at staggered times.
    pub count: u32,
    /// `[min, max]` radius of a drop's head in pixels, each at least 2. A drop grows (up to half
    /// again) as it absorbs the beads in its way and shrinks as it sheds water onto its trail.
    pub radius_px: [f64; 2],
    /// `[min, max]` average speed in pixels per second, including the stops, each above 0. Bigger
    /// drops draw from the faster end; within a run a drop accelerates toward a terminal speed
    /// proportional to its radius.
    pub speed_px_s: [f64; 2],
    /// Share of the time a drop rests between its runs, 0 to 0.9. Defaults to 0.45.
    #[serde(default = "default_stutter")]
    pub stutter: f64,
    /// Sideways jog of the path, 0 to 8: the run drifts sideways by up to `0.025 * wobble_px` px per
    /// px of descent, the drift flipping direction at most stalls. Defaults to 2.
    #[serde(default = "default_wobble")]
    pub wobble_px: f64,
    /// Seconds a drop hangs and grows at its starting point before it detaches. Defaults to 1.2.
    #[serde(default = "default_hang")]
    pub hang_s: f64,
    /// Width of the clear strip a drop cuts through the pane's `mist`, as a share of the head's
    /// width, 0.2 to 1.5. The strip narrows as it ages and re-mists. Defaults to 0.8.
    #[serde(default = "default_trail_width")]
    pub trail_width: f64,
    /// Strength of the 1 px wet sheen along a fresh trail, on its side toward the light, in the
    /// `highlight` colour, 0 (none) to 1. It fades with the trail's age. Defaults to 0.
    #[serde(default)]
    pub streak: f64,
    /// Residual micro-droplets a drop leaves along its trail, per 100 px of run, 0 to 30. They are
    /// 0.5 to 1.5 px lenses with a highlight pixel and stay until the drop's next cycle. Defaults
    /// to 0.
    #[serde(default)]
    pub residue: f64,
}

fn default_trail_width() -> f64 {
    0.8
}

/// The film of fine mist on a `glass` pane: what a drop's trail cuts through.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct GlassMist {
    /// Colour the misted pane is lifted toward.
    pub color: Color,
    /// Mix toward `color` of a misted pixel, in linear light, 0 to 1. Defaults to 0.3.
    #[serde(default = "default_mist_amount")]
    pub amount: f64,
    /// Share of the pane's pixels that are misted where no drop has passed, 0 to 1, as a world-stable
    /// Bayer-8 pattern. Defaults to 1 (all of them).
    #[serde(default = "default_mist_density")]
    pub density: f64,
}

fn default_mist_amount() -> f64 {
    0.3
}

fn default_mist_density() -> f64 {
    1.0
}

fn default_stutter() -> f64 {
    0.45
}

fn default_wobble() -> f64 {
    2.0
}

fn default_hang() -> f64 {
    1.2
}

/// `glass` layer: a pane covering `x0..x1`, `y0..y1` with water on it, drawn over everything before
/// it. Each water bead and each drop is a tiny lens: its pixels show what is behind the glass
/// sampled at the mirrored point `centre + (centre - pixel) * refract`, an inverted and shrunk view,
/// with a dark rim on the side away from the light and one highlight pixel on the side facing it.
/// Drops hang, detach periodically and run down the pane: they accelerate, stall at dry spots, jog
/// sideways, stretch into teardrops at speed, absorb the beads they touch (growing and jumping ahead;
/// those beads vanish and regrow later) and leave a trail that refills with fine beads, cuts a clear
/// strip through the optional `mist`, and can carry a wet streak and residual droplets. Everything is a closed form of time with a period of `cycle_s`: no GPU state, exact
/// frames for any `n`, and a perfect loop. Whatever is not a bead is the clear pane: the scene
/// behind it, darkened and tinted.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct Glass {
    /// Unique layer id.
    pub id: String,
    /// Left edge of the pane (internal pixels).
    pub x0: f64,
    /// Top edge.
    pub y0: f64,
    /// Right edge, exclusive.
    pub x1: f64,
    /// Bottom edge, exclusive.
    pub y1: f64,
    /// Seed of the beads and drops, independent of the scene seed.
    pub seed: u32,
    /// Static water beads.
    pub beads: GlassBeads,
    /// Sliding drops, if any.
    #[serde(default)]
    pub drops: Option<GlassDrops>,
    /// Seconds after which beads and drop schedules repeat. Defaults to `duration_s`. In a loop it
    /// snaps so that a whole number of cycles fits `duration_s` (a `scene.loop.snapped` warning).
    /// About a third of the beads are reborn once per cycle (they shrink away over the last 1.5 s
    /// of their life and grow back); the rest stay until a drop clears them.
    #[serde(default)]
    pub cycle_s: Option<f64>,
    /// Seconds after a drop clears a bead before it grows back (each bead waits 0.3 to 1 times
    /// this). Defaults to 5.
    #[serde(default = "default_refill")]
    pub refill_s: f64,
    /// Lens strength, 1 to 6: a bead of radius `r` shows a view `refract` times as wide, inverted.
    /// Defaults to 2.5.
    #[serde(default = "default_refract")]
    pub refract: f64,
    /// Brightness of the lens pixels of beads and drops relative to the clear pane (water gathers
    /// light), 0.5 to 3. Defaults to 1.3.
    #[serde(default = "default_gain")]
    pub gain: f64,
    /// Colour the pane is tinted with, mixed in linear light by `tint_amount`. Optional.
    #[serde(default)]
    pub tint: Option<Color>,
    /// Mix toward `tint`, 0 to 1. Defaults to 0.15.
    #[serde(default = "default_tint_amount")]
    pub tint_amount: f64,
    /// How much the scene seen through the pane is darkened, 0 to 1. Defaults to 0.
    #[serde(default)]
    pub darken: f64,
    /// Brightness of a bead's rim relative to what it shows, 0 (black) to 1 (no rim). Defaults to 0.45.
    #[serde(default = "default_rim")]
    pub rim: f64,
    /// Colour of the one highlight pixel of each bead and drop. No highlight when absent.
    #[serde(default)]
    pub highlight: Option<Color>,
    /// Id of a `point` or `directional` light the highlights face (a rim goes on the opposite side).
    /// Without it the light is straight above.
    #[serde(default)]
    pub light: Option<String>,
    /// A film of mist on the pane, lifted toward a colour; drops cut clear trails through it that
    /// re-mist over `refill_s`. No mist when absent.
    #[serde(default)]
    pub mist: Option<GlassMist>,
    /// Second at which the layer appears, 0 or more and below `end_s`. Defaults to 0 (the clip
    /// start). The layer is hidden outside `start_s..end_s`; with `canvas.loop` the window is read
    /// modulo `duration_s`. A hidden layer keeps simulating (water, fire, cloth and particles run
    /// the whole clip), so it shows up already warmed up and the loop stays perfect.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub start_s: Option<f64>,
    /// Second at which the layer disappears (exclusive), above `start_s` and at most
    /// `canvas.duration_s`. Defaults to the clip end.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub end_s: Option<f64>,
    /// Seconds over which the layer dissolves in after `start_s` and out before `end_s`, as a
    /// world-stable Bayer-8 dither (each pixel shows the layer or what is behind it, so every pixel
    /// stays a palette colour). Only a bound inside the clip fades; at most half the window.
    /// A layer fading out and another fading in over the same seconds dissolve into each other
    /// pixel for pixel. Defaults to 0 (a cut).
    #[serde(default, skip_serializing_if = "crate::timeline::is_zero")]
    pub fade_s: f64,
    /// Opacity 0 to 1, or keyframes `[{"t": 0, "v": 0}, {"t": 2, "v": 1, "ease": "ease_in_out"}]`
    /// (interpolated like rig keyframes: held outside the keys, wrapped with `canvas.loop`). Drawn
    /// as a world-stable Bayer-8 dither of the layer over what is behind it, times the window fade.
    /// Defaults to 1.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub opacity: Option<crate::timeline::Opacity>,
}

fn default_gain() -> f64 {
    1.3
}

fn default_refill() -> f64 {
    5.0
}

fn default_refract() -> f64 {
    2.5
}

fn default_tint_amount() -> f64 {
    0.15
}

fn default_rim() -> f64 {
    0.45
}
