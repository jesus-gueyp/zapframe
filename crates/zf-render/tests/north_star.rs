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

/// Hard invariant: the north-star scenes, which use no time window, opacity or scene fade, render
/// exactly as before those existed. The hashes were recorded on an Apple M4 (Metal) from the
/// renderer before the time-window work.
#[test]
fn north_star_scenes_render_byte_identical_without_windows() {
    use sha2::{Digest, Sha256};
    let pins: [(&str, &[(u32, &str)]); 3] = [
        (
            "lake-drop",
            &[
                (
                    0,
                    "ffdc6a824f8881c4b005cae17eb09deac2c52c8f0b87fcb895953f6d85d04837",
                ),
                (
                    299,
                    "540f96bb4aa07b8c436b18f9732cdb0380fa771e04e908b00763d459c6a83a0a",
                ),
                (
                    590,
                    "59cff0eda2e905af7b691b053beecaeb5e6898d701a582a3452de99b57bb8260",
                ),
            ],
        ),
        (
            "campfire-knight",
            &[
                (
                    0,
                    "8410657480db277c83d26dfc1b5825147691dd08593dfc845aa9f93d8ef58740",
                ),
                (
                    150,
                    "eaf5d54cc5a1994f81951a7b772665cd2da47cf04ea010a4c5babc5c9af3eeb8",
                ),
            ],
        ),
        (
            "rain-window",
            &[
                (
                    0,
                    "513c9044b6e41eb1175c7f9fc034e0faa7f32a6cad123f665c90d020b0600a3b",
                ),
                (
                    150,
                    "031763cd2be51cfdc7d9b7904b3918b7df080755bcbd217f04576851520685a3",
                ),
            ],
        ),
    ];
    for (name, frames) in pins {
        let p = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
            .join(format!("../../examples/scenes/north-star/{name}.json"));
        let s = parse_str(&std::fs::read_to_string(p).unwrap())
            .unwrap()
            .data;
        assert!(s.fade.is_none());
        assert!(s.layers.iter().all(|l| l.always_on(s.canvas.duration_s)));
        let mut r = match Renderer::new(&s) {
            Ok(r) => r,
            Err(issues) if issues.iter().any(|i| i.code == "render.no_adapter") => {
                eprintln!("skipping: no GPU adapter");
                return;
            }
            Err(issues) => panic!("renderer failed: {issues:?}"),
        };
        // GPUs differ in the last bit of float maths, so the pins only hold on the recording GPU.
        let adapter = r.adapter().name;
        if adapter != "Apple M4" {
            eprintln!("skipping: pins recorded on Apple M4, this is {adapter}");
            return;
        }
        for (n, want) in frames {
            let got = format!("{:x}", Sha256::digest(frame(&mut r, *n)));
            assert_eq!(got, *want, "{name} frame {n}");
        }
    }
}
