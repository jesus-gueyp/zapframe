//! Sprite DSL types. Doc comments here end up in the JSON Schema agents read.

use crate::fill::Fill;
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;

/// A colour reference: a palette index (integer), a `#rrggbb` string that exists in the scene
/// palette, or `"<material>.<shade>"` where `shade` is an index into that material's `ramp`
/// (0 is the darkest). Material references are accepted in `legend` and `outline.color`, not in a
/// `ramp`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(untagged)]
pub enum ColorRef {
    /// Index into the scene palette, starting at 0.
    Index(u32),
    /// `#rrggbb` hex that exists in the palette, or `<material>.<shade>`.
    Name(String),
}

/// A named colour ramp, dark to light.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct Material {
    /// 1 or more palette colours (index or `#rrggbb` hex in the palette), darkest first. The
    /// legend picks one with `"<material>.<shade>"`, shade 0 being the first entry.
    pub ramp: Vec<ColorRef>,
}

/// Horizontal mirroring of the authored grid.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub enum Mirror {
    /// The grid is the left half: the final sprite is the grid followed by its mirror image, so
    /// the width doubles (`2 * w`). Even final width, no centre column.
    #[serde(rename = "x")]
    X,
    /// The grid is the left half plus the centre column: its last column is the axis and is not
    /// repeated, so the final width is `2 * w - 1`. Odd final width.
    #[serde(rename = "x_centre")]
    XCentre,
}

/// Automatic 1 px outline around the sprite.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct Outline {
    /// Outline colour: palette index, `#rrggbb` hex in the palette, or `"<material>.<shade>"`
    /// (usually shade 0, the darkest).
    pub color: ColorRef,
}

/// A named, layered sub-grid of a sprite. Parts share the sprite's `legend` and `materials` and are
/// composited into one picture; the rig keeps them apart by `id`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct Part {
    /// Part id, unique within the sprite (`body`, `tail`, `arm_l`).
    pub id: String,
    /// `[x, y]` cell of the composite where the part's top-left cell sits. Not negative.
    pub at: [i32; 2],
    /// Layer order: higher is drawn on top. Ties keep the order of `parts` (later on top).
    /// Defaults to 0.
    #[serde(default, skip_serializing_if = "is_zero")]
    pub z: i32,
    /// Rows of equal width, every character a key of the sprite's `legend`. Transparent cells
    /// never overwrite what is below. With `mirror`, the rows hold only the left half. May be left
    /// out when `size` and `fills` paint the part.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub grid: Vec<String>,
    /// `[width, height]` of the part's canvas in cells (the left half with `mirror`). Needed when
    /// the part has no `grid`; with a `grid` it must match the grid's size.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub size: Option<[usize; 2]>,
    /// Painterly fills (gradients, lit shapes, textures) painted in order before the `grid`, whose
    /// opaque cells go on top. Coordinates are the part's own cells. See [`Fill`].
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub fills: Vec<Fill>,
    /// Mirror this part's left half to its full width. See [`Mirror`].
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub mirror: Option<Mirror>,
    /// Alternate grids of this part (blink, mouth open, tongue out), switched on over time by the
    /// instance's `variant_tracks`. Variant ids are unique within the part.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub variants: Vec<Variant>,
}

/// An alternate grid of a [`Part`]. While a variant is active it replaces the part's `grid`
/// entirely (so repeat the rows that do not change), with the part's `z` and bone pose. It shares
/// the sprite's `legend`, `materials`, `details` and `outline`; it may have another size and its
/// own offset. The sprite's composite is large enough for the part and all its variants.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct Variant {
    /// Variant id, unique within the part (`eyes_closed`, `tongue`). Not empty.
    pub id: String,
    /// `[x, y]` cell offset of the variant's top-left cell relative to the part's `at`. Defaults
    /// to `[0, 0]`. May be negative, but the variant must stay inside the composite
    /// (`part.at + at` not negative).
    #[serde(default, skip_serializing_if = "is_origin")]
    pub at: [i32; 2],
    /// Rows of equal width, every character a key of the sprite's `legend`. With `mirror`, the rows
    /// hold only the left half.
    pub grid: Vec<String>,
    /// Mirror this variant's left half to its full width. It does not inherit the part's `mirror`.
    /// See [`Mirror`].
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub mirror: Option<Mirror>,
}

/// A bone of the rig: it moves one part of a sprite built from `parts`. The pose of a bone is a
/// rotation about its `pivot` and a whole-pixel translation, composed down the `parent` chain, so a
/// child follows its parent. Parts without a bone are static (attached to the root).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct Bone {
    /// Id of the part this bone moves. At most one bone per part; the bone is named by it.
    pub part: String,
    /// Rotation centre `[x, y]` in the composite's coordinates (the coordinates of `at` and
    /// `anchors`, before the outline's growth; `[0, 0]` is the top-left corner of the top-left
    /// cell, so `[3, 2]` is the corner shared by cells 2 and 3 of row 1 and 2). May be fractional.
    /// Must lie inside the composite. Put it on the joint: the neck for a head, the root of a tail.
    pub pivot: [f64; 2],
    /// Part id of the parent bone (that part must have a bone too). Absent: the bone hangs off the
    /// root. A child moves with its parent: a head on a body, a tail tip on the tail's middle.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub parent: Option<String>,
}

/// A pixel-art sprite defined by a character grid.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct Sprite {
    /// Unique sprite id.
    pub id: String,
    /// Maps each grid character to a colour: a palette index, a `#rrggbb` hex that exists in the
    /// palette, `"<material>.<shade>"`, or `null` for transparent.
    pub legend: BTreeMap<String, Option<ColorRef>>,
    /// Rows of equal width; every character must be a key of `legend`. With `mirror`, the rows
    /// hold only the left half. Give exactly one of `grid` and `parts` (or `size` with `fills`
    /// instead of a `grid`).
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub grid: Vec<String>,
    /// `[width, height]` of the sprite's canvas in cells (the left half with `mirror`), at most
    /// 540x960 (the largest canvas). Needed when the sprite has `fills` and no `grid`; with a
    /// `grid` it must match the grid's size. Not with `parts` (each part has its own).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub size: Option<[usize; 2]>,
    /// Painterly fills (gradients, lit shapes, textures) painted in order before the `grid`, whose
    /// opaque cells go on top: a full-screen backdrop or the base of a figure without hand-placing
    /// every cell. Not with `parts` (give each part its own `fills`). See [`Fill`].
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub fills: Vec<Fill>,
    /// Layered named sub-grids composited by `z` instead of one `grid`; see [`Part`]. The
    /// composite is as large as the bounding box of the parts. Anchors, `outline` and `details`
    /// work on the composite. Top-level `mirror` is not allowed with `parts` (use each part's).
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub parts: Vec<Part>,
    /// Legend keys whose cells are intentional single pixels (pupil, highlight, nose): the
    /// orphan lint of `sprite check` skips them.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub details: Vec<String>,
    /// Whether the sprite blocks shadow-casting lights. Defaults to false.
    #[serde(default)]
    pub occludes_light: bool,
    /// Named colour ramps (dark to light) the legend can reference as `"<material>.<shade>"`.
    /// Material names have no `.` and no whitespace.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub materials: BTreeMap<String, Material>,
    /// Named points `[x, y]` as grid cells of the final sprite (after `mirror`, before the
    /// outline's 1 px growth; `[0, 0]` is the top-left cell). For attachment and rigs.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub anchors: BTreeMap<String, [i32; 2]>,
    /// Mirror the authored left half to the full width. See [`Mirror`].
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub mirror: Option<Mirror>,
    /// Bone rig over `parts`: one bone per part that moves. The motion itself is set on the
    /// `sprite_instance` (`motions`, `keyframes`). A sprite with bones and no motion renders exactly
    /// like one without bones.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub bones: Vec<Bone>,
    /// Add a 1 px outline in the transparent cells 4-adjacent to opaque cells. The sprite grows by
    /// 1 px on every side, so the outline is never clipped and the sprite becomes 2 px wider and
    /// taller; anchors shift with it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub outline: Option<Outline>,
}

fn is_origin(a: &[i32; 2]) -> bool {
    *a == [0, 0]
}

fn is_zero(z: &i32) -> bool {
    *z == 0
}
