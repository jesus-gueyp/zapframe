//! `sprite check` on rigged sprites: parts on the wrong bone, parts that collide once posed, and
//! the lints run on every variant.

use serde_json::{Value, json};
use zf_sprite::{Clip, Motion, NO_CELL, Rig, Sprite, Track, check, check_poses, expand};

fn sprite(v: Value) -> Sprite {
    serde_json::from_value(v).expect("sprite parses")
}

fn fixture() -> Value {
    let p = concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/tests/fixtures/back-hair-on-body.json"
    );
    serde_json::from_str(&std::fs::read_to_string(p).unwrap()).unwrap()
}

fn palette(scene: &Value) -> Vec<String> {
    serde_json::from_value(scene["palette"].clone()).unwrap()
}

fn warnings(s: &Sprite, palette: &[String]) -> Vec<(String, String, String)> {
    check(s, palette)
        .expect("checks")
        .warnings
        .into_iter()
        .map(|w| {
            assert!(!w.hint.is_empty(), "{} has a hint", w.code);
            (w.code, w.path, w.message)
        })
        .collect()
}

fn has(w: &[(String, String, String)], code: &str, path: &str) -> bool {
    w.iter().any(|(c, p, _)| c == code && p == path)
}

fn clip() -> Clip {
    Clip {
        duration_s: 6.0,
        fps: 30.0,
        looped: true,
    }
}

/// Cells of palette colour 1 or 2 (the hair ramp) in the posed raster at `t`.
fn hair_cells(s: &Sprite, palette: &[String], keyframes: &Value, t: f64) -> usize {
    let e = expand(s, palette).unwrap();
    let tracks: Vec<Track> = serde_json::from_value(keyframes.clone()).unwrap();
    let rig = Rig::new(&e, s, &[], &tracks, &[], clip(), 0).unwrap();
    rig.raster(t)
        .into_iter()
        .filter(|c| *c != NO_CELL && (*c == 1 || *c == 2))
        .count()
}

#[test]
fn back_hair_attached_to_the_body_shows_twice_when_the_head_turns_and_check_flags_it() {
    let scene = fixture();
    let pal = palette(&scene);
    let keys = &scene["layers"][1]["keyframes"];
    let buggy = sprite(scene["sprites"][0].clone());

    // The fixture reproduces the bug: turning the head uncovers the back hair left on the body,
    // so a second mass of hair appears next to the head's own.
    let grown =
        hair_cells(&buggy, &pal, keys, 2.0) as f64 / hair_cells(&buggy, &pal, keys, 0.0) as f64;
    let mut fixed_v = scene["sprites"][0].clone();
    fixed_v["bones"][2]["parent"] = json!("head");
    let fixed = sprite(fixed_v);
    let kept =
        hair_cells(&fixed, &pal, keys, 2.0) as f64 / hair_cells(&fixed, &pal, keys, 0.0) as f64;
    assert!(
        grown > kept + 0.15,
        "hair grows {grown:.2}x on the body bone, {kept:.2}x on the head"
    );

    let w = warnings(&buggy, &pal);
    assert!(
        has(&w, "sprite.check.part_off_bone", "/bones/2/parent"),
        "{w:?}"
    );
    let msg = &w
        .iter()
        .find(|x| x.0 == "sprite.check.part_off_bone")
        .unwrap()
        .2;
    assert!(
        msg.contains("hair_back") && msg.contains("`head`") && msg.contains("`body`"),
        "{msg}"
    );
    assert!(
        !w.iter().any(|x| x.0 == "sprite.check.part_bone_name"),
        "one warning per part: {w:?}"
    );

    let w = warnings(&fixed, &pal);
    assert!(
        !w.iter().any(|x| x.0.starts_with("sprite.check.part_")),
        "attached to the head: {w:?}"
    );

    // Posed as the instance poses it, the turn uncovers the back hair: flagged at the turn's key.
    let tracks: Vec<Track> = serde_json::from_value(keys.clone()).unwrap();
    let posed = check_poses(&buggy, &pal, &[], &tracks, &[], clip());
    let hit: Vec<(&str, &str)> = posed
        .iter()
        .map(|i| (i.code.as_str(), i.path.as_str()))
        .collect();
    assert!(
        hit.contains(&("sprite.check.part_uncovered", "/keyframes/0/keys/1")),
        "{hit:?}"
    );
    let m = &posed
        .iter()
        .find(|i| i.code == "sprite.check.part_uncovered")
        .unwrap()
        .message;
    assert!(m.contains("`hair_back`") && m.contains("`head`"), "{m}");
    assert!(check_poses(&fixed, &pal, &[], &tracks, &[], clip()).is_empty());
}

fn figure(extra_parts: Value, extra_bones: Value) -> Sprite {
    let mut parts = json!([
        {"id": "torso", "at": [6, 11], "grid": ["aaaaaa", "aaaaaa", "aaaaaa", "aaaaaa", "aaaaaa", "aaaaaa", "aaaaaa", "aaaaaa"]},
        {"id": "head", "at": [5, 0], "z": 1, "grid": ["bbbbbbbb", "bbbbbbbb", "bbbbbbbb", "bbbbbbbb", "bbbbbbbb", "bbbbbbbb", "bbbbbbbb", "bbbbbbbb", "bbbbbbbb", "bbbbbbbb"]},
        {"id": "upper_arm_r", "at": [12, 11], "grid": ["cc", "cc", "cc", "cc"]},
        {"id": "forearm_r", "at": [12, 15], "grid": ["cc", "cc", "cc", "cc"]},
        {"id": "upper_arm_l", "at": [4, 11], "grid": ["cc", "cc", "cc", "cc"]},
        {"id": "forearm_l", "at": [4, 15], "grid": ["cc", "cc", "cc", "cc"]}
    ]);
    let mut bones = json!([
        {"part": "torso", "pivot": [9, 19]},
        {"part": "head", "pivot": [9, 10.5], "parent": "torso"},
        {"part": "upper_arm_r", "pivot": [13, 11], "parent": "torso"},
        {"part": "forearm_r", "pivot": [13, 15], "parent": "upper_arm_r"},
        {"part": "upper_arm_l", "pivot": [5, 11], "parent": "torso"},
        {"part": "forearm_l", "pivot": [5, 15], "parent": "upper_arm_l"}
    ]);
    parts
        .as_array_mut()
        .unwrap()
        .extend(extra_parts.as_array().unwrap().clone());
    bones
        .as_array_mut()
        .unwrap()
        .extend(extra_bones.as_array().unwrap().clone());
    sprite(json!({
        "id": "f",
        "legend": {".": null, "a": 1, "b": 2, "c": 3, "d": 4},
        "parts": parts,
        "bones": bones
    }))
}

fn pal6() -> Vec<String> {
    [
        "#000000", "#222222", "#555555", "#888888", "#bbbbbb", "#ff0000",
    ]
    .map(String::from)
    .to_vec()
}

#[test]
fn head_parts_and_hands_must_hang_off_the_bone_that_carries_them() {
    // An ear beside the head (outside its region) hanging off the torso: caught by its name.
    let s = figure(
        json!([{"id": "ear_l", "at": [3, 2], "z": 2, "grid": ["dd", "dd"]}]),
        json!([{"part": "ear_l", "pivot": [5, 3], "parent": "torso"}]),
    );
    let w = warnings(&s, &pal6());
    assert!(
        has(&w, "sprite.check.part_bone_name", "/bones/6/parent"),
        "{w:?}"
    );

    // A right hand on the upper arm instead of the forearm, and a left hand on the right forearm.
    let s = figure(
        json!([
            {"id": "hand_r", "at": [12, 19], "grid": ["dd", "dd"]},
            {"id": "hand_l", "at": [4, 19], "grid": ["dd", "dd"]}
        ]),
        json!([
            {"part": "hand_r", "pivot": [13, 19], "parent": "upper_arm_r"},
            {"part": "hand_l", "pivot": [5, 19], "parent": "forearm_r"}
        ]),
    );
    let w = warnings(&s, &pal6());
    assert!(
        has(&w, "sprite.check.part_bone_name", "/bones/6/parent"),
        "{w:?}"
    );
    assert!(
        has(&w, "sprite.check.part_bone_name", "/bones/7/parent"),
        "{w:?}"
    );
    let hint = check(&s, &pal6()).unwrap().warnings[0].hint.clone();
    assert!(hint.contains("forearm_r"), "{hint}");

    // On the right bones: nothing to report.
    let s = figure(
        json!([
            {"id": "ear_l", "at": [3, 2], "z": 2, "grid": ["dd", "dd"]},
            {"id": "hand_r", "at": [12, 19], "grid": ["dd", "dd"]},
            {"id": "hand_l", "at": [4, 19], "grid": ["dd", "dd"]}
        ]),
        json!([
            {"part": "ear_l", "pivot": [5, 3], "parent": "head"},
            {"part": "hand_r", "pivot": [13, 19], "parent": "forearm_r"},
            {"part": "hand_l", "pivot": [5, 19], "parent": "forearm_l"}
        ]),
    );
    let w = warnings(&s, &pal6());
    assert!(
        !w.iter().any(|x| x.0.starts_with("sprite.check.part_")),
        "{w:?}"
    );
}

#[test]
fn a_part_without_a_bone_inside_a_bone_region_is_flagged_at_the_part() {
    let s = figure(
        json!([{"id": "mask", "at": [6, 3], "z": 3, "grid": ["dddd", "dddd"]}]),
        json!([]),
    );
    let w = warnings(&s, &pal6());
    assert!(has(&w, "sprite.check.part_off_bone", "/parts/6"), "{w:?}");
}

#[test]
fn every_variant_gets_the_orphan_and_colour_lints() {
    let s = sprite(json!({
        "id": "v",
        "legend": {".": null, "a": 1, "x": 5},
        "parts": [{
            "id": "head", "at": [0, 0], "grid": ["aaaa", "aaaa", "aaaa"],
            "variants": [
                {"id": "ok", "grid": ["aaaa", "aaaa", "aaaa"]},
                {"id": "speck", "grid": ["aaaa", "axaa", "aaaa"]}
            ]
        }]
    }));
    let w = warnings(&s, &pal6());
    assert!(
        !has(&w, "sprite.check.orphan_pixels", ""),
        "the part's own grid is clean: {w:?}"
    );
    assert!(
        !has(&w, "sprite.check.orphan_pixels", "/parts/0/variants/0"),
        "{w:?}"
    );
    assert!(
        has(&w, "sprite.check.orphan_pixels", "/parts/0/variants/1"),
        "{w:?}"
    );
    let msg = &w.iter().find(|x| x.1 == "/parts/0/variants/1").unwrap().2;
    assert!(msg.contains("head.speck") && msg.contains("(1,1)"), "{msg}");
}

#[test]
fn parts_that_collide_once_posed_are_flagged_at_the_keyframe() {
    let s = figure(json!([]), json!([]));
    let tracks: Vec<Track> = serde_json::from_value(json!([
        {"bone": "upper_arm_r", "keys": [{"t": 0, "deg": 0}, {"t": 2, "deg": 150}, {"t": 4, "deg": 0}]}
    ]))
    .unwrap();
    let issues = check_poses(&s, &pal6(), &[], &tracks, &[], clip());
    let hit: Vec<(&str, &str)> = issues
        .iter()
        .map(|i| (i.code.as_str(), i.path.as_str()))
        .collect();
    assert!(
        hit.contains(&("sprite.check.part_overlap", "/keyframes/0/keys/1")),
        "{hit:?}"
    );
    assert!(issues.iter().all(|i| !i.hint.is_empty()));
    let m = &issues
        .iter()
        .find(|i| i.code == "sprite.check.part_overlap")
        .unwrap()
        .message;
    assert!(m.contains("`head`") && m.contains("upper_arm_r"), "{m}");

    // A gentle idle sway collides with nothing; a still rig has nothing to check.
    let sway: Vec<Motion> = serde_json::from_value(json!([
        {"type": "sway", "bone": "upper_arm_r", "amplitude_deg": 4, "period_s": 3}
    ]))
    .unwrap();
    assert!(check_poses(&s, &pal6(), &sway, &[], &[], clip()).is_empty());
    assert!(check_poses(&s, &pal6(), &[], &[], &[], clip()).is_empty());
}
