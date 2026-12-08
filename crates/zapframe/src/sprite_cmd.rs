//! `zapframe sprite preview` and `zapframe sprite check`: the sprite QA loop.

use serde::Serialize;
use std::path::{Path, PathBuf};
use zf_core::{Issue, Outcome, Reported};
use zf_render::{FRAME_BYTES, OUT_W, Renderer};
use zf_scene::{Anchor, Breath, Color, Layer, Light, Normals, Rect, Scene, Sprite, SpriteInstance};
use zf_sprite::{CheckReport, Expanded};

/// Empty cells kept around the sprite in each preview panel.
const MARGIN: usize = 2;
/// Preview scale aims for panels about this many output pixels on their longer side.
const TARGET_PX: usize = 480;
const MAX_SCALE: usize = 16;
const DARK: [u8; 3] = [0x16, 0x18, 0x20];
const LIGHT: [u8; 3] = [0xe6, 0xe2, 0xd6];
const ANCHOR: [u8; 3] = [0xff, 0x00, 0xff];
/// Silhouette panel: every opaque cell in this one dark colour on the light ground.
const SILHOUETTE: [u8; 3] = [0x0c, 0x0e, 0x14];
/// Mid-grey ground of the lit panels, so both dark and light ramps stay judgeable.
const GROUND: [u8; 3] = [0x70, 0x70, 0x70];
/// Sheet backdrop where a row is narrower than the widest one.
const BACKDROP: [u8; 3] = [0x2a, 0x2a, 0x30];
/// Breath key frames, as fractions of the breath period.
const BREATH_PHASES: [f64; 4] = [0.0, 0.25, 0.5, 0.75];

pub(crate) fn load_scene(path: &Path) -> Result<Scene, Vec<Issue>> {
    let text = std::fs::read_to_string(path).map_err(|e| {
        vec![Issue::new(
            "scene.io",
            path.display().to_string(),
            format!("cannot read {}: {e}", path.display()),
            "Pass the path of an existing, readable UTF-8 JSON scene file.",
        )]
    })?;
    let text = text.strip_prefix('\u{feff}').unwrap_or(&text);
    Ok(zf_scene::parse_str(text)?.data)
}

/// Index and definition of the sprite called `id`.
fn find<'a>(scene: &'a Scene, id: &str) -> Result<(usize, &'a Sprite), Vec<Issue>> {
    scene
        .sprites
        .iter()
        .enumerate()
        .find(|(_, s)| s.id == id)
        .ok_or_else(|| {
            let known: Vec<&str> = scene.sprites.iter().map(|s| s.id.as_str()).collect();
            vec![Issue::new(
                "sprite.unknown",
                "/sprites",
                format!("scene has no sprite `{id}`"),
                if known.is_empty() {
                    "The scene defines no sprites; add one to `sprites`.".to_string()
                } else {
                    format!("Use one of: {}.", known.join(" "))
                },
            )]
        })
}

/// Re-root a sprite-relative issue under `/sprites/<index>`.
fn rooted(index: usize, i: Issue) -> Issue {
    Issue {
        path: format!("/sprites/{index}{}", i.path),
        ..i
    }
}

pub(crate) fn rgb(hex: &str) -> [u8; 3] {
    let v = u32::from_str_radix(hex.trim_start_matches('#'), 16).unwrap_or(0);
    [(v >> 16) as u8, (v >> 8) as u8, v as u8]
}

// ---------------------------------------------------------------- check

#[derive(Debug, Serialize)]
pub struct CheckData {
    pub scene: String,
    pub sprites: Vec<CheckReport>,
}

pub fn check(scene_path: &Path, sprite: Option<&str>) -> Outcome<CheckData> {
    let scene = load_scene(scene_path)?;
    let picked: Vec<(usize, &Sprite)> = match sprite {
        Some(id) => vec![find(&scene, id)?],
        None => scene.sprites.iter().enumerate().collect(),
    };
    let (mut reports, mut errors, mut warnings) = (Vec::new(), Vec::new(), Vec::new());
    for (i, sp) in picked {
        match zf_sprite::check(sp, &scene.palette) {
            Ok(mut r) => {
                warnings.extend(r.warnings.iter().cloned().map(|w| rooted(i, w)));
                r.warnings.clear();
                reports.push(r);
                warnings.extend(pose_warnings(&scene, sp));
            }
            Err(issues) => errors.extend(issues.into_iter().map(|e| rooted(i, e))),
        }
    }
    if !errors.is_empty() {
        return Err(errors);
    }
    Ok(Reported {
        data: CheckData {
            scene: scene.name.clone(),
            sprites: reports,
        },
        warnings,
    })
}

/// The posed-rig lints of every `sprite_instance` of `sprite`, rooted at its layer.
fn pose_warnings(scene: &Scene, sprite: &Sprite) -> Vec<Issue> {
    let cv = &scene.canvas;
    let clip = zf_sprite::Clip {
        duration_s: cv.duration_s,
        fps: f64::from(cv.fps),
        looped: cv.looped,
    };
    let mut out = Vec::new();
    for (li, layer) in scene.layers.iter().enumerate() {
        let Layer::SpriteInstance(inst) = layer else {
            continue;
        };
        if inst.sprite != sprite.id {
            continue;
        }
        let motions = zf_scene::snapped_motions(&inst.motions, cv.looped, cv.duration_s);
        for w in zf_sprite::check_poses(
            sprite,
            &scene.palette,
            &motions,
            &inst.keyframes,
            &inst.variant_tracks,
            clip,
        ) {
            out.push(Issue {
                path: format!("/layers/{li}{}", w.path),
                message: format!("instance `{}`: {}", inst.id, w.message),
                ..w
            });
        }
    }
    out
}

pub fn check_human(d: &CheckData) -> String {
    let mut out = Vec::new();
    for r in &d.sprites {
        let mats: Vec<String> = r
            .materials
            .iter()
            .map(|m| format!("{} {:?}/{}", m.name, m.shades_used, m.ramp_len))
            .collect();
        out.push(format!(
            "{}: {}x{}, {} opaque cells, {} colours, {} orphan pixels{}",
            r.sprite,
            r.width,
            r.height,
            r.opaque_cells,
            r.colors.len(),
            r.orphans.len(),
            if mats.is_empty() {
                String::new()
            } else {
                format!(", materials (shades used/ramp): {}", mats.join(", "))
            }
        ));
    }
    out.join("\n")
}

// -------------------------------------------------------------- preview

#[derive(Debug, Serialize)]
pub struct PreviewData {
    pub sprite: String,
    pub file: PathBuf,
    /// Sprite size in cells.
    pub width: usize,
    pub height: usize,
    /// Pixels per sprite cell in the PNG.
    pub scale: usize,
    /// First row of panels, left to right: `silhouette`, `dark`, `light` and, when the scene has
    /// lights and a GPU is available, `lit` (on a mid-grey ground).
    pub panels: Vec<&'static str>,
    /// Number of breath key frames in the second row (lit, at 0, 1/4, 1/2 and 3/4 of the breath
    /// period); 0 when the instance has no breath or the lit panel is unavailable.
    pub breath_frames: usize,
    /// Extra row of panels, one per part variant (`<part>.<variant>`, authored order): the sprite
    /// on the dark ground with that part showing the variant. Empty when no part has variants.
    pub variant_panels: Vec<String>,
    /// PNG size `[width, height]`.
    pub png: [usize; 2],
}

pub struct PreviewArgs<'a> {
    pub scene: &'a Path,
    pub sprite: &'a str,
    pub out: &'a Path,
    pub scale: Option<usize>,
}

/// An RGB image, row-major.
struct Panel {
    w: usize,
    h: usize,
    px: Vec<[u8; 3]>,
}

pub fn preview(a: PreviewArgs<'_>) -> Outcome<PreviewData> {
    let scene = load_scene(a.scene)?;
    let (index, sprite) = find(&scene, a.sprite)?;
    let e = zf_sprite::expand(sprite, &scene.palette)
        .map_err(|v| v.into_iter().map(|i| rooted(index, i)).collect::<Vec<_>>())?;
    let breath = scene.layers.iter().find_map(|l| match l {
        Layer::SpriteInstance(i) if i.sprite == sprite.id => i.breath.clone(),
        _ => None,
    });
    // Room for the breath displacement around the sprite.
    let margin = breath
        .as_ref()
        .map_or(MARGIN, |b| MARGIN.max(b.amplitude_px.ceil() as usize + 1));
    let side = e.width.max(e.height) + 2 * margin;
    let scale = a.scale.unwrap_or((TARGET_PX / side).clamp(1, MAX_SCALE));
    if !(1..=MAX_SCALE).contains(&scale) {
        return Err(vec![Issue::new(
            "sprite.scale",
            "--scale",
            format!("scale {scale} is outside 1..{MAX_SCALE}"),
            format!(
                "Pass --scale between 1 and {MAX_SCALE}, or omit it to pick one automatically."
            ),
        )]);
    }

    let mut warnings = Vec::new();
    let mut names = vec!["silhouette", "dark", "light"];
    let mut row1 = vec![
        silhouette_panel(&e, scale, margin),
        flat_panel(&e, &scene.palette, DARK, scale, margin),
        flat_panel(&e, &scene.palette, LIGHT, scale, margin),
    ];
    let mut row2: Vec<Panel> = Vec::new();
    if !scene.lights.is_empty() {
        match lit_panels(&scene, sprite, &e, scale, margin, breath.as_ref()) {
            Ok((lit, frames)) => {
                names.push("lit");
                row1.push(lit);
                row2 = frames;
            }
            Err(i) => warnings.push(Issue {
                code: "sprite.preview.lit_unavailable".into(),
                ..i
            }),
        }
    }

    // One flat panel per part variant: the whole sprite with that part swapped to the variant.
    let mut row3: Vec<Panel> = Vec::new();
    let mut variant_panels = Vec::new();
    for part in &sprite.parts {
        for v in &part.variants {
            // The renderer's own posing: the part shows the variant from t = 0.
            let track = zf_sprite::VariantTrack {
                part: part.id.clone(),
                keys: vec![zf_sprite::VariantKey {
                    t: 0.0,
                    variant: Some(v.id.clone()),
                }],
            };
            let clip = zf_sprite::Clip {
                duration_s: 1.0,
                fps: 30.0,
                looped: false,
            };
            let Ok(rig) = zf_sprite::Rig::new(&e, sprite, &[], &[], &[track], clip, 0) else {
                continue;
            };
            let cv = rig.canvas();
            if (cv.width, cv.height) != (e.width, e.height) {
                continue;
            }
            let mut ev = e.clone();
            ev.cells = rig
                .raster(0.0)
                .into_iter()
                .map(|c| (c != zf_sprite::NO_CELL).then_some(c))
                .collect();
            row3.push(flat_panel(&ev, &scene.palette, DARK, scale, margin));
            variant_panels.push(format!("{}.{}", part.id, v.id));
        }
    }

    let w = [&row1, &row2, &row3]
        .iter()
        .map(|r| r.iter().map(|p| p.w).sum::<usize>())
        .max()
        .unwrap_or(0);
    let h: usize = [&row1, &row2, &row3]
        .iter()
        .map(|r| r.first().map_or(0, |p| p.h))
        .sum();
    let mut sheet = vec![BACKDROP; w * h];
    let mut top = 0;
    for row in [&row1, &row2, &row3] {
        let Some(first) = row.first() else { continue };
        let mut left = 0;
        for p in row {
            for y in 0..p.h {
                let at = (top + y) * w + left;
                sheet[at..at + p.w].copy_from_slice(&p.px[y * p.w..(y + 1) * p.w]);
            }
            left += p.w;
        }
        top += first.h;
    }
    let rgb_bytes: Vec<u8> = sheet.iter().flatten().copied().collect();
    write_png(a.out, w, h, &rgb_bytes)?;
    Ok(Reported {
        data: PreviewData {
            sprite: sprite.id.clone(),
            file: a.out.to_path_buf(),
            width: e.width,
            height: e.height,
            scale,
            panels: names,
            breath_frames: row2.len(),
            variant_panels,
            png: [w, h],
        },
        warnings,
    })
}

pub fn preview_human(d: &PreviewData) -> String {
    format!(
        "{}: {}x{} cells at {}x -> {} ({}x{} px, panels: {}{})",
        d.sprite,
        d.width,
        d.height,
        d.scale,
        d.file.display(),
        d.png[0],
        d.png[1],
        d.panels.join(" "),
        [
            if d.breath_frames > 0 {
                format!(" + {} breath frames", d.breath_frames)
            } else {
                String::new()
            },
            if d.variant_panels.is_empty() {
                String::new()
            } else {
                format!(" + variants {}", d.variant_panels.join(" "))
            },
        ]
        .concat()
    )
}

/// Every opaque cell in one dark colour on the light ground: the shape alone.
fn silhouette_panel(e: &Expanded, scale: usize, margin: usize) -> Panel {
    let (cw, ch) = (e.width + 2 * margin, e.height + 2 * margin);
    let (w, h) = (cw * scale, ch * scale);
    let mut px = vec![LIGHT; w * h];
    for y in 0..e.height {
        for x in 0..e.width {
            if e.at(x, y).is_some() {
                for py in (y + margin) * scale..(y + margin + 1) * scale {
                    for pxx in (x + margin) * scale..(x + margin + 1) * scale {
                        px[py * w + pxx] = SILHOUETTE;
                    }
                }
            }
        }
    }
    Panel { w, h, px }
}

/// The sprite in palette colours on a flat ground, anchors marked in magenta.
fn flat_panel(
    e: &Expanded,
    palette: &[String],
    ground: [u8; 3],
    scale: usize,
    margin: usize,
) -> Panel {
    let (cw, ch) = (e.width + 2 * margin, e.height + 2 * margin);
    let (w, h) = (cw * scale, ch * scale);
    let mut px = vec![ground; w * h];
    let colours: Vec<[u8; 3]> = palette.iter().map(|p| rgb(p)).collect();
    let mut fill = |cx: usize, cy: usize, inset: usize, c: [u8; 3]| {
        for y in cy * scale + inset..(cy + 1) * scale - inset {
            for x in cx * scale + inset..(cx + 1) * scale - inset {
                px[y * w + x] = c;
            }
        }
    };
    for y in 0..e.height {
        for x in 0..e.width {
            if let Some(i) = e.at(x, y) {
                fill(x + margin, y + margin, 0, colours[i as usize]);
            }
        }
    }
    for [x, y] in e.anchors.values() {
        // Inside the final grid by validation; the outline's growth is already included.
        fill(
            *x as usize + margin,
            *y as usize + margin,
            scale / 4,
            ANCHOR,
        );
    }
    Panel { w, h, px }
}

/// Index of the palette colour closest to [`GROUND`] (squared RGB distance, first on ties);
/// entries that are not `#rrggbb` are skipped (validation already rejected them).
fn nearest_to_ground(palette: &[String]) -> u32 {
    let dist = |hex: &str| -> Option<u32> {
        let h = hex.strip_prefix('#')?;
        let c = |i: usize| u8::from_str_radix(h.get(i..i + 2)?, 16).ok();
        let rgb = [c(0)?, c(2)?, c(4)?];
        Some(
            (0..3)
                .map(|k| (i32::from(rgb[k]) - i32::from(GROUND[k])).pow(2) as u32)
                .sum(),
        )
    };
    palette
        .iter()
        .enumerate()
        .filter_map(|(i, p)| dist(p).map(|d| (d, i)))
        .min()
        .map_or(0, |(_, i)| i as u32)
}

/// The sprite lit by the scene's lights on a mid-grey ground, rendered with the real renderer on a
/// canvas that holds only this sprite: at its first `sprite_instance`'s position and settings when
/// the scene has one, else centred with `dome` normals. Returns the rest-pose panel and, when the
/// instance breathes, the key frames at 0, 1/4, 1/2 and 3/4 of the breath period. Needs a GPU
/// adapter.
fn lit_panels(
    scene: &Scene,
    sprite: &Sprite,
    e: &Expanded,
    scale: usize,
    margin: usize,
    breath: Option<&Breath>,
) -> Result<(Panel, Vec<Panel>), Issue> {
    let c = &scene.canvas;
    let inst = scene
        .layers
        .iter()
        .find_map(|l| match l {
            Layer::SpriteInstance(i) if i.sprite == sprite.id => Some(i.clone()),
            _ => None,
        })
        .unwrap_or_else(|| SpriteInstance {
            id: String::new(),
            sprite: sprite.id.clone(),
            x: f64::from(c.internal_w) / 2.0,
            y: f64::from(c.internal_h) / 2.0,
            anchor: Anchor::Center,
            breath: None,
            motions: Vec::new(),
            keyframes: Vec::new(),
            variant_tracks: Vec::new(),
            lit: None,
            normals: Normals::Dome,
            rim: None,
            lit_dither: false,
            reflect_base_y: None,
            depth: 0.0,
            start_s: None,
            end_s: None,
            fade_s: 0.0,
            opacity: None,
        });
    let (ox, oy) = match inst.anchor {
        Anchor::TopLeft => (0.0, 0.0),
        Anchor::BottomLeft => (0.0, -(e.height as f64)),
        Anchor::Center => (-(e.width as f64) / 2.0, -(e.height as f64) / 2.0),
    };
    let (left, top) = ((inst.x + ox).round() as i64, (inst.y + oy).round() as i64);

    let mut lone = scene.clone();
    lone.sprites = vec![sprite.clone()];
    lone.overlays.clear();
    lone.atmosphere = None;
    lone.fade = None;
    lone.canvas.looped = false;
    // Long enough to hold a whole breath period; frame 0 is the rest pose of the breath.
    lone.canvas.duration_s = breath.map_or(1.0, |b| b.period_s.max(1.0));
    for l in &mut lone.lights {
        // The preview is a still of the sprite under every light: no time windows.
        match l {
            Light::Point(p) => {
                p.driven_by = None;
                (p.start_s, p.end_s, p.fade_s) = (None, None, 0.0);
            }
            Light::Ambient(a) => (a.start_s, a.end_s, a.fade_s) = (None, None, 0.0),
            Light::Directional(d) => (d.start_s, d.end_s, d.fade_s) = (None, None, 0.0),
        }
    }
    // Unlit mid-grey ground: a palette colour appended after the scene's own. A full palette (64,
    // the scene maximum) has no room for it, so the ground is its existing colour closest to the
    // grey; adding nothing keeps the lit sprite quantised exactly as in the scene.
    let ground_index = if lone.palette.len() < 64 {
        lone.palette.push(format!(
            "#{:02x}{:02x}{:02x}",
            GROUND[0], GROUND[1], GROUND[2]
        ));
        lone.palette.len() as u32 - 1
    } else {
        nearest_to_ground(&lone.palette)
    };
    lone.layers = vec![
        Layer::Rect(Rect {
            id: "preview-ground".into(),
            x0: 0.0,
            y0: 0.0,
            x1: f64::from(c.internal_w),
            y1: f64::from(c.internal_h),
            color: Color::Index(ground_index),
            edge_color: None,
            gaps: None,
            lit: false,
            occludes_light: false,
            lit_dither: false,
            reflect_base_y: None,
            depth: 0.0,
            start_s: None,
            end_s: None,
            fade_s: 0.0,
            opacity: None,
        }),
        Layer::SpriteInstance(SpriteInstance {
            id: "preview".into(),
            start_s: None,
            end_s: None,
            fade_s: 0.0,
            opacity: None,
            breath: breath.cloned(),
            motions: Vec::new(),
            keyframes: Vec::new(),
            variant_tracks: Vec::new(),
            reflect_base_y: None,
            depth: 0.0,
            lit: Some(true),
            ..inst
        }),
    ];
    let unavailable = |m: String| {
        Issue::new(
            "",
            "",
            m,
            "Run `zapframe doctor` to check the GPU adapter; the silhouette, dark and light panels do not need it.",
        )
    };
    let mut renderer = Renderer::new(&lone).map_err(|v| {
        unavailable(format!(
            "lit panel skipped: {}",
            v.first()
                .map_or("renderer unavailable", |i| i.message.as_str())
        ))
    })?;
    let mut frame = vec![0u8; FRAME_BYTES];
    let mut shoot = |n: u32| -> Result<Panel, Issue> {
        renderer
            .render_frame(n, &mut frame)
            .map_err(|i| unavailable(format!("lit panel skipped: {}", i.message)))?;
        let sc = c.scale as usize;
        let (cw, ch) = (e.width + 2 * margin, e.height + 2 * margin);
        let (w, h) = (cw * scale, ch * scale);
        let mut px = vec![GROUND; w * h];
        for cy in 0..ch {
            for cx in 0..cw {
                let (ix, iy) = (
                    left + cx as i64 - margin as i64,
                    top + cy as i64 - margin as i64,
                );
                if ix < 0
                    || iy < 0
                    || ix >= i64::from(c.internal_w)
                    || iy >= i64::from(c.internal_h)
                {
                    continue;
                }
                // Frame pixels of one internal pixel are equal: sample its middle.
                let at =
                    ((iy as usize * sc + sc / 2) * OUT_W as usize + ix as usize * sc + sc / 2) * 4;
                let v = [frame[at], frame[at + 1], frame[at + 2]];
                for y in cy * scale..(cy + 1) * scale {
                    for x in cx * scale..(cx + 1) * scale {
                        px[y * w + x] = v;
                    }
                }
            }
        }
        Ok(Panel { w, h, px })
    };
    let lit = shoot(0)?;
    let mut frames = Vec::new();
    if let Some(b) = breath {
        for phase in BREATH_PHASES {
            frames.push(shoot(
                (phase * b.period_s * f64::from(c.fps)).round() as u32
            )?);
        }
    }
    Ok((lit, frames))
}

pub(crate) fn write_png(path: &Path, w: usize, h: usize, rgb: &[u8]) -> Result<(), Vec<Issue>> {
    let io = |m: String| {
        vec![Issue::new(
            "sprite.io",
            path.display().to_string(),
            m,
            "Pass a writable `--out` path ending in .png.",
        )]
    };
    if let Some(dir) = path.parent().filter(|d| !d.as_os_str().is_empty()) {
        std::fs::create_dir_all(dir)
            .map_err(|e| io(format!("cannot create {}: {e}", dir.display())))?;
    }
    let file = std::fs::File::create(path)
        .map_err(|e| io(format!("cannot write {}: {e}", path.display())))?;
    let mut enc = png::Encoder::new(std::io::BufWriter::new(file), w as u32, h as u32);
    enc.set_color(png::ColorType::Rgb);
    enc.set_depth(png::BitDepth::Eight);
    enc.write_header()
        .and_then(|mut wr| wr.write_image_data(rgb))
        .map_err(|e| io(format!("cannot encode PNG: {e}")))
}

// --------------------------------------------------------------- import

#[derive(Debug, Serialize)]
pub struct ImportMaterial {
    pub name: String,
    /// Palette indices, darkest first.
    pub ramp: Vec<u32>,
}

#[derive(Debug, Serialize)]
pub struct ImportData {
    pub sprite: String,
    pub file: PathBuf,
    /// Final size in cells, outline included.
    pub width: usize,
    pub height: usize,
    /// Palette indices the subject uses.
    pub colors: Vec<u32>,
    pub materials: Vec<ImportMaterial>,
    /// Palette index of the outline, when there is one.
    pub outline: Option<u32>,
    /// How the background was removed: `alpha`, `flood`, `key` or `none`.
    pub background: &'static str,
    /// Cells changed or removed by the cleanup.
    pub cleaned: usize,
    pub flipped: bool,
    /// Reference-and-result comparison PNG, when `--preview` was given.
    pub preview: Option<PathBuf>,
}

pub struct ImportArgs<'a> {
    pub image: &'a Path,
    pub scene: &'a Path,
    pub height: usize,
    pub out: &'a Path,
    pub id: Option<&'a str>,
    pub bg: &'a str,
    pub outline: &'a str,
    pub materials: bool,
    pub colors: Option<usize>,
    pub flip: bool,
    pub preview: Option<&'a Path>,
}

pub(crate) fn io_issue(code: &str, path: &Path, m: String, hint: &str) -> Vec<Issue> {
    vec![Issue::new(code, path.display().to_string(), m, hint)]
}

fn read_image(path: &Path) -> Result<zf_sprite::Image, Vec<Issue>> {
    let bytes = std::fs::read(path).map_err(|e| {
        io_issue(
            "sprite.import.io",
            path,
            format!("cannot read {}: {e}", path.display()),
            "Pass the path of an existing PNG or JPEG file.",
        )
    })?;
    let img = image::load_from_memory(&bytes).map_err(|e| {
        io_issue(
            "sprite.import.image",
            path,
            format!("cannot decode {}: {e}", path.display()),
            "Only PNG and JPEG are supported; re-export the reference as one of them.",
        )
    })?;
    let rgba = img.to_rgba8();
    Ok(zf_sprite::Image {
        width: rgba.width() as usize,
        height: rgba.height() as usize,
        rgba: rgba.pixels().map(|p| p.0).collect(),
    })
}

pub(crate) fn default_id(path: &Path) -> String {
    let stem = path.file_stem().and_then(|s| s.to_str()).unwrap_or("");
    let id: String = stem
        .chars()
        .map(|c| {
            if c.is_ascii_alphanumeric() {
                c.to_ascii_lowercase()
            } else {
                '_'
            }
        })
        .collect();
    if id.is_empty() { "sprite".into() } else { id }
}

/// Box-average resample of straight-alpha `src` to `w x h`, composited over `ground`.
fn resample_over(src: &zf_sprite::Image, w: usize, h: usize, ground: [u8; 3]) -> Vec<[u8; 3]> {
    let mut out = Vec::with_capacity(w * h);
    for y in 0..h {
        let (y0, y1) = (y * src.height / h, ((y + 1) * src.height).div_ceil(h));
        for x in 0..w {
            let (x0, x1) = (x * src.width / w, ((x + 1) * src.width).div_ceil(w));
            let (mut acc, mut n) = ([0.0f64; 3], 0.0f64);
            for sy in y0..y1.min(src.height).max(y0 + 1) {
                for sx in x0..x1.min(src.width).max(x0 + 1) {
                    let p = src.rgba[sy.min(src.height - 1) * src.width + sx.min(src.width - 1)];
                    let a = f64::from(p[3]) / 255.0;
                    for c in 0..3 {
                        acc[c] += f64::from(p[c]) * a + f64::from(ground[c]) * (1.0 - a);
                    }
                    n += 1.0;
                }
            }
            out.push([
                (acc[0] / n).round() as u8,
                (acc[1] / n).round() as u8,
                (acc[2] / n).round() as u8,
            ]);
        }
    }
    out
}

fn import_preview(
    path: &Path,
    r: &zf_sprite::Imported,
    palette: &[String],
) -> Result<(), Vec<Issue>> {
    let e = &r.expanded;
    let scale = (TARGET_PX / e.height).clamp(1, MAX_SCALE);
    let ph = e.height * scale;
    let ref_w = ((r.crop.width * ph).div_ceil(r.crop.height)).max(1);
    let pw = e.width * scale;
    const GAP: usize = 8;
    let (w, h) = (ref_w + GAP + pw, ph);
    let mut px = vec![BACKDROP; w * h];
    for (i, c) in resample_over(&r.crop, ref_w, ph, GROUND)
        .into_iter()
        .enumerate()
    {
        px[(i / ref_w) * w + i % ref_w] = c;
    }
    for y in 0..ph {
        for x in 0..pw {
            let c = e.cells[(y / scale) * e.width + x / scale]
                .map_or(GROUND, |i| rgb(&palette[i as usize]));
            px[y * w + ref_w + GAP + x] = c;
        }
    }
    let flat: Vec<u8> = px.into_iter().flatten().collect();
    write_png(path, w, h, &flat)
}

/// `auto`, `none` or `#rrggbb`; anything else is an error with `code`.
pub(crate) fn parse_background(s: &str, code: &str) -> Result<zf_sprite::Background, Vec<Issue>> {
    match s {
        "auto" => Ok(zf_sprite::Background::Auto),
        "none" => Ok(zf_sprite::Background::None),
        s if s.starts_with('#') && s.len() == 7 && u32::from_str_radix(&s[1..], 16).is_ok() => {
            Ok(zf_sprite::Background::Key(rgb(s)))
        }
        s => Err(vec![Issue::new(
            code,
            "--bg",
            format!("`{s}` is not `auto`, `none` or `#rrggbb`"),
            "Pass --bg auto, --bg none or the background colour as #rrggbb.",
        )]),
    }
}

pub fn import(a: ImportArgs<'_>) -> Outcome<ImportData> {
    let scene = load_scene(a.scene)?;
    let background = parse_background(a.bg, "sprite.import.bg")?;
    let outline = match a.outline {
        "auto" => zf_sprite::OutlineChoice::Auto,
        "none" => zf_sprite::OutlineChoice::None,
        s => zf_sprite::OutlineChoice::Colour(s.to_string()),
    };
    let img = read_image(a.image)?;
    let id = a.id.map_or_else(|| default_id(a.image), str::to_string);
    let r = zf_sprite::import(
        &img,
        &scene.palette,
        &zf_sprite::ImportOptions {
            id: id.clone(),
            height: a.height,
            background,
            outline,
            materials: a.materials,
            colors: a.colors,
            flip: a.flip,
        },
    )?;
    let mut text = serde_json::to_string_pretty(&r.sprite).map_err(|e| {
        io_issue(
            "sprite.import.io",
            a.out,
            format!("cannot serialize the sprite: {e}"),
            "This is a bug; report it.",
        )
    })?;
    text.push('\n');
    let io = |m: String| {
        io_issue(
            "sprite.import.io",
            a.out,
            m,
            "Pass a writable `--out` path.",
        )
    };
    if let Some(dir) = a.out.parent().filter(|d| !d.as_os_str().is_empty()) {
        std::fs::create_dir_all(dir)
            .map_err(|e| io(format!("cannot create {}: {e}", dir.display())))?;
    }
    std::fs::write(a.out, text)
        .map_err(|e| io(format!("cannot write {}: {e}", a.out.display())))?;
    if let Some(p) = a.preview {
        import_preview(p, &r, &scene.palette)?;
    }
    let materials = r
        .sprite
        .materials
        .iter()
        .map(|(name, m)| ImportMaterial {
            name: name.clone(),
            ramp: m
                .ramp
                .iter()
                .filter_map(|c| match c {
                    zf_sprite::ColorRef::Index(i) => Some(*i),
                    zf_sprite::ColorRef::Name(_) => None,
                })
                .collect(),
        })
        .collect();
    Ok(Reported {
        data: ImportData {
            sprite: id,
            file: a.out.to_path_buf(),
            width: r.expanded.width,
            height: r.expanded.height,
            colors: r.colors,
            materials,
            outline: r.outline,
            background: r.background,
            cleaned: r.cleaned,
            flipped: a.flip,
            preview: a.preview.map(Path::to_path_buf),
        },
        warnings: Vec::new(),
    })
}

pub fn import_human(d: &ImportData) -> String {
    let mats = if d.materials.is_empty() {
        String::new()
    } else {
        let m: Vec<String> = d
            .materials
            .iter()
            .map(|m| format!("{} {:?}", m.name, m.ramp))
            .collect();
        format!(", materials: {}", m.join(", "))
    };
    format!(
        "{}: {}x{} cells, {} colours {:?}{}, outline {}, background {}, {} cells cleaned{} -> {}{}",
        d.sprite,
        d.width,
        d.height,
        d.colors.len(),
        d.colors,
        mats,
        d.outline.map_or("none".to_string(), |c| c.to_string()),
        d.background,
        d.cleaned,
        if d.flipped { ", flipped" } else { "" },
        d.file.display(),
        d.preview
            .as_ref()
            .map_or(String::new(), |p| format!(" (preview {})", p.display()))
    )
}
