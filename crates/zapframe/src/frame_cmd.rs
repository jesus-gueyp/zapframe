//! `zapframe frame`: one frame of the pixel layer (no text overlays, no encode) as a PNG, through
//! the same renderer path as `render`, so the still equals the corresponding video frame before
//! compression. It is the cheap way to check a composition, instead of a draft render.

use serde::Serialize;
use std::path::{Path, PathBuf};
use zf_core::{Issue, Outcome, Reported};
use zf_render::{FRAME_BYTES, OUT_W, Renderer};

pub struct FrameArgs<'a> {
    pub scene: &'a Path,
    pub at: f64,
    pub out: &'a Path,
    pub scale: Option<u32>,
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

    let mut renderer = Renderer::new(&scene)?;
    let mut full = vec![0u8; FRAME_BYTES];
    renderer.render_frame(n, &mut full).map_err(|e| vec![e])?;

    // The renderer upscales by `scene_scale`; take one sample per cell and redo it at `scale`.
    let (w, h) = (
        scene.canvas.internal_w as usize,
        scene.canvas.internal_h as usize,
    );
    let (s, ss) = (scale as usize, scene_scale as usize);
    let (ow, oh) = (w * s, h * s);
    let mut rgb = Vec::with_capacity(ow * oh * 3);
    for y in 0..oh {
        let row = (y / s) * ss * OUT_W as usize;
        for x in 0..ow {
            let i = (row + (x / s) * ss) * 4;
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
        },
        warnings,
    })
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
        "wrote {} (frame {} at {:.3}s, {}x{} px, scale {})",
        r.output.display(),
        r.frame,
        r.at_s,
        r.size[0],
        r.size[1],
        r.scale
    )
}
