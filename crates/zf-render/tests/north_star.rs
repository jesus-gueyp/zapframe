//! The lake north-star scene: it validates cleanly, renders deterministically and loops without a
//! visible seam. GPU tests skip (with a message) when the machine has no adapter at all.

use std::path::PathBuf;
use zf_render::{FRAME_BYTES, Renderer, loop_seam};
use zf_scene::{Layer, Scene, load_and_validate, parse_str};

fn path() -> PathBuf {
    PathBuf::from(concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/../../examples/scenes/north-star/lake-drop.json"
    ))
}

fn scene() -> Scene {
    let json = std::fs::read_to_string(path()).expect("north-star scene exists");
    parse_str(&json).expect("scene parses").data
}

fn renderer() -> Option<Renderer> {
    match Renderer::new(&scene()) {
        Ok(r) => Some(r),
        Err(issues) if issues.iter().any(|i| i.code == "render.no_adapter") => {
            eprintln!("skipping: no GPU adapter ({})", issues[0].hint);
            None
        }
        Err(issues) => panic!("renderer failed: {issues:?}"),
    }
}

fn frame(r: &mut Renderer, n: u32) -> Vec<u8> {
    let mut buf = vec![0u8; FRAME_BYTES];
    r.render_frame(n, &mut buf).expect("render_frame");
    buf
}

#[test]
fn the_scene_validates_with_no_warnings_and_matches_the_brief() {
    let r = load_and_validate(&path()).expect("scene is valid");
    assert!(r.warnings.is_empty(), "{:#?}", r.warnings);
    assert_eq!(
        (r.data.internal, r.data.scale, r.data.fps, r.data.frames),
        ([270, 480], 4, 60, 600)
    );
    let s = scene();
    assert!(s.canvas.looped, "the clip must loop");
    assert!(s.overlays.is_empty(), "north-star clips carry no text");
    assert!(
        (24..=48).contains(&s.palette.len()),
        "{} colours",
        s.palette.len()
    );
    let Some(Layer::Water(w)) = s.layers.iter().find(|l| matches!(l, Layer::Water(_))) else {
        panic!("no water layer");
    };
    assert!((3..=4).contains(&w.drops.len()), "{} drops", w.drops.len());
    assert!(w.splash.is_some(), "drops splash");
    assert!(!w.reflection.columns.is_empty(), "moon and lantern columns");
}

#[test]
fn the_lantern_rests_on_the_planks() {
    let s = scene();
    let rect = |id: &str| {
        s.layers
            .iter()
            .find_map(|l| match l {
                Layer::Rect(r) if r.id == id => Some((r.y0, r.y1)),
                _ => None,
            })
            .unwrap_or_else(|| panic!("no rect `{id}`"))
    };
    assert_eq!(
        rect("lantern-body").1,
        rect("planks").0,
        "the lantern floats"
    );
}

#[test]
fn the_scene_renders_deterministically() {
    let (Some(mut a), Some(mut b)) = (renderer(), renderer()) else {
        return;
    };
    for n in [0, 200, 450, 599] {
        assert!(frame(&mut a, n) == frame(&mut b, n), "frame {n} differs");
    }
}

#[test]
fn the_loop_seam_is_no_larger_than_a_normal_step() {
    let Some(mut r) = renderer() else { return };
    let (first, last, prev) = (frame(&mut r, 0), frame(&mut r, 599), frame(&mut r, 598));
    let ratio = loop_seam(&first, &last, &prev);
    assert!(ratio <= 1.5, "loop seam ratio {ratio}");
}
