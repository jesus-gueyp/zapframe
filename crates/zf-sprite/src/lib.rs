//! Sprite DSL v1.1: the sprite type of a scene and its expansion into a plain palette-index grid.
//!
//! A [`Sprite`] is a text grid plus a legend. Besides palette indices, legend values may name a
//! shade of a material ramp (`"skin.2"`), a palette colour by hex, or be `null`. A sprite can also
//! carry named anchors, mirror its left half, get an automatic outline, be composed of layered `parts` and mark intended single-pixel `details`. [`expand`] resolves all
//! of it in one place into an [`Expanded`] grid of palette indices, which the renderer and the
//! sprite tools both consume. A sprite that uses none of the new fields expands to exactly the grid
//! its legend describes.

mod check;
mod expand;
mod fill;
mod import;
mod model;
mod rig;
pub mod video;

pub use check::{CheckReport, MAX_COLORS, MaterialUse, check, check_poses};
pub use expand::{Expanded, ExpandedPart, ExpandedVariant, expand, validate};
pub use fill::{
    DEFAULT_LIGHT, Dither, Ellipse, Fill, FillStat, Gradient, MAX_POLYGON_POINTS, Noise, Pattern,
    Polygon, Rect, Texture,
};
pub use import::{
    BG_TOLERANCE, Background, COVERAGE_THRESHOLD, Image, ImportOptions, Imported, MAX_HEIGHT,
    OutlineChoice, import, import_set, oklab, subject_mask,
};
pub use model::{Bone, ColorRef, Material, Mirror, Outline, Part, Sprite, Variant};
pub use rig::{
    Axis, Bob, Canvas, Clip, Ease, FOLLOW_DAMPING_RANGE, FOLLOW_LAG_RANGE, Follow, Key, Motion,
    NO_CELL, PartPose, Rig, Sway, Track, Twitch, VariantKey, VariantTrack, WeightShift,
    validate_motions,
};

/// Largest width a mirrored sprite may expand to.
pub const MAX_MIRRORED_WIDTH: usize = 512;
/// Largest composite of a sprite (its `size`, or its parts' bounding box) in cells: the largest
/// canvas, 540x960, so one sprite can be a full-screen background.
pub const MAX_SPRITE_WIDTH: usize = 540;
pub const MAX_SPRITE_HEIGHT: usize = 960;
