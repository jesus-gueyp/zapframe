//! Sprite lint (issue paths are relative to the sprite): warnings about a valid sprite that usually mean a drawing mistake.
//!
//! Thresholds: any orphan pixel warns; a material whose ramp has 2 or more shades warns when the
//! grid uses only 1 of them (cells of `details` keys are exempt from the orphan rule); a defined material that nothing references warns; more than
//! [`MAX_COLORS`] distinct palette colours warns.

use crate::expand::{Expanded, expand};
use crate::model::{ColorRef, Sprite};
use crate::{Clip, Motion, Rig, Track, VariantTrack};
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
    let outline_group = e.groups.iter().position(|g| g == "outline");
    let orphans = orphans_in(w, h, &e.group_of, &e.is_detail, outline_group, None);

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
        warnings.push(orphan_issue(&orphans, String::new(), ""));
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
        warnings.push(many_colors_issue(colors.len(), String::new(), ""));
    }
    variant_lints(sprite, &e, outline_group, &mut warnings);
    bone_lints(sprite, &e, &mut warnings);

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

/// `[x, y]` of every orphan: an opaque, non-outline, non-detail cell with no 4-neighbour of its
/// group. With `only`, just the cells marked there.
fn orphans_in(
    w: usize,
    h: usize,
    group_of: &[Option<usize>],
    is_detail: &[bool],
    outline_group: Option<usize>,
    only: Option<&[bool]>,
) -> Vec<[usize; 2]> {
    let at = |x: i64, y: i64| -> Option<usize> {
        if x < 0 || y < 0 || x as usize >= w || y as usize >= h {
            return None;
        }
        group_of[y as usize * w + x as usize]
    };
    let mut orphans = Vec::new();
    for y in 0..h {
        for x in 0..w {
            let i = y * w + x;
            let Some(g) = group_of[i] else {
                continue;
            };
            if Some(g) == outline_group || is_detail[i] || only.is_some_and(|o| !o[i]) {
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
    orphans
}

fn orphan_issue(orphans: &[[usize; 2]], path: String, prefix: &str) -> Issue {
    let shown: Vec<String> = orphans
        .iter()
        .take(8)
        .map(|[x, y]| format!("({x},{y})"))
        .collect();
    Issue::new(
        "sprite.check.orphan_pixels",
        path,
        format!(
            "{prefix}{} orphan pixel(s) with no 4-neighbour of the same colour group: {}{}",
            orphans.len(),
            shown.join(" "),
            if orphans.len() > 8 { " ..." } else { "" }
        ),
        "Join each one to a neighbour of its material or colour, or remove it; stray pixels read as noise at 1x.",
    )
}

fn many_colors_issue(n: usize, path: String, prefix: &str) -> Issue {
    Issue::new(
        "sprite.check.many_colors",
        path,
        format!("{prefix}{n} distinct palette colours used (more than {MAX_COLORS})"),
        "Merge near-identical colours; a character usually needs 3 shades per material and a few materials.",
    )
}

/// The orphan and colour lints on the composite as it looks with each variant shown: the part
/// swapped for the variant, every other part as authored, the outline redrawn. Orphans count only
/// the variant's own cells (the rest is checked on the composite already). Coordinates are those
/// of the final grid, as for the composite.
fn variant_lints(
    sprite: &Sprite,
    e: &Expanded,
    outline_group: Option<usize>,
    warnings: &mut Vec<Issue>,
) {
    let (w, h) = (e.width, e.height);
    for (pi, part) in e.parts.iter().enumerate() {
        let Some(authored) = sprite.parts.iter().position(|p| p.id == part.id) else {
            continue;
        };
        for (vj, v) in part.variants.iter().enumerate() {
            let mut cells = vec![None; w * h];
            let mut group = vec![None; w * h];
            let mut detail = vec![false; w * h];
            let mut mine = vec![false; w * h];
            for (qi, q) in e.parts.iter().enumerate() {
                let own = qi == pi;
                let (x0, y0, fw, fh, fc, fg, fd) = if own {
                    (
                        v.x,
                        v.y,
                        v.width,
                        v.height,
                        &v.cells,
                        &v.group_of,
                        &v.is_detail,
                    )
                } else {
                    (
                        q.x,
                        q.y,
                        q.width,
                        q.height,
                        &q.cells,
                        &q.group_of,
                        &q.is_detail,
                    )
                };
                for y in 0..fh {
                    for x in 0..fw {
                        let Some(c) = fc[y * fw + x] else {
                            continue;
                        };
                        let (cx, cy) = (x0 + x as i32, y0 + y as i32);
                        if cx < 0 || cy < 0 || cx as usize >= w || cy as usize >= h {
                            continue;
                        }
                        let i = cy as usize * w + cx as usize;
                        cells[i] = Some(c);
                        group[i] = fg[y * fw + x];
                        detail[i] = fd[y * fw + x];
                        mine[i] = own;
                    }
                }
            }
            if let (Some(oc), Some(og)) = (e.outline, outline_group) {
                let opaque: Vec<bool> = cells.iter().map(Option::is_some).collect();
                for y in 0..h {
                    for x in 0..w {
                        let i = y * w + x;
                        let near = (x > 0 && opaque[i - 1])
                            || (x + 1 < w && opaque[i + 1])
                            || (y > 0 && opaque[i - w])
                            || (y + 1 < h && opaque[i + w]);
                        if !opaque[i] && near {
                            cells[i] = Some(oc);
                            group[i] = Some(og);
                        }
                    }
                }
            }
            let path = format!("/parts/{authored}/variants/{vj}");
            let prefix = format!("variant `{}.{}`: ", part.id, v.id);
            let orphans = orphans_in(w, h, &group, &detail, outline_group, Some(&mine));
            if !orphans.is_empty() {
                warnings.push(orphan_issue(&orphans, path.clone(), &prefix));
            }
            let colors: BTreeSet<u32> = cells.iter().flatten().copied().collect();
            if colors.len() > MAX_COLORS {
                warnings.push(many_colors_issue(colors.len(), path, &prefix));
            }
        }
    }
}

// ------------------------------------------------------------------------------ rig coherence

/// Words in a part id that say which bone must carry it. The id is split into lowercase words at
/// `_`, `-` and digit boundaries (`hair_back` -> hair, back; `ear2` -> ear).
const HEAD_PARTS: &[&str] = &[
    "hair",
    "bangs",
    "fringe",
    "ponytail",
    "braid",
    "ear",
    "ears",
    "eye",
    "eyes",
    "pupil",
    "brow",
    "brows",
    "eyebrow",
    "lash",
    "lashes",
    "face",
    "mouth",
    "lip",
    "lips",
    "tongue",
    "teeth",
    "nose",
    "snout",
    "muzzle",
    "beak",
    "jaw",
    "cheek",
    "beard",
    "mustache",
    "moustache",
    "whisker",
    "whiskers",
    "hat",
    "cap",
    "hood",
    "helmet",
    "crown",
    "horn",
    "horns",
    "antler",
    "antlers",
];
const HAND_PARTS: &[&str] = &[
    "hand", "hands", "fist", "finger", "fingers", "thumb", "palm", "glove", "mitten",
];
const FOOT_PARTS: &[&str] = &[
    "foot", "feet", "shoe", "shoes", "boot", "boots", "hoof", "toe", "toes",
];

/// Bones that carry a kind of part, most specific first: the first tier any bone of the sprite
/// matches is the one the part must hang from.
const HEAD_BONES: &[&[&str]] = &[&["head", "skull"]];
const HAND_BONES: &[&[&str]] = &[&["forearm", "lowerarm", "wrist"], &["arm"]];
const FOOT_BONES: &[&[&str]] = &[&["shin", "calf", "lowerleg", "ankle"], &["leg", "thigh"]];

fn words(id: &str) -> Vec<String> {
    let mut out: Vec<String> = Vec::new();
    let mut cur = String::new();
    let mut digit = false;
    for c in id.chars() {
        if !c.is_alphanumeric() || (!cur.is_empty() && c.is_ascii_digit() != digit) {
            if !cur.is_empty() {
                out.push(std::mem::take(&mut cur));
            }
            if !c.is_alphanumeric() {
                continue;
            }
        }
        digit = c.is_ascii_digit();
        cur.extend(c.to_lowercase());
    }
    if !cur.is_empty() {
        out.push(cur);
    }
    out
}

/// Side word of an id: `l`/`left`, `r`/`right`, `near`, `far`.
fn side(w: &[String]) -> Option<&'static str> {
    w.iter().find_map(|x| match x.as_str() {
        "l" | "left" => Some("l"),
        "r" | "right" => Some("r"),
        "near" => Some("near"),
        "far" => Some("far"),
        _ => None,
    })
}

/// The bone ids from `id` up to the root: the part's own bone and its ancestors. Empty for a part
/// without a bone (it stays at rest, attached to the root).
fn chain(sprite: &Sprite, id: &str) -> Vec<String> {
    let mut out = Vec::new();
    let mut cur = sprite.bones.iter().find(|b| b.part == id);
    while let Some(b) = cur {
        if out.contains(&b.part) {
            break;
        }
        out.push(b.part.clone());
        cur = b
            .parent
            .as_deref()
            .and_then(|p| sprite.bones.iter().find(|x| x.part == p));
    }
    out
}

/// Path of the field to fix for a part: its bone's `parent` (or the bone), or the part itself
/// when it has no bone.
fn attach_path(sprite: &Sprite, id: &str) -> String {
    match sprite.bones.iter().position(|b| b.part == id) {
        Some(b) if sprite.bones[b].parent.is_some() => format!("/bones/{b}/parent"),
        Some(b) => format!("/bones/{b}"),
        None => format!(
            "/parts/{}",
            sprite.parts.iter().position(|p| p.id == id).unwrap_or(0)
        ),
    }
}

/// How a part hangs, for messages.
fn hangs(sprite: &Sprite, id: &str) -> String {
    match sprite.bones.iter().find(|b| b.part == id) {
        Some(b) => match &b.parent {
            Some(p) => format!("hangs off `{p}`"),
            None => "is a root bone".to_string(),
        },
        None => "has no bone (it stays still)".to_string(),
    }
}

/// Parts on the wrong bone, at rest. Two rules, at most one warning per part:
///
/// - **Region**: a part whose opaque cells lie mostly (half or more) inside the bounding box of
///   another, larger (1.5x the cells) boned part `B` that hangs below the part's own anchor (the
///   part's parent bone is an ancestor of `B`, or the part has no bone or is a root): it belongs
///   to `B` but will not follow it (`sprite.check.part_off_bone`). A part on a limb of its own (a
///   far hand behind the near one) is only layered and is not flagged.
/// - **Name**: a part named like a head part (hair, ear, eye, face, mouth, hat...), a hand (hand,
///   fist, finger...) or a foot (foot, shoe, boot...) whose chain of bones does not include the
///   bone that carries such parts in this sprite: `head`/`skull`; the forearm (`forearm`,
///   `lowerarm`, `wrist`, else `arm`); the lower leg (`shin`, `calf`, `lowerleg`, `ankle`, else
///   `leg`, `thigh`), of the same side (`l`, `r`, `left`, `right`, `near`, `far`) when the sprite
///   has one (`sprite.check.part_bone_name`).
fn bone_lints(sprite: &Sprite, e: &Expanded, warnings: &mut Vec<Issue>) {
    if sprite.bones.is_empty() {
        return;
    }
    let cells = |p: &crate::ExpandedPart| -> Vec<(i32, i32)> {
        let mut v = Vec::new();
        for y in 0..p.height {
            for x in 0..p.width {
                if p.cells[y * p.width + x].is_some() {
                    v.push((p.x + x as i32, p.y + y as i32));
                }
            }
        }
        v
    };
    let parts: Vec<(&str, Vec<(i32, i32)>)> = sprite
        .parts
        .iter()
        .filter_map(|sp| e.parts.iter().find(|p| p.id == sp.id))
        .map(|p| (p.id.as_str(), cells(p)))
        .collect();
    let boxes: Vec<Option<[i32; 4]>> = parts
        .iter()
        .map(|(_, c)| {
            if c.is_empty() {
                return None;
            }
            let (mut x0, mut y0, mut x1, mut y1) = (i32::MAX, i32::MAX, i32::MIN, i32::MIN);
            for &(x, y) in c {
                (x0, y0, x1, y1) = (x0.min(x), y0.min(y), x1.max(x + 1), y1.max(y + 1));
            }
            Some([x0, y0, x1, y1])
        })
        .collect();
    let chains: Vec<Vec<String>> = parts.iter().map(|(id, _)| chain(sprite, id)).collect();
    let boned = |id: &str| sprite.bones.iter().any(|b| b.part == id);
    for (pi, (pid, pc)) in parts.iter().enumerate() {
        if pc.is_empty() {
            continue;
        }
        // Region rule.
        let mut best: Option<(f64, i32, usize)> = None;
        for (qi, (qid, qc)) in parts.iter().enumerate() {
            let Some([x0, y0, x1, y1]) = boxes[qi] else {
                continue;
            };
            // Only a bone below where the part hangs: the part is anchored higher up the chain
            // than the bone it sits on (back hair on the body instead of the head). A part on a
            // limb of its own (a far hand behind a near one) is layered, not misattached.
            let anchor = sprite
                .bones
                .iter()
                .find(|b| b.part == *pid)
                .map(|b| b.parent.as_deref());
            let below = match anchor {
                None | Some(None) => true,
                Some(Some(parent)) => chains[qi].iter().any(|c| c == parent),
            };
            if qi == pi
                || !boned(qid)
                || !below
                || chains[pi].iter().any(|c| c == qid)
                || chains[qi].iter().any(|c| c == pid)
                || (qc.len() as f64) < 1.5 * pc.len() as f64
            {
                continue;
            }
            let inside = pc
                .iter()
                .filter(|&&(x, y)| x >= x0 && x < x1 && y >= y0 && y < y1)
                .count();
            let share = inside as f64 / pc.len() as f64;
            let area = (x1 - x0) * (y1 - y0);
            if best.is_none_or(|(s, a, _)| share > s || (share == s && area < a)) {
                best = Some((share, area, qi));
            }
        }
        if let Some((share, _, qi)) = best
            && share >= 0.5
        {
            let q = parts[qi].0;
            let has_bone = boned(pid);
            warnings.push(Issue::new(
                "sprite.check.part_off_bone",
                attach_path(sprite, pid),
                format!(
                    "part `{pid}` sits {:.0}% inside the region of bone `{q}` but {}, so it does not follow `{q}` and shows twice when `{q}` moves",
                    share * 100.0,
                    hangs(sprite, pid)
                ),
                if has_bone {
                    format!(
                        "Set the `parent` of bone `{pid}` to `{q}` (or to a bone below `{q}`), or move its cells into `{q}`'s grid. The check compares each part's cells with the bounding box of every other bone's part."
                    )
                } else {
                    format!(
                        "Give `{pid}` a bone with `parent` `{q}` (pivot on the joint), or move its cells into `{q}`'s grid. The check compares each part's cells with the bounding box of every other bone's part."
                    )
                },
            ));
            continue;
        }
        // Name rule.
        let w = words(pid);
        let (kind, tiers, needs) = if w.iter().any(|x| HEAD_PARTS.contains(&x.as_str())) {
            ("a head part", HEAD_BONES, "the head")
        } else if w.iter().any(|x| HAND_PARTS.contains(&x.as_str())) {
            ("a hand", HAND_BONES, "the forearm")
        } else if w.iter().any(|x| FOOT_PARTS.contains(&x.as_str())) {
            ("a foot", FOOT_BONES, "the lower leg")
        } else {
            continue;
        };
        if tiers
            .iter()
            .any(|t| w.iter().any(|x| t.contains(&x.as_str())))
        {
            continue; // the part is itself a carrier (`head_hair` is the head).
        }
        let Some(mut carriers) = tiers.iter().find_map(|t| {
            let c: Vec<&str> = sprite
                .bones
                .iter()
                .map(|b| b.part.as_str())
                .filter(|b| words(b).iter().any(|x| t.contains(&x.as_str())))
                .collect();
            (!c.is_empty()).then_some(c)
        }) else {
            continue;
        };
        if let Some(sd) = side(&w) {
            let same: Vec<&str> = carriers
                .iter()
                .copied()
                .filter(|c| side(&words(c)) == Some(sd))
                .collect();
            if !same.is_empty() {
                carriers = same;
            }
        }
        if chains[pi].iter().any(|c| carriers.contains(&c.as_str())) {
            continue;
        }
        let list = carriers
            .iter()
            .map(|c| format!("`{c}`"))
            .collect::<Vec<_>>()
            .join(" or ");
        warnings.push(Issue::new(
            "sprite.check.part_bone_name",
            attach_path(sprite, pid),
            format!(
                "part `{pid}` is named like {kind} but {}, not {list}, so it does not follow {needs}",
                hangs(sprite, pid)
            ),
            format!(
                "Give `{pid}` a bone whose `parent` is {list} (or a bone below it). The check reads part ids: hair, ears, eyes, face, mouth and hats go on the head, hands on the forearm, feet on the lower leg; rename the part if it is something else."
            ),
        ));
    }
}

/// Times at which [`check_poses`] compares the posed rig with its rest pose: 24 even samples of
/// the clip plus every keyframe key.
const POSE_SAMPLES: usize = 24;

/// Lint a rigged sprite as one instance poses it (its loop-snapped `motions`, `keyframes` and
/// `variant_tracks`, over `clip`), sampled at every keyframe key and 24 times over the clip. For
/// two parts on different chains of bones (neither is the other's ancestor):
///
/// - `sprite.check.part_overlap`: their bounding boxes at rest (with the variants shown at that
///   time) are apart (not even touching), yet
///   once posed they overlap by at least 3 cells and half of the smaller part: one passes
///   through the other (an arm through the head). Parts that touch or overlap at rest are layered
///   on purpose (`z`) and may cross, as the near and far limbs of a side view do.
/// - `sprite.check.part_uncovered`: a part drawn over another at rest moves away and uncovers at
///   least 3 cells and a tenth of it, while the covered part never moves relative to the bone they
///   share: the hidden part was meant to move with the one that covered it (back hair left on the
///   body shows twice when the head turns).
///
/// Each pair is reported once, at the time it is worst. Paths are relative to the instance layer:
/// the key nearest in time on a track of either part's chain (`/keyframes/<k>/keys/<j>`), else
/// `/motions`. A sprite without bones, or an invalid or still rig, gives nothing.
pub fn check_poses(
    sprite: &Sprite,
    palette: &[String],
    motions: &[Motion],
    tracks: &[Track],
    variant_tracks: &[VariantTrack],
    clip: Clip,
) -> Vec<Issue> {
    if sprite.bones.is_empty() {
        return Vec::new();
    }
    let Ok(e) = expand(sprite, palette) else {
        return Vec::new();
    };
    let Ok(rig) = Rig::new(&e, sprite, motions, tracks, variant_tracks, clip, 0) else {
        return Vec::new();
    };
    if !rig.is_moving() {
        return Vec::new();
    }
    let cv = rig.canvas();
    let ids: Vec<&str> = e.parts.iter().map(|p| p.id.as_str()).collect();
    let n = ids.len();
    let chains: Vec<Vec<String>> = ids.iter().map(|id| chain(sprite, id)).collect();
    let related = |a: usize, b: usize| {
        chains[a].iter().any(|c| c == ids[b]) || chains[b].iter().any(|c| c == ids[a])
    };
    let mut times: Vec<f64> = (0..POSE_SAMPLES)
        .map(|k| clip.duration_s * k as f64 / POSE_SAMPLES as f64)
        .chain(tracks.iter().flat_map(|t| t.keys.iter().map(|k| k.t)))
        .collect();
    times.sort_by(f64::total_cmp);
    times.dedup_by(|a, b| (*a - *b).abs() < 1e-9);

    // Bounding box of a part's cells on the rig canvas.
    let bbox = |cells: &[usize]| -> Option<[usize; 4]> {
        let (mut x0, mut y0, mut x1, mut y1) = (usize::MAX, usize::MAX, 0, 0);
        for &i in cells {
            let (x, y) = (i % cv.width, i / cv.width);
            (x0, y0, x1, y1) = (x0.min(x), y0.min(y), x1.max(x + 1), y1.max(y + 1));
        }
        (!cells.is_empty()).then_some([x0, y0, x1, y1])
    };
    // Apart: the boxes neither overlap nor touch.
    let apart = |p: Option<[usize; 4]>, q: Option<[usize; 4]>| match (p, q) {
        (Some(p), Some(q)) => p[2] < q[0] || q[2] < p[0] || p[3] < q[1] || q[3] < p[1],
        _ => false,
    };
    // The bone two parts share (the first of `a`'s chain in `b`'s), as a part index.
    let shared = |a: usize, b: usize| -> Option<usize> {
        chains[a]
            .iter()
            .find(|c| chains[b].contains(c))
            .and_then(|c| ids.iter().position(|id| id == c))
    };
    let poses: Vec<Vec<crate::PartPose>> = times.iter().map(|&t| rig.pose(t)).collect();
    let same = |p: &crate::PartPose, q: &crate::PartPose| {
        (p.deg - q.deg).abs() < 1e-6 && (p.tx - q.tx).abs() < 1e-6 && (p.ty - q.ty).abs() < 1e-6
    };
    let identity = crate::PartPose {
        deg: 0.0,
        tx: 0.0,
        ty: 0.0,
    };
    // Part `a` never moves relative to the bone it shares with `b` (or the root).
    let still = |a: usize, b: usize| {
        let base = shared(a, b);
        poses
            .iter()
            .all(|ps| same(&ps[a], base.map_or(&identity, |i| &ps[i])))
    };

    // Passing through: at least half of the smaller part (a touch, a paw at the mouth, is less).
    let threshold = |a: usize, b: usize, sizes: &[usize]| {
        3usize.max((sizes[a].min(sizes[b]) as f64 * 0.5).ceil() as usize)
    };
    let mut mask = vec![false; cv.width * cv.height];
    let overlap = |a: &[usize], b: &[usize], mask: &mut Vec<bool>| -> usize {
        for &i in a {
            mask[i] = true;
        }
        let o = b.iter().filter(|&&i| mask[i]).count();
        for &i in a {
            mask[i] = false;
        }
        o
    };
    // Per (code, a, b): (cells, time).
    let mut worst: BTreeMap<(&'static str, usize, usize), (usize, f64)> = BTreeMap::new();
    let mut note = |key: (&'static str, usize, usize), cells: usize, t: f64| {
        if worst.get(&key).is_none_or(|(x, _)| cells > *x) {
            worst.insert(key, (cells, t));
        }
    };
    for &t in &times {
        let posed = rig.part_cells(t, true);
        let rest = rig.part_cells(t, false);
        let sizes: Vec<usize> = posed.iter().map(Vec::len).collect();
        // At rest with the frames (variants) shown at `t`: a variant that reaches another part
        // (a paw raised to the mouth) is drawn that way on purpose.
        let boxes: Vec<Option<[usize; 4]>> = rest.iter().map(|c| bbox(c)).collect();
        for a in 0..n {
            for b in a + 1..n {
                if related(a, b) || (chains[a].is_empty() && chains[b].is_empty()) {
                    continue;
                }
                let o_posed = overlap(&posed[a], &posed[b], &mut mask);
                let o_rest = overlap(&rest[a], &rest[b], &mut mask);
                if apart(boxes[a], boxes[b]) && o_posed >= threshold(a, b, &sizes) {
                    note(("sprite.check.part_overlap", a, b), o_posed, t);
                }
                // `b` is drawn over `a` (later in draw order).
                let uncovered = o_rest.saturating_sub(o_posed);
                let need = 3usize.max((rest[a].len() as f64 * 0.1).ceil() as usize);
                if uncovered >= need && still(a, b) && !still(b, a) {
                    note(("sprite.check.part_uncovered", a, b), uncovered, t);
                }
            }
        }
    }
    let mut out = Vec::new();
    for ((code, a, b), (cells, t)) in worst {
        let on_chain = |bone: &str| chains[a].iter().chain(&chains[b]).any(|c| c == bone);
        // The related key nearest in time: the pose that drives the parts.
        let path = tracks
            .iter()
            .enumerate()
            .filter(|(_, tr)| on_chain(&tr.bone))
            .flat_map(|(k, tr)| {
                tr.keys
                    .iter()
                    .enumerate()
                    .map(move |(j, key)| ((key.t - t).abs(), k, j))
            })
            .min_by(|x, y| x.0.total_cmp(&y.0).then((x.1, x.2).cmp(&(y.1, y.2))))
            .map_or_else(
                || "/motions".to_string(),
                |(_, k, j)| format!("/keyframes/{k}/keys/{j}"),
            );
        let (pa, pb) = (ids[a], ids[b]);
        out.push(if code == "sprite.check.part_overlap" {
            Issue::new(
                code,
                path,
                format!(
                    "parts `{pa}` and `{pb}` are apart at rest but overlap by {cells} cells at t = {t:.2} s: one passes through the other"
                ),
                "Reduce that rotation or translation, move the pivot onto the joint, or change the pose so the parts do not cross; parts meant to overlap belong on one chain of bones (a parent and its child) or touch at rest. The check samples every keyframe key and 24 times over the clip.",
            )
        } else {
            let base = shared(a, b).map_or("the root".to_string(), |i| format!("`{}`", ids[i]));
            Issue::new(
                code,
                path,
                format!(
                    "part `{pb}` moves away and uncovers {cells} cells of `{pa}` at t = {t:.2} s, while `{pa}` stays still on {base}: the hidden part shows (twice, when it repeats what `{pb}` draws)"
                ),
                format!(
                    "Attach `{pa}` to `{pb}`: give it a bone with `parent` `{pb}` (or set its bone's `parent`), so it moves with what covers it; or remove the cells of `{pa}` that `{pb}` is meant to hide."
                ),
            )
        });
    }
    out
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
