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

// ---------------------------------------------------------------- DSL v1.1: parts and details

#[test]
fn parts_composite_by_z_with_ties_in_authored_order() {
    let legend = json!({".": null, "a": 1, "b": 2, "c": 3});
    // `top` is listed first but has the higher z, so it is drawn over `base`.
    let s = sprite(json!({
        "id": "p", "legend": legend,
        "parts": [
            {"id": "top", "at": [1, 0], "z": 1, "grid": ["bb", "bb"]},
            {"id": "base", "at": [0, 0], "grid": ["aaa", "aaa"]}
        ]
    }));
    assert_eq!(rows(&s), ["122", "122"]);
    // Equal z: the later part is on top.
    let s = sprite(json!({
        "id": "p", "legend": legend,
        "parts": [
            {"id": "one", "at": [0, 0], "grid": ["aaa"]},
            {"id": "two", "at": [1, 0], "grid": ["bb"]}
        ]
    }));
    assert_eq!(rows(&s), ["122"]);
}

#[test]
fn transparent_part_cells_do_not_overwrite_and_the_composite_is_the_bounding_box() {
    let s = sprite(json!({
        "id": "p", "legend": {".": null, "a": 1, "b": 2},
        "parts": [
            {"id": "base", "at": [0, 0], "grid": ["aaa"]},
            {"id": "over", "at": [1, 0], "z": 1, "grid": [".b", "b."]}
        ]
    }));
    // `over` is ".b" / "b." at x = 1..3: (1, 0) is transparent so `base` shows through.
    assert_eq!(rows(&s), ["112", ".2."]);
    let e = expand(&s, &palette()).unwrap();
    assert_eq!((e.width, e.height), (3, 2));
}

#[test]
fn a_part_can_mirror_itself_and_expansion_keeps_parts_by_name() {
    let s = sprite(json!({
        "id": "p", "legend": {".": null, "a": 1, "b": 2},
        "parts": [
            {"id": "body", "at": [0, 1], "grid": ["aaaa"]},
            {"id": "ears", "at": [0, 0], "z": 1, "grid": ["b."], "mirror": "x"}
        ],
        "anchors": {"top": [3, 0]}
    }));
    assert_eq!(rows(&s), ["2..2", "1111"]);
    let e = expand(&s, &palette()).unwrap();
    // Drawing order: bottom first.
    let ids: Vec<&str> = e.parts.iter().map(|p| p.id.as_str()).collect();
    assert_eq!(ids, ["body", "ears"]);
    let ears = &e.parts[1];
    assert_eq!(
        (ears.x, ears.y, ears.z, ears.width, ears.height),
        (0, 0, 1, 4, 1)
    );
    assert_eq!(ears.cells, [Some(2), None, None, Some(2)]);
    assert_eq!(e.anchors["top"], [3, 0]);
}

#[test]
fn outline_wraps_the_composite_silhouette_and_shifts_parts_and_anchors() {
    let s = sprite(json!({
        "id": "p", "legend": {".": null, "a": 3},
        "outline": {"color": 1}, "anchors": {"tip": [2, 0]},
        "parts": [
            {"id": "l", "at": [0, 0], "grid": ["a"]},
            {"id": "r", "at": [2, 0], "grid": ["a"]}
        ]
    }));
    // One cell gap between the parts: the outline fills it from both sides.
    assert_eq!(rows(&s), [".1.1.", "13131", ".1.1."]);
    let e = expand(&s, &palette()).unwrap();
    assert_eq!(e.pad, 1);
    assert_eq!((e.parts[0].x, e.parts[0].y), (1, 1));
    assert_eq!((e.parts[1].x, e.parts[1].y), (3, 1));
    assert_eq!(e.anchors["tip"], [3, 1]);
}

#[test]
fn details_are_exempt_from_the_orphan_lint_and_nothing_else_is() {
    let g = json!({
        "id": "d", "legend": {".": null, "s": 2, "p": 5, "x": 4},
        "grid": ["ss...", "ss.p.", ".....", "...x."]
    });
    let r = check(&sprite(g.clone()), &palette()).unwrap();
    assert_eq!(r.orphans, [[3, 1], [3, 3]]);
    let mut with = g;
    with["details"] = json!(["p"]);
    let r = check(&sprite(with), &palette()).unwrap();
    assert_eq!(r.orphans, [[3, 3]]);
}

#[test]
fn check_counts_parts_when_looking_for_material_use() {
    let s = sprite(json!({
        "id": "p", "materials": {"m": {"ramp": [1, 2]}},
        "legend": {"a": "m.0", "b": "m.1"},
        "parts": [{"id": "x", "at": [0, 0], "grid": ["ab"]}]
    }));
    let r = check(&s, &palette()).unwrap();
    assert_eq!(r.materials[0].shades_used, [0, 1]);
    assert!(r.warnings.is_empty(), "{:?}", r.warnings);
}

#[test]
fn parts_validation_codes() {
    let one = |v: serde_json::Value| {
        let mut s = json!({"id": "p", "legend": {".": null, "a": 1}});
        for (k, val) in v.as_object().unwrap() {
            s[k] = val.clone();
        }
        sprite(s)
    };
    let part = |id: &str, at: [i32; 2]| json!({"id": id, "at": at, "grid": ["a"]});
    assert!(
        codes(&one(
            json!({"parts": [part("a", [0, 0]), part("b", [3, 2])]})
        ))
        .is_empty()
    );
    assert_eq!(
        codes(&one(
            json!({"parts": [part("a", [0, 0]), part("a", [1, 0])]})
        )),
        ["scene.sprite.part_duplicate_id"]
    );
    assert_eq!(
        codes(&one(json!({"parts": [part("a", [-1, 0])]}))),
        ["scene.sprite.part_bounds"]
    );
    assert_eq!(
        codes(&one(json!({"parts": [part("a", [600, 0])]}))),
        ["scene.sprite.part_bounds"]
    );
    assert_eq!(
        codes(&one(json!({"grid": ["a"], "parts": [part("a", [0, 0])]}))),
        ["scene.sprite.grid_and_parts"]
    );
    assert_eq!(codes(&one(json!({}))), ["scene.sprite.empty"]);
    assert_eq!(
        codes(&one(json!({"mirror": "x", "parts": [part("a", [0, 0])]}))),
        ["scene.sprite.mirror_with_parts"]
    );
    assert_eq!(
        codes(&one(
            json!({"parts": [part("a", [0, 0])], "details": ["z"]})
        )),
        ["scene.sprite.detail_key"]
    );
    // Anchors are checked against the composite (bounding box of the parts).
    assert_eq!(
        codes(&one(
            json!({"parts": [part("a", [0, 0]), part("b", [3, 2])], "anchors": {"far": [3, 2]}})
        )),
        Vec::<String>::new()
    );
    assert_eq!(
        codes(&one(
            json!({"parts": [part("a", [0, 0])], "anchors": {"far": [3, 2]}})
        )),
        ["scene.sprite.anchor_range"]
    );
    // Rows and legend of a part are validated with the part's path.
    let bad = one(json!({"parts": [{"id": "a", "at": [0, 0], "grid": ["a", "aa", "q"]}]}));
    let issues = validate(&bad, &palette());
    let paths: Vec<(&str, &str)> = issues
        .iter()
        .map(|i| (i.code.as_str(), i.path.as_str()))
        .collect();
    assert!(
        paths.contains(&("scene.sprite.row_width", "/parts/0/grid/1")),
        "{paths:?}"
    );
    assert!(
        paths.contains(&("scene.sprite.unknown_char", "/parts/0/grid/2")),
        "{paths:?}"
    );
}
