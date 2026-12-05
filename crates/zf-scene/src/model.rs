//! Typed scene model. Doc comments here end up in the JSON Schema agents read.

use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;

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
    /// Id of a `disc` layer or a `point` light whose x and colour are mirrored.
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
    /// Atmospheric depth, 0 (near, the default) to 1 (far). After lighting, the layer's colour
    /// moves toward the scene `atmosphere` colour by `atmosphere.strength * depth`. Additive
    /// layers (`stars`, a disc `halo`) fade by the same factor instead.
    #[serde(default)]
    pub depth: f64,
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
    /// Atmospheric depth, 0 (near, the default) to 1 (far). After lighting, the layer's colour
    /// moves toward the scene `atmosphere` colour by `atmosphere.strength * depth`. Additive
    /// layers (`stars`, a disc `halo`) fade by the same factor instead.
    #[serde(default)]
    pub depth: f64,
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
    /// Inclusive `[first, last]` grid rows that move.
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
    /// Optional breathing animation.
    #[serde(default)]
    pub breath: Option<Breath>,
    /// Whether lights affect this sprite. Defaults to true when the scene has any light.
    #[serde(default)]
    pub lit: Option<bool>,
    /// Per-pixel normals used by lights. Defaults to `flat`.
    #[serde(default)]
    pub normals: Normals,
    /// Optional rim light on the sprite's edge pixels, from point lights.
    #[serde(default)]
    pub rim: Option<Rim>,
    /// Atmospheric depth, 0 (near, the default) to 1 (far). After lighting, the layer's colour
    /// moves toward the scene `atmosphere` colour by `atmosphere.strength * depth`. Additive
    /// layers (`stars`, a disc `halo`) fade by the same factor instead.
    #[serde(default)]
    pub depth: f64,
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
}

fn default_shadow_strength() -> f64 {
    0.15
}

/// A pixel-art sprite defined by a character grid.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct Sprite {
    /// Unique sprite id.
    pub id: String,
    /// Maps each grid character to a palette index, or `null` for transparent.
    pub legend: BTreeMap<String, Option<u32>>,
    /// Rows of equal width; every character must be a key of `legend`.
    pub grid: Vec<String>,
    /// Whether the sprite blocks shadow-casting lights. Defaults to false.
    #[serde(default)]
    pub occludes_light: bool,
}

/// One overlay, composited over the finished pixel art. The `type` field selects the variant.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum Overlay {
    /// Wrapped, centred text in the bundled pixel font.
    Text(TextOverlay),
}

impl Overlay {
    /// The overlay's unique id.
    pub fn id(&self) -> &str {
        match self {
            Overlay::Text(o) => &o.id,
        }
    }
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
