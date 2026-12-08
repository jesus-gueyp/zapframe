//! Sprite lint (issue paths are relative to the sprite): warnings about a valid sprite that usually mean a drawing mistake.
//!
//! Thresholds: any orphan pixel warns; a material whose ramp has 2 or more shades warns when the
//! grid uses only 1 of them (cells of `details` keys are exempt from the orphan rule); a defined material that nothing references warns; more than
//! [`MAX_COLORS`] distinct palette colours warns.

use crate::expand::{Expanded, expand};
use crate::model::{ColorRef, Sprite};
use serde::Serialize;
use std::collections::{BTreeMap, BTreeSet};
use zf_core::Issue;

/// More distinct palette colours than this in one sprite reads as noise at pixel-art scale.
pub const MAX_COLORS: usize = 16;

/// How a material is used by a sprite.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct MaterialUse {
    pub name: String,
    /// Entries in the material's ramp.
    pub ramp_len: usize,
    /// Distinct shades that cells of the grid use, ascending.
    pub shades_used: Vec<usize>,
}

/// Facts and lint warnings about one sprite.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct CheckReport {
    pub sprite: String,
    /// Final size in cells (after `mirror` and outline growth).
    pub width: usize,
    pub height: usize,
    /// Non-transparent cells.
    pub opaque_cells: usize,
    /// Distinct palette indices used, ascending.
    pub colors: Vec<u32>,
    /// `[x, y]` of every orphan pixel: an opaque, non-outline cell with no 4-neighbour of the same
    /// colour group (same material, or same palette colour), and not from a `details` legend key.
    pub orphans: Vec<[usize; 2]>,
    pub materials: Vec<MaterialUse>,
    /// Anchors as `[x, y]` cells of the final grid.
    pub anchors: BTreeMap<String, [i32; 2]>,
    pub warnings: Vec<Issue>,
}

/// Expand and lint a sprite. Invalid sprites return their validation errors.
pub fn check(sprite: &Sprite, palette: &[String]) -> Result<CheckReport, Vec<Issue>> {
    let e = expand(sprite, palette)?;
    let (w, h) = (e.width, e.height);
    let at = |x: i64, y: i64| -> Option<usize> {
        if x < 0 || y < 0 || x as usize >= w || y as usize >= h {
            return None;
        }
        e.group_of[y as usize * w + x as usize]
    };
    let outline_group = e.groups.iter().position(|g| g == "outline");
    let mut orphans = Vec::new();
    for y in 0..h {
        for x in 0..w {
            let Some(g) = e.group_of[y * w + x] else {
                continue;
            };
            if Some(g) == outline_group || e.is_detail[y * w + x] {
                continue;
            }
            let (xi, yi) = (x as i64, y as i64);
            let same = [(-1, 0), (1, 0), (0, -1), (0, 1)]
                .iter()
                .any(|(dx, dy)| at(xi + dx, yi + dy) == Some(g));
            if !same {
                orphans.push([x, y]);
            }
        }
    }

    let colors: Vec<u32> = e
        .cells
        .iter()
        .flatten()
        .copied()
        .collect::<BTreeSet<_>>()
        .into_iter()
        .collect();
    let materials = material_use(sprite, &e);

    let mut warnings = Vec::new();
    if !orphans.is_empty() {
        let shown: Vec<String> = orphans
            .iter()
            .take(8)
            .map(|[x, y]| format!("({x},{y})"))
            .collect();
        warnings.push(Issue::new(
            "sprite.check.orphan_pixels",
            String::new(),
            format!(
                "{} orphan pixel(s) with no 4-neighbour of the same colour group: {}{}",
                orphans.len(),
                shown.join(" "),
                if orphans.len() > 8 { " ..." } else { "" }
            ),
            "Join each one to a neighbour of its material or colour, or remove it; stray pixels read as noise at 1x.",
        ));
    }
    for m in &materials {
        let path = format!("/materials/{}", m.name);
        if m.shades_used.is_empty() && !outline_uses(sprite, &m.name) {
            warnings.push(Issue::new(
                "sprite.check.unused_material",
                path,
                format!("material `{}` is defined but nothing uses it", m.name),
                "Reference it from the legend as `<material>.<shade>`, or remove it from `materials`.",
            ));
        } else if m.ramp_len >= 2 && m.shades_used.len() == 1 {
            warnings.push(Issue::new(
                "sprite.check.single_shade",
                path,
                format!(
                    "material `{}` has {} shades but only shade {} is drawn",
                    m.name, m.ramp_len, m.shades_used[0]
                ),
                "Use at least a base and a shadow or highlight shade so the form reads, or trim the ramp.",
            ));
        }
    }
    fill_lints(sprite, &e, &mut warnings);
    if colors.len() > MAX_COLORS {
        warnings.push(Issue::new(
            "sprite.check.many_colors",
            String::new(),
            format!(
                "{} distinct palette colours used (more than {MAX_COLORS})",
                colors.len()
            ),
            "Merge near-identical colours; a character usually needs 3 shades per material and a few materials.",
        ));
    }

    Ok(CheckReport {
        sprite: sprite.id.clone(),
        width: w,
        height: h,
        opaque_cells: e.cells.iter().flatten().count(),
        colors,
        orphans,
        materials,
        anchors: e.anchors,
        warnings,
    })
}

fn outline_uses(sprite: &Sprite, material: &str) -> bool {
    matches!(
        sprite.outline.as_ref().map(|o| &o.color),
        Some(ColorRef::Name(s)) if s.rsplit_once('.').is_some_and(|(m, _)| m == material)
    )
}

/// Lints of the painterly fills: cut off by the canvas, painting nothing, hidden, or lit from the
/// other side than the sprite's first lit shape.
fn fill_lints(sprite: &Sprite, e: &Expanded, warnings: &mut Vec<Issue>) {
    for f in &e.fills {
        if f.painted == 0 {
            warnings.push(Issue::new(
                "sprite.check.fill_empty",
                f.path.clone(),
                format!("{} fill of `{}` paints no cell", f.kind, f.material),
                "Move or grow it into its canvas (coordinates are cells from the top-left corner of the sprite, or of the part), or remove it.",
            ));
            continue;
        }
        if f.clipped {
            warnings.push(Issue::new(
                "sprite.check.fill_out_of_bounds",
                f.path.clone(),
                format!(
                    "{} fill of `{}` reaches outside its canvas and is cut off",
                    f.kind, f.material
                ),
                "Keep the shape (or `region`) inside the canvas, or enlarge `size`: a cut-off shape loses its outline and shading on that side.",
            ));
        }
        if f.visible == 0 {
            warnings.push(Issue::new(
                "sprite.check.fill_hidden",
                f.path.clone(),
                format!(
                    "{} fill of `{}` is entirely covered by later fills or the grid",
                    f.kind, f.material
                ),
                "Remove it, or move it after the fills that cover it (later fills are drawn on top).",
            ));
        }
    }
    let fills = sprite
        .fills
        .iter()
        .enumerate()
        .map(|(k, f)| (format!("/fills/{k}"), f))
        .chain(sprite.parts.iter().enumerate().flat_map(|(i, p)| {
            p.fills
                .iter()
                .enumerate()
                .map(move |(k, f)| (format!("/parts/{i}/fills/{k}"), f))
        }));
    let mut first: Option<(String, [f64; 2])> = None;
    for (path, f) in fills {
        let Some(l) = f.light() else {
            continue;
        };
        match &first {
            None => first = Some((path, l)),
            Some((fp, fl)) if l[0] * fl[0] + l[1] * fl[1] < 0.0 => {
                warnings.push(Issue::new(
                    "sprite.check.fill_light",
                    format!("{path}/light"),
                    format!(
                        "this shape is lit from {l:?}, the opposite side of {fp} (lit from {fl:?})"
                    ),
                    "Light every shape of a sprite from the same side, the scene's key light (`light` [-1, -1] is top-left, the default).",
                ));
            }
            Some(_) => {}
        }
    }
}

/// Shades each material uses: the legend characters that appear in the authored grids, and the
/// shades the fills painted.
fn material_use(sprite: &Sprite, e: &Expanded) -> Vec<MaterialUse> {
    let drawn: BTreeSet<char> = sprite
        .grid
        .iter()
        .chain(sprite.parts.iter().flat_map(|p| {
            p.grid
                .iter()
                .chain(p.variants.iter().flat_map(|v| v.grid.iter()))
        }))
        .flat_map(|r| r.chars())
        .collect();
    sprite
        .materials
        .iter()
        .map(|(name, m)| {
            let mut shades: BTreeSet<usize> = BTreeSet::new();
            for (key, v) in &sprite.legend {
                let Some(ch) = key.chars().next() else {
                    continue;
                };
                if let Some(ColorRef::Name(s)) = v
                    && drawn.contains(&ch)
                    && let Some((mn, shade)) = s.rsplit_once('.')
                    && mn == name
                    && let Ok(shade) = shade.parse::<usize>()
                {
                    shades.insert(shade);
                }
            }
            for f in e.fills.iter().filter(|f| f.material == *name) {
                shades.extend(f.shades.iter().copied());
            }
            MaterialUse {
                name: name.clone(),
                ramp_len: m.ramp.len(),
                shades_used: shades.into_iter().collect(),
            }
        })
        .collect()
}
