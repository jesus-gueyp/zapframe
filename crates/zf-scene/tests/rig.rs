//! Bone rig inside a scene: schema, validation paths, loop snapping warnings and the approved cat.

use serde_json::{Value, json};
use std::path::PathBuf;
use zf_scene::{Scene, parse_str, schema, validate};

fn load(rel: &str) -> Value {
    let p = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("../..")
        .join(rel);
    serde_json::from_str(&std::fs::read_to_string(p).unwrap()).unwrap()
}

fn scene(v: &Value) -> Scene {
    parse_str(&v.to_string()).expect("parses").data
}

fn cat() -> Value {
    load("examples/scenes/test/cat-rig.json")
}

/// Index of the cat's sprite_instance layer.
fn cat_layer(v: &Value) -> usize {
    v["layers"]
        .as_array()
        .unwrap()
        .iter()
        .position(|l| l["id"] == "cat")
        .unwrap()
}

#[test]
fn the_rigged_cat_is_valid_and_round_trips() {
    let v = cat();
    let s = scene(&v);
    validate(&s).expect("valid");
    let back = serde_json::to_value(&s).unwrap();
    let again: Scene = serde_json::from_value(back.clone()).unwrap();
    assert_eq!(again, s);
    let i = cat_layer(&v);
    assert_eq!(back["layers"][i]["motions"].as_array().unwrap().len(), 8);
    assert_eq!(back["sprites"][0]["bones"].as_array().unwrap().len(), 7);
}

#[test]
fn the_cat_rig_only_adds_to_the_approved_cat() {
    // cat-rig is cat-ref with its tail and ears split into parts: every drawn cell is the same.
    let (a, b) = (load("examples/scenes/test/cat-ref.json"), cat());
    let cells = |v: &Value, id: &str| -> usize {
        v["sprites"][0]["parts"]
            .as_array()
            .unwrap()
            .iter()
            .filter(|p| id == "all" || p["id"].as_str().unwrap().starts_with(id))
            .map(|p| {
                p["grid"]
                    .as_array()
                    .unwrap()
                    .iter()
                    .map(|r| r.as_str().unwrap().chars().filter(|c| *c != '.').count())
                    .sum::<usize>()
            })
            .sum()
    };
    assert_eq!(cells(&a, "all"), cells(&b, "all"));
    assert_eq!(cells(&a, "tail"), cells(&b, "tail"));
}

#[test]
fn legacy_scenes_serialize_without_rig_fields() {
    let s = scene(&load("examples/scenes/test/cat-ref.json"));
    let back = serde_json::to_value(&s).unwrap();
    assert!(back["sprites"][0].get("bones").is_none());
    let i = cat_layer(&back);
    assert!(back["layers"][i].get("motions").is_none());
    assert!(back["layers"][i].get("keyframes").is_none());
}

#[test]
fn motion_errors_are_rooted_at_the_layer() {
    let mut v = cat();
    let i = cat_layer(&v);
    v["layers"][i]["motions"][0]["bone"] = json!("whisker");
    v["layers"][i]["motions"][4]["period_s"] = json!(0);
    v["layers"][i]["keyframes"] = json!([{ "bone": "head", "keys": [{ "t": 2 }, { "t": 1 }] }]);
    let errs = validate(&scene(&v)).unwrap_err();
    let at = |code: &str| errs.iter().find(|e| e.code == code).map(|e| e.path.clone());
    assert_eq!(
        at("scene.layer.motion_unknown_bone"),
        Some(format!("/layers/{i}/motions/0/bone"))
    );
    assert_eq!(
        at("scene.layer.motion_period"),
        Some(format!("/layers/{i}/motions/4/period_s"))
    );
    assert_eq!(
        at("scene.layer.motion_keyframes"),
        Some(format!("/layers/{i}/keyframes/0/keys/1/t"))
    );
    assert!(errs.iter().all(|e| !e.hint.is_empty()));
}

#[test]
fn rig_errors_are_rooted_at_the_sprite() {
    let mut v = cat();
    v["sprites"][0]["bones"][0]["parent"] = json!("head");
    v["sprites"][0]["bones"][4]["pivot"] = json!([200, 4]);
    let errs = validate(&scene(&v)).unwrap_err();
    let at = |code: &str| {
        errs.iter()
            .find(|e| e.code == code)
            .map(|e| e.path.as_str())
    };
    assert!(at("scene.sprite.rig_cycle").is_some(), "{errs:#?}");
    assert_eq!(
        at("scene.sprite.rig_pivot"),
        Some("/sprites/0/bones/4/pivot")
    );
}

#[test]
fn motions_on_a_sprite_without_bones_are_an_error_with_a_hint() {
    let mut v = load("examples/scenes/test/cat-ref.json");
    let i = cat_layer(&v);
    v["layers"][i]["motions"] =
        json!([{ "type": "sway", "bone": "tail", "amplitude_deg": 3, "period_s": 5 }]);
    let errs = validate(&scene(&v)).unwrap_err();
    assert_eq!(errs.len(), 1, "{errs:#?}");
    assert_eq!(errs[0].code, "scene.layer.motion_unknown_bone");
    assert!(errs[0].hint.contains("bones"), "{}", errs[0].hint);
}

#[test]
fn a_loop_snaps_motion_periods_with_a_warning() {
    let mut v = cat();
    let i = cat_layer(&v);
    v["layers"][i]["motions"][0]["period_s"] = json!(3.2);
    v["layers"][i]["motions"][5]["every_s"] = json!(3.2);
    let w = validate(&scene(&v)).expect("valid").warnings;
    let sway = w
        .iter()
        .find(|x| {
            x.code == "scene.loop.snapped" && x.path == format!("/layers/{i}/motions/0/period_s")
        })
        .expect("sway snapped");
    assert!(
        sway.message.contains("3.2") && sway.message.contains("3.33"),
        "{}",
        sway.message
    );
    assert!(
        w.iter()
            .any(|x| x.path == format!("/layers/{i}/motions/5/every_s")),
        "{w:#?}"
    );
    // The shipped cat already divides the loop: no snapping warning for its motions.
    let w = validate(&scene(&cat())).expect("valid").warnings;
    assert!(w.iter().all(|x| !x.path.contains("/motions/")), "{w:#?}");
    // Not looping: nothing snaps.
    let mut v = cat();
    v["canvas"]["loop"] = json!(false);
    v["layers"][i]["motions"][0]["period_s"] = json!(3.2);
    let w = validate(&scene(&v)).expect("valid").warnings;
    assert!(w.iter().all(|x| x.code != "scene.loop.snapped"), "{w:#?}");
}

#[test]
fn the_schema_documents_the_rig() {
    let text = schema().to_string();
    for needle in [
        "bones",
        "motions",
        "keyframes",
        "weight_shift",
        "follow",
        "twitch",
        "ease_in_out",
    ] {
        assert!(text.contains(needle), "{needle} missing from the schema");
    }
}

/// A small sprite with a head that has two variants, and an instance with a variant track.
fn blink_scene() -> Value {
    let mut v = cat();
    let i = cat_layer(&v);
    let sprite_id = v["layers"][i]["sprite"].clone();
    let s = v["sprites"]
        .as_array_mut()
        .unwrap()
        .iter_mut()
        .find(|s| s["id"] == sprite_id)
        .unwrap();
    let head = s["parts"]
        .as_array_mut()
        .unwrap()
        .iter_mut()
        .find(|p| p["id"] == "head")
        .unwrap();
    let grid = head["grid"].clone();
    head["variants"] = json!([{ "id": "eyes_closed", "grid": grid }]);
    v["layers"][i]["variant_tracks"] = json!([{ "part": "head", "keys": [
        { "t": 1.0, "variant": "eyes_closed" }, { "t": 2.0, "variant": null }
    ]}]);
    v
}

#[test]
fn variant_tracks_validate_round_trip_and_are_in_the_schema() {
    let v = blink_scene();
    let s = scene(&v);
    validate(&s).expect("valid");
    let back = serde_json::to_value(&s).unwrap();
    assert_eq!(
        back["layers"][cat_layer(&v)]["variant_tracks"][0]["part"],
        "head"
    );
    let again: Scene = serde_json::from_value(back).unwrap();
    assert_eq!(again, s);
    let schema = schema().to_string();
    assert!(schema.contains("variant_tracks") && schema.contains("variants"));
}

#[test]
fn variant_errors_are_rooted_at_the_layer_and_the_sprite() {
    let mut v = blink_scene();
    let i = cat_layer(&v);
    v["layers"][i]["variant_tracks"] = json!([
        { "part": "wing", "keys": [{ "t": 0, "variant": null }] },
        { "part": "head", "keys": [{ "t": 2, "variant": "winking" }, { "t": 1, "variant": null }] }
    ]);
    let errs = validate(&scene(&v)).unwrap_err();
    let at = |code: &str| errs.iter().find(|e| e.code == code).map(|e| e.path.clone());
    assert_eq!(
        at("scene.layer.variant_unknown_part"),
        Some(format!("/layers/{i}/variant_tracks/0/part"))
    );
    assert_eq!(
        at("scene.layer.variant_unknown"),
        Some(format!("/layers/{i}/variant_tracks/1/keys/0/variant"))
    );
    assert_eq!(
        at("scene.layer.variant_keyframes"),
        Some(format!("/layers/{i}/variant_tracks/1/keys/1/t"))
    );
    assert!(errs.iter().all(|e| !e.hint.is_empty()));

    let mut v = blink_scene();
    let sprite_id = v["layers"][cat_layer(&v)]["sprite"].clone();
    let si = v["sprites"]
        .as_array()
        .unwrap()
        .iter()
        .position(|s| s["id"] == sprite_id)
        .unwrap();
    let pi = v["sprites"][si]["parts"]
        .as_array()
        .unwrap()
        .iter()
        .position(|p| p["id"] == "head")
        .unwrap();
    let dup = v["sprites"][si]["parts"][pi]["variants"][0].clone();
    v["sprites"][si]["parts"][pi]["variants"]
        .as_array_mut()
        .unwrap()
        .push(dup);
    let errs = validate(&scene(&v)).unwrap_err();
    let e = errs
        .iter()
        .find(|e| e.code == "scene.sprite.variant_duplicate_id")
        .expect("duplicate variant id");
    assert_eq!(e.path, format!("/sprites/{si}/parts/{pi}/variants/1/id"));
}
