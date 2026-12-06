//! Check a looping scene's seam: write its last frame and its first frame side by side to a PNG,
//! print the seam ratio (`loop_seam`; about 1 or less is seamless) and the whole-clip QA that
//! `zapframe render` reports (`qa.loop_seam` against the median step, and `qa.flicker`):
//! `cargo run --release -p zf-render --example dump_loop -- <scene.json> <out.png>`

use std::fs::File;
use std::io::BufWriter;
use std::process::ExitCode;
use zf_render::{FRAME_BYTES, OUT_H, OUT_W, Renderer, loop_seam};

fn run(args: &[String]) -> Result<(), String> {
    let [scene_path, out_path] = args else {
        return Err("usage: dump_loop <scene.json> <out.png>".into());
    };
    let json = std::fs::read_to_string(scene_path).map_err(|e| format!("{scene_path}: {e}"))?;
    let scene = zf_scene::parse_str(&json)
        .map_err(|issues| format!("{issues:#?}"))?
        .data;
    if !scene.canvas.looped {
        eprintln!("note: canvas.loop is off, so this shows the hard cut");
    }
    let mut renderer = Renderer::new(&scene).map_err(|issues| format!("{issues:#?}"))?;
    let last = renderer.frame_count() - 1;
    let mut frames = Vec::new();
    for n in [last - 1, last, 0] {
        let mut rgba = vec![0u8; FRAME_BYTES];
        renderer
            .render_frame(n, &mut rgba)
            .map_err(|issue| format!("{issue:?}"))?;
        frames.push(rgba);
    }
    println!(
        "seam ratio (change last->first over change before last): {:.3}",
        loop_seam(&frames[2], &frames[1], &frames[0])
    );
    let qa = renderer
        .render_all_qa(&mut |_, _| Ok(()))
        .map_err(|issues| format!("{issues:#?}"))?;
    if let Some(s) = &qa.loop_seam {
        println!(
            "qa.loop_seam: {:.3} (seam {:.5} vs median step {:.5}, threshold {})",
            s.value, s.seam, s.typical, s.threshold
        );
    }
    println!(
        "qa.flicker: {:.5} ({} of {} static cells, threshold {})",
        qa.flicker.value,
        qa.flicker.flickering_cells,
        qa.flicker.static_cells,
        qa.flicker.threshold
    );
    // Last frame on the left, first frame on the right.
    let (w, h) = (OUT_W as usize, OUT_H as usize);
    let mut both = vec![0u8; w * 2 * h * 4];
    for y in 0..h {
        both[y * w * 8..y * w * 8 + w * 4].copy_from_slice(&frames[1][y * w * 4..(y + 1) * w * 4]);
        both[y * w * 8 + w * 4..(y + 1) * w * 8]
            .copy_from_slice(&frames[2][y * w * 4..(y + 1) * w * 4]);
    }
    let file = File::create(out_path).map_err(|e| format!("{out_path}: {e}"))?;
    let mut encoder = png::Encoder::new(BufWriter::new(file), OUT_W * 2, OUT_H);
    encoder.set_color(png::ColorType::Rgba);
    encoder.set_depth(png::BitDepth::Eight);
    encoder
        .write_header()
        .and_then(|mut w| w.write_image_data(&both))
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
