//! Painterly fills (DSL v1.3): gradients, lit shapes and textures painted from a material ramp.
//!
//! A fill computes a value `u` in `[0, 1]` per cell (a gradient position, the light on a shape's
//! surface, a texture), maps it onto a range of the material's shades and quantizes it with an
//! ordered (Bayer) dither in sprite space, so every cell is one ramp colour: no antialiasing, no
//! colour outside the palette, and the same input always paints the same cells. Coordinates are
//! the ones of `at`, anchors and pivots: `[0, 0]` is the top-left corner of the canvas, the centre
//! of cell `(x, y)` is `(x + 0.5, y + 0.5)`.

use crate::model::ColorRef;
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};

/// Ordered dither between neighbouring shades, in sprite space.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum Dither {
    /// No dither: every cell takes the nearest shade, so the fill shows hard bands.
    None,
    /// 4x4 Bayer matrix: shades meet in a small checker pattern. The default.
    #[default]
    Bayer4,
    /// 8x8 Bayer matrix: finer steps between shades, for large smooth areas (sky, fog).
    Bayer8,
}

/// A procedural texture, seeded, so the same seed always paints the same pattern.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum Pattern {
    /// Soft clumps (leaves, grass, moss, clouds): two octaves of value noise, contrast raised so
    /// shades gather in clusters.
    Foliage,
    /// Grain along x (planks, bark, a table top): stretched noise folded into wavy bands.
    Wood,
    /// Woven threads (cloth, a rug, a sack): an alternating weave with a little noise.
    Fabric,
}

/// A texture laid over a fill: shifts the fill's value by `amount * (texture - 0.5)`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct Texture {
    pub pattern: Pattern,
    /// Feature size in cells (a leaf clump, a plank's grain, a thread), above 0. Defaults to 3.
    #[serde(default = "default_scale")]
    pub scale: f64,
    /// Seed of the pattern. Defaults to 0.
    #[serde(default)]
    pub seed: u32,
    /// Strength, 0 to 2: 0 leaves the fill as it is, 1 lets the texture swing it by half the
    /// shade range. Defaults to 0.5.
    #[serde(default = "default_amount")]
    pub amount: f64,
}

/// `gradient`: shades along a direction (`from` to `to`) or outward from a centre (`radial`).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct Gradient {
    /// Material whose ramp the fill paints with.
    pub material: String,
    /// `[at from, at to]` shades of the ramp; may run light to dark. Defaults to the whole ramp,
    /// darkest at `from`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub shades: Option<[usize; 2]>,
    /// Where the gradient starts (`[x, y]`, may lie outside the canvas). With `radial`, the centre.
    pub from: [f64; 2],
    /// Where it ends. With `radial`, a point on the outer circle (the radius is the distance).
    pub to: [f64; 2],
    /// Radial instead of linear. Defaults to false.
    #[serde(default, skip_serializing_if = "is_false")]
    pub radial: bool,
    /// `[x, y, width, height]` in cells to paint; defaults to the whole canvas.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub region: Option<[i32; 4]>,
    #[serde(default)]
    pub dither: Dither,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub texture: Option<Texture>,
}

/// `ellipse`: a lit ellipsoid (a rock, a head, a bush, a cloud).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct Ellipse {
    pub material: String,
    /// `[darkest, lightest]` shades of the ramp the light spans. Defaults to the whole ramp.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub shades: Option<[usize; 2]>,
    /// Centre `[x, y]`.
    pub center: [f64; 2],
    /// Semi-axes `[rx, ry]` in cells, above 0.
    pub radius: [f64; 2],
    /// Direction toward the light `[x, y]` on screen (y down): `[-1, -1]` is top-left, the default.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub light: Option<[f64; 2]>,
    #[serde(default)]
    pub dither: Dither,
    /// Colour of a 1 px edge inside the shape (index, hex or `material.shade`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub outline: Option<ColorRef>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub texture: Option<Texture>,
}

/// `rect`: a lit slab with optional rounded corners (a crate, a wall, a sign, a torso).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct Rect {
    pub material: String,
    /// `[darkest, lightest]` shades of the ramp the light spans. Defaults to the whole ramp.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub shades: Option<[usize; 2]>,
    /// Top-left cell `[x, y]`.
    pub at: [i32; 2],
    /// `[width, height]` in cells, each 1 or more.
    pub size: [i32; 2],
    /// Corner radius in cells, 0 (square, the default) to half the shorter side.
    #[serde(default, skip_serializing_if = "is_zero")]
    pub radius: f64,
    /// Depth in cells of the rounded edge that turns toward and away from the light, above 0.
    /// Defaults to 2.
    #[serde(default = "default_bevel")]
    pub bevel: f64,
    /// Direction toward the light `[x, y]` on screen (y down): `[-1, -1]` is top-left, the default.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub light: Option<[f64; 2]>,
    #[serde(default)]
    pub dither: Dither,
    /// Colour of a 1 px edge inside the shape (index, hex or `material.shade`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub outline: Option<ColorRef>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub texture: Option<Texture>,
}

/// `polygon`: a lit flat shape with bevelled edges (a mountain, a roof, a cape, a shard).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct Polygon {
    pub material: String,
    /// `[darkest, lightest]` shades of the ramp the light spans. Defaults to the whole ramp.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub shades: Option<[usize; 2]>,
    /// Corners `[x, y]` in order (3 to 256); the edge from the last back to the first closes it.
    /// Cells whose centre is inside (even-odd rule) are painted.
    pub points: Vec<[f64; 2]>,
    /// Depth in cells of the edge that turns toward and away from the light, above 0. Defaults
    /// to 2.
    #[serde(default = "default_bevel")]
    pub bevel: f64,
    /// Direction toward the light `[x, y]` on screen (y down): `[-1, -1]` is top-left, the default.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub light: Option<[f64; 2]>,
    #[serde(default)]
    pub dither: Dither,
    /// Colour of a 1 px edge inside the shape (index, hex or `material.shade`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub outline: Option<ColorRef>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub texture: Option<Texture>,
}

/// `noise`: a region filled with a texture alone (ground, foliage mass, a wooden floor).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct Noise {
    pub material: String,
    /// `[low, high]` shades the texture spans. Defaults to the whole ramp.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub shades: Option<[usize; 2]>,
    /// `[x, y, width, height]` in cells to paint; defaults to the whole canvas.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub region: Option<[i32; 4]>,
    pub pattern: Pattern,
    /// Feature size in cells, above 0. Defaults to 3.
    #[serde(default = "default_scale")]
    pub scale: f64,
    /// Seed of the pattern. Defaults to 0.
    #[serde(default)]
    pub seed: u32,
    #[serde(default)]
    pub dither: Dither,
}

/// One painterly fill. Fills paint in list order (later on top) before the `grid`, whose opaque
/// cells are drawn over them; a `null` cell of the grid keeps the fill below it.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum Fill {
    Gradient(Gradient),
    Ellipse(Ellipse),
    Rect(Rect),
    Polygon(Polygon),
    Noise(Noise),
}

fn default_scale() -> f64 {
    3.0
}
fn default_amount() -> f64 {
    0.5
}
fn default_bevel() -> f64 {
    2.0
}
fn is_false(b: &bool) -> bool {
    !*b
}
fn is_zero(v: &f64) -> bool {
    *v == 0.0
}

/// Most corners of a polygon.
pub const MAX_POLYGON_POINTS: usize = 256;
/// Default light direction: top-left.
pub const DEFAULT_LIGHT: [f64; 2] = [-1.0, -1.0];

impl Fill {
    pub fn kind(&self) -> &'static str {
        match self {
            Fill::Gradient(_) => "gradient",
            Fill::Ellipse(_) => "ellipse",
            Fill::Rect(_) => "rect",
            Fill::Polygon(_) => "polygon",
            Fill::Noise(_) => "noise",
        }
    }

    pub fn material(&self) -> &str {
        match self {
            Fill::Gradient(f) => &f.material,
            Fill::Ellipse(f) => &f.material,
            Fill::Rect(f) => &f.material,
            Fill::Polygon(f) => &f.material,
            Fill::Noise(f) => &f.material,
        }
    }

    pub fn shades(&self) -> Option<[usize; 2]> {
        match self {
            Fill::Gradient(f) => f.shades,
            Fill::Ellipse(f) => f.shades,
            Fill::Rect(f) => f.shades,
            Fill::Polygon(f) => f.shades,
            Fill::Noise(f) => f.shades,
        }
    }

    pub fn outline(&self) -> Option<&ColorRef> {
        match self {
            Fill::Ellipse(f) => f.outline.as_ref(),
            Fill::Rect(f) => f.outline.as_ref(),
            Fill::Polygon(f) => f.outline.as_ref(),
            Fill::Gradient(_) | Fill::Noise(_) => None,
        }
    }

    /// Light direction of a lit shape (the default when unset); `None` for gradients and noise.
    pub fn light(&self) -> Option<[f64; 2]> {
        match self {
            Fill::Ellipse(f) => Some(f.light.unwrap_or(DEFAULT_LIGHT)),
            Fill::Rect(f) => Some(f.light.unwrap_or(DEFAULT_LIGHT)),
            Fill::Polygon(f) => Some(f.light.unwrap_or(DEFAULT_LIGHT)),
            Fill::Gradient(_) | Fill::Noise(_) => None,
        }
    }

    fn texture(&self) -> Option<&Texture> {
        match self {
            Fill::Gradient(f) => f.texture.as_ref(),
            Fill::Ellipse(f) => f.texture.as_ref(),
            Fill::Rect(f) => f.texture.as_ref(),
            Fill::Polygon(f) => f.texture.as_ref(),
            Fill::Noise(_) => None,
        }
    }

    fn dither(&self) -> Dither {
        match self {
            Fill::Gradient(f) => f.dither,
            Fill::Ellipse(f) => f.dither,
            Fill::Rect(f) => f.dither,
            Fill::Polygon(f) => f.dither,
            Fill::Noise(f) => f.dither,
        }
    }

    /// Bounding box `[x0, y0, x1, y1]` of what the fill covers, in canvas coordinates (corners);
    /// `None` for a fill over the whole canvas.
    pub fn bounds(&self) -> Option<[f64; 4]> {
        let region = |r: [i32; 4]| {
            [
                f64::from(r[0]),
                f64::from(r[1]),
                f64::from(r[0]) + f64::from(r[2]),
                f64::from(r[1]) + f64::from(r[3]),
            ]
        };
        match self {
            Fill::Gradient(f) => f.region.map(region),
            Fill::Noise(f) => f.region.map(region),
            Fill::Ellipse(f) => Some([
                f.center[0] - f.radius[0],
                f.center[1] - f.radius[1],
                f.center[0] + f.radius[0],
                f.center[1] + f.radius[1],
            ]),
            Fill::Rect(f) => Some(region([f.at[0], f.at[1], f.size[0], f.size[1]])),
            Fill::Polygon(f) => {
                let (mut b0, mut b1) = ([f64::MAX; 2], [f64::MIN; 2]);
                for p in &f.points {
                    for k in 0..2 {
                        b0[k] = b0[k].min(p[k]);
                        b1[k] = b1[k].max(p[k]);
                    }
                }
                Some([b0[0], b0[1], b1[0], b1[1]])
            }
        }
    }
}

/// A problem with a fill: code, path below the fill, message, hint.
pub(crate) type FillFail = (&'static str, String, String, String);

/// Structural checks of one fill (numbers, counts); material and colour references are checked by
/// the caller, which knows the sprite.
pub(crate) fn fill_issues(f: &Fill) -> Vec<FillFail> {
    let mut out = Vec::new();
    let bad = |field: &str, msg: String, hint: &str| -> FillFail {
        (
            "scene.sprite.fill_value",
            format!("/{field}"),
            msg,
            hint.to_string(),
        )
    };
    let finite = |v: &[f64]| v.iter().all(|x| x.is_finite());
    let tex = |t: &Option<Texture>, out: &mut Vec<FillFail>| {
        if let Some(t) = t {
            if !(t.scale.is_finite() && t.scale > 0.0) {
                out.push(bad(
                    "texture/scale",
                    format!("texture scale {} is not above 0", t.scale),
                    "Set `scale` to the feature size in cells, e.g. 3.",
                ));
            }
            if !(t.amount.is_finite() && (0.0..=2.0).contains(&t.amount)) {
                out.push(bad(
                    "texture/amount",
                    format!("texture amount {} is outside 0..2", t.amount),
                    "Use 0 (no texture) to 2; 0.3 to 0.8 keeps the fill's shading readable.",
                ));
            }
        }
    };
    let light = |l: &Option<[f64; 2]>, out: &mut Vec<FillFail>| {
        if let Some(l) = l
            && !(finite(l) && (l[0] != 0.0 || l[1] != 0.0))
        {
            out.push(bad(
                "light",
                format!("light direction {l:?} is zero or not finite"),
                "Point `light` toward the light on screen, y down: [-1, -1] is top-left, [1, -0.5] right and a little up.",
            ));
        }
    };
    let bevel = |b: f64, out: &mut Vec<FillFail>| {
        if !(b.is_finite() && b > 0.0) {
            out.push(bad(
                "bevel",
                format!("bevel {b} is not above 0"),
                "Set `bevel` to the depth of the rounded edge in cells, e.g. 2.",
            ));
        }
    };
    match f {
        Fill::Gradient(g) => {
            if !finite(&[g.from[0], g.from[1], g.to[0], g.to[1]]) || g.from == g.to {
                out.push(bad(
                    "to",
                    format!("gradient from {:?} to {:?} has no length", g.from, g.to),
                    "Give `from` and `to` two different finite points: the direction (or, with `radial`, the radius) of the gradient.",
                ));
            }
            region_issue(g.region, &mut out);
            tex(&g.texture, &mut out);
        }
        Fill::Ellipse(e) => {
            if !finite(&e.center) || !finite(&e.radius) || e.radius[0] <= 0.0 || e.radius[1] <= 0.0
            {
                out.push(bad(
                    "radius",
                    format!("ellipse at {:?} with radius {:?}", e.center, e.radius),
                    "Give a finite `center` and both semi-axes of `radius` above 0, in cells.",
                ));
            }
            light(&e.light, &mut out);
            tex(&e.texture, &mut out);
        }
        Fill::Rect(r) => {
            if r.size[0] < 1 || r.size[1] < 1 {
                out.push(bad(
                    "size",
                    format!("rect size {:?} is not at least 1x1", r.size),
                    "Give `size` as [width, height] in cells, each 1 or more.",
                ));
            }
            let half = f64::from(r.size[0].min(r.size[1]).max(0)) / 2.0;
            if !(r.radius.is_finite() && r.radius >= 0.0 && r.radius <= half) {
                out.push(bad(
                    "radius",
                    format!("corner radius {} is outside 0..{half}", r.radius),
                    "Use a corner radius from 0 (square) to half the shorter side.",
                ));
            }
            bevel(r.bevel, &mut out);
            light(&r.light, &mut out);
            tex(&r.texture, &mut out);
        }
        Fill::Polygon(p) => {
            if p.points.len() < 3 || p.points.len() > MAX_POLYGON_POINTS {
                out.push(bad(
                    "points",
                    format!("polygon has {} corners", p.points.len()),
                    "Give 3 to 256 `points` [x, y] in order around the shape.",
                ));
            }
            if p.points.iter().any(|q| !finite(q)) {
                out.push(bad(
                    "points",
                    "a polygon corner is not finite".to_string(),
                    "Give every corner as two finite numbers [x, y].",
                ));
            }
            bevel(p.bevel, &mut out);
            light(&p.light, &mut out);
            tex(&p.texture, &mut out);
        }
        Fill::Noise(n) => {
            if !(n.scale.is_finite() && n.scale > 0.0) {
                out.push(bad(
                    "scale",
                    format!("noise scale {} is not above 0", n.scale),
                    "Set `scale` to the feature size in cells, e.g. 3.",
                ));
            }
            region_issue(n.region, &mut out);
        }
    }
    out
}

fn region_issue(r: Option<[i32; 4]>, out: &mut Vec<FillFail>) {
    if let Some(r) = r
        && (r[2] < 1 || r[3] < 1)
    {
        out.push((
            "scene.sprite.fill_value",
            "/region".to_string(),
            format!("region {r:?} is empty"),
            "Give `region` as [x, y, width, height] in cells, width and height 1 or more, or leave it out for the whole canvas."
                .to_string(),
        ));
    }
}

// ------------------------------------------------------------------------------------ painting

/// What a fill painted, for the lint.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FillStat {
    /// JSON path of the fill relative to the sprite (`/fills/0`, `/parts/2/fills/1`).
    pub path: String,
    pub kind: &'static str,
    pub material: String,
    /// Cells the fill painted (before later fills and the grid covered any).
    pub painted: usize,
    /// Cells of the fill still showing in its canvas after later fills and the grid.
    pub visible: usize,
    /// The fill's shape or region reaches outside its canvas and is cut off.
    pub clipped: bool,
    /// Distinct shades the fill painted, ascending.
    pub shades: Vec<usize>,
}

/// A material's ramp resolved for painting: palette index and colour group per shade.
pub(crate) struct Ramp {
    pub index: Vec<u32>,
    pub group: usize,
}

/// A cell painted by a fill: palette index, group, painting fill (index into the list).
pub(crate) type Painted = Option<(u32, usize, usize)>;

const BAYER4: [[u8; 4]; 4] = [[0, 8, 2, 10], [12, 4, 14, 6], [3, 11, 1, 9], [15, 7, 13, 5]];

fn bayer8(x: usize, y: usize) -> u8 {
    // Recursive construction from the 4x4: M8 = 4 * M4[x/2][y/2] + M2[x%2][y%2].
    const M2: [[u8; 2]; 2] = [[0, 2], [3, 1]];
    4 * BAYER4[(y / 2) % 4][(x / 2) % 4] + M2[y % 2][x % 2]
}

/// Threshold in `[0, 1)` of the dither at sprite cell `(x, y)`; 0.5 without dither.
fn threshold(d: Dither, x: i64, y: i64) -> f64 {
    let (x, y) = (x.rem_euclid(8) as usize, y.rem_euclid(8) as usize);
    match d {
        Dither::None => 0.5,
        Dither::Bayer4 => (f64::from(BAYER4[y % 4][x % 4]) + 0.5) / 16.0,
        Dither::Bayer8 => (f64::from(bayer8(x, y)) + 0.5) / 64.0,
    }
}

/// Integer hash of a lattice point, in `[0, 1)`.
fn hash(seed: u32, x: i64, y: i64) -> f64 {
    let mut h = seed
        .wrapping_mul(0x9E37_79B9)
        .wrapping_add((x as u32).wrapping_mul(0x85EB_CA6B))
        .wrapping_add((y as u32).wrapping_mul(0xC2B2_AE35));
    h ^= h >> 16;
    h = h.wrapping_mul(0x7FEB_352D);
    h ^= h >> 15;
    h = h.wrapping_mul(0x846C_A68B);
    h ^= h >> 16;
    f64::from(h) / 4_294_967_296.0
}

/// Smooth value noise in `[0, 1)` at `(x, y)` lattice units.
fn value_noise(seed: u32, x: f64, y: f64) -> f64 {
    let (x0, y0) = (x.floor(), y.floor());
    let (fx, fy) = (x - x0, y - y0);
    let (sx, sy) = (fx * fx * (3.0 - 2.0 * fx), fy * fy * (3.0 - 2.0 * fy));
    let (ix, iy) = (x0 as i64, y0 as i64);
    let a = hash(seed, ix, iy);
    let b = hash(seed, ix + 1, iy);
    let c = hash(seed, ix, iy + 1);
    let d = hash(seed, ix + 1, iy + 1);
    let top = a + (b - a) * sx;
    let bottom = c + (d - c) * sx;
    top + (bottom - top) * sy
}

fn smoothstep(e0: f64, e1: f64, v: f64) -> f64 {
    let t = ((v - e0) / (e1 - e0)).clamp(0.0, 1.0);
    t * t * (3.0 - 2.0 * t)
}

/// The texture value in `[0, 1]` at sprite cell centre `(x, y)`.
fn pattern(p: Pattern, scale: f64, seed: u32, x: f64, y: f64) -> f64 {
    match p {
        Pattern::Foliage => {
            let n = 0.65 * value_noise(seed, x / scale, y / scale)
                + 0.35 * value_noise(seed ^ 0x5bd1_e995, x * 2.0 / scale, y * 2.0 / scale);
            smoothstep(0.3, 0.7, n)
        }
        Pattern::Wood => {
            let warp = value_noise(seed, x / (scale * 6.0), y / scale);
            let t = y / scale + 1.8 * warp;
            let tri = 1.0 - 2.0 * (t - t.floor() - 0.5).abs();
            0.75 * tri + 0.25 * value_noise(seed ^ 0x27d4_eb2f, x / (scale * 3.0), y)
        }
        Pattern::Fabric => {
            let s = scale.max(1.0);
            let (cx, cy) = ((x / s).floor() as i64, (y / s).floor() as i64);
            let weave = if (cx + cy).rem_euclid(2) == 0 {
                0.65
            } else {
                0.35
            };
            let along = if (cx + cy).rem_euclid(2) == 0 {
                (x / s).fract()
            } else {
                (y / s).fract()
            };
            let thread = 0.12 * (1.0 - 2.0 * (along - 0.5).abs());
            (weave + thread + 0.2 * (hash(seed, x as i64, y as i64) - 0.5)).clamp(0.0, 1.0)
        }
    }
}

/// Signed distance of `p` to a polygon (negative inside, even-odd rule).
fn polygon_sdf(points: &[[f64; 2]], p: [f64; 2]) -> f64 {
    let mut d = f64::MAX;
    let mut inside = false;
    let n = points.len();
    for i in 0..n {
        let (a, b) = (points[i], points[(i + n - 1) % n]);
        let e = [b[0] - a[0], b[1] - a[1]];
        let w = [p[0] - a[0], p[1] - a[1]];
        let len2 = e[0] * e[0] + e[1] * e[1];
        let t = if len2 > 0.0 {
            ((w[0] * e[0] + w[1] * e[1]) / len2).clamp(0.0, 1.0)
        } else {
            0.0
        };
        let q = [w[0] - e[0] * t, w[1] - e[1] * t];
        d = d.min((q[0] * q[0] + q[1] * q[1]).sqrt());
        if (a[1] > p[1]) != (b[1] > p[1])
            && p[0] < (b[0] - a[0]) * (p[1] - a[1]) / (b[1] - a[1]) + a[0]
        {
            inside = !inside;
        }
    }
    if inside { -d } else { d }
}

/// Signed distance of `p` to a rounded rectangle (negative inside).
fn rect_sdf(c: [f64; 2], half: [f64; 2], r: f64, p: [f64; 2]) -> f64 {
    let q = [
        (p[0] - c[0]).abs() - (half[0] - r),
        (p[1] - c[1]).abs() - (half[1] - r),
    ];
    let outside = (q[0].max(0.0).powi(2) + q[1].max(0.0).powi(2)).sqrt();
    outside + q[0].max(q[1]).min(0.0) - r
}

/// Surface normal (x, y) of a slab shape at `p` from its signed distance: the edge within `bevel`
/// turns outward, the face curves gently away from the centre of `[x0, y0, x1, y1]`.
fn slab_normal(sdf: &dyn Fn([f64; 2]) -> f64, b: [f64; 4], bevel: f64, p: [f64; 2]) -> [f64; 2] {
    let d = -sdf(p);
    let h = 0.5;
    let g = [
        sdf([p[0] + h, p[1]]) - sdf([p[0] - h, p[1]]),
        sdf([p[0], p[1] + h]) - sdf([p[0], p[1] - h]),
    ];
    let gl = (g[0] * g[0] + g[1] * g[1]).sqrt();
    let g = if gl > 1e-9 {
        [g[0] / gl, g[1] / gl]
    } else {
        [0.0, 0.0]
    };
    let edge = (1.0 - d / bevel).clamp(0.0, 1.0) * 0.85;
    let (c, half) = (
        [(b[0] + b[2]) / 2.0, (b[1] + b[3]) / 2.0],
        [
            ((b[2] - b[0]) / 2.0).max(0.5),
            ((b[3] - b[1]) / 2.0).max(0.5),
        ],
    );
    let face = [
        0.35 * (p[0] - c[0]) / half[0],
        0.35 * (p[1] - c[1]) / half[1],
    ];
    [
        edge * g[0] + (1.0 - edge) * face[0],
        edge * g[1] + (1.0 - edge) * face[1],
    ]
}

/// Light on a surface with normal `n.xy` (z completes a unit vector), wrapped so the terminator
/// sits past the middle: `u = clamp((n.L + 0.3) / 1.3, 0, 1)` with `L = normalize(lx, ly, 1)`.
fn lambert(n: [f64; 2], light: [f64; 2]) -> f64 {
    let len = (n[0] * n[0] + n[1] * n[1]).sqrt();
    let n = if len > 0.95 {
        [n[0] * 0.95 / len, n[1] * 0.95 / len]
    } else {
        n
    };
    let nz = (1.0 - n[0] * n[0] - n[1] * n[1]).max(0.0).sqrt();
    let ll = (light[0] * light[0] + light[1] * light[1] + 1.0).sqrt();
    let d = (n[0] * light[0] + n[1] * light[1] + nz) / ll;
    ((d + 0.3) / 1.3).clamp(0.0, 1.0)
}

/// Paint `fills` over a transparent `w x h` canvas whose top-left cell is sprite cell `origin`
/// (dither and textures are phased in sprite space). `ramp(material)` and `outline(fill)` resolve
/// colours (validated before). Returns the cells and one [`FillStat`] per fill (`visible` is
/// filled in by the caller after the grid is drawn).
pub(crate) fn paint(
    fills: &[Fill],
    w: usize,
    h: usize,
    origin: [i32; 2],
    ramp: &dyn Fn(&str) -> Ramp,
    outline: &dyn Fn(&ColorRef) -> (u32, usize),
    path: &str,
) -> (Vec<Painted>, Vec<FillStat>) {
    let mut cells: Vec<Painted> = vec![None; w * h];
    let mut stats = Vec::with_capacity(fills.len());
    for (k, f) in fills.iter().enumerate() {
        let r = ramp(f.material());
        let [a, b] = f.shades().unwrap_or([0, r.index.len() - 1]);
        let (lo, hi) = (a.min(b), a.max(b));
        let dither = f.dither();
        let tex = f.texture();
        let bounds = f.bounds();
        let clipped = bounds
            .is_some_and(|[x0, y0, x1, y1]| x0 < 0.0 || y0 < 0.0 || x1 > w as f64 || y1 > h as f64);
        // Cells to visit.
        let [cx0, cy0, cx1, cy1] = match bounds {
            None => [0, 0, w, h],
            Some([x0, y0, x1, y1]) => [
                x0.floor().max(0.0) as usize,
                y0.floor().max(0.0) as usize,
                (x1.ceil().max(0.0) as usize).min(w),
                (y1.ceil().max(0.0) as usize).min(h),
            ],
        };
        // Value of the fill at a cell centre, `None` outside the fill.
        let value: Box<dyn Fn([f64; 2]) -> Option<f64>> = match f {
            Fill::Gradient(g) => {
                let (from, to) = (g.from, g.to);
                let d = [to[0] - from[0], to[1] - from[1]];
                let len2 = d[0] * d[0] + d[1] * d[1];
                let radial = g.radial;
                Box::new(move |p| {
                    let v = [p[0] - from[0], p[1] - from[1]];
                    Some(if radial {
                        ((v[0] * v[0] + v[1] * v[1]) / len2).sqrt().min(1.0)
                    } else {
                        ((v[0] * d[0] + v[1] * d[1]) / len2).clamp(0.0, 1.0)
                    })
                })
            }
            Fill::Noise(n) => {
                let (pt, sc, seed) = (n.pattern, n.scale, n.seed);
                let (ox, oy) = (f64::from(origin[0]), f64::from(origin[1]));
                Box::new(move |p| Some(pattern(pt, sc, seed, p[0] + ox, p[1] + oy)))
            }
            Fill::Ellipse(e) => {
                let (c, rad, light) = (e.center, e.radius, f.light().unwrap_or(DEFAULT_LIGHT));
                Box::new(move |p| {
                    let n = [(p[0] - c[0]) / rad[0], (p[1] - c[1]) / rad[1]];
                    (n[0] * n[0] + n[1] * n[1] <= 1.0).then(|| lambert(n, light))
                })
            }
            Fill::Rect(rc) => {
                let b = bounds.expect("rect bounds");
                let c = [(b[0] + b[2]) / 2.0, (b[1] + b[3]) / 2.0];
                let half = [(b[2] - b[0]) / 2.0, (b[3] - b[1]) / 2.0];
                let (rad, bevel, light) = (rc.radius, rc.bevel, f.light().unwrap_or(DEFAULT_LIGHT));
                Box::new(move |p| {
                    let sdf = |q: [f64; 2]| rect_sdf(c, half, rad, q);
                    (sdf(p) <= 0.0).then(|| lambert(slab_normal(&sdf, b, bevel, p), light))
                })
            }
            Fill::Polygon(pg) => {
                let b = bounds.expect("polygon bounds");
                let pts = pg.points.clone();
                let (bevel, light) = (pg.bevel, f.light().unwrap_or(DEFAULT_LIGHT));
                Box::new(move |p| {
                    let sdf = |q: [f64; 2]| polygon_sdf(&pts, q);
                    (sdf(p) <= 0.0).then(|| lambert(slab_normal(&sdf, b, bevel, p), light))
                })
            }
        };
        let (bw, bh) = (cx1.saturating_sub(cx0), cy1.saturating_sub(cy0));
        // Values over the visited box first, so the outline can see which cells are inside.
        let mut vals: Vec<Option<f64>> = Vec::with_capacity(bw * bh);
        for y in cy0..cy1 {
            for x in cx0..cx1 {
                vals.push(value([x as f64 + 0.5, y as f64 + 0.5]));
            }
        }
        let inside = |x: i64, y: i64| -> bool {
            if x < cx0 as i64 || y < cy0 as i64 || x >= cx1 as i64 || y >= cy1 as i64 {
                // Outside the visited box: inside the shape only if the shape goes on (clipped by
                // the canvas edge), so the canvas edge never gets an outline of its own.
                return (x < 0 || y < 0 || x >= w as i64 || y >= h as i64)
                    && value([x as f64 + 0.5, y as f64 + 0.5]).is_some();
            }
            vals[(y as usize - cy0) * bw + (x as usize - cx0)].is_some()
        };
        let line = f.outline().map(outline);
        let mut painted = 0;
        let mut shades = std::collections::BTreeSet::new();
        for y in cy0..cy1 {
            for x in cx0..cx1 {
                let Some(mut u) = vals[(y - cy0) * bw + (x - cx0)] else {
                    continue;
                };
                let (sx, sy) = (
                    i64::from(origin[0]) + x as i64,
                    i64::from(origin[1]) + y as i64,
                );
                if let Some(t) = tex {
                    let tv = pattern(t.pattern, t.scale, t.seed, sx as f64 + 0.5, sy as f64 + 0.5);
                    u = (u + t.amount * (tv - 0.5)).clamp(0.0, 1.0);
                }
                let edge = line.is_some()
                    && [(-1, 0), (1, 0), (0, -1), (0, 1)]
                        .iter()
                        .any(|(dx, dy)| !inside(x as i64 + dx, y as i64 + dy));
                let cell = if let (true, Some((idx, grp))) = (edge, line) {
                    (idx, grp)
                } else {
                    let v = a as f64 + (b as f64 - a as f64) * u;
                    let s = (v + threshold(dither, sx, sy)).floor() as i64;
                    let s = s.clamp(lo as i64, hi as i64) as usize;
                    shades.insert(s);
                    (r.index[s], r.group)
                };
                cells[y * w + x] = Some((cell.0, cell.1, k));
                painted += 1;
            }
        }
        stats.push(FillStat {
            path: format!("{path}/{k}"),
            kind: f.kind(),
            material: f.material().to_string(),
            painted,
            visible: 0,
            clipped,
            shades: shades.into_iter().collect(),
        });
    }
    (cells, stats)
}
