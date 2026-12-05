//! Tile crops of several frames of a scene into one PNG, to judge motion at a glance:
//! `cargo run --release -p zf-render --example contact_sheet -- <scene.json> <out.png> <x> <y> <w> <h> <frame>...`
//!
//! `x y w h` is the crop in internal pixels; every tile is shown at 2x (every other output pixel of
//! the 4x upscale), tiles side by side in the order of the frames.

use std::fs::File;
use std::io::BufWriter;
use std::process::ExitCode;
use zf_render::{FRAME_BYTES, OUT_W, Renderer};

fn run(args: &[String]) -> Result<(), String> {
    let [scene_path, out_path, x, y, w, h, frames @ ..] = args else {
        return Err(
            "usage: contact_sheet <scene.json> <out.png> <x> <y> <w> <h> <frame>...".into(),
        );
    };
    let num = |s: &String| {
        s.parse::<u32>()
            .map_err(|_| format!("`{s}` is not a number"))
    };
    let (x, y, w, h) = (num(x)?, num(y)?, num(w)?, num(h)?);
    let frames: Vec<u32> = frames.iter().map(num).collect::<Result<_, _>>()?;
    if frames.is_empty() {
        return Err("give at least one frame".into());
    }
    let json = std::fs::read_to_string(scene_path).map_err(|e| format!("{scene_path}: {e}"))?;
    let scene = zf_scene::parse_str(&json)
        .map_err(|issues| format!("{issues:#?}"))?
        .data;
    let scale = scene.canvas.scale;
    let mut renderer = Renderer::new(&scene).map_err(|issues| format!("{issues:#?}"))?;
    let step = (scale / 2).max(1);
    let (tw, th) = ((w * scale).div_ceil(step), (h * scale).div_ceil(step));
    let sheet_w = tw * frames.len() as u32;
    let mut sheet = vec![0u8; (sheet_w * th * 4) as usize];
    let mut rgba = vec![0u8; FRAME_BYTES];
    for (i, &f) in frames.iter().enumerate() {
        renderer
            .render_frame(f, &mut rgba)
            .map_err(|issue| format!("{issue:?}"))?;
        for ty in 0..th {
            for tx in 0..tw {
                let (sx, sy) = (x * scale + tx * step, y * scale + ty * step);
                let src = ((sy * OUT_W + sx) * 4) as usize;
                let dst = ((ty * sheet_w + i as u32 * tw + tx) * 4) as usize;
                sheet[dst..dst + 4].copy_from_slice(&rgba[src..src + 4]);
            }
        }
    }
    let file = File::create(out_path).map_err(|e| format!("{out_path}: {e}"))?;
    let mut encoder = png::Encoder::new(BufWriter::new(file), sheet_w, th);
    encoder.set_color(png::ColorType::Rgba);
    encoder.set_depth(png::BitDepth::Eight);
    encoder
        .write_header()
        .and_then(|mut wr| wr.write_image_data(&sheet))
        .map_err(|e| format!("{out_path}: {e}"))
}

fn main() -> ExitCode {
    let args: Vec<String> = std::env::args().skip(1).collect();
    match run(&args) {
        Ok(()) => ExitCode::SUCCESS,
        Err(message) => {
            eprintln!("{message}");
            ExitCode::FAILURE
        }
    }
}
