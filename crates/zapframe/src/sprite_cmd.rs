//! `zapframe sprite preview` and `zapframe sprite check`: the sprite QA loop.

use serde::Serialize;
use std::path::{Path, PathBuf};
use zf_core::{Issue, Outcome, Reported};
use zf_render::{FRAME_BYTES, OUT_W, Renderer};
use zf_scene::{Anchor, Layer, Light, Normals, Scene, Sprite, SpriteInstance};
use zf_sprite::{CheckReport, Expanded};

/// Empty cells kept around the sprite in each preview panel.
const MARGIN: usize = 2;
/// Preview scale aims for panels about this many output pixels on their longer side.
const TARGET_PX: usize = 480;
const MAX_SCALE: usize = 16;
const DARK: [u8; 3] = [0x16, 0x18, 0x20];
const LIGHT: [u8; 3] = [0xe6, 0xe2, 0xd6];
const ANCHOR: [u8; 3] = [0xff, 0x00, 0xff];

fn load_scene(path: &Path) -> Result<Scene, Vec<Issue>> {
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

fn rgb(hex: &str) -> [u8; 3] {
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
    /// Panels left to right: `dark`, `light` and, when the scene has lights and a GPU is
    /// available, `lit`.
    pub panels: Vec<&'static str>,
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
    let side = e.width.max(e.height) + 2 * MARGIN;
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
    let mut names = vec!["dark", "light"];
    let mut panels = vec![
        flat_panel(&e, &scene.palette, DARK, scale),
        flat_panel(&e, &scene.palette, LIGHT, scale),
    ];
    if !scene.lights.is_empty() {
        match lit_panel(&scene, sprite, &e, scale) {
            Ok(p) => {
                names.push("lit");
                panels.push(p);
            }
            Err(i) => warnings.push(Issue {
                code: "sprite.preview.lit_unavailable".into(),
                ..i
            }),
        }
    }

    let (w, h) = (panels.iter().map(|p| p.w).sum::<usize>(), panels[0].h);
    let mut rgb_bytes = Vec::with_capacity(w * h * 3);
    for y in 0..h {
        for p in &panels {
            for x in 0..p.w {
                rgb_bytes.extend(p.px[y * p.w + x]);
            }
        }
    }
    write_png(a.out, w, h, &rgb_bytes)?;
    Ok(Reported {
        data: PreviewData {
            sprite: sprite.id.clone(),
            file: a.out.to_path_buf(),
            width: e.width,
            height: e.height,
            scale,
            panels: names,
            png: [w, h],
        },
        warnings,
    })
}

pub fn preview_human(d: &PreviewData) -> String {
    format!(
        "{}: {}x{} cells at {}x -> {} ({}x{} px, panels: {})",
        d.sprite,
        d.width,
        d.height,
        d.scale,
        d.file.display(),
        d.png[0],
        d.png[1],
        d.panels.join(" ")
    )
}

/// The sprite in palette colours on a flat ground, anchors marked in magenta.
fn flat_panel(e: &Expanded, palette: &[String], ground: [u8; 3], scale: usize) -> Panel {
    let (cw, ch) = (e.width + 2 * MARGIN, e.height + 2 * MARGIN);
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
                fill(x + MARGIN, y + MARGIN, 0, colours[i as usize]);
            }
        }
    }
    for [x, y] in e.anchors.values() {
        // Inside the final grid by validation; the outline's growth is already included.
        fill(
            *x as usize + MARGIN,
            *y as usize + MARGIN,
            scale / 4,
            ANCHOR,
        );
    }
    Panel { w, h, px }
}

/// The sprite lit by the scene's lights, rendered with the real renderer on a canvas that holds
/// only this sprite: at its first `sprite_instance`'s position and settings when the scene has
/// one, else centred with `dome` normals. Needs a GPU adapter.
fn lit_panel(scene: &Scene, sprite: &Sprite, e: &Expanded, scale: usize) -> Result<Panel, Issue> {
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
            lit: None,
            normals: Normals::Dome,
            rim: None,
            lit_dither: false,
            reflect_base_y: None,
            depth: 0.0,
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
    lone.canvas.looped = false;
    lone.canvas.duration_s = 1.0;
    for l in &mut lone.lights {
        if let Light::Point(p) = l {
            p.driven_by = None;
        }
    }
    lone.layers = vec![Layer::SpriteInstance(SpriteInstance {
        id: "preview".into(),
        breath: None,
        reflect_base_y: None,
        depth: 0.0,
        lit: Some(true),
        ..inst
    })];
    let unavailable = |m: String| {
        Issue::new(
            "",
            "",
            m,
            "Run `zapframe doctor` to check the GPU adapter; the dark and light panels do not need it.",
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
    renderer
        .render_frame(0, &mut frame)
        .map_err(|i| unavailable(format!("lit panel skipped: {}", i.message)))?;

    let sc = c.scale as usize;
    let (cw, ch) = (e.width + 2 * MARGIN, e.height + 2 * MARGIN);
    let (w, h) = (cw * scale, ch * scale);
    let mut px = vec![[0u8; 3]; w * h];
    for cy in 0..ch {
        for cx in 0..cw {
            let (ix, iy) = (
                left + cx as i64 - MARGIN as i64,
                top + cy as i64 - MARGIN as i64,
            );
            if ix < 0 || iy < 0 || ix >= i64::from(c.internal_w) || iy >= i64::from(c.internal_h) {
                continue;
            }
            // Frame pixels of one internal pixel are equal: sample its middle.
            let at = ((iy as usize * sc + sc / 2) * OUT_W as usize + ix as usize * sc + sc / 2) * 4;
            let v = [frame[at], frame[at + 1], frame[at + 2]];
            for y in cy * scale..(cy + 1) * scale {
                for x in cx * scale..(cx + 1) * scale {
                    px[y * w + x] = v;
                }
            }
        }
    }
    Ok(Panel { w, h, px })
}

fn write_png(path: &Path, w: usize, h: usize, rgb: &[u8]) -> Result<(), Vec<Issue>> {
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
