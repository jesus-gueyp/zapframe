//! `zapframe frame`: one frame of the pixel layer (no encode) as a PNG, through the same renderer
//! path as `render`, so the still equals the corresponding video frame before compression. It is
//! the cheap way to check a composition, instead of a draft render. With `--overlays` the text
//! overlays (hook, captions) at that time are composed over it from a HyperFrames snapshot of the
//! same overlay project `render` uses.

use serde::Serialize;
use std::path::{Path, PathBuf};
use zf_core::{Issue, Outcome, Reported};
use zf_render::{FRAME_BYTES, OUT_W, Renderer};

pub struct FrameArgs<'a> {
    pub scene: &'a Path,
    pub at: f64,
    pub out: &'a Path,
    pub scale: Option<u32>,
    /// Compose the text overlays over the pixel layer.
    pub overlays: bool,
}

#[derive(Debug, Clone, Serialize)]
pub struct FrameReport {
    pub scene: String,
    pub output: PathBuf,
    /// Requested time in seconds.
    pub at_s: f64,
    /// Frame index rendered: `round(at * fps)`.
    pub frame: u32,
    /// PNG size in pixels `[width, height]`.
    pub size: [u32; 2],
    /// Upscale factor of the PNG (cells to pixels).
    pub scale: u32,
    /// Overlays composed over the pixel layer: the scene's overlay count with `--overlays`, else 0.
    pub overlays: usize,
}

fn issue(code: &str, path: impl Into<String>, msg: impl Into<String>, hint: &str) -> Issue {
    Issue::new(code, path, msg, hint)
}

pub fn frame(args: FrameArgs<'_>) -> Outcome<FrameReport> {
    let (scene, warnings) = crate::render_cmd::load_scene(args.scene)?;
    let fps = f64::from(scene.canvas.fps);
    let frames = (scene.canvas.duration_s * fps).round() as u32;
    if !args.at.is_finite() || args.at < 0.0 || (args.at * fps).round() >= f64::from(frames) {
        return Err(vec![issue(
            "frame.at",
            "--at",
            format!(
                "--at {} is outside the clip (0 to {:.3} s)",
                args.at,
                f64::from(frames.saturating_sub(1)) / fps
            ),
            "pass a time in seconds inside the scene's duration",
        )]);
    }
    let n = (args.at * fps).round() as u32;
    // Internal resolution and the scene's own upscale factor to 1080x1920.
    let scene_scale = scene.canvas.scale;
    if let Some(s) = args.scale
        && !(1..=64).contains(&s)
    {
        return Err(vec![issue(
            "frame.scale",
            "--scale",
            format!("--scale {s} is outside 1 to 64"),
            "pass an integer from 1 to 64, or omit it for the scene's output scale",
        )]);
    }
    let scale = args.scale.unwrap_or(scene_scale);
    let composed = args.overlays && !scene.overlays.is_empty();
    // Fail on a missing HyperFrames before the GPU work.
    let hyperframes = if composed {
        Some(zf_doctor::find_hyperframes().ok_or_else(|| {
            vec![issue(
                "overlay.hyperframes_missing",
                "--overlays",
                "--overlays needs HyperFrames to draw the text overlays, and it is not installed",
                "run `zapframe doctor` and follow the hyperframes hint, or drop --overlays for the pixel layer alone",
            )]
        })?)
    } else {
        None
    };

    let mut renderer = Renderer::new(&scene)?;
    let mut full = vec![0u8; FRAME_BYTES];
    renderer.render_frame(n, &mut full).map_err(|e| vec![e])?;
    if let Some(bin) = hyperframes {
        // A fresh private directory (random name, mode 0700), removed when it drops.
        let work = tempfile::Builder::new()
            .prefix("zapframe-frame-")
            .tempdir()
            .map_err(|e| {
                vec![issue(
                    "frame.io",
                    std::env::temp_dir().display().to_string(),
                    format!("cannot create a work directory for the overlay snapshot: {e}"),
                    "check that the system temp directory is writable",
                )]
            })?;
        let shot = zf_hyperframes::snapshot_overlay(&scene, work.path(), &bin, f64::from(n) / fps);
        if let Some(ov) = shot?.data {
            over(&mut full, &ov);
        }
    }

    // The renderer upscales by `scene_scale`; take one sample per cell and redo it at `scale`.
    let (w, h) = (
        scene.canvas.internal_w as usize,
        scene.canvas.internal_h as usize,
    );
    let (s, ss) = (scale as usize, scene_scale as usize);
    let (ow, oh) = (w * s, h * s);
    let mut rgb = Vec::with_capacity(ow * oh * 3);
    for y in 0..oh {
        // Without overlays every output pixel of a cell is the cell's colour; with them, each output
        // pixel samples the nearest pixel of the composed 1080x1920 frame.
        let row = if composed { y * ss / s } else { (y / s) * ss } * OUT_W as usize;
        for x in 0..ow {
            let i = (row + if composed { x * ss / s } else { (x / s) * ss }) * 4;
            rgb.extend_from_slice(&full[i..i + 3]);
        }
    }
    write_png(args.out, ow, oh, &rgb)?;
    Ok(Reported {
        data: FrameReport {
            scene: scene.name.clone(),
            output: args.out.to_path_buf(),
            at_s: args.at,
            frame: n,
            size: [ow as u32, oh as u32],
            scale,
            overlays: if composed { scene.overlays.len() } else { 0 },
        },
        warnings,
    })
}

/// `src` (straight-alpha RGBA) over `dst` (opaque RGBA), both 1080x1920, in 8-bit sRGB like
/// ffmpeg's `overlay` filter in `render`.
fn over(dst: &mut [u8], src: &[u8]) {
    for (d, s) in dst
        .as_chunks_mut::<4>()
        .0
        .iter_mut()
        .zip(src.as_chunks::<4>().0)
    {
        let a = u32::from(s[3]);
        if a == 0 {
            continue;
        }
        for c in 0..3 {
            d[c] = ((u32::from(s[c]) * a + u32::from(d[c]) * (255 - a) + 127) / 255) as u8;
        }
    }
}

fn write_png(path: &Path, w: usize, h: usize, rgb: &[u8]) -> Result<(), Vec<Issue>> {
    let io = |m: String| {
        vec![issue(
            "frame.io",
            path.display().to_string(),
            m,
            "pass a writable --out path ending in .png",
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

pub fn human(r: &FrameReport) -> String {
    format!(
        "wrote {} (frame {} at {:.3}s, {}x{} px, scale {}{})",
        r.output.display(),
        r.frame,
        r.at_s,
        r.size[0],
        r.size[1],
        r.scale,
        if r.overlays > 0 {
            format!(", {} overlays", r.overlays)
        } else {
            String::new()
        }
    )
}
