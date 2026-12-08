//! Sprite import: turn a reference image into a DSL sprite.
//!
//! The pipeline is deterministic and has no randomness: background removal, crop to the subject,
//! area-average pixelization in linear light, optional colour reduction (k-means in OKLab),
//! nearest-palette mapping in OKLab (no dithering), a conservative cleanup, an optional outline
//! colour and optional material ramps grouped by hue. Decoding image files is the caller's job:
//! [`import`] takes decoded straight-alpha sRGB pixels.

use crate::model::{ColorRef, Material, Outline, Sprite};
use crate::{Expanded, expand};
use std::collections::{BTreeMap, BTreeSet};
use zf_core::Issue;

/// OKLab distance under which a pixel counts as background in `Background::Auto` and
/// `Background::Key`.
pub const BG_TOLERANCE: f64 = 0.08;
/// A target cell is opaque when at least this share of its source area is subject.
pub const COVERAGE_THRESHOLD: f64 = 0.5;
/// Largest target height in cells: the height of the tallest canvas (540x960), so a reference can
/// become a full-screen background.
pub const MAX_HEIGHT: usize = 960;
/// Largest target width in cells: the width of the widest canvas (540x960).
pub const MAX_WIDTH: usize = 540;
/// Chroma under which a colour is neutral (no hue) when grouping materials.
const NEUTRAL_CHROMA: f64 = 0.03;
/// Hue gap in degrees that separates two materials.
const HUE_GAP: f64 = 25.0;
/// Legend characters handed out in order, after `.` for transparent.
/// The digits and letters come first, so a sprite of up to 62 colours keeps the legend it always had;
/// the symbols after them let a full-screen import use a whole 64-colour palette.
const LEGEND_CHARS: &str =
    "0123456789abcdefghijklmnopqrstuvwxyzABCDEFGHIJKLMNOPQRSTUVWXYZ!#$%&*+-:;<=>?@^_|~";

/// A decoded image: row-major straight-alpha sRGB.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Image {
    pub width: usize,
    pub height: usize,
    pub rgba: Vec<[u8; 4]>,
}

/// How the subject is separated from its background.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Background {
    /// Use the alpha channel when the image has transparency; otherwise flood-fill from the
    /// borders over pixels within [`BG_TOLERANCE`] (OKLab) of the dominant border colour.
    Auto,
    /// Keep every opaque pixel (alpha still respected).
    None,
    /// Every pixel within [`BG_TOLERANCE`] (OKLab) of this colour is background, anywhere.
    Key([u8; 3]),
}

/// Outline choice of the imported sprite.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum OutlineChoice {
    /// A palette colour darker than the subject's darkest colour with a close hue.
    Auto,
    None,
    /// `#rrggbb` (the nearest palette colour is used) or a palette index.
    Colour(String),
}

#[derive(Debug, Clone)]
pub struct ImportOptions {
    pub id: String,
    /// Subject height in cells (before the outline adds 2).
    pub height: usize,
    pub background: Background,
    pub outline: OutlineChoice,
    /// Group the used colours into material ramps by hue.
    pub materials: bool,
    /// Reduce the subject to at most this many colours before the palette mapping.
    pub colors: Option<usize>,
    /// Mirror the result horizontally.
    pub flip: bool,
}

#[derive(Debug, Clone)]
pub struct Imported {
    pub sprite: Sprite,
    /// The sprite expanded (outline included).
    pub expanded: Expanded,
    /// The reference cropped to the subject's bounding box (flipped when requested).
    pub crop: Image,
    /// Palette indices used by the subject, ascending (outline colour excluded unless the subject
    /// uses it).
    pub colors: Vec<u32>,
    /// Palette index of the outline, when there is one.
    pub outline: Option<u32>,
    /// Cells changed or removed by the cleanup.
    pub cleaned: usize,
    /// How the background was removed: `alpha`, `flood`, `key` or `none`.
    pub background: &'static str,
}

fn fail(
    code: &str,
    path: impl Into<String>,
    msg: impl Into<String>,
    hint: impl Into<String>,
) -> Vec<Issue> {
    vec![Issue::new(code, path, msg, hint)]
}

// ------------------------------------------------------------------ colour

fn to_linear(v: u8) -> f64 {
    let c = f64::from(v) / 255.0;
    if c <= 0.04045 {
        c / 12.92
    } else {
        ((c + 0.055) / 1.055).powf(2.4)
    }
}

fn to_srgb(l: f64) -> u8 {
    let l = l.clamp(0.0, 1.0);
    let c = if l <= 0.003_130_8 {
        l * 12.92
    } else {
        1.055 * l.powf(1.0 / 2.4) - 0.055
    };
    (c * 255.0).round().clamp(0.0, 255.0) as u8
}

/// OKLab `[L, a, b]` of an sRGB colour.
pub fn oklab(rgb: [u8; 3]) -> [f64; 3] {
    let (r, g, b) = (to_linear(rgb[0]), to_linear(rgb[1]), to_linear(rgb[2]));
    let l = (0.412_221_470_8 * r + 0.536_332_536_3 * g + 0.051_445_992_9 * b).cbrt();
    let m = (0.211_903_498_2 * r + 0.680_699_545_1 * g + 0.107_396_956_6 * b).cbrt();
    let s = (0.088_302_461_9 * r + 0.281_718_837_6 * g + 0.629_978_700_5 * b).cbrt();
    [
        0.210_454_255_3 * l + 0.793_617_785_0 * m - 0.004_072_046_8 * s,
        1.977_998_495_1 * l - 2.428_592_205_0 * m + 0.450_593_709_9 * s,
        0.025_904_037_1 * l + 0.782_771_766_2 * m - 0.808_675_766_0 * s,
    ]
}

fn dist2(a: [f64; 3], b: [f64; 3]) -> f64 {
    (a[0] - b[0]).powi(2) + (a[1] - b[1]).powi(2) + (a[2] - b[2]).powi(2)
}

fn parse_hex(s: &str) -> Option<[u8; 3]> {
    let h = s.strip_prefix('#')?;
    if h.len() != 6 || !h.is_ascii() {
        return None;
    }
    let v = u32::from_str_radix(h, 16).ok()?;
    Some([(v >> 16) as u8, (v >> 8) as u8, v as u8])
}

fn nearest(labs: &[[f64; 3]], c: [f64; 3]) -> u32 {
    let mut best = (f64::INFINITY, 0usize);
    for (i, l) in labs.iter().enumerate() {
        let d = dist2(*l, c);
        if d < best.0 {
            best = (d, i);
        }
    }
    best.1 as u32
}

// -------------------------------------------------------------- background

fn foreground(img: &Image, bg: Background) -> (Vec<bool>, &'static str) {
    let n = img.width * img.height;
    let has_alpha = img.rgba.iter().any(|p| p[3] < 255);
    let mut mask: Vec<bool> = img.rgba.iter().map(|p| p[3] >= 128).collect();
    match bg {
        Background::None => (mask, "none"),
        Background::Key(k) => {
            let kl = oklab(k);
            for (m, p) in mask.iter_mut().zip(&img.rgba) {
                if *m && dist2(oklab([p[0], p[1], p[2]]), kl) <= BG_TOLERANCE * BG_TOLERANCE {
                    *m = false;
                }
            }
            (mask, "key")
        }
        Background::Auto if has_alpha => (mask, "alpha"),
        Background::Auto => {
            let (w, h) = (img.width, img.height);
            let border: Vec<usize> = (0..n)
                .filter(|i| i % w == 0 || i % w == w - 1 || i / w == 0 || i / w == h - 1)
                .collect();
            // Dominant border colour: the fullest 4-bit-per-channel bucket, averaged.
            let mut buckets: BTreeMap<[u8; 3], (usize, [u64; 3])> = BTreeMap::new();
            for &i in &border {
                let p = img.rgba[i];
                let e = buckets
                    .entry([p[0] >> 4, p[1] >> 4, p[2] >> 4])
                    .or_insert((0, [0; 3]));
                e.0 += 1;
                for (acc, v) in e.1.iter_mut().zip(p) {
                    *acc += u64::from(v);
                }
            }
            let (_, (cnt, sum)) = buckets
                .iter()
                .max_by_key(|(k, (c, _))| (*c, std::cmp::Reverse(**k)))
                .expect("a non-empty image has border pixels");
            let reference = oklab([
                (sum[0] / *cnt as u64) as u8,
                (sum[1] / *cnt as u64) as u8,
                (sum[2] / *cnt as u64) as u8,
            ]);
            let tol2 = BG_TOLERANCE * BG_TOLERANCE;
            let near: Vec<bool> = img
                .rgba
                .iter()
                .map(|p| dist2(oklab([p[0], p[1], p[2]]), reference) <= tol2)
                .collect();
            let mut seen = vec![false; n];
            let mut stack: Vec<usize> = border.into_iter().filter(|&i| near[i]).collect();
            for &i in &stack {
                seen[i] = true;
            }
            while let Some(i) = stack.pop() {
                let (x, y) = (i % w, i / w);
                let mut push = |j: usize| {
                    if near[j] && !seen[j] {
                        seen[j] = true;
                        stack.push(j);
                    }
                };
                if x > 0 {
                    push(i - 1);
                }
                if x + 1 < w {
                    push(i + 1);
                }
                if y > 0 {
                    push(i - w);
                }
                if y + 1 < h {
                    push(i + w);
                }
            }
            (seen.iter().map(|s| !s).collect(), "flood")
        }
    }
}

// ------------------------------------------------------------- pixelize

/// Area-average `src` (with its subject mask) down or up to `w x h` cells. Colours average in
/// linear light over subject pixels only; a cell is opaque by subject coverage.
fn pixelize(src: &Image, mask: &[bool], w: usize, h: usize) -> Vec<Option<[u8; 3]>> {
    let (sw, sh) = (src.width as f64, src.height as f64);
    let mut out = Vec::with_capacity(w * h);
    for ty in 0..h {
        let (y0, y1) = (ty as f64 * sh / h as f64, (ty + 1) as f64 * sh / h as f64);
        for tx in 0..w {
            let (x0, x1) = (tx as f64 * sw / w as f64, (tx + 1) as f64 * sw / w as f64);
            let (mut total, mut fg, mut acc) = (0.0, 0.0, [0.0; 3]);
            for sy in (y0.floor() as usize)..(y1.ceil() as usize).min(src.height) {
                let wy = (sy as f64 + 1.0).min(y1) - (sy as f64).max(y0);
                for sx in (x0.floor() as usize)..(x1.ceil() as usize).min(src.width) {
                    let wx = (sx as f64 + 1.0).min(x1) - (sx as f64).max(x0);
                    let wgt = wx * wy;
                    total += wgt;
                    let i = sy * src.width + sx;
                    if mask[i] {
                        fg += wgt;
                        let p = src.rgba[i];
                        for (c, a) in acc.iter_mut().enumerate() {
                            *a += wgt * to_linear(p[c]);
                        }
                    }
                }
            }
            out.push((total > 0.0 && fg / total >= COVERAGE_THRESHOLD).then(|| {
                [
                    to_srgb(acc[0] / fg),
                    to_srgb(acc[1] / fg),
                    to_srgb(acc[2] / fg),
                ]
            }));
        }
    }
    out
}

// ------------------------------------------------------------ reduction

/// Deterministic k-means in OKLab over the distinct colours (weighted by cell count). Seeds: the
/// most common colour, then repeatedly the colour with the largest `distance² x count` to the
/// seeds so far. Returns the cluster centre (OKLab) of every distinct colour.
fn reduce(colors: &BTreeMap<[u8; 3], usize>, k: usize) -> BTreeMap<[u8; 3], [f64; 3]> {
    let items: Vec<([u8; 3], [f64; 3], f64)> = colors
        .iter()
        .map(|(c, n)| (*c, oklab(*c), *n as f64))
        .collect();
    if items.len() <= k {
        return items.iter().map(|(c, l, _)| (*c, *l)).collect();
    }
    let first = items
        .iter()
        .enumerate()
        .max_by(|a, b| a.1.2.total_cmp(&b.1.2).then(b.0.cmp(&a.0)))
        .map_or(0, |(i, _)| i);
    let mut centres = vec![items[first].1];
    while centres.len() < k {
        let score = |l: [f64; 3], n: f64| {
            centres
                .iter()
                .map(|c| dist2(*c, l))
                .fold(f64::INFINITY, f64::min)
                * n
        };
        let pick = items
            .iter()
            .enumerate()
            .max_by(|a, b| {
                score(a.1.1, a.1.2)
                    .total_cmp(&score(b.1.1, b.1.2))
                    .then(b.0.cmp(&a.0))
            })
            .map_or(0, |(i, _)| i);
        centres.push(items[pick].1);
    }
    let mut assign = vec![usize::MAX; items.len()];
    for _ in 0..32 {
        let next: Vec<usize> = items
            .iter()
            .map(|(_, l, _)| nearest(&centres, *l) as usize)
            .collect();
        if next == assign {
            break;
        }
        assign = next;
        for (ci, centre) in centres.iter_mut().enumerate() {
            let (mut w, mut sum) = (0.0, [0.0; 3]);
            for ((_, l, n), a) in items.iter().zip(&assign) {
                if *a == ci {
                    w += n;
                    for (s, v) in sum.iter_mut().zip(l) {
                        *s += n * v;
                    }
                }
            }
            if w > 0.0 {
                *centre = [sum[0] / w, sum[1] / w, sum[2] / w];
            }
        }
    }
    items
        .iter()
        .zip(&assign)
        .map(|((c, _, _), a)| (*c, centres[*a]))
        .collect()
}

// -------------------------------------------------------------- cleanup

type Cells = Vec<Option<u32>>;

fn neighbours4(cells: &Cells, w: usize, h: usize, x: usize, y: usize) -> [Option<Option<u32>>; 4] {
    // `None` outside the grid, `Some(None)` transparent, `Some(Some(c))` opaque.
    let at = |dx: isize, dy: isize| {
        let (nx, ny) = (x as isize + dx, y as isize + dy);
        (nx >= 0 && ny >= 0 && (nx as usize) < w && (ny as usize) < h)
            .then(|| cells[ny as usize * w + nx as usize])
    };
    [at(0, -1), at(-1, 0), at(1, 0), at(0, 1)]
}

/// Majority colour among opaque neighbours; ties go to the colour closest to `like`.
fn majority(n: &[Option<Option<u32>>; 4], labs: &[[f64; 3]], like: Option<u32>) -> Option<u32> {
    let mut counts: BTreeMap<u32, usize> = BTreeMap::new();
    for c in n.iter().flatten().flatten() {
        *counts.entry(*c).or_insert(0) += 1;
    }
    let top = counts.values().copied().max()?;
    let mut tied = counts.iter().filter(|(_, c)| **c == top).map(|(k, _)| *k);
    let first = tied.next()?;
    let Some(like) = like else {
        return Some(first);
    };
    let d = |c: u32| dist2(labs[c as usize], labs[like as usize]);
    Some(tied.fold(first, |best, c| if d(c) < d(best) { c } else { best }))
}

/// Conservative cleanup, returns how many cells it changed:
/// 1. an opaque cell with no opaque 8-neighbour (a speck) becomes transparent;
/// 2. a transparent cell with 4 opaque 4-neighbours (a pinhole) takes their majority colour;
/// 3. an opaque cell fully surrounded by opaque cells, none of its colour, takes the majority
///    colour of its 4 neighbours (ties go to the closest colour).
///
/// Cells on the silhouette edge (a transparent or out-of-grid 4-neighbour) keep their colour, so
/// 1 px features of the outline survive.
fn cleanup(cells: &mut Cells, w: usize, h: usize, labs: &[[f64; 3]]) -> usize {
    let mut changed = 0;
    let snap = cells.clone();
    for y in 0..h {
        for x in 0..w {
            if snap[y * w + x].is_none() {
                continue;
            }
            let mut lonely = true;
            for dy in -1isize..=1 {
                for dx in -1isize..=1 {
                    let (nx, ny) = (x as isize + dx, y as isize + dy);
                    if (dx, dy) != (0, 0)
                        && nx >= 0
                        && ny >= 0
                        && (nx as usize) < w
                        && (ny as usize) < h
                        && snap[ny as usize * w + nx as usize].is_some()
                    {
                        lonely = false;
                    }
                }
            }
            if lonely {
                cells[y * w + x] = None;
                changed += 1;
            }
        }
    }
    let snap = cells.clone();
    for y in 0..h {
        for x in 0..w {
            if snap[y * w + x].is_some() {
                continue;
            }
            let n = neighbours4(&snap, w, h, x, y);
            if n.iter().all(|v| matches!(v, Some(Some(_)))) {
                cells[y * w + x] = majority(&n, labs, None);
                changed += 1;
            }
        }
    }
    let snap = cells.clone();
    for y in 0..h {
        for x in 0..w {
            let Some(own) = snap[y * w + x] else { continue };
            let n = neighbours4(&snap, w, h, x, y);
            if n.iter().all(|v| matches!(v, Some(Some(c)) if *c != own)) {
                cells[y * w + x] = majority(&n, labs, Some(own));
                changed += 1;
            }
        }
    }
    changed
}

// -------------------------------------------------------------- outline

fn auto_outline(used: &[u32], labs: &[[f64; 3]]) -> u32 {
    let darkest = used
        .iter()
        .copied()
        .min_by(|a, b| {
            labs[*a as usize][0]
                .total_cmp(&labs[*b as usize][0])
                .then(a.cmp(b))
        })
        .expect("subject has colours");
    let d = labs[darkest as usize];
    // Distance with lightness weighted down, so hue and chroma decide among darker colours.
    let score = |c: usize| {
        let l = labs[c];
        (l[1] - d[1]).powi(2) + (l[2] - d[2]).powi(2) + 0.25 * (l[0] - d[0]).powi(2)
    };
    (0..labs.len())
        .filter(|c| labs[*c][0] < d[0] - 1e-9)
        .min_by(|a, b| score(*a).total_cmp(&score(*b)).then(a.cmp(b)))
        .map_or(darkest, |c| c as u32)
}

// ------------------------------------------------------------ materials

fn hue_deg(l: [f64; 3]) -> f64 {
    l[2].atan2(l[1]).to_degrees().rem_euclid(360.0)
}

fn chroma(l: [f64; 3]) -> f64 {
    l[1].hypot(l[2])
}

/// Groups by hue (single linkage on the hue circle, gaps over [`HUE_GAP`] split), neutrals apart.
fn hue_groups(used: &[u32], labs: &[[f64; 3]]) -> Vec<Vec<u32>> {
    let mut neutral: Vec<u32> = Vec::new();
    let mut chromatic: Vec<(f64, u32)> = Vec::new();
    for &c in used {
        let l = labs[c as usize];
        if chroma(l) < NEUTRAL_CHROMA {
            neutral.push(c);
        } else {
            chromatic.push((hue_deg(l), c));
        }
    }
    chromatic.sort_by(|a, b| a.0.total_cmp(&b.0).then(a.1.cmp(&b.1)));
    let n = chromatic.len();
    let mut groups = Vec::new();
    if n > 0 {
        let splits: Vec<usize> = (0..n)
            .filter(|&i| {
                n > 1 && (chromatic[(i + 1) % n].0 - chromatic[i].0).rem_euclid(360.0) > HUE_GAP
            })
            .collect();
        if splits.is_empty() {
            groups.push(chromatic.iter().map(|c| c.1).collect());
        } else {
            let start = (splits[0] + 1) % n;
            let mut cur = Vec::new();
            for k in 0..n {
                let i = (start + k) % n;
                cur.push(chromatic[i].1);
                if splits.contains(&i) {
                    groups.push(std::mem::take(&mut cur));
                }
            }
            if !cur.is_empty() {
                groups.push(cur);
            }
        }
    }
    if !neutral.is_empty() {
        groups.push(neutral);
    }
    groups
}

fn group_name(group: &[u32], labs: &[[f64; 3]]) -> &'static str {
    let k = group.len() as f64;
    let mean = group.iter().fold([0.0; 3], |m, c| {
        let l = labs[*c as usize];
        [m[0] + l[0] / k, m[1] + l[1] / k, m[2] + l[2] / k]
    });
    if chroma(mean) < NEUTRAL_CHROMA {
        return "grey";
    }
    let h = hue_deg(mean);
    if (20.0..110.0).contains(&h) && mean[0] < 0.65 && chroma(mean) < 0.14 {
        return "brown";
    }
    match h {
        h if !(15.0..345.0).contains(&h) => "rose",
        h if h < 45.0 => "red",
        h if h < 75.0 => "orange",
        h if h < 125.0 => "yellow",
        h if h < 165.0 => "green",
        h if h < 215.0 => "teal",
        h if h < 280.0 => "blue",
        h if h < 330.0 => "purple",
        _ => "magenta",
    }
}

// ----------------------------------------------------------------- main

/// Colours and outline shared by a set of sprites, so they get the same legend and materials.
struct Shared {
    /// Palette indices of the legend, ascending.
    colors: Vec<u32>,
    outline: Option<u32>,
}

/// The outline colour `choice` asks for, given the palette indices the subject uses.
fn resolve_outline(
    choice: &OutlineChoice,
    used: &[u32],
    pal: &[[f64; 3]],
) -> Result<Option<u32>, Vec<Issue>> {
    Ok(match choice {
        OutlineChoice::None => None,
        OutlineChoice::Auto => Some(auto_outline(used, pal)),
        OutlineChoice::Colour(s) => Some(match (parse_hex(s), s.parse::<u32>()) {
            (Some(rgb), _) => nearest(pal, oklab(rgb)),
            (None, Ok(i)) if (i as usize) < pal.len() => i,
            _ => {
                return Err(fail(
                    "sprite.import.outline",
                    "--outline",
                    format!("`{s}` is not `auto`, `none`, `#rrggbb` or a palette index"),
                    format!("Pass a `#rrggbb` colour or an index below {}.", pal.len()),
                ));
            }
        }),
    })
}

/// Which pixels of `img` are the subject under `bg`, and how that was decided (`alpha`, `flood`,
/// `key` or `none`). The same separation [`import`] applies before it crops.
pub fn subject_mask(img: &Image, bg: Background) -> (Vec<bool>, &'static str) {
    if img.width == 0 || img.height == 0 || img.rgba.len() != img.width * img.height {
        return (Vec::new(), "none");
    }
    foreground(img, bg)
}

/// Import several images as one set of sprites that share the legend, materials and outline:
/// every sprite lists the union of the colours the set uses, in the same characters, so they can
/// become part variants of one character. Each entry is `(id, image, subject height in cells)`;
/// `opts.id` and `opts.height` are ignored. A single entry imports exactly like [`import`] except
/// that its legend is the set's.
pub fn import_set(
    items: &[(String, &Image, usize)],
    palette: &[String],
    opts: &ImportOptions,
) -> Result<Vec<Imported>, Vec<Issue>> {
    let with = |id: &str, h: usize| ImportOptions {
        id: id.to_string(),
        height: h,
        ..opts.clone()
    };
    let mut first = Vec::with_capacity(items.len());
    for (id, img, h) in items {
        first.push(import_with(img, palette, &with(id, *h), None)?);
    }
    let colors: Vec<u32> = first
        .iter()
        .flat_map(|r| r.colors.iter().copied())
        .collect::<BTreeSet<_>>()
        .into_iter()
        .collect();
    let pal: Vec<[f64; 3]> = palette
        .iter()
        .map(|p| oklab(parse_hex(p).expect("validated by the first pass")))
        .collect();
    let outline = resolve_outline(&opts.outline, &colors, &pal)?;
    let shared = Shared { colors, outline };
    items
        .iter()
        .map(|(id, img, h)| import_with(img, palette, &with(id, *h), Some(&shared)))
        .collect()
}

/// Import `img` as a sprite whose colours are all entries of `palette` (`#rrggbb`).
pub fn import(
    img: &Image,
    palette: &[String],
    opts: &ImportOptions,
) -> Result<Imported, Vec<Issue>> {
    import_with(img, palette, opts, None)
}

fn import_with(
    img: &Image,
    palette: &[String],
    opts: &ImportOptions,
    shared: Option<&Shared>,
) -> Result<Imported, Vec<Issue>> {
    if palette.is_empty() {
        return Err(fail(
            "sprite.import.palette",
            "/palette",
            "the scene palette is empty",
            "Import maps to the scene palette; add colours to `palette` first.",
        ));
    }
    let mut pal = Vec::with_capacity(palette.len());
    for (i, p) in palette.iter().enumerate() {
        pal.push(oklab(parse_hex(p).ok_or_else(|| {
            fail(
                "sprite.import.palette",
                format!("/palette/{i}"),
                format!("palette entry `{p}` is not `#rrggbb`"),
                "Fix the palette entry.",
            )
        })?));
    }
    if !(1..=MAX_HEIGHT).contains(&opts.height) {
        return Err(fail(
            "sprite.import.height",
            "--height",
            format!("height {} is outside 1..{MAX_HEIGHT}", opts.height),
            format!(
                "Pass --height between 1 and {MAX_HEIGHT} cells: 60 to 160 for a character, up to {MAX_HEIGHT} (the 540x960 canvas) for a full-screen background."
            ),
        ));
    }
    if opts.colors == Some(0) {
        return Err(fail(
            "sprite.import.colors",
            "--colors",
            "--colors must be at least 1",
            "Pass --colors 1 or more, or omit it.",
        ));
    }
    if img.width == 0 || img.height == 0 || img.rgba.len() != img.width * img.height {
        return Err(fail(
            "sprite.import.image",
            "<image>",
            "the image has no pixels",
            "Pass a non-empty PNG or JPEG.",
        ));
    }

    let (mask, bg_kind) = foreground(img, opts.background);
    let (mut x0, mut y0, mut x1, mut y1) = (usize::MAX, usize::MAX, 0, 0);
    for (i, m) in mask.iter().enumerate() {
        if *m {
            let (x, y) = (i % img.width, i / img.width);
            (x0, y0, x1, y1) = (x0.min(x), y0.min(y), x1.max(x), y1.max(y));
        }
    }
    if x0 == usize::MAX {
        return Err(fail(
            "sprite.import.empty",
            "<image>",
            "no subject left after background removal",
            "Try `--bg none`, `--bg #rrggbb` with the background colour, or a reference with a plain background.",
        ));
    }
    let (cw, ch) = (x1 - x0 + 1, y1 - y0 + 1);
    let mut crop = Image {
        width: cw,
        height: ch,
        rgba: Vec::with_capacity(cw * ch),
    };
    let mut cmask = Vec::with_capacity(cw * ch);
    for y in y0..=y1 {
        for x in x0..=x1 {
            crop.rgba.push(img.rgba[y * img.width + x]);
            cmask.push(mask[y * img.width + x]);
        }
    }
    let h = opts.height;
    let w = ((cw as f64 * h as f64 / ch as f64).round() as usize).max(1);
    if w > MAX_WIDTH {
        return Err(fail(
            "sprite.import.width",
            "--height",
            format!("the subject would be {w} cells wide (limit {MAX_WIDTH}, the widest canvas)"),
            format!(
                "Use a smaller --height, or crop the reference so the subject is at most {MAX_WIDTH} cells wide at that height."
            ),
        ));
    }
    let mut px = pixelize(&crop, &cmask, w, h);
    if opts.flip {
        for row in px.chunks_mut(w) {
            row.reverse();
        }
        for row in crop.rgba.chunks_mut(cw) {
            row.reverse();
        }
    }

    // Colour reduction, then the palette map, both per distinct colour.
    let mut distinct: BTreeMap<[u8; 3], usize> = BTreeMap::new();
    for c in px.iter().flatten() {
        *distinct.entry(*c).or_insert(0) += 1;
    }
    let centres = match opts.colors {
        Some(k) => reduce(&distinct, k),
        None => distinct.keys().map(|c| (*c, oklab(*c))).collect(),
    };
    let to_palette: BTreeMap<[u8; 3], u32> = centres
        .iter()
        .map(|(c, lab)| (*c, nearest(&pal, *lab)))
        .collect();
    let mut cells: Cells = px.iter().map(|c| c.map(|c| to_palette[&c])).collect();
    let cleaned = cleanup(&mut cells, w, h, &pal);
    let used: Vec<u32> = cells
        .iter()
        .flatten()
        .copied()
        .collect::<BTreeSet<_>>()
        .into_iter()
        .collect();
    if used.is_empty() {
        return Err(fail(
            "sprite.import.empty",
            "<image>",
            "no subject cells left after pixelizing",
            "Use a larger --height or a reference where the subject fills the frame.",
        ));
    }

    let outline = match shared {
        Some(s) => s.outline,
        None => resolve_outline(&opts.outline, &used, &pal)?,
    };

    // Legend: characters in order, materials grouped by hue when asked.
    let mut chars = LEGEND_CHARS.chars();
    let mut legend: BTreeMap<String, Option<ColorRef>> = BTreeMap::new();
    legend.insert(".".to_string(), None);
    let mut materials: BTreeMap<String, Material> = BTreeMap::new();
    let mut key_of: BTreeMap<u32, char> = BTreeMap::new();
    let mut take = |value: ColorRef, colour: u32| -> Result<(), Vec<Issue>> {
        let ch = chars.next().ok_or_else(|| {
            fail(
                "sprite.import.too_many_colors",
                "--colors",
                format!("more than {} colours in the subject", LEGEND_CHARS.len()),
                "Pass --colors with a smaller number.",
            )
        })?;
        legend.insert(ch.to_string(), Some(value));
        key_of.insert(colour, ch);
        Ok(())
    };
    let legend_colors: &[u32] = shared.map_or(&used, |s| &s.colors);
    if opts.materials {
        let mut named: BTreeMap<String, Vec<u32>> = BTreeMap::new();
        for mut group in hue_groups(legend_colors, &pal) {
            group.sort_by(|a, b| {
                pal[*a as usize][0]
                    .total_cmp(&pal[*b as usize][0])
                    .then(a.cmp(b))
            });
            let base = group_name(&group, &pal);
            let mut name = base.to_string();
            let mut n = 2;
            while named.contains_key(&name) {
                name = format!("{base}_{n}");
                n += 1;
            }
            named.insert(name, group);
        }
        for (name, group) in named {
            for (shade, c) in group.iter().enumerate() {
                take(ColorRef::Name(format!("{name}.{shade}")), *c)?;
            }
            materials.insert(
                name,
                Material {
                    ramp: group.into_iter().map(ColorRef::Index).collect(),
                },
            );
        }
    } else {
        for &c in legend_colors {
            take(ColorRef::Index(c), c)?;
        }
    }
    let grid: Vec<String> = cells
        .chunks(w)
        .map(|row| {
            row.iter()
                .map(|c| c.map_or('.', |c| key_of[&c]))
                .collect::<String>()
        })
        .collect();
    let sprite = Sprite {
        id: opts.id.clone(),
        legend,
        grid,
        size: None,
        fills: Vec::new(),
        parts: Vec::new(),
        details: Vec::new(),
        occludes_light: false,
        materials,
        anchors: BTreeMap::new(),
        mirror: None,
        bones: Vec::new(),
        outline: outline.map(|c| Outline {
            color: ColorRef::Index(c),
        }),
    };
    let expanded = expand(&sprite, palette)?;
    Ok(Imported {
        sprite,
        expanded,
        crop,
        colors: used,
        outline,
        cleaned,
        background: bg_kind,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn oklab_of_white_and_black() {
        let w = oklab([255, 255, 255]);
        assert!((w[0] - 1.0).abs() < 1e-3 && w[1].abs() < 1e-3 && w[2].abs() < 1e-3);
        assert!(oklab([0, 0, 0])[0].abs() < 1e-9);
    }

    #[test]
    fn cleanup_removes_specks_and_interior_orphans_but_keeps_edge_pixels() {
        // 5x5: a red block, one blue interior orphan at (2,2), a 1 px red bump on the top edge at
        // (2,0) of the block, a lone speck at (4,4) and a pinhole at (1,3).
        let labs = [[0.5, 0.1, 0.0], [0.4, 0.0, 0.1]];
        let rows = [
            "..R..", //
            ".RRR.", //
            ".RBR.", //
            ".R.R.", //
            ".RRRR", //
        ];
        let mut cells: Cells = rows
            .iter()
            .flat_map(|r| r.chars())
            .map(|c| match c {
                'R' => Some(0),
                'B' => Some(1),
                _ => None,
            })
            .collect();
        // (1,3) is a pinhole only when its 4 neighbours are opaque: make it so.
        cells[3 * 5 + 2] = Some(0);
        cells[4 * 5 + 4] = None;
        cells[4 * 5 + 3] = None;
        let changed = cleanup(&mut cells, 5, 5, &labs);
        assert!(changed >= 1);
        assert_eq!(
            cells[2 * 5 + 2],
            Some(0),
            "interior orphan takes the majority colour"
        );
        assert_eq!(cells[2], Some(0), "1 px bump on the silhouette edge stays");
    }

    #[test]
    fn hue_groups_wrap_around_the_circle() {
        // Two reds either side of 0 degrees and a distant green: two groups.
        let labs = [[0.6, 0.15, -0.02], [0.5, 0.15, 0.02], [0.6, -0.1, 0.1]];
        let g = hue_groups(&[0, 1, 2], &labs);
        assert_eq!(g.len(), 2);
        assert!(g.iter().any(|x| x.len() == 2));
    }
}
