//! Public-interface tests of sprite validation, expansion and lint.

use serde_json::json;
use zf_sprite::{Sprite, check, expand, validate};

fn palette() -> Vec<String> {
    [
        "#000000", "#222222", "#555555", "#888888", "#bbbbbb", "#ff0000",
    ]
    .map(String::from)
    .to_vec()
}

fn sprite(v: serde_json::Value) -> Sprite {
    serde_json::from_value(v).expect("sprite parses")
}

fn codes(s: &Sprite) -> Vec<String> {
    validate(s, &palette())
        .into_iter()
        .map(|i| i.code)
        .collect()
}

fn rows(s: &Sprite) -> Vec<String> {
    let e = expand(s, &palette()).expect("expands");
    (0..e.height)
        .map(|y| {
            (0..e.width)
                .map(|x| e.at(x, y).map_or('.', |i| char::from(b'0' + i as u8)))
                .collect()
        })
        .collect()
}

#[test]
fn legacy_sprite_expands_to_its_legend_grid() {
    let s = sprite(json!({
        "id": "a", "legend": {".": null, "x": 3, "y": 5}, "grid": [".xy", "yx."]
    }));
    assert_eq!(rows(&s), [".35", "53."]);
    let e = expand(&s, &palette()).unwrap();
    assert_eq!((e.width, e.height, e.pad), (3, 2, 0));
}

#[test]
fn materials_hex_and_index_resolve_to_palette_indices() {
    let s = sprite(json!({
        "id": "a",
        "materials": {"skin": {"ramp": [1, "#888888", "#BBBBBB"]}},
        "legend": {".": null, "d": "skin.0", "m": "skin.1", "l": "skin.2", "r": "#ff0000", "i": 2},
        "grid": ["dmlri."]
    }));
    assert_eq!(rows(&s), ["13452."]);
}

#[test]
fn mirror_x_doubles_and_x_centre_keeps_one_axis_column() {
    let g =
        json!({"id": "a", "legend": {".": null, "a": 1, "b": 2, "c": 3}, "grid": ["abc", ".c."]});
    let mut x = g.clone();
    x["mirror"] = json!("x");
    assert_eq!(rows(&sprite(x)), ["123321", ".3..3."]);
    let mut c = g;
    c["mirror"] = json!("x_centre");
    assert_eq!(rows(&sprite(c)), ["12321", ".3.3."]);
}

#[test]
fn outline_grows_the_sprite_by_one_pixel_and_shifts_anchors() {
    let s = sprite(json!({
        "id": "a", "legend": {"x": 3}, "grid": ["x"],
        "outline": {"color": 1}, "anchors": {"c": [0, 0]}
    }));
    assert_eq!(rows(&s), [".1.", "131", ".1."]);
    let e = expand(&s, &palette()).unwrap();
    assert_eq!((e.width, e.height, e.pad), (3, 3, 1));
    assert_eq!(e.anchors["c"], [1, 1]);
}

#[test]
fn outline_can_use_a_material_shade() {
    let s = sprite(json!({
        "id": "a", "materials": {"m": {"ramp": [2, 3]}},
        "legend": {"x": "m.1"}, "grid": ["x"], "outline": {"color": "m.0"}
    }));
    assert_eq!(rows(&s), [".2.", "232", ".2."]);
}

#[test]
fn mirror_and_outline_compose_with_anchors_in_final_coordinates() {
    let s = sprite(json!({
        "id": "a", "legend": {"x": 3}, "grid": ["x"], "mirror": "x",
        "outline": {"color": 1}, "anchors": {"right": [1, 0]}
    }));
    let e = expand(&s, &palette()).unwrap();
    assert_eq!((e.width, e.height), (4, 3));
    assert_eq!(e.anchors["right"], [2, 1]);
}

#[test]
fn validation_reports_actionable_codes() {
    let base = |extra: serde_json::Value| {
        let mut v = json!({
            "id": "a", "materials": {"m": {"ramp": [1, 2]}},
            "legend": {"x": "m.0"}, "grid": ["xx", "xx"]
        });
        for (k, val) in extra.as_object().unwrap() {
            v[k] = val.clone();
        }
        sprite(v)
    };
    assert!(codes(&base(json!({}))).is_empty());
    let legend = |val: serde_json::Value| base(json!({"legend": {"x": val}}));
    assert_eq!(
        codes(&legend(json!("nope.0"))),
        ["scene.sprite.unknown_material"]
    );
    assert_eq!(codes(&legend(json!("m.2"))), ["scene.sprite.shade_range"]);
    assert_eq!(
        codes(&legend(json!("#123456"))),
        ["scene.sprite.hex_not_in_palette"]
    );
    assert_eq!(codes(&legend(json!(9))), ["scene.sprite.legend_index"]);
    assert_eq!(codes(&legend(json!("skin"))), ["scene.sprite.legend_value"]);
    assert_eq!(
        codes(&base(json!({"anchors": {"p": [2, 0]}}))),
        ["scene.sprite.anchor_range"]
    );
    assert_eq!(
        codes(&base(json!({"anchors": {"p": [3, 0]}, "mirror": "x"}))),
        Vec::<String>::new(),
        "mirror widens the valid anchor range"
    );
    assert_eq!(
        codes(&base(json!({"materials": {"m": {"ramp": []}}}))),
        ["scene.sprite.ramp_empty", "scene.sprite.shade_range"]
    );
    assert_eq!(
        codes(&base(json!({"outline": {"color": "m.5"}}))),
        ["scene.sprite.shade_range"]
    );
    let wide = "x".repeat(300);
    assert_eq!(
        codes(&base(
            json!({"legend": {"x": 1}, "grid": [wide], "mirror": "x"})
        )),
        ["scene.sprite.mirror_width"]
    );
}

#[test]
fn legacy_validation_codes_are_unchanged() {
    let s = sprite(json!({"id": "a", "legend": {"xy": 1, "z": 99}, "grid": ["a", "bb"]}));
    let c = codes(&s);
    for code in [
        "scene.sprite.legend_key",
        "scene.sprite.legend_index",
        "scene.sprite.row_width",
        "scene.sprite.unknown_char",
    ] {
        assert!(c.iter().any(|x| x == code), "missing {code} in {c:?}");
    }
}

#[test]
fn expand_refuses_invalid_sprites_with_the_validation_issues() {
    let s = sprite(json!({"id": "a", "legend": {"x": "m.0"}, "grid": ["x"]}));
    let issues = expand(&s, &palette()).unwrap_err();
    assert_eq!(issues[0].code, "scene.sprite.unknown_material");
    assert_eq!(issues[0].path, "/legend/x");
    assert!(!issues[0].hint.is_empty());
}

#[test]
fn check_finds_orphans_single_shade_unused_material_and_colour_count() {
    let s = sprite(json!({
        "id": "a",
        "materials": {
            "skin": {"ramp": [1, 2, 3]},
            "cloth": {"ramp": [4, 5]},
            "spare": {"ramp": [1, 2]}
        },
        "legend": {".": null, "s": "skin.1", "c": "cloth.0", "o": "#ff0000"},
        "grid": ["ss....", "ss..c.", "......", "o.....", "......"]
    }));
    let r = check(&s, &palette()).unwrap();
    assert_eq!(r.orphans, [[4, 1], [0, 3]]);
    let codes: Vec<&str> = r.warnings.iter().map(|w| w.code.as_str()).collect();
    assert!(codes.contains(&"sprite.check.orphan_pixels"));
    assert!(
        codes.contains(&"sprite.check.single_shade"),
        "skin uses only shade 1: {codes:?}"
    );
    assert!(
        codes.contains(&"sprite.check.unused_material"),
        "spare: {codes:?}"
    );
    assert_eq!(r.colors, [2, 4, 5]);
    assert_eq!(r.opaque_cells, 6);
}

#[test]
fn check_treats_shades_of_one_material_as_one_group_and_ignores_the_outline() {
    let s = sprite(json!({
        "id": "a", "materials": {"m": {"ramp": [1, 2, 3]}},
        "legend": {"a": "m.0", "b": "m.2"}, "grid": ["ab"], "outline": {"color": "m.0"}
    }));
    let r = check(&s, &palette()).unwrap();
    assert!(r.orphans.is_empty(), "{:?}", r.orphans);
    assert!(r.warnings.is_empty(), "{:?}", r.warnings);
}

#[test]
fn check_returns_errors_for_an_invalid_sprite() {
    let s = sprite(json!({"id": "a", "legend": {"x": 99}, "grid": ["x"]}));
    assert_eq!(
        check(&s, &palette()).unwrap_err()[0].code,
        "scene.sprite.legend_index"
    );
}
