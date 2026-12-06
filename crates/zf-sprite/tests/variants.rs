//! Public-interface tests of part variants: validation codes, step-wise switching at the right
//! frames, loop periodicity, variants on moving bones, and no change without a variant track.

use serde_json::{Value, json};
use zf_sprite::{
    Clip, Motion, Rig, Sprite, Track, VariantTrack, expand, validate, validate_motions,
};

fn palette() -> Vec<String> {
    [
        "#000000", "#222222", "#555555", "#888888", "#bbbbbb", "#ff0000",
    ]
    .map(String::from)
    .to_vec()
}

fn clip(looped: bool) -> Clip {
    Clip {
        duration_s: 4.0,
        fps: 20.0,
        looped,
    }
}

/// A head (open eyes `e`, index 5) over a body, with variants: `closed` (same size, eyes `k`,
/// index 1), `tongue` (one row taller, a tongue `t`, index 2, below the chin) and `left` (shifted
/// one cell left of the part, a `l`, index 4, column).
fn cat(extra_bones: bool) -> Value {
    let mut s = json!({
        "id": "cat",
        "legend": {".": null, "a": 3, "b": 4, "e": 5, "k": 1, "t": 2, "l": 0},
        "parts": [
            {"id": "head", "at": [1, 0], "grid": ["bbbb", "bebe", "bbbb", "bbbb"],
             "variants": [
                {"id": "closed", "grid": ["bbbb", "bkbk", "bbbb", "bbbb"]},
                {"id": "tongue", "grid": ["bbbb", "bebe", "bbbb", "bbbb", ".tt."]},
                {"id": "left", "at": [-1, 0], "grid": ["lbbbb", "lbebe", "lbbbb", "lbbbb"]}
             ]},
            {"id": "body", "at": [0, 6], "grid": ["aaaaaa", "aaaaaa"]}
        ]
    });
    if extra_bones {
        s["bones"] = json!([
            {"part": "body", "pivot": [3, 7]},
            {"part": "head", "pivot": [3, 4], "parent": "body"}
        ]);
    }
    s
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

fn vtracks(v: Value) -> Vec<VariantTrack> {
    serde_json::from_value(v).expect("variant tracks parse")
}

fn rig_of(s: &Sprite, motions: Value, vt: Value, c: Clip) -> Rig {
    let e = expand(s, &palette()).expect("expands");
    let m: Vec<Motion> = serde_json::from_value(motions).expect("motions parse");
    let none: Vec<Track> = Vec::new();
    Rig::new(&e, s, &m, &none, &vtracks(vt), c, 0).expect("rig builds")
}

fn cell(r: &Rig, t: f64, x: usize, y: usize) -> u32 {
    let w = r.canvas().width;
    r.raster(t)[y * w + x]
}

/// The colour at the left eye cell of the head: 5 open, 1 closed.
fn eye(r: &Rig, t: f64) -> u32 {
    cell(r, t, 2, 1)
}

const BLINK: fn() -> Value = || {
    json!([{"part": "head", "keys": [
        {"t": 1.0, "variant": "closed"}, {"t": 2.5, "variant": null}
    ]}])
};

#[test]
fn expansion_keeps_variants_per_part_and_the_composite_holds_them() {
    let e = expand(&sprite(cat(false)), &palette()).unwrap();
    // Head 4 wide at x = 1 and the `tongue` variant makes it 5 tall; the body ends at row 8, the
    // `left` variant starts at column 0: the composite is 6 x 8.
    assert_eq!((e.width, e.height), (6, 8));
    let head = e.parts.iter().find(|p| p.id == "head").unwrap();
    let ids: Vec<&str> = head.variants.iter().map(|v| v.id.as_str()).collect();
    assert_eq!(ids, ["closed", "tongue", "left"]);
    let left = &head.variants[2];
    assert_eq!((left.x, left.y, left.width, left.height), (0, 0, 5, 4));
    let tongue = &head.variants[1];
    assert_eq!(
        (tongue.x, tongue.y, tongue.width, tongue.height),
        (1, 0, 4, 5)
    );
    assert!(
        e.parts
            .iter()
            .find(|p| p.id == "body")
            .unwrap()
            .variants
            .is_empty()
    );
}

#[test]
fn a_sprite_that_fits_its_variants_has_the_composite_it_had_without_them() {
    let mut v = cat(false);
    v["parts"][0]["variants"] = json!([{"id": "closed", "grid": ["bbbb", "bkbk", "bbbb", "bbbb"]}]);
    let with = expand(&sprite(v.clone()), &palette()).unwrap();
    v["parts"][0]["variants"] = json!([]);
    let without = expand(&sprite(v), &palette()).unwrap();
    assert_eq!(with.cells, without.cells);
    assert_eq!((with.width, with.height), (without.width, without.height));
}

#[test]
fn variant_validation_codes() {
    assert!(codes(&sprite(cat(false))).is_empty());

    let mut dup = cat(false);
    dup["parts"][0]["variants"][1]["id"] = json!("closed");
    assert_eq!(codes(&sprite(dup)), ["scene.sprite.variant_duplicate_id"]);

    let mut empty_id = cat(false);
    empty_id["parts"][0]["variants"][0]["id"] = json!("");
    assert_eq!(
        codes(&sprite(empty_id)),
        ["scene.sprite.variant_duplicate_id"]
    );

    // The variant would start at column -1 of the composite.
    let mut neg = cat(false);
    neg["parts"][0]["variants"][2]["at"] = json!([-2, 0]);
    assert_eq!(codes(&sprite(neg)), ["scene.sprite.variant_bounds"]);

    let mut ragged = cat(false);
    ragged["parts"][0]["variants"][0]["grid"] = json!(["bbbb", "bk"]);
    assert_eq!(codes(&sprite(ragged)), ["scene.sprite.row_width"]);

    let mut unknown = cat(false);
    unknown["parts"][0]["variants"][0]["grid"] = json!(["bbbb", "bzbz"]);
    assert_eq!(codes(&sprite(unknown)), ["scene.sprite.unknown_char"]);

    let mut none = cat(false);
    none["parts"][0]["variants"][0]["grid"] = json!([]);
    assert_eq!(codes(&sprite(none)), ["scene.sprite.empty"]);
}

#[test]
fn variant_track_validation_codes() {
    let s = sprite(cat(false));
    let issues = |vt: Value| -> Vec<String> {
        validate_motions(&s, &[], &[], &vtracks(vt), 4.0)
            .into_iter()
            .map(|i| i.code)
            .collect()
    };
    assert!(issues(BLINK()).is_empty());
    assert_eq!(
        issues(json!([{"part": "tail", "keys": [{"t": 0, "variant": null}]}])),
        ["scene.layer.variant_unknown_part"]
    );
    assert_eq!(
        issues(json!([{"part": "head", "keys": [{"t": 0, "variant": "sleepy"}]}])),
        ["scene.layer.variant_unknown"]
    );
    // Unsorted, equal and outside the clip.
    assert_eq!(
        issues(json!([{"part": "head", "keys": [
            {"t": 2.0, "variant": "closed"}, {"t": 1.0, "variant": null}
        ]}])),
        ["scene.layer.variant_keyframes"]
    );
    assert_eq!(
        issues(json!([{"part": "head", "keys": [
            {"t": 1.0, "variant": "closed"}, {"t": 1.0, "variant": null}
        ]}])),
        ["scene.layer.variant_keyframes"]
    );
    assert_eq!(
        issues(json!([{"part": "head", "keys": [{"t": 4.5, "variant": "closed"}]}])),
        ["scene.layer.variant_keyframes"]
    );
    assert_eq!(
        issues(json!([{"part": "head", "keys": [{"t": -0.5, "variant": "closed"}]}])),
        ["scene.layer.variant_keyframes"]
    );
    assert_eq!(
        issues(json!([{"part": "head", "keys": []}])),
        ["scene.layer.variant_keyframes"]
    );
    assert_eq!(
        issues(json!([
            {"part": "head", "keys": [{"t": 0, "variant": "closed"}]},
            {"part": "head", "keys": [{"t": 1, "variant": "left"}]}
        ])),
        ["scene.layer.variant_track_duplicate"]
    );
    // A part without a bone can switch: no bone code is raised.
    assert!(!issues(BLINK()).iter().any(|c| c.contains("bone")));
}

#[test]
fn the_variant_shows_from_its_key_until_the_next_one_without_a_loop() {
    let s = sprite(cat(false));
    let r = rig_of(&s, json!([]), BLINK(), clip(false));
    // 20 fps: key at 1.0 s is frame 20, key at 2.5 s is frame 50.
    for (frame, want) in [(0, 5), (19, 5), (20, 1), (35, 1), (49, 1), (50, 5), (79, 5)] {
        assert_eq!(eye(&r, f64::from(frame) / 20.0), want, "frame {frame}");
    }
    // Step-wise: no in-between colour ever appears.
    for f in 0..80 {
        let c = eye(&r, f64::from(f) / 20.0);
        assert!(c == 5 || c == 1, "frame {f} has colour {c}");
    }
}

#[test]
fn a_looped_track_wraps_its_last_key_over_the_clip_end() {
    let s = sprite(cat(false));
    // One key at 1.0 s: before it, the loop is still showing the key from the previous cycle.
    let one = json!([{"part": "head", "keys": [{"t": 1.0, "variant": "closed"}]}]);
    let looped = rig_of(&s, json!([]), one.clone(), clip(true));
    let plain = rig_of(&s, json!([]), one, clip(false));
    assert_eq!(eye(&looped, 0.0), 1);
    assert_eq!(eye(&looped, 0.5), 1);
    assert_eq!(eye(&plain, 0.5), 5);
    assert_eq!(eye(&plain, 1.0), 1);

    // The blink ends with `null`, so before its first key the looped part shows its own grid.
    let blink = rig_of(&s, json!([]), BLINK(), clip(true));
    assert_eq!(eye(&blink, 0.0), 5);
    assert_eq!(eye(&blink, 3.95), 5);
    // The raster is periodic over the clip, including times past it.
    for f in 0..80 {
        let t = f64::from(f) / 20.0;
        assert_eq!(blink.raster(t), blink.raster(t + 4.0), "frame {f}");
        assert_eq!(blink.raster(t), blink.raster(t + 8.0), "frame {f}");
    }
}

#[test]
fn variants_may_differ_in_size_and_offset() {
    let s = sprite(cat(false));
    let vt = json!([{"part": "head", "keys": [
        {"t": 0.0, "variant": "tongue"}, {"t": 1.0, "variant": "left"}, {"t": 2.0, "variant": null}
    ]}]);
    let r = rig_of(&s, json!([]), vt, clip(false));
    let w = r.canvas().width;
    assert_eq!(w, 6);
    // Tongue: a fifth row under the head at columns 2 and 3 (head x = 1, grid ".tt.").
    assert_eq!((cell(&r, 0.0, 2, 4), cell(&r, 0.0, 3, 4)), (2, 2));
    assert_eq!(cell(&r, 0.0, 1, 4), zf_sprite::NO_CELL);
    // Left: a one-cell wider grid whose first column sits one cell left of the part.
    assert_eq!(cell(&r, 1.0, 0, 1), 0);
    assert_eq!(cell(&r, 1.0, 1, 1), 4);
    assert_eq!(cell(&r, 1.0, 2, 1), 5);
    // Base again: no tongue, no left column.
    assert_eq!(cell(&r, 2.0, 2, 4), zf_sprite::NO_CELL);
    assert_eq!(cell(&r, 2.0, 0, 1), zf_sprite::NO_CELL);
}

#[test]
fn without_a_variant_track_the_raster_is_that_of_the_sprite_without_variants() {
    let motions = json!([
        {"type": "sway", "bone": "head", "amplitude_deg": 12, "period_s": 2},
        {"type": "bob", "bone": "body", "amplitude_px": 1, "period_s": 4}
    ]);
    let mut plain = cat(true);
    // Variants that fit inside the base composite, so the canvases are comparable.
    plain["parts"][0]["variants"] = json!([
        {"id": "closed", "grid": ["bbbb", "bkbk", "bbbb", "bbbb"]}
    ]);
    let with = rig_of(
        &sprite(plain.clone()),
        motions.clone(),
        json!([]),
        clip(true),
    );
    plain["parts"][0]["variants"] = json!([]);
    let without = rig_of(&sprite(plain), motions, json!([]), clip(true));
    assert_eq!(with.canvas(), without.canvas());
    for f in 0..80 {
        let t = f64::from(f) / 20.0;
        assert_eq!(with.raster(t), without.raster(t), "frame {f}");
    }
    // Pointing a track at `null` all along is the same picture too.
    let null = json!([{"part": "head", "keys": [{"t": 0.0, "variant": null}]}]);
    let motions = json!([{"type": "sway", "bone": "head", "amplitude_deg": 12, "period_s": 2}]);
    let tracked = rig_of(&sprite(cat(true)), motions.clone(), null, clip(true));
    let bare = rig_of(&sprite(cat(true)), motions, json!([]), clip(true));
    for f in 0..80 {
        let t = f64::from(f) / 20.0;
        assert_eq!(tracked.raster(t), bare.raster(t), "frame {f}");
    }
}

#[test]
fn a_variant_follows_its_bone_pose() {
    let s = sprite(cat(true));
    let motions = json!([{"type": "sway", "bone": "head", "amplitude_deg": 15, "period_s": 2}]);
    let blink = json!([{"part": "head", "keys": [
        {"t": 1.0, "variant": "closed"}, {"t": 2.5, "variant": null}
    ]}]);
    let swayed = rig_of(&s, motions.clone(), blink, clip(true));
    let base = rig_of(&s, motions, json!([]), clip(true));
    // Same canvas (the head never leaves the base frame by more than the variants' own bounds).
    assert_eq!(swayed.canvas(), base.canvas());
    // While open (before 1.0 s and from 2.5 s) the two agree exactly; while closed they differ.
    for f in [0, 5, 10, 55, 70] {
        let t = f64::from(f) / 20.0;
        assert_eq!(swayed.raster(t), base.raster(t), "frame {f}");
    }
    let mut differs = 0;
    for f in 20..50 {
        let t = f64::from(f) / 20.0;
        if swayed.raster(t) != base.raster(t) {
            differs += 1;
        }
    }
    assert!(
        differs > 10,
        "the closed eyes changed only {differs} frames"
    );
    // Pose is identical: the parts' world poses do not depend on the variant.
    assert!(
        swayed
            .pose(1.5)
            .iter()
            .zip(base.pose(1.5))
            .all(|(a, b)| a == &b)
    );
    // Loops without a seam.
    for f in 0..80 {
        let t = f64::from(f) / 20.0;
        assert_eq!(swayed.raster(t), swayed.raster(t + 4.0), "frame {f}");
    }
}

#[test]
fn a_variant_track_alone_makes_the_rig_move() {
    let s = sprite(cat(false));
    let still = rig_of(&s, json!([]), json!([]), clip(true));
    assert!(!still.is_moving());
    let blink = rig_of(&s, json!([]), BLINK(), clip(true));
    assert!(blink.is_moving());
}
