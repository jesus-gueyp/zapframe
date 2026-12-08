//! Time windows on layers and lights, layer opacity and the scene fade: validation codes and the
//! pure functions of time the renderer and the soundtrack read.

use serde_json::{Value, json};
use std::path::PathBuf;
use zf_core::Issue;
use zf_scene::{Mask, Scene, parse_str, validate};

fn fixture() -> Value {
    let p = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../examples/scenes/lake-drop.json");
    serde_json::from_str(&std::fs::read_to_string(p).unwrap()).unwrap()
}

fn with(edits: &[(&str, Value)]) -> Value {
    let mut v = fixture();
    for (pointer, value) in edits {
        let (parent, key) = pointer.rsplit_once('/').unwrap();
        let obj = if parent.is_empty() {
            &mut v
        } else {
            v.pointer_mut(parent)
                .unwrap_or_else(|| panic!("no {parent}"))
        };
        obj[key] = value.clone();
    }
    v
}

fn errors(v: &Value) -> Vec<Issue> {
    match parse_str(&v.to_string()).and_then(|r| validate(&r.data)) {
        Ok(_) => Vec::new(),
        Err(e) => e,
    }
}

fn scene(v: &Value) -> Scene {
    let s = parse_str(&v.to_string()).expect("parses").data;
    validate(&s).expect("valid");
    s
}

fn has(issues: &[Issue], code: &str, path: &str) {
    let i = issues
        .iter()
        .find(|i| i.code == code && i.path == path)
        .unwrap_or_else(|| panic!("no {code} at {path} in {issues:#?}"));
    assert!(!i.hint.is_empty(), "{code} has no hint");
}

#[test]
fn windows_opacity_and_fade_are_optional_and_valid_when_in_range() {
    let v = with(&[
        ("/layers/2/start_s", json!(1.0)),
        ("/layers/2/end_s", json!(4.0)),
        ("/layers/2/fade_s", json!(0.5)),
        ("/layers/3/opacity", json!(0.5)),
        (
            "/layers/1/opacity",
            json!([{"t": 0, "v": 0}, {"t": 2, "v": 1, "ease": "ease_in_out"}]),
        ),
        ("/lights/2/start_s", json!(3.0)),
        ("/lights/2/fade_s", json!(0.25)),
        ("/fade", json!({"color": 0, "in_s": 0.5, "out_s": 1.0})),
    ]);
    assert!(errors(&v).is_empty(), "{:#?}", errors(&v));
    // A scene without the new fields serializes without them.
    let s = scene(&fixture());
    let out = serde_json::to_value(&s).unwrap();
    assert!(out["layers"][0].get("start_s").is_none());
    assert!(out["layers"][0].get("opacity").is_none());
    assert!(out.get("fade").is_none());
}

#[test]
fn window_bounds_must_sit_inside_the_clip_in_order() {
    let e = errors(&with(&[
        ("/layers/2/start_s", json!(-1.0)),
        ("/layers/3/end_s", json!(7.0)),
        ("/layers/4/start_s", json!(3.0)),
        ("/layers/4/end_s", json!(3.0)),
        ("/lights/0/start_s", json!(6.0)),
    ]));
    has(&e, "scene.window.start", "/layers/2/start_s");
    has(&e, "scene.window.end", "/layers/3/end_s");
    has(&e, "scene.window.order", "/layers/4/end_s");
    has(&e, "scene.window.start", "/lights/0/start_s");
}

#[test]
fn window_fade_fits_half_the_window() {
    let e = errors(&with(&[
        ("/layers/2/start_s", json!(1.0)),
        ("/layers/2/end_s", json!(2.0)),
        ("/layers/2/fade_s", json!(0.6)),
        ("/lights/1/fade_s", json!(-0.1)),
    ]));
    has(&e, "scene.window.fade", "/layers/2/fade_s");
    has(&e, "scene.window.fade", "/lights/1/fade_s");
}

#[test]
fn opacity_values_and_keys_are_checked() {
    let e = errors(&with(&[
        ("/layers/2/opacity", json!(1.5)),
        ("/layers/3/opacity", json!([])),
        (
            "/layers/4/opacity",
            json!([{"t": 1, "v": 0.2}, {"t": 1, "v": 2}, {"t": 9, "v": 1}]),
        ),
    ]));
    has(&e, "scene.opacity.range", "/layers/2/opacity");
    has(&e, "scene.opacity.keys", "/layers/3/opacity");
    has(&e, "scene.opacity.keys", "/layers/4/opacity/1/t");
    has(&e, "scene.opacity.range", "/layers/4/opacity/1/v");
    has(&e, "scene.opacity.keys", "/layers/4/opacity/2/t");
}

#[test]
fn scene_fade_lengths_and_colour_are_checked() {
    let e = errors(&with(&[(
        "/fade",
        json!({"color": "#123456", "in_s": 4.0, "out_s": 3.0}),
    )]));
    has(&e, "scene.fade.duration", "/fade");
    has(&e, "scene.color.not_in_palette", "/fade/color");
    let e = errors(&with(&[("/fade", json!({"color": 0, "in_s": -1}))]));
    has(&e, "scene.fade.duration", "/fade/in_s");
}

fn canvas(looped: bool) -> zf_scene::Canvas {
    let mut s = scene(&fixture());
    s.canvas.looped = looped;
    s.canvas
}

#[test]
fn a_window_cuts_or_ramps_only_at_bounds_inside_the_clip() {
    let s = scene(&with(&[
        ("/layers/2/start_s", json!(1.0)),
        ("/layers/2/end_s", json!(4.0)),
        ("/layers/2/fade_s", json!(0.5)),
        ("/layers/3/end_s", json!(3.0)),
        ("/layers/3/fade_s", json!(1.0)),
    ]));
    let c = canvas(false);
    let moon = &s.layers[2];
    assert_eq!(moon.mask(0.99, &c), Mask::NONE);
    assert_eq!(moon.mask(1.25, &c), Mask { lo: 0.0, hi: 0.5 });
    assert_eq!(moon.mask(2.0, &c), Mask::FULL);
    // Fading out shows the complement of a fade in at the same progress.
    assert_eq!(moon.mask(3.75, &c), Mask { lo: 0.5, hi: 1.0 });
    assert_eq!(moon.mask(4.0, &c), Mask::NONE);
    // A window from the clip start does not fade in at 0.
    let trees = &s.layers[3];
    assert_eq!(trees.mask(0.0, &c), Mask::FULL);
    assert_eq!(trees.mask(2.5, &c), Mask { lo: 0.5, hi: 1.0 });
    assert!(s.layers[0].always_on(c.duration_s));
    assert!(!moon.always_on(c.duration_s));
}

#[test]
fn opacity_keys_ease_hold_and_wrap_in_a_loop() {
    let s = scene(&with(&[(
        "/layers/2/opacity",
        json!([{"t": 1, "v": 0}, {"t": 3, "v": 1, "ease": "ease_in_out"}, {"t": 5, "v": 0.5}]),
    )]));
    let op = s.layers[2].opacity().unwrap();
    let c = canvas(false);
    assert_eq!(op.at(0.0, &c), 0.0);
    assert_eq!(op.at(2.0, &c), 0.5);
    assert_eq!(op.at(4.0, &c), 0.75); // smoothstep(0.5) = 0.5
    assert_eq!(op.at(6.0, &c), 0.5);
    // In a loop the last key flows into the first over the clip end (5 -> 1 + 6 = 7).
    let l = canvas(true);
    assert_eq!(op.at(6.0, &l), 0.25);
    assert_eq!(op.at(12.0, &l), op.at(6.0, &l));
    // Opacity multiplies the window level.
    assert_eq!(s.layers[2].mask(2.0, &c), Mask { lo: 0.0, hi: 0.5 });
}

#[test]
fn windows_and_light_ramps_wrap_in_a_loop() {
    let s = scene(&with(&[
        ("/canvas/loop", json!(true)),
        ("/layers/2/start_s", json!(3.0)),
        ("/lights/2/start_s", json!(3.0)),
        ("/lights/2/end_s", json!(5.0)),
        ("/lights/2/fade_s", json!(1.0)),
    ]));
    let c = &s.canvas;
    assert_eq!(s.layers[2].mask(-1.0, c), Mask::FULL);
    assert_eq!(s.layers[2].mask(7.0, c), Mask::NONE);
    let lamp = &s.lights[2];
    assert_eq!(lamp.level(3.5, c), 0.5);
    assert_eq!(lamp.level(4.5, c), 0.5);
    assert_eq!(lamp.level(4.0 - 6.0, c), 1.0);
    assert_eq!(lamp.level(1.0, c), 0.0);
    assert!(s.lights[0].always_on(c.duration_s));
}

#[test]
fn scene_fade_covers_the_start_and_the_end() {
    let s = scene(&with(&[(
        "/fade",
        json!({"color": 0, "in_s": 1.0, "out_s": 2.0}),
    )]));
    let f = s.fade.as_ref().unwrap();
    let c = &s.canvas;
    assert_eq!(f.level(0.0, c), 1.0);
    assert_eq!(f.level(0.5, c), 0.5);
    assert_eq!(f.level(3.0, c), 0.0);
    assert_eq!(f.level(5.0, c), 0.5);
    assert_eq!(f.level(6.0, c), 1.0);
}

#[test]
fn the_schema_documents_windows_opacity_and_the_fade() {
    let s = zf_scene::schema().to_string();
    for needle in [
        "\"start_s\"",
        "\"end_s\"",
        "\"fade_s\"",
        "\"opacity\"",
        "\"SceneFade\"",
        "\"OpacityKey\"",
        "\"in_s\"",
        "\"out_s\"",
    ] {
        assert!(s.contains(needle), "schema lacks {needle}");
    }
    let v = zf_scene::schema();
    let defs = &v["$defs"];
    let variants = |ty: &str| defs[ty]["oneOf"].as_array().unwrap().clone();
    assert_eq!(variants("Layer").len(), 12);
    for l in variants("Layer") {
        assert!(l["properties"].get("start_s").is_some(), "{l}");
        assert!(l["properties"].get("opacity").is_some(), "{l}");
    }
    for l in variants("Light") {
        assert!(l["properties"].get("fade_s").is_some(), "{l}");
        assert!(l["properties"].get("opacity").is_none(), "{l}");
    }
    assert!(v["properties"].get("fade").is_some());
}
