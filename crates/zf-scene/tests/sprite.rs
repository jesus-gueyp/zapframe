//! Sprite DSL inside a scene: validation paths, schema, and unchanged expansion of existing scenes.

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

#[test]
fn dsl_fixture_is_valid_and_reserializes_with_its_dsl_fields() {
    let v = load("examples/scenes/test/sprite-dsl.json");
    let s = scene(&v);
    validate(&s).expect("valid");
    let back = serde_json::to_value(&s).unwrap();
    for key in ["materials", "anchors", "mirror", "outline"] {
        assert_eq!(back["sprites"][0][key], v["sprites"][0][key], "{key}");
    }
}

#[test]
fn legacy_sprites_serialize_without_dsl_fields() {
    let s = scene(&load("examples/scenes/m1-skeleton.json"));
    let back = serde_json::to_value(&s).unwrap();
    let sprite = back["sprites"][0].as_object().unwrap();
    for key in ["materials", "anchors", "mirror", "outline"] {
        assert!(!sprite.contains_key(key), "{key}");
    }
}

#[test]
fn sprite_errors_are_rooted_at_the_sprite() {
    let mut v = load("examples/scenes/test/sprite-dsl.json");
    v["sprites"][0]["legend"]["g"] = json!("brass.1");
    v["sprites"][0]["anchors"]["head"] = json!([40, 0]);
    let errs = validate(&scene(&v)).unwrap_err();
    let at = |code: &str| {
        errs.iter()
            .find(|e| e.code == code)
            .map(|e| e.path.as_str())
    };
    assert_eq!(
        at("scene.sprite.unknown_material"),
        Some("/sprites/0/legend/g")
    );
    assert_eq!(
        at("scene.sprite.anchor_range"),
        Some("/sprites/0/anchors/head")
    );
}

#[test]
fn unknown_sprite_fields_are_still_rejected() {
    let mut v = load("examples/scenes/test/sprite-dsl.json");
    v["sprites"][0]["mirrors"] = json!("x");
    assert!(parse_str(&v.to_string()).is_err());
}

#[test]
fn schema_describes_the_dsl_fields() {
    let text = schema().to_string();
    for needle in [
        "materials",
        "anchors",
        "mirror",
        "outline",
        "x_centre",
        "ramp",
    ] {
        assert!(text.contains(needle), "schema lacks `{needle}`");
    }
}

#[test]
fn existing_scenes_expand_to_the_grid_their_legend_describes() {
    for rel in [
        "examples/scenes/m1-skeleton.json",
        "examples/scenes/north-star/campfire-knight.json",
        "examples/scenes/north-star/lake-drop.json",
        "examples/scenes/north-star/rain-window.json",
    ] {
        let s = scene(&load(rel));
        for sp in &s.sprites {
            let e = zf_sprite::expand(sp, &s.palette).unwrap_or_else(|i| panic!("{rel}: {i:?}"));
            let want: Vec<Option<u32>> = sp
                .grid
                .iter()
                .flat_map(|r| r.chars())
                .map(|ch| match sp.legend[&ch.to_string()].as_ref() {
                    None => None,
                    Some(zf_scene::ColorRef::Index(i)) => Some(*i),
                    Some(other) => panic!("{rel}: unexpected {other:?}"),
                })
                .collect();
            assert_eq!(e.cells, want, "{rel} / {}", sp.id);
            assert_eq!(
                (e.width, e.height, e.pad),
                (sp.grid[0].chars().count(), sp.grid.len(), 0)
            );
        }
    }
}

#[test]
fn parts_fixture_is_valid_reserializes_and_legacy_sprites_gain_no_new_fields() {
    let v = load("examples/scenes/test/sprite-parts.json");
    let s = scene(&v);
    validate(&s).expect("valid");
    let back = serde_json::to_value(&s).unwrap();
    for key in ["parts", "details", "anchors", "outline"] {
        assert_eq!(back["sprites"][0][key], v["sprites"][0][key], "{key}");
    }
    assert!(
        back["sprites"][0].get("grid").is_none(),
        "parts replace the grid"
    );

    let legacy = serde_json::to_value(scene(&load("examples/scenes/m1-skeleton.json"))).unwrap();
    let sprite = legacy["sprites"][0].as_object().unwrap();
    for key in ["parts", "details"] {
        assert!(!sprite.contains_key(key), "{key}");
    }
    assert!(sprite.contains_key("grid"));
}

#[test]
fn part_errors_are_rooted_at_the_part() {
    let mut v = load("examples/scenes/test/sprite-parts.json");
    v["sprites"][0]["parts"][2]["at"] = json!([-1, 13]);
    v["sprites"][0]["parts"][1]["id"] = json!("body");
    let errs = validate(&scene(&v)).unwrap_err();
    let path = |code: &str| {
        errs.iter()
            .find(|e| e.code == code)
            .map(|e| e.path.as_str())
    };
    assert_eq!(
        path("scene.sprite.part_bounds"),
        Some("/sprites/0/parts/2/at")
    );
    assert_eq!(
        path("scene.sprite.part_duplicate_id"),
        Some("/sprites/0/parts/1/id")
    );
}

#[test]
fn fill_errors_are_rooted_at_the_sprite_and_fills_are_in_the_schema() {
    let mut v = load("examples/scenes/test/sprite-dsl.json");
    v["sprites"][0]["fills"] = json!([
        {"type": "gradient", "material": "chrome", "from": [0, 0], "to": [0, 4]}
    ]);
    let errs = validate(&scene(&v)).unwrap_err();
    assert!(
        errs.iter()
            .any(|e| e.code == "scene.sprite.fill_material"
                && e.path == "/sprites/0/fills/0/material"),
        "{errs:?}"
    );
    let s = serde_json::to_string(&schema()).unwrap();
    for word in [
        "\"fills\"",
        "\"gradient\"",
        "\"ellipse\"",
        "\"polygon\"",
        "\"noise\"",
        "\"bayer8\"",
        "\"foliage\"",
    ] {
        assert!(s.contains(word), "{word} in the scene schema");
    }
}
