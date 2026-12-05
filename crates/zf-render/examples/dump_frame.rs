//! Render one frame of a scene to a PNG:
//! `cargo run --release -p zf-render --example dump_frame -- <scene.json> <frame> <out.png>`
//!
//! Scenes with a simulation or a loop work too: the renderer steps (or replays) the simulation up
//! to the requested frame, so the PNG is the same frame a full render produces.

use std::fs::File;
use std::io::BufWriter;
use std::process::ExitCode;
use zf_render::{FRAME_BYTES, OUT_H, OUT_W, Renderer};

fn run(args: &[String]) -> Result<(), String> {
    let [scene_path, frame, out_path] = args else {
        return Err("usage: dump_frame <scene.json> <frame> <out.png>".into());
    };
    let frame: u32 = frame
        .parse()
        .map_err(|_| format!("`{frame}` is not a frame number"))?;
    let json = std::fs::read_to_string(scene_path).map_err(|e| format!("{scene_path}: {e}"))?;
    let scene = zf_scene::parse_str(&json)
        .map_err(|issues| format!("{issues:#?}"))?
        .data;
    let mut renderer = Renderer::new(&scene).map_err(|issues| format!("{issues:#?}"))?;
    let mut rgba = vec![0u8; FRAME_BYTES];
    renderer
        .render_frame(frame, &mut rgba)
        .map_err(|issue| format!("{issue:?}"))?;
    let file = File::create(out_path).map_err(|e| format!("{out_path}: {e}"))?;
    let mut encoder = png::Encoder::new(BufWriter::new(file), OUT_W, OUT_H);
    encoder.set_color(png::ColorType::Rgba);
    encoder.set_depth(png::BitDepth::Eight);
    encoder
        .write_header()
        .and_then(|mut w| w.write_image_data(&rgba))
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
