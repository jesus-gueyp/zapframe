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
mod import;
mod model;

pub use check::{CheckReport, MAX_COLORS, MaterialUse, check};
pub use expand::{Expanded, ExpandedPart, expand, validate};
pub use import::{
    BG_TOLERANCE, Background, COVERAGE_THRESHOLD, Image, ImportOptions, Imported, MAX_HEIGHT,
    OutlineChoice, import, oklab,
};
pub use model::{ColorRef, Material, Mirror, Outline, Part, Sprite};

/// Largest width a mirrored sprite may expand to.
pub const MAX_MIRRORED_WIDTH: usize = 512;
