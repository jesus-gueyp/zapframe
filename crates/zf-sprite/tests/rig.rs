//! Public-interface tests of the bone rig: validation, pose composition, pixel-clean rotation,
//! loop periodicity and determinism.

use serde_json::{Value, json};
use zf_sprite::{Clip, Motion, NO_CELL, Rig, Sprite, Track, expand, validate, validate_motions};

fn palette() -> Vec<String> {
    [
        "#000000", "#222222", "#555555", "#888888", "#bbbbbb", "#ff0000",
    ]
    .map(String::from)
    .to_vec()
}

fn sprite(v: Value) -> Sprite {
    serde_json::from_value(v).expect("sprite parses")
}

fn codes(s: &Sprite) -> Vec<String> {
    validate(s, &palette())
        .into_iter()
        .map(|i| i.code)
        .collect()
}

fn clip(looped: bool) -> Clip {
    Clip {
        duration_s: 4.0,
        fps: 20.0,
        looped,
    }
}

fn rig_of(s: &Sprite, motions: Value, tracks: Value, c: Clip) -> Rig {
    let e = expand(s, &palette()).expect("expands");
    let m: Vec<Motion> = serde_json::from_value(motions).expect("motions parse");
    let t: Vec<Track> = serde_json::from_value(tracks).expect("tracks parse");
    Rig::new(&e, s, &m, &t, &[], c, 0).expect("rig builds")
}

/// A 24x8 composite: a root block, an arm bar from it (child) and a hand bar at its end.
fn arm() -> Sprite {
    sprite(json!({
        "id": "arm",
        "legend": {".": null, "a": 2, "b": 3, "c": 5},
        "parts": [
            {"id": "root", "at": [0, 2], "grid": ["aaaa", "aaaa", "aaaa", "aaaa"]},
            {"id": "arm", "at": [4, 3], "grid": ["bbbbbbbb", "bbbbbbbb"]},
            {"id": "hand", "at": [12, 3], "grid": ["cccc", "cccc"]}
        ],
        "bones": [
            {"part": "root", "pivot": [2, 4]},
            {"part": "arm", "pivot": [4, 4], "parent": "root"},
            {"part": "hand", "pivot": [12, 4], "parent": "arm"}
        ]
    }))
}

/// A long thin bar, for pixel-cleanliness.
fn bar() -> Sprite {
    sprite(json!({
        "id": "bar",
        "legend": {".": null, "x": 4},
        "parts": [{"id": "bar", "at": [10, 10], "grid": ["xxxxxxxxxxxxxxxxxxxx", "xxxxxxxxxxxxxxxxxxxx", "xxxxxxxxxxxxxxxxxxxx"]},
                  {"id": "pad", "at": [0, 0], "grid": ["x"]},
                  {"id": "pad2", "at": [39, 39], "grid": ["x"]}],
        "bones": [{"part": "bar", "pivot": [20, 11.5]}]
    }))
}

fn same_pose(a: &[zf_sprite::PartPose], b: &[zf_sprite::PartPose]) -> bool {
    a.iter().zip(b).all(|(x, y)| {
        (x.deg - y.deg).abs() < 1e-9 && (x.tx - y.tx).abs() < 1e-9 && (x.ty - y.ty).abs() < 1e-9
    })
}

fn snapshot(r: &Rig, t: f64) -> Vec<u32> {
    r.raster(t)
}

#[test]
fn bone_validation_codes() {
    let base = |bones: Value| {
        sprite(json!({
            "id": "a", "legend": {".": null, "x": 1},
            "parts": [{"id": "a", "at": [0, 0], "grid": ["xx", "xx"]}, {"id": "b", "at": [2, 0], "grid": ["xx", "xx"]}],
            "bones": bones
        }))
    };
    assert!(
        codes(&base(
            json!([{"part": "a", "pivot": [1, 1]}, {"part": "b", "pivot": [3, 1], "parent": "a"}])
        ))
        .is_empty()
    );
    let c = codes(&base(json!([{"part": "zz", "pivot": [1, 1]}])));
    assert!(
        c.contains(&"scene.sprite.rig_unknown_part".to_string()),
        "{c:?}"
    );
    let c = codes(&base(
        json!([{"part": "a", "pivot": [1, 1]}, {"part": "a", "pivot": [1, 1]}]),
    ));
    assert!(
        c.contains(&"scene.sprite.rig_duplicate_bone".to_string()),
        "{c:?}"
    );
    let c = codes(&base(json!([{"part": "a", "pivot": [9, 1]}])));
    assert!(c.contains(&"scene.sprite.rig_pivot".to_string()), "{c:?}");
    let c = codes(&base(json!([{"part": "a", "pivot": [-1, 1]}])));
    assert!(c.contains(&"scene.sprite.rig_pivot".to_string()), "{c:?}");
    let c = codes(&base(
        json!([{"part": "a", "pivot": [1, 1], "parent": "b"}]),
    ));
    assert!(
        c.contains(&"scene.sprite.rig_unknown_parent".to_string()),
        "{c:?}"
    );
    let c = codes(&base(json!([
        {"part": "a", "pivot": [1, 1], "parent": "b"},
        {"part": "b", "pivot": [3, 1], "parent": "a"}
    ])));
    assert!(c.contains(&"scene.sprite.rig_cycle".to_string()), "{c:?}");
    let c = codes(&base(
        json!([{"part": "a", "pivot": [1, 1], "parent": "a"}]),
    ));
    assert!(c.contains(&"scene.sprite.rig_cycle".to_string()), "{c:?}");
    let c = codes(&sprite(json!({
        "id": "g", "legend": {".": null, "x": 1}, "grid": ["xx"], "bones": [{"part": "a", "pivot": [0, 0]}]
    })));
    assert!(
        c.contains(&"scene.sprite.rig_needs_parts".to_string()),
        "{c:?}"
    );
}

#[test]
fn motion_validation_codes() {
    let s = arm();
    let issues = |motions: Value, tracks: Value| -> Vec<String> {
        let m: Vec<Motion> = serde_json::from_value(motions).unwrap();
        let t: Vec<Track> = serde_json::from_value(tracks).unwrap();
        validate_motions(&s, &m, &t, &[], 4.0)
            .into_iter()
            .map(|i| i.code)
            .collect()
    };
    let none = json!([]);
    assert!(
        issues(
            json!([{"type": "sway", "bone": "arm", "amplitude_deg": 5, "period_s": 2}]),
            none.clone()
        )
        .is_empty()
    );
    assert_eq!(
        issues(
            json!([{"type": "sway", "bone": "nope", "amplitude_deg": 5, "period_s": 2}]),
            none.clone()
        ),
        ["scene.layer.motion_unknown_bone"]
    );
    assert_eq!(
        issues(
            json!([{"type": "bob", "bone": "arm", "amplitude_px": 1, "period_s": 0}]),
            none.clone()
        ),
        ["scene.layer.motion_period"]
    );
    assert_eq!(
        issues(
            json!([{"type": "twitch", "bone": "arm", "amplitude_deg": 5, "every_s": 1, "duration_s": 2}]),
            none.clone()
        ),
        ["scene.layer.motion_period"]
    );
    assert_eq!(
        issues(
            json!([{"type": "follow", "bone": "root", "lag_s": 0.3}]),
            none.clone()
        ),
        ["scene.layer.motion_follow_root"]
    );
    assert_eq!(
        issues(
            json!([{"type": "follow", "bone": "arm", "lag_s": 0.001}]),
            none.clone()
        ),
        ["scene.layer.motion_period"]
    );
    assert_eq!(
        issues(
            json!([{"type": "weight_shift", "body": "root", "head": "ghost", "amplitude_px": 1, "period_s": 2}]),
            none.clone()
        ),
        ["scene.layer.motion_unknown_bone"]
    );
    assert_eq!(
        issues(none.clone(), json!([{"bone": "ghost", "keys": [{"t": 0}]}])),
        ["scene.layer.motion_unknown_bone"]
    );
    assert_eq!(
        issues(
            none.clone(),
            json!([{"bone": "arm", "keys": [{"t": 1}, {"t": 1}]}])
        ),
        ["scene.layer.motion_keyframes"]
    );
    assert_eq!(
        issues(none.clone(), json!([{"bone": "arm", "keys": [{"t": 9}]}])),
        ["scene.layer.motion_keyframes"]
    );
    assert_eq!(
        issues(none, json!([{"bone": "arm", "keys": []}])),
        ["scene.layer.motion_keyframes"]
    );
    // A sprite without bones names the missing rig in the hint.
    let plain = sprite(json!({"id": "p", "legend": {".": null, "x": 1}, "grid": ["x"]}));
    let m: Vec<Motion> = serde_json::from_value(
        json!([{"type": "sway", "bone": "a", "amplitude_deg": 1, "period_s": 1}]),
    )
    .unwrap();
    let out = validate_motions(&plain, &m, &[], &[], 4.0);
    assert_eq!(out.len(), 1);
    assert!(out[0].hint.contains("`bones`"), "{}", out[0].hint);
}

#[test]
fn a_child_bone_inherits_its_parent_pose() {
    // Rotating the root block 90 degrees about [2, 4] swings the whole arm below it: the arm and the
    // hand, whose own bones do not move, rotate with it down the chain.
    let r = rig_of(
        &arm(),
        json!([]),
        json!([{"bone": "root", "keys": [{"t": 0, "deg": 90}]}]),
        clip(false),
    );
    let poses = r.pose(0.0);
    let (root, arm_p, hand) = (poses[0], poses[1], poses[2]);
    assert_eq!(root.deg, 90.0);
    assert_eq!((arm_p.deg, hand.deg), (90.0, 90.0));
    assert_eq!((arm_p.tx, arm_p.ty), (root.tx, root.ty));
    assert_eq!((hand.tx, hand.ty), (root.tx, root.ty));
    // The arm's bar was horizontal at y = 3..5; now it hangs vertically below the pivot (x = 2).
    let cv = r.canvas();
    let img = r.raster(0.0);
    let at = |x: usize, y: usize| img[y * cv.width + x] != NO_CELL;
    let (ox, oy) = (cv.left, cv.top);
    // Hand cell (14, 4) -> offset (12, 0) from the pivot, rotated clockwise 90: (0, 12) below.
    assert!(
        at(ox + 1, oy + 4 + 12) || at(ox + 2, oy + 4 + 12),
        "the hand swung below the pivot"
    );
    assert!(!at(ox + 14, oy + 4), "nothing left at the old hand place");
}

#[test]
fn rotation_composes_along_the_chain() {
    // root +30, arm -30 about their own pivots: the arm ends up level again but displaced.
    let r = rig_of(
        &arm(),
        json!([]),
        json!([
            {"bone": "root", "keys": [{"t": 0, "deg": 30}]},
            {"bone": "arm", "keys": [{"t": 0, "deg": -30}]}
        ]),
        clip(false),
    );
    let p = r.pose(0.0);
    assert_eq!(p[0].deg, 30.0);
    assert_eq!(p[1].deg, 0.0, "30 - 30");
    assert_eq!(p[2].deg, 0.0);
    // The arm's world translation is the root's rotation of the arm's pivot: nonzero.
    assert!(p[1].ty.abs() > 0.5, "{:?}", p[1]);
}

#[test]
fn rotated_bars_have_no_isolated_pixels() {
    for deg in [3.0, 7.5, 11.0, 17.0, 29.0, 45.0, 61.0, 83.0, -19.0, -44.0] {
        let r = rig_of(
            &bar(),
            json!([]),
            json!([{"bone": "bar", "keys": [{"t": 0, "deg": deg}]}]),
            clip(false),
        );
        let cv = r.canvas();
        let img = r.raster(0.0);
        let at = |x: i64, y: i64| {
            x >= 0
                && y >= 0
                && (x as usize) < cv.width
                && (y as usize) < cv.height
                && img[y as usize * cv.width + x as usize] != NO_CELL
        };
        let mut bar_cells = 0;
        for y in 0..cv.height as i64 {
            for x in 0..cv.width as i64 {
                if !at(x, y) {
                    continue;
                }
                // The two 1x1 pads are single pixels by design; skip them.
                if (x - cv.left as i64, y - cv.top as i64) == (0, 0)
                    || (x - cv.left as i64, y - cv.top as i64) == (39, 39)
                {
                    continue;
                }
                bar_cells += 1;
                assert!(
                    at(x - 1, y) || at(x + 1, y) || at(x, y - 1) || at(x, y + 1),
                    "isolated pixel at ({x}, {y}) rotating {deg} degrees"
                );
            }
        }
        // The bar keeps its area (60 cells) to within a tenth.
        assert!(
            (54..=66).contains(&bar_cells),
            "{bar_cells} cells at {deg} degrees"
        );
    }
}

#[test]
fn a_zero_rotation_is_the_rest_pose_exactly() {
    let s = arm();
    let e = expand(&s, &palette()).unwrap();
    let r = rig_of(
        &s,
        json!([{"type": "sway", "bone": "arm", "amplitude_deg": 0, "period_s": 2}, {"type": "bob", "bone": "hand", "amplitude_px": 0, "period_s": 2}]),
        json!([]),
        clip(true),
    );
    assert!(r.is_moving());
    let cv = r.canvas();
    assert_eq!(
        (cv.width, cv.height, cv.left, cv.top),
        (e.width, e.height, 0, 0)
    );
    let rest: Vec<u32> = e.cells.iter().map(|c| c.unwrap_or(NO_CELL)).collect();
    for t in [0.0, 0.7, 1.9, 3.95] {
        assert_eq!(r.raster(t), rest, "t = {t}");
    }
}

#[test]
fn every_motion_loops_without_a_seam() {
    let s = arm();
    let motions = [
        json!({"type": "sway", "bone": "arm", "amplitude_deg": 12, "period_s": 2}),
        json!({"type": "sway", "bone": "arm", "amplitude_deg": 7, "period_s": 4, "phase": 0.3}),
        json!({"type": "bob", "bone": "root", "amplitude_px": 2, "period_s": 1, "phase": 0.2, "axis": "x"}),
        json!({"type": "bob", "bone": "root", "amplitude_px": 2, "period_s": 4, "axis": "y"}),
        json!({"type": "twitch", "bone": "hand", "amplitude_deg": 25, "every_s": 1.3, "duration_s": 0.3, "seed": 5}),
        json!({"type": "follow", "bone": "hand", "lag_s": 0.4, "damping": 0.4, "gain": 2}),
        json!({"type": "weight_shift", "body": "root", "head": "arm", "amplitude_px": 2, "period_s": 2}),
    ];
    for m in motions {
        let r = rig_of(&s, json!([m.clone()]), json!([]), clip(true));
        // Follow needs a moving driver: the arm sways in the combined case below.
        assert_eq!(snapshot(&r, 0.0), snapshot(&r, 4.0), "{m}");
        assert!(same_pose(&r.pose(0.0), &r.pose(4.0)), "{m}");
    }
    // The follow spring tracks a moving parent and still loops.
    let all: Vec<Value> = [
        json!({"type": "sway", "bone": "arm", "amplitude_deg": 12, "period_s": 2}),
        json!({"type": "follow", "bone": "hand", "lag_s": 0.4, "damping": 0.4, "gain": 2}),
    ]
    .to_vec();
    let r = rig_of(&s, Value::Array(all), json!([]), clip(true));
    assert_eq!(snapshot(&r, 0.0), snapshot(&r, 4.0));
    assert!(same_pose(&r.pose(0.0), &r.pose(4.0)));
    assert!(
        r.pose(0.4)[2].deg != r.pose(0.4)[1].deg,
        "the hand trails the arm"
    );
    // Keyframes wrap from the last key back to the first.
    let r = rig_of(
        &s,
        json!([]),
        json!([{"bone": "arm", "keys": [{"t": 0, "deg": 0}, {"t": 1, "deg": 20, "ease": "ease_in_out"}, {"t": 3, "deg": -20}]}]),
        clip(true),
    );
    assert!(same_pose(&r.pose(0.0), &r.pose(4.0)));
    assert_eq!(snapshot(&r, 0.0), snapshot(&r, 4.0));
    assert!(r.pose(1.0)[1].deg > 19.9 && r.pose(3.0)[1].deg < -19.9);
    let mid = r.pose(3.5)[1].deg;
    assert!(
        (mid + 10.0).abs() < 1e-6,
        "halfway back to the first key: {mid}"
    );
}

#[test]
fn keyframes_hold_without_a_loop_and_ease_in_out() {
    let s = arm();
    let r = rig_of(
        &s,
        json!([]),
        json!([{"bone": "arm", "keys": [{"t": 1, "deg": 10, "ease": "ease_in_out"}, {"t": 3, "deg": 30, "dx": 3.4, "dy": -1.6}]}]),
        clip(false),
    );
    assert_eq!(r.pose(0.0)[1].deg, 10.0, "held before the first key");
    assert_eq!(r.pose(3.9)[1].deg, 30.0, "held after the last key");
    // Smoothstep at a quarter of the segment is 0.15625.
    let q = r.pose(1.5)[1].deg;
    assert!((q - (10.0 + 20.0 * 0.15625)).abs() < 1e-9, "{q}");
    // Translations are whole pixels: the arm bone's own translation rounds (3.4 -> 3, -1.6 -> -2).
    let p = r.pose(3.0);
    let rot = 30f64.to_radians();
    let (px, py) = (4.0, 4.0);
    let want_tx = px + 3.0 - (rot.cos() * px - rot.sin() * py);
    let want_ty = py - 2.0 - (rot.sin() * px + rot.cos() * py);
    assert!(
        (p[1].tx - want_tx).abs() < 1e-9 && (p[1].ty - want_ty).abs() < 1e-9,
        "{:?}",
        p[1]
    );
}

#[test]
fn the_pose_is_deterministic_and_seeds_differ() {
    let s = arm();
    let m = |seed: u32| {
        json!([{"type": "twitch", "bone": "arm", "amplitude_deg": 30, "every_s": 1, "duration_s": 0.25, "seed": seed},
               {"type": "follow", "bone": "hand", "lag_s": 0.3}])
    };
    let a = rig_of(&s, m(1), json!([]), clip(true));
    let b = rig_of(&s, m(1), json!([]), clip(true));
    let c = rig_of(&s, m(2), json!([]), clip(true));
    let times: Vec<f64> = (0..80).map(|n| f64::from(n) / 20.0).collect();
    let frames = |r: &Rig| times.iter().map(|t| r.raster(*t)).collect::<Vec<_>>();
    assert_eq!(frames(&a), frames(&b));
    assert_ne!(frames(&a), frames(&c));
    // The schedule has `round(clip / every_s)` flicks.
    let flicks = times
        .iter()
        .filter(|t| a.pose(**t)[1].deg.abs() > 1.0)
        .count();
    assert!(flicks >= 4, "{flicks} frames inside a flick");
    // Rotation is a function of time, not of the call order.
    assert_eq!(a.raster(1.35), a.raster(1.35));
}

#[test]
fn follow_through_trails_and_is_still_without_a_moving_parent() {
    let s = arm();
    let still = rig_of(
        &s,
        json!([{"type": "follow", "bone": "hand", "lag_s": 0.3}]),
        json!([]),
        clip(true),
    );
    assert!(still.pose(1.0).iter().all(|p| p.deg == 0.0));
    let r = rig_of(
        &s,
        json!([{"type": "sway", "bone": "arm", "amplitude_deg": 10, "period_s": 2}, {"type": "follow", "bone": "hand", "lag_s": 0.2, "damping": 0.5}]),
        json!([]),
        clip(true),
    );
    // The hand's world angle follows the arm's with a delay: at the arm's zero crossing going up
    // the hand has not yet got there, so it is still negative.
    let (arm_deg, hand_deg) = (r.pose(2.0)[1].deg, r.pose(2.0)[2].deg);
    assert!(arm_deg.abs() < 1e-6);
    assert!(hand_deg < -0.5, "hand lags behind the arm: {hand_deg}");
}
