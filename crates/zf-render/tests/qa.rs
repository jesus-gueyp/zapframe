//! Render QA (PLAN §3.6): the flicker metric (palette changes in static cells) and the loop-seam
//! check, on hand-made scenes that must pass or fail and on the three north-star clips, plus the
//! internal-throughput benchmark. GPU tests skip (with a message) when the machine has no adapter.

use std::path::PathBuf;
use std::time::Instant;
use zf_render::{FLICKER_MAX, LOOP_SEAM_MAX, Qa, Renderer};
use zf_scene::parse_str;

fn renderer(json: &str) -> Option<Renderer> {
    let scene = parse_str(json).expect("scene parses").data;
    match Renderer::new(&scene) {
        Ok(r) => Some(r),
        Err(issues) if issues.iter().any(|i| i.code == "render.no_adapter") => {
            eprintln!("skipping: no GPU adapter ({})", issues[0].hint);
            None
        }
        Err(issues) => panic!("renderer failed: {issues:?}"),
    }
}

/// A fine ramp of 64 greys (#000000, #040404, ... #fcfcfc): neighbouring entries are so close that
/// a change of the lit colour far below one display step moves the ramp dither.
fn grey_ramp() -> String {
    let list: Vec<String> = (0..64)
        .map(|i| format!("\"#{0:02x}{0:02x}{0:02x}\"", i * 4))
        .collect();
    format!("[{}]", list.join(","))
}

/// A still, fully lit grey wall under one big point light whose intensity flickers by `amp` at
/// `hz` (phase pi/2, so a 30 Hz flicker alternates between `1 + amp` and `1 - amp` at 60 fps).
fn wall(amp: f64, hz: f64, fps: u32, looped: bool) -> String {
    format!(
        r##"{{ "version": 0, "name": "qa-wall", "seed": 1,
  "canvas": {{ "internal_w": 270, "internal_h": 480, "scale": 4, "fps": {fps}, "duration_s": 5,
              "loop": {looped} }},
  "palette": {pal},
  "layers": [{{ "type": "rect", "id": "wall", "x0": 0, "y0": 0, "x1": 270, "y1": 480,
               "color": "#808080", "lit": true }}],
  "lights": [{{ "type": "ambient", "id": "amb", "color": "#fcfcfc", "strength": 0.3 }},
             {{ "type": "point", "id": "lamp", "x": 135, "y": 240, "color": "#fcfcfc",
               "radius": 600, "intensity": 1.0, "height_px": 200,
               "flicker": [{{ "amp": {amp}, "hz": {hz}, "phase": 1.5708 }}] }}] }}"##,
        pal = grey_ramp()
    )
}

/// QA of frames `frames` rendered in order (no wrap pair).
fn measure(r: &mut Renderer, frames: std::ops::Range<u32>) -> Qa {
    let mut meter = r.qa_meter();
    r.render_range_hdr(frames, &mut |_, rgba, hdr| {
        meter.push(rgba, hdr);
        Ok(())
    })
    .expect("render");
    meter.finish(false)
}

#[test]
fn dither_crawl_on_a_still_wall_is_caught() {
    // The flicker moves the lit colour by under a third of a display step per frame: every cell
    // is static, yet the fine ramp's dither pattern crawls across the wall.
    let Some(mut r) = renderer(&wall(0.005, 30.0, 60, false)) else {
        return;
    };
    let qa = measure(&mut r, 0..30);
    let f = &qa.flicker;
    eprintln!("dither crawl: {f:?}");
    assert_eq!(f.pairs, 29);
    assert!(
        f.static_cells > 29 * 270 * 480 * 9 / 10,
        "the wall should be static: {f:?}"
    );
    assert!(f.value > FLICKER_MAX, "crawl not caught: {f:?}");
    assert!(!f.passed && !qa.passed);
}

#[test]
fn a_still_wall_does_not_flicker() {
    let Some(mut r) = renderer(&wall(0.0, 30.0, 60, false)) else {
        return;
    };
    let qa = measure(&mut r, 0..30);
    assert_eq!(qa.flicker.static_cells, 29 * 270 * 480);
    assert_eq!(qa.flicker.flickering_cells, 0);
    assert_eq!(qa.flicker.value, 0.0);
    assert!(qa.flicker.passed && qa.passed);
    assert!(qa.loop_seam.is_none(), "no wrap pair, no seam");
}

#[test]
fn real_light_flicker_is_motion_not_flicker() {
    // A 30 % flicker changes every cell by far more than the static tolerance: nothing is static,
    // so the palette changes it causes are not counted.
    let Some(mut r) = renderer(&wall(0.3, 30.0, 60, false)) else {
        return;
    };
    let qa = measure(&mut r, 0..30);
    assert!(
        qa.flicker.static_cells < 29 * 270 * 480 / 100,
        "{:?}",
        qa.flicker
    );
    assert!(qa.flicker.passed, "{:?}", qa.flicker);
}

/// QA over every frame of a clip, with the wrap pair (last frame to first).
fn measure_loop(r: &mut Renderer) -> Qa {
    let mut meter = r.qa_meter();
    let n = r.frame_count();
    r.render_range_hdr(0..n, &mut |_, rgba, hdr| {
        meter.push(rgba, hdr);
        Ok(())
    })
    .expect("render");
    meter.finish(true)
}

#[test]
fn a_looping_clip_passes_the_seam_check() {
    // 1.5 cycles of a slow, deep flicker in 5 s; `loop` snaps it to a whole number of cycles.
    let Some(mut r) = renderer(&wall(0.5, 0.3, 30, true)) else {
        return;
    };
    let qa = r.render_all_qa(&mut |_, _| Ok(())).expect("render");
    let seam = qa.loop_seam.expect("a loop reports its seam");
    eprintln!("good loop: {seam:?}");
    assert!(seam.typical > 0.0, "{seam:?}");
    assert!(seam.value <= LOOP_SEAM_MAX && seam.passed, "{seam:?}");
}

#[test]
fn a_broken_loop_is_caught() {
    // The same clip without `loop`: the light ends dim and starts bright, so playing it as a loop
    // jumps at the wrap.
    let Some(mut r) = renderer(&wall(0.5, 0.3, 30, false)) else {
        return;
    };
    let qa = measure_loop(&mut r);
    let seam = qa.loop_seam.expect("a wrap pair reports its seam");
    eprintln!("broken loop: {seam:?}");
    assert!(seam.value > LOOP_SEAM_MAX, "{seam:?}");
    assert!(!seam.passed && !qa.passed);
    // A clip without `loop` reports no seam from `render_all_qa`.
    let qa = r.render_all_qa(&mut |_, _| Ok(())).expect("render");
    assert!(qa.loop_seam.is_none());
}

// ---------------------------------------------------------------- north-star clips

fn north_star(name: &str) -> String {
    let path = PathBuf::from(concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/../../examples/scenes/north-star/"
    ))
    .join(format!("{name}.json"));
    std::fs::read_to_string(&path).unwrap_or_else(|e| panic!("{}: {e}", path.display()))
}

/// The first `window` frames and, with `wrap`, the wrap pair from the last frame back to frame 0:
/// flicker over those pairs and the seam against the window's typical step. Software adapters on
/// CI cannot afford whole clips of the simulation scenes; `zapframe render` measures whole clips.
fn north_star_qa(name: &str, window: u32, wrap: bool) {
    let Some(mut r) = renderer(&north_star(name)) else {
        return;
    };
    let n = r.frame_count();
    let mut meter = r.qa_meter();
    r.render_range_hdr(0..window, &mut |_, rgba, hdr| {
        meter.push(rgba, hdr);
        Ok(())
    })
    .expect("render");
    if wrap {
        meter.gap();
        r.render_range_hdr(n - 1..n, &mut |_, rgba, hdr| {
            meter.push(rgba, hdr);
            Ok(())
        })
        .expect("render");
    }
    let qa = meter.finish(wrap);
    eprintln!("{name}: {qa:?}");
    assert!(qa.flicker.static_cells > 0, "{:?}", qa.flicker);
    assert!(qa.flicker.passed, "{name} flickers: {:?}", qa.flicker);
    if wrap {
        let seam = qa.loop_seam.expect("seam");
        assert!(seam.passed, "{name} loop seam: {seam:?}");
    }
}

#[test]
fn the_lake_does_not_flicker_and_loops() {
    north_star_qa("lake-drop", 60, true);
}

#[test]
fn the_campfire_does_not_flicker() {
    // Stepping the fire to the last frame costs about a minute on lavapipe, so the seam of this
    // clip is left to `campfire.rs` (`the_loop_seam_is_no_larger_than_a_normal_step`) and to the
    // whole-clip measurement of `zapframe render`.
    north_star_qa("campfire-knight", 20, false);
}

#[test]
fn the_rain_window_does_not_flicker_and_loops() {
    north_star_qa("rain-window", 60, true);
}

/// Internal render throughput of each north-star clip (every frame rendered and read back, no
/// encode), after the loop prewarm. On an Apple GPU it must reach 60 fps (PLAN §7 M2). Run with
/// `cargo test --release -p zf-render --test qa -- --ignored --nocapture bench_north_star_internal_fps`.
#[test]
#[ignore = "benchmark"]
fn bench_north_star_internal_fps() {
    for name in ["lake-drop", "campfire-knight", "rain-window"] {
        let Some(mut r) = renderer(&north_star(name)) else {
            return;
        };
        let adapter = r.adapter();
        let n = r.frame_count();
        let t = Instant::now();
        let fps = r.internal_fps(0..n).expect("render");
        eprintln!(
            "BENCH {name}: {fps:.1} fps internal ({n} frames, {:.2} s with prewarm) on {} [{}]",
            t.elapsed().as_secs_f64(),
            adapter.name,
            adapter.backend
        );
        if adapter.backend == "Metal" && adapter.name.starts_with("Apple") {
            assert!(fps >= 60.0, "{name}: {fps:.1} fps < 60 on {}", adapter.name);
        } else {
            eprintln!(
                "skipping the 60 fps assertion: {} is not an Apple GPU",
                adapter.name
            );
        }
    }
}
