//! Sprite DSL types. Doc comments here end up in the JSON Schema agents read.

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
    /// hold only the left half.
    pub grid: Vec<String>,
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
    /// Add a 1 px outline in the transparent cells 4-adjacent to opaque cells. The sprite grows by
    /// 1 px on every side, so the outline is never clipped and the sprite becomes 2 px wider and
    /// taller; anchors shift with it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub outline: Option<Outline>,
}
