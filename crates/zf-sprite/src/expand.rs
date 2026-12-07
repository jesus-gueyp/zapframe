//! Validation and expansion of a sprite into a plain palette-index grid.

use crate::MAX_MIRRORED_WIDTH;
use crate::model::{ColorRef, Mirror, Part, Sprite, Variant};
use std::collections::{BTreeMap, BTreeSet};
use zf_core::Issue;

/// A sprite resolved to palette indices, the one form the renderer and the tools consume.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Expanded {
    /// Final width in cells (after `mirror` and the outline's growth).
    pub width: usize,
    /// Final height in cells.
    pub height: usize,
    /// Cells added on every side by the outline: 1 with an `outline`, otherwise 0.
    pub pad: usize,
    /// Row-major palette indices, `None` for transparent. `width * height` entries.
    pub cells: Vec<Option<u32>>,
    /// Row-major colour group of each opaque cell, an index into `groups`.
    pub group_of: Vec<Option<usize>>,
    /// Group names: a material name, `palette:<index>` for a plain colour, or `outline`.
    pub groups: Vec<String>,
    /// Anchors as `[x, y]` cells of the final grid (outline growth included).
    pub anchors: BTreeMap<String, [i32; 2]>,
    /// Row-major: the cell comes from a `details` legend key (an intentional single pixel).
    pub is_detail: Vec<bool>,
    /// The parts of a sprite built from `parts`, in drawing order (bottom first); empty for a
    /// plain `grid`. The composite above is these placed and layered, plus the outline; a rig
    /// moves a part by its `id`.
    pub parts: Vec<ExpandedPart>,
    /// Palette index of the automatic outline, when the sprite has one.
    pub outline: Option<u32>,
}

/// One part of a composed sprite after `mirror`, placed in the final grid.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ExpandedPart {
    pub id: String,
    /// Top-left cell of the part in the final grid (outline growth included).
    pub x: i32,
    pub y: i32,
    pub z: i32,
    pub width: usize,
    pub height: usize,
    /// Row-major palette indices of the part alone, `None` for transparent. `width * height`.
    pub cells: Vec<Option<u32>>,
    /// Row-major group of each opaque cell, an index into [`Expanded::groups`].
    pub group_of: Vec<Option<usize>>,
    /// The part's alternate grids, in authored order (see [`crate::Variant`]).
    pub variants: Vec<ExpandedVariant>,
}

/// One variant of a part after `mirror`, placed in the final grid like [`ExpandedPart`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ExpandedVariant {
    pub id: String,
    /// Top-left cell of the variant in the final grid (the part's `at`, the variant's `at` and the
    /// outline's growth included).
    pub x: i32,
    pub y: i32,
    pub width: usize,
    pub height: usize,
    pub cells: Vec<Option<u32>>,
    pub group_of: Vec<Option<usize>>,
}

impl Expanded {
    /// Palette index of cell `(x, y)`.
    pub fn at(&self, x: usize, y: usize) -> Option<u32> {
        self.cells[y * self.width + x]
    }
}

/// Where a legend value or outline colour points.
#[derive(Clone)]
struct Resolved {
    index: u32,
    /// Material name, when the value was `"<material>.<shade>"`.
    material: Option<(String, usize)>,
}

/// A composited cell: palette index, group, from a `details` key.
type Cell = Option<(u32, usize, bool)>;

type Fail = (&'static str, String, String);

struct Ctx<'a> {
    sprite: &'a Sprite,
    palette: &'a [String],
}

impl Ctx<'_> {
    fn last(&self) -> usize {
        self.palette.len().saturating_sub(1)
    }

    fn index(&self, i: u32) -> Result<Resolved, Fail> {
        if (i as usize) < self.palette.len() {
            return Ok(Resolved {
                index: i,
                material: None,
            });
        }
        Err((
            "scene.sprite.legend_index",
            format!("palette index {i} does not exist"),
            format!(
                "Use a palette index from 0 to {}, or null for transparent.",
                self.last()
            ),
        ))
    }

    fn hex(&self, h: &str) -> Result<Resolved, Fail> {
        let found = self
            .palette
            .iter()
            .position(|p| p.eq_ignore_ascii_case(h))
            .map(|i| Resolved {
                index: i as u32,
                material: None,
            });
        found.ok_or_else(|| {
            (
                "scene.sprite.hex_not_in_palette",
                format!("colour `{h}` is not in the scene palette"),
                format!(
                    "Use a `#rrggbb` that is one of the scene's `palette` entries (case-insensitive), or its index 0 to {}.",
                    self.last()
                ),
            )
        })
    }

    /// A palette colour: index or hex.
    fn plain(&self, c: &ColorRef) -> Result<Resolved, Fail> {
        match c {
            ColorRef::Index(i) => self.index(*i),
            ColorRef::Name(s) if s.starts_with('#') => self.hex(s),
            ColorRef::Name(s) => Err((
                "scene.sprite.ramp_entry",
                format!("ramp entry `{s}` is not a palette index or `#rrggbb` hex"),
                "A ramp holds palette indices or `#rrggbb` hex colours that exist in the palette; \
                 material references only go in `legend` and `outline.color`."
                    .to_string(),
            )),
        }
    }

    /// A legend value or outline colour: index, hex or `<material>.<shade>`.
    fn colour(&self, c: &ColorRef) -> Result<Resolved, Fail> {
        let ColorRef::Name(s) = c else {
            return self.plain(c);
        };
        if s.starts_with('#') {
            return self.hex(s);
        }
        let bad = || -> Fail {
            (
                "scene.sprite.legend_value",
                format!("`{s}` is not a palette index, `#rrggbb` hex or `<material>.<shade>`"),
                "Use a palette index, a hex colour from the palette, `<material>.<shade>` such as \
                 `skin.1`, or null for transparent."
                    .to_string(),
            )
        };
        let (name, shade) = s.rsplit_once('.').ok_or_else(bad)?;
        let shade: usize = shade.parse().map_err(|_| bad())?;
        let Some(m) = self.sprite.materials.get(name) else {
            let known: Vec<&str> = self.sprite.materials.keys().map(String::as_str).collect();
            return Err((
                "scene.sprite.unknown_material",
                format!("material `{name}` is not defined"),
                if known.is_empty() {
                    format!(
                        "Define it under the sprite's `materials`: {{\"{name}\": {{\"ramp\": [..]}}}}."
                    )
                } else {
                    format!(
                        "Define `{name}` under `materials`, or use one of: {}.",
                        known.join(" ")
                    )
                },
            ));
        };
        let Some(entry) = m.ramp.get(shade) else {
            return Err((
                "scene.sprite.shade_range",
                format!(
                    "shade {shade} is outside the {}-entry ramp of material `{name}`",
                    m.ramp.len()
                ),
                format!(
                    "Use a shade from 0 (darkest) to {} for `{name}`, or add colours to its ramp.",
                    m.ramp.len().saturating_sub(1)
                ),
            ));
        };
        let mut r = self.plain(entry)?;
        r.material = Some((name.to_string(), shade));
        Ok(r)
    }
}

/// Width of the sprite after `mirror`, from the authored width.
fn mirrored_width(w: usize, mirror: Option<Mirror>) -> usize {
    match mirror {
        None => w,
        Some(Mirror::X) => 2 * w,
        Some(Mirror::XCentre) => (2 * w).saturating_sub(1),
    }
}

/// Row and legend checks of one grid; returns the width of its first row.
fn grid_issues(
    sprite: &Sprite,
    rows: &[String],
    path: &str,
    push: &mut impl FnMut(Fail, String),
) -> usize {
    let width = rows.first().map_or(0, |r| r.chars().count());
    for (r, row) in rows.iter().enumerate() {
        let rp = format!("{path}/{r}");
        let w = row.chars().count();
        if w != width {
            push(
                (
                    "scene.sprite.row_width",
                    format!("row {r} is {w} characters wide, row 0 is {width}"),
                    format!(
                        "Pad or trim row {r} to {width} characters so every row has the width of row 0."
                    ),
                ),
                rp.clone(),
            );
        }
        let mut missing: Vec<char> = Vec::new();
        for ch in row.chars() {
            if !sprite.legend.contains_key(ch.to_string().as_str()) && !missing.contains(&ch) {
                missing.push(ch);
            }
        }
        for ch in missing {
            let keys: Vec<&str> = sprite.legend.keys().map(String::as_str).collect();
            push(
                (
                    "scene.sprite.unknown_char",
                    format!("character `{ch}` in row {r} is not in the legend"),
                    format!(
                        "Add `{ch}` to the sprite's `legend` (palette index, hex, `<material>.<shade>`, or null for transparent), or use one of: {}.",
                        keys.join(" ")
                    ),
                ),
                rp.clone(),
            );
        }
    }
    width
}

/// Check a sprite against the scene palette (`#rrggbb` strings). Returns every problem found, with
/// paths relative to the sprite (`/legend/k`, `/grid/2`, `/materials/skin/ramp/1`, `/anchors/foot`).
pub fn validate(sprite: &Sprite, palette: &[String]) -> Vec<Issue> {
    let cx = Ctx { sprite, palette };
    let mut out = Vec::new();
    let mut push = |f: Fail, path: String| out.push(Issue::new(f.0, path, f.1, f.2));

    for (name, m) in &sprite.materials {
        let mp = format!("/materials/{}", escape(name));
        if name.is_empty() || name.contains('.') || name.chars().any(char::is_whitespace) {
            push(
                (
                    "scene.sprite.material_name",
                    format!("material name `{name}` is empty or contains `.` or whitespace"),
                    "Name materials with letters, digits, `-` or `_`, e.g. `skin`; the `.` separates the shade in `skin.1`."
                        .to_string(),
                ),
                mp.clone(),
            );
        }
        if m.ramp.is_empty() {
            push(
                (
                    "scene.sprite.ramp_empty",
                    format!("material `{name}` has an empty ramp"),
                    "List at least one palette colour in `ramp`, darkest first.".to_string(),
                ),
                format!("{mp}/ramp"),
            );
        }
        for (i, c) in m.ramp.iter().enumerate() {
            if let Err(f) = cx.plain(c) {
                push(f, format!("{mp}/ramp/{i}"));
            }
        }
    }

    for (key, value) in &sprite.legend {
        let kp = format!("/legend/{}", escape(key));
        if key.chars().count() != 1 {
            push(
                (
                    "scene.sprite.legend_key",
                    format!("legend key `{key}` is not a single character"),
                    "Use exactly one character per legend key.".to_string(),
                ),
                kp.clone(),
            );
        }
        if let Some(c) = value
            && let Err(f) = cx.colour(c)
        {
            push(f, kp);
        }
    }

    if !sprite.grid.is_empty() && !sprite.parts.is_empty() {
        push(
            (
                "scene.sprite.grid_and_parts",
                "sprite has both `grid` and `parts`".to_string(),
                "Give exactly one: a single `grid`, or `parts` (move the grid into a part)."
                    .to_string(),
            ),
            "/parts".to_string(),
        );
    }
    if sprite.grid.is_empty() && sprite.parts.is_empty() {
        push(
            (
                "scene.sprite.empty",
                "sprite has neither `grid` rows nor `parts`".to_string(),
                "Add at least one row of characters to `grid`, or a list of `parts` (exactly one of the two)."
                    .to_string(),
            ),
            "/grid".to_string(),
        );
    }
    let (full_w, height);
    if sprite.parts.is_empty() {
        let width = grid_issues(sprite, &sprite.grid, "/grid", &mut push);
        full_w = mirrored_width(width, sprite.mirror);
        if sprite.mirror.is_some() && full_w > MAX_MIRRORED_WIDTH {
            push(
                (
                    "scene.sprite.mirror_width",
                    format!("mirrored width {full_w} exceeds {MAX_MIRRORED_WIDTH}"),
                    format!(
                        "With `mirror` the grid holds only the left half; keep it at most {} columns wide.",
                        MAX_MIRRORED_WIDTH / 2
                    ),
                ),
                "/mirror".to_string(),
            );
        }
        height = sprite.grid.len();
    } else {
        if sprite.mirror.is_some() {
            push(
                (
                    "scene.sprite.mirror_with_parts",
                    "top-level `mirror` cannot be combined with `parts`".to_string(),
                    "Remove the sprite's `mirror` and set `mirror` on the parts that are symmetric."
                        .to_string(),
                ),
                "/mirror".to_string(),
            );
        }
        let (mut w, mut h) = (0usize, 0usize);
        let mut seen: Vec<&str> = Vec::new();
        for (i, part) in sprite.parts.iter().enumerate() {
            let pp = format!("/parts/{i}");
            if part.id.is_empty() || seen.contains(&part.id.as_str()) {
                push(
                    (
                        "scene.sprite.part_duplicate_id",
                        format!("part id `{}` is empty or used more than once", part.id),
                        "Give every part a unique, non-empty `id`.".to_string(),
                    ),
                    format!("{pp}/id"),
                );
            }
            seen.push(&part.id);
            if part.grid.is_empty() {
                push(
                    (
                        "scene.sprite.empty",
                        format!("part `{}` has no grid rows", part.id),
                        "Add at least one row of characters to the part's `grid`.".to_string(),
                    ),
                    format!("{pp}/grid"),
                );
            }
            let pw = mirrored_width(
                grid_issues(sprite, &part.grid, &format!("{pp}/grid"), &mut push),
                part.mirror,
            );
            let [ax, ay] = part.at;
            if ax < 0 || ay < 0 {
                push(
                    (
                        "scene.sprite.part_bounds",
                        format!("part `{}` is placed at [{ax}, {ay}], which is negative", part.id),
                        "Use `at` with x and y of 0 or more: `at` is the part's top-left cell in the composite, whose top-left is [0, 0]."
                            .to_string(),
                    ),
                    format!("{pp}/at"),
                );
            }
            w = w.max(ax.max(0) as usize + pw);
            h = h.max(ay.max(0) as usize + part.grid.len());
            let mut vseen: Vec<&str> = Vec::new();
            for (j, v) in part.variants.iter().enumerate() {
                let vp = format!("{pp}/variants/{j}");
                if v.id.is_empty() || vseen.contains(&v.id.as_str()) {
                    push(
                        (
                            "scene.sprite.variant_duplicate_id",
                            format!(
                                "variant id `{}` of part `{}` is empty or used more than once",
                                v.id, part.id
                            ),
                            "Give every variant of a part a unique, non-empty `id`.".to_string(),
                        ),
                        format!("{vp}/id"),
                    );
                }
                vseen.push(&v.id);
                if v.grid.is_empty() {
                    push(
                        (
                            "scene.sprite.empty",
                            format!("variant `{}` of part `{}` has no grid rows", v.id, part.id),
                            "Add at least one row of characters to the variant's `grid`."
                                .to_string(),
                        ),
                        format!("{vp}/grid"),
                    );
                }
                let vw = mirrored_width(
                    grid_issues(sprite, &v.grid, &format!("{vp}/grid"), &mut push),
                    v.mirror,
                );
                let (vx, vy) = (ax + v.at[0], ay + v.at[1]);
                if vx < 0 || vy < 0 {
                    push(
                        (
                            "scene.sprite.variant_bounds",
                            format!(
                                "variant `{}` of part `{}` sits at [{vx}, {vy}] in the composite, which is negative",
                                v.id, part.id
                            ),
                            "Raise the variant's `at` (or the part's) so that part `at` plus variant `at` is 0 or more in x and y."
                                .to_string(),
                        ),
                        format!("{vp}/at"),
                    );
                }
                w = w.max(vx.max(0) as usize + vw);
                h = h.max(vy.max(0) as usize + v.grid.len());
            }
        }
        if w > MAX_MIRRORED_WIDTH || h > MAX_MIRRORED_WIDTH {
            push(
                (
                    "scene.sprite.part_bounds",
                    format!("the parts span {w}x{h} cells, over the {MAX_MIRRORED_WIDTH} limit"),
                    format!(
                        "Keep every part's `at` plus its size within {MAX_MIRRORED_WIDTH} cells."
                    ),
                ),
                "/parts".to_string(),
            );
        }
        full_w = w;
        height = h;
    }
    crate::rig::validate_bones(sprite, full_w, height, &mut push);
    for key in &sprite.details {
        if key.chars().count() != 1 || !sprite.legend.contains_key(key) {
            push(
                (
                    "scene.sprite.detail_key",
                    format!("detail key `{key}` is not a single-character legend key"),
                    "List legend keys (one character each) in `details`.".to_string(),
                ),
                "/details".to_string(),
            );
        }
    }
    for (name, [x, y]) in &sprite.anchors {
        if *x < 0 || *y < 0 || *x as usize >= full_w || *y as usize >= height {
            push(
                (
                    "scene.sprite.anchor_range",
                    format!(
                        "anchor `{name}` at [{x}, {y}] is outside the {full_w}x{height} sprite"
                    ),
                    format!(
                        "Use x in 0..{full_w} and y in 0..{height}; anchors count cells of the final sprite (after `mirror`, before the outline's growth)."
                    ),
                ),
                format!("/anchors/{}", escape(name)),
            );
        }
    }
    if let Some(o) = &sprite.outline
        && let Err(f) = cx.colour(&o.color)
    {
        push(f, "/outline/color".to_string());
    }
    out
}

/// Resolve a sprite into palette indices: materials, hex colours, mirror, outline and anchors.
/// Returns the problems [`validate`] finds instead when the sprite is invalid. A sprite with none
/// of the DSL fields expands to exactly the grid its legend describes.
pub fn expand(sprite: &Sprite, palette: &[String]) -> Result<Expanded, Vec<Issue>> {
    let issues = validate(sprite, palette);
    if !issues.is_empty() {
        return Err(issues);
    }
    let cx = Ctx { sprite, palette };
    let mut groups: Vec<String> = Vec::new();
    let mut group = |name: String| -> usize {
        groups.iter().position(|g| *g == name).unwrap_or_else(|| {
            groups.push(name);
            groups.len() - 1
        })
    };

    // Legend resolved once per character: (palette index, group).
    let mut legend: BTreeMap<char, Option<(u32, usize)>> = BTreeMap::new();
    for (key, value) in &sprite.legend {
        let ch = key.chars().next().expect("validated single-char key");
        let cell = value.as_ref().map(|c| {
            let r = cx.colour(c).expect("validated colour");
            let name = r
                .material
                .map_or_else(|| format!("palette:{}", r.index), |(m, _)| m);
            (r.index, group(name))
        });
        legend.insert(ch, cell);
    }

    let detail: BTreeSet<char> = sprite
        .details
        .iter()
        .filter_map(|k| k.chars().next())
        .collect();
    let layout = |rows: &[String], mirror: Option<Mirror>| -> (usize, usize, Vec<Cell>) {
        let aw = rows.first().map_or(0, |r| r.chars().count());
        let mut cells = Vec::with_capacity(mirrored_width(aw, mirror) * rows.len());
        for row in rows {
            let left: Vec<Cell> = row
                .chars()
                .map(|ch| legend[&ch].map(|(i, g)| (i, g, detail.contains(&ch))))
                .collect();
            cells.extend(&left);
            match mirror {
                None => {}
                Some(Mirror::X) => cells.extend(left.iter().rev()),
                Some(Mirror::XCentre) => cells.extend(left[..left.len() - 1].iter().rev()),
            }
        }
        (mirrored_width(aw, mirror), rows.len(), cells)
    };
    type Laid<'a> = (&'a Part, usize, usize, Vec<Cell>, Vec<LaidVariant<'a>>);
    type LaidVariant<'a> = (&'a Variant, usize, usize, Vec<Cell>);
    let (w, h, body, laid) = if sprite.parts.is_empty() {
        let (w, h, body) = layout(&sprite.grid, sprite.mirror);
        (w, h, body, Vec::new())
    } else {
        let mut laid: Vec<Laid> = sprite
            .parts
            .iter()
            .map(|p| {
                let (pw, ph, cells) = layout(&p.grid, p.mirror);
                let variants = p
                    .variants
                    .iter()
                    .map(|v| {
                        let (vw, vh, vcells) = layout(&v.grid, v.mirror);
                        (v, vw, vh, vcells)
                    })
                    .collect();
                (p, pw, ph, cells, variants)
            })
            .collect();
        // Stable: ties keep authored order, later on top.
        laid.sort_by_key(|(p, ..)| p.z);
        // The composite holds every part and every variant.
        let w = laid
            .iter()
            .flat_map(|(p, pw, _, _, vs)| {
                std::iter::once(p.at[0] as usize + pw).chain(
                    vs.iter()
                        .map(|(v, vw, ..)| (p.at[0] + v.at[0]) as usize + vw),
                )
            })
            .max()
            .unwrap_or(0);
        let h = laid
            .iter()
            .flat_map(|(p, _, ph, _, vs)| {
                std::iter::once(p.at[1] as usize + ph).chain(
                    vs.iter()
                        .map(|(v, _, vh, _)| (p.at[1] + v.at[1]) as usize + vh),
                )
            })
            .max()
            .unwrap_or(0);
        let mut body: Vec<Cell> = vec![None; w * h];
        for (p, pw, ph, cells, _) in &laid {
            for y in 0..*ph {
                for x in 0..*pw {
                    if let Some(c) = cells[y * pw + x] {
                        body[(p.at[1] as usize + y) * w + p.at[0] as usize + x] = Some(c);
                    }
                }
            }
        }
        (w, h, body, laid)
    };

    let mut outline_index = None;
    let (pad, fw, fh, cells) = match &sprite.outline {
        None => (0, w, h, body),
        Some(o) => {
            let r = cx.colour(&o.color).expect("validated outline colour");
            outline_index = Some(r.index);
            let og = group("outline".to_string());
            let (fw, fh) = (w + 2, h + 2);
            let mut cells = vec![None; fw * fh];
            for y in 0..h {
                for x in 0..w {
                    cells[(y + 1) * fw + x + 1] = body[y * w + x];
                }
            }
            let opaque = |x: i32, y: i32| {
                x >= 0
                    && y >= 0
                    && (x as usize) < w
                    && (y as usize) < h
                    && body[y as usize * w + x as usize].is_some()
            };
            for y in 0..fh as i32 {
                for x in 0..fw as i32 {
                    let (bx, by) = (x - 1, y - 1);
                    if !opaque(bx, by)
                        && (opaque(bx - 1, by)
                            || opaque(bx + 1, by)
                            || opaque(bx, by - 1)
                            || opaque(bx, by + 1))
                    {
                        cells[y as usize * fw + x as usize] = Some((r.index, og, false));
                    }
                }
            }
            (1, fw, fh, cells)
        }
    };

    let shift = pad as i32;
    let parts = laid
        .iter()
        .map(|(p, pw, ph, cells, vs)| ExpandedPart {
            id: p.id.clone(),
            x: p.at[0] + shift,
            y: p.at[1] + shift,
            z: p.z,
            width: *pw,
            height: *ph,
            cells: cells.iter().map(|c| c.map(|(i, ..)| i)).collect(),
            group_of: cells.iter().map(|c| c.map(|(_, g, _)| g)).collect(),
            variants: vs
                .iter()
                .map(|(v, vw, vh, vcells)| ExpandedVariant {
                    id: v.id.clone(),
                    x: p.at[0] + v.at[0] + shift,
                    y: p.at[1] + v.at[1] + shift,
                    width: *vw,
                    height: *vh,
                    cells: vcells.iter().map(|c| c.map(|(i, ..)| i)).collect(),
                    group_of: vcells.iter().map(|c| c.map(|(_, g, _)| g)).collect(),
                })
                .collect(),
        })
        .collect();
    Ok(Expanded {
        width: fw,
        height: fh,
        pad,
        cells: cells.iter().map(|c| c.map(|(i, ..)| i)).collect(),
        group_of: cells.iter().map(|c| c.map(|(_, g, _)| g)).collect(),
        groups,
        anchors: sprite
            .anchors
            .iter()
            .map(|(k, [x, y])| (k.clone(), [x + shift, y + shift]))
            .collect(),
        is_detail: cells.iter().map(|c| c.is_some_and(|(.., d)| d)).collect(),
        parts,
        outline: outline_index,
    })
}

fn escape(key: &str) -> String {
    key.replace('~', "~0").replace('/', "~1")
}
