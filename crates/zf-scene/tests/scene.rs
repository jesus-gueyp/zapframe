//! Public-interface tests: the fixture is valid and every validation rule reports its code and path.

use serde_json::{Value, json};
use std::path::PathBuf;
use zf_core::Issue;
use zf_scene::{SceneSummary, load_and_validate, parse_str, schema, validate};

fn fixture_path() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../examples/scenes/lake-drop.json")
}

fn fixture() -> Value {
    serde_json::from_str(&std::fs::read_to_string(fixture_path()).unwrap()).unwrap()
}

/// Parse then validate scene JSON, returning errors (parse stops early, validation collects all).
fn errors(v: &Value) -> Vec<Issue> {
    match parse_str(&v.to_string()).and_then(|r| validate(&r.data)) {
        Ok(_) => Vec::new(),
        Err(e) => e,
    }
}

fn warnings(v: &Value) -> Vec<Issue> {
    let scene = parse_str(&v.to_string()).expect("parses").data;
    validate(&scene).expect("valid").warnings
}

fn find<'a>(issues: &'a [Issue], code: &str, path: &str) -> &'a Issue {
    issues
        .iter()
        .find(|i| i.code == code && i.path == path)
        .unwrap_or_else(|| panic!("no {code} at {path} in {issues:#?}"))
}

fn mutated(pointer: &str, value: Value) -> Value {
    let mut v = fixture();
    *v.pointer_mut(pointer)
        .unwrap_or_else(|| panic!("no {pointer}")) = value;
    v
}

#[test]
fn fixture_validates_with_correct_summary() {
    let r = load_and_validate(&fixture_path()).expect("fixture is valid");
    assert!(r.warnings.is_empty(), "{:#?}", r.warnings);
    assert_eq!(
        r.data,
        SceneSummary {
            name: "lake-drop".into(),
            duration_s: 6.0,
            fps: 60,
            frames: 360,
            internal: [270, 480],
            scale: 4,
            palette_len: 32,
            layers: 12,
        }
    );
}

#[test]
fn missing_file_is_scene_io() {
    let e = load_and_validate(&PathBuf::from("/definitely/not/here.json")).unwrap_err();
    assert_eq!(e[0].code, "scene.io");
    assert_eq!(e[0].path, "/definitely/not/here.json");
}

#[test]
fn load_accepts_a_utf8_bom() {
    let dir = tempfile::tempdir().unwrap();
    let p = dir.path().join("bom.json");
    std::fs::write(&p, format!("\u{feff}{}", fixture())).unwrap();
    assert_eq!(load_and_validate(&p).unwrap().data.name, "lake-drop");
}

#[test]
fn load_reads_a_file_from_disk() {
    let dir = tempfile::tempdir().unwrap();
    let p = dir.path().join("s.json");
    std::fs::write(&p, fixture().to_string()).unwrap();
    assert_eq!(load_and_validate(&p).unwrap().data.name, "lake-drop");
}

#[test]
fn schema_is_an_object_naming_every_layer_and_light_type() {
    let s = schema();
    assert!(s.is_object());
    let text = s.to_string();
    for t in [
        "sky_gradient",
        "stars",
        "disc",
        "silhouette",
        "water",
        "rect",
        "sprite_instance",
        "particles",
        "fire",
        "cloth",
        "ambient",
        "directional",
        "point",
    ] {
        assert!(text.contains(&format!("\"{t}\"")), "schema lacks {t}");
    }
    assert!(
        text.contains("Scene format version"),
        "doc comments reach the schema"
    );
}

#[test]
fn syntax_error_is_scene_parse() {
    let e = parse_str("{ \"version\": ").unwrap_err();
    assert_eq!(e[0].code, "scene.parse");
    assert!(e[0].hint.contains("line"));
}

#[test]
fn trailing_garbage_is_scene_parse() {
    let e = parse_str(&format!("{} x", fixture())).unwrap_err();
    assert_eq!(e[0].code, "scene.parse");
}

#[test]
fn type_error_has_path() {
    let e = errors(&mutated("/canvas/fps", json!("fast")));
    find(&e, "scene.parse", "/canvas/fps");
}

#[test]
fn type_error_inside_a_layer_has_full_path() {
    let e = errors(&mutated("/layers/4/sim/grid_scale", json!("x")));
    find(&e, "scene.parse", "/layers/4/sim/grid_scale");
}

#[test]
fn bad_colour_type_explains_both_forms() {
    let e = errors(&mutated("/layers/1/color", json!(-1)));
    let i = find(&e, "scene.parse", "/layers/1/color");
    assert!(i.hint.contains("palette index") && i.hint.contains("#rrggbb"));
}

#[test]
fn missing_field() {
    let mut v = fixture();
    v.as_object_mut().unwrap().remove("seed");
    find(&errors(&v), "scene.missing_field", "/seed");
    let mut v = fixture();
    v["layers"][4]["sim"]
        .as_object_mut()
        .unwrap()
        .remove("damping_per_s");
    find(
        &errors(&v),
        "scene.missing_field",
        "/layers/4/sim/damping_per_s",
    );
}

#[test]
fn unknown_field_lists_allowed_fields() {
    let mut v = fixture();
    v["canvas"]["bogus"] = json!(1);
    let e = errors(&v);
    let i = find(&e, "scene.unknown_field", "/canvas/bogus");
    assert!(
        i.hint.contains("`internal_w`") && i.hint.contains("`duration_s`"),
        "{}",
        i.hint
    );
}

#[test]
fn unknown_field_deep_inside_a_layer_has_full_path() {
    let mut v = fixture();
    v["layers"][4]["sim"]["bogus"] = json!(1);
    let e = errors(&v);
    let i = find(&e, "scene.unknown_field", "/layers/4/sim/bogus");
    assert!(i.hint.contains("`grid_scale`"));
    let mut v = fixture();
    v["lights"][2]["flicker"][0]["bogus"] = json!(1);
    find(
        &errors(&v),
        "scene.unknown_field",
        "/lights/2/flicker/0/bogus",
    );
}

#[test]
fn unknown_layer_type_lists_types() {
    let e = errors(&mutated("/layers/1/type", json!("nope")));
    let i = find(&e, "scene.unknown_type", "/layers/1/type");
    assert!(i.hint.contains("`sky_gradient`") && i.hint.contains("`sprite_instance`"));
}

#[test]
fn version_must_be_zero() {
    find(
        &errors(&mutated("/version", json!(1))),
        "scene.version",
        "/version",
    );
}

#[test]
fn name_must_be_kebab_case() {
    for bad in ["Lake Drop", "", "-a", "a--b", &"a".repeat(65)] {
        find(
            &errors(&mutated("/name", json!(bad))),
            "scene.name.invalid",
            "/name",
        );
    }
    assert!(errors(&mutated("/name", json!("a-1"))).is_empty());
}

#[test]
fn output_size_must_be_1080x1920() {
    let mut v = fixture();
    v["canvas"]["scale"] = json!(3);
    let e = errors(&v);
    let i = find(&e, "scene.canvas.output_size", "/canvas");
    assert!(
        i.hint.contains("270x480x4")
            && i.hint.contains("360x640x3")
            && i.hint.contains("540x960x2")
    );
    let mut v = fixture();
    v["canvas"] =
        json!({"internal_w": 360, "internal_h": 640, "scale": 3, "fps": 30, "duration_s": 10});
    assert!(errors(&v).is_empty());
}

#[test]
fn fps_must_be_30_or_60() {
    let e = errors(&mutated("/canvas/fps", json!(24)));
    assert!(
        find(&e, "scene.canvas.fps", "/canvas/fps")
            .hint
            .contains("30 or 60")
    );
}

#[test]
fn duration_must_be_within_5_and_90() {
    for bad in [4.9, 90.1] {
        find(
            &errors(&mutated("/canvas/duration_s", json!(bad))),
            "scene.canvas.duration_s",
            "/canvas/duration_s",
        );
    }
    assert!(errors(&mutated("/canvas/duration_s", json!(90))).is_empty());
    assert!(errors(&mutated("/canvas/duration_s", json!(5))).is_empty());
}

#[test]
fn palette_needs_2_to_64_entries() {
    let e = errors(&mutated("/palette", json!(["#000000"])));
    find(&e, "scene.palette.size", "/palette");
    let many: Vec<String> = (0..65).map(|i| format!("#0000{i:02x}")).collect();
    find(
        &errors(&mutated("/palette", json!(many))),
        "scene.palette.size",
        "/palette",
    );
}

#[test]
fn palette_entries_must_be_hex() {
    let e = errors(&mutated("/palette/3", json!("blue")));
    find(&e, "scene.palette.invalid_hex", "/palette/3");
}

#[test]
fn duplicate_palette_entry_is_a_warning() {
    let w = warnings(&mutated("/palette/31", json!("#1A2347")));
    let i = find(&w, "scene.palette.duplicate", "/palette/31");
    assert!(i.hint.contains("/palette/31"));
}

#[test]
fn colour_not_in_palette_names_nearest_in_oklab() {
    let e = errors(&mutated("/layers/2/color", json!("#e8ecf6")));
    let i = find(&e, "scene.color.not_in_palette", "/layers/2/color");
    assert!(
        i.hint.contains("#e8ecf5") && i.hint.contains("index 9"),
        "{}",
        i.hint
    );
}

#[test]
fn colour_index_out_of_range() {
    let e = errors(&mutated("/lights/0/color", json!(32)));
    let i = find(&e, "scene.color.index_out_of_range", "/lights/0/color");
    assert!(i.hint.contains("0 to 31"));
}

#[test]
fn colour_hex_must_be_valid() {
    let e = errors(&mutated("/layers/3/color", json!("#12")));
    find(&e, "scene.color.invalid_hex", "/layers/3/color");
}

#[test]
fn colour_index_and_hex_forms_both_work() {
    let v = mutated("/layers/3/color", json!(11));
    assert!(errors(&v).is_empty());
    assert!(errors(&mutated("/layers/3/color", json!("#04080C"))).is_empty());
}

#[test]
fn duplicate_ids() {
    let e = errors(&mutated("/layers/1/id", json!("sky")));
    find(&e, "scene.layer.duplicate_id", "/layers/1/id");
    let e = errors(&mutated("/lights/1/id", json!("ambient")));
    find(&e, "scene.light.duplicate_id", "/lights/1/id");
    let mut v = fixture();
    let sprite = v["sprites"][0].clone();
    v["sprites"].as_array_mut().unwrap().push(sprite);
    find(&errors(&v), "scene.sprite.duplicate_id", "/sprites/1/id");
}

#[test]
fn sprite_instance_needs_a_known_sprite() {
    let e = errors(&mutated("/layers/11/sprite", json!("ghost")));
    let i = find(
        &e,
        "scene.sprite_instance.unknown_sprite",
        "/layers/11/sprite",
    );
    assert!(i.hint.contains("character"));
}

#[test]
fn water_reflection_source_must_exist() {
    let e = errors(&mutated(
        "/layers/4/reflection/columns/0/source",
        json!("sun"),
    ));
    let i = find(
        &e,
        "scene.water.unknown_source",
        "/layers/4/reflection/columns/0/source",
    );
    assert!(i.hint.contains("moon") && i.hint.contains("lantern-light"));
}

#[test]
fn sprite_rows_must_have_equal_width() {
    let e = errors(&mutated("/sprites/0/grid/4", json!("...hh")));
    let i = find(&e, "scene.sprite.row_width", "/sprites/0/grid/4");
    assert!(i.hint.contains("10"));
}

#[test]
fn sprite_chars_must_be_in_legend() {
    let e = errors(&mutated("/sprites/0/grid/0", json!("...hhz....")));
    let i = find(&e, "scene.sprite.unknown_char", "/sprites/0/grid/0");
    assert!(i.hint.contains("`z`"));
}

#[test]
fn sprite_legend_index_must_exist() {
    let e = errors(&mutated("/sprites/0/legend/h", json!(99)));
    find(&e, "scene.sprite.legend_index", "/sprites/0/legend/h");
}

#[test]
fn sprite_legend_keys_are_single_chars_and_grid_not_empty() {
    let mut v = fixture();
    v["sprites"][0]["legend"]["xy"] = json!(1);
    find(
        &errors(&v),
        "scene.sprite.legend_key",
        "/sprites/0/legend/xy",
    );
    let e = errors(&mutated("/sprites/0/grid", json!([])));
    find(&e, "scene.sprite.empty", "/sprites/0/grid");
}

#[test]
fn geometry_outside_canvas_is_a_warning() {
    let w = warnings(&mutated("/layers/2/x", json!(300)));
    find(&w, "scene.geometry.out_of_bounds", "/layers/2");
    let w = warnings(&mutated("/lights/2/y", json!(-5)));
    find(&w, "scene.geometry.out_of_bounds", "/lights/2");
}

#[test]
fn all_validation_errors_are_collected() {
    let mut v = fixture();
    v["version"] = json!(3);
    v["canvas"]["fps"] = json!(24);
    v["layers"][2]["color"] = json!("#ff0000");
    v["layers"][11]["sprite"] = json!("ghost");
    let e = errors(&v);
    find(&e, "scene.version", "/version");
    find(&e, "scene.canvas.fps", "/canvas/fps");
    find(&e, "scene.color.not_in_palette", "/layers/2/color");
    find(
        &e,
        "scene.sprite_instance.unknown_sprite",
        "/layers/11/sprite",
    );
    assert!(
        e.iter()
            .all(|i| i.code.starts_with("scene.") && !i.hint.is_empty())
    );
}

fn with_overlay(patch: Value) -> Value {
    let mut v = fixture();
    let mut o = json!({
        "type": "text", "id": "caption", "text": "Hola", "y_px": 1450, "size_px": 48,
        "color": "#fff1dc", "start_s": 1.0, "end_s": 5.0
    });
    for (k, val) in patch.as_object().unwrap() {
        o[k] = val.clone();
    }
    v["overlays"] = json!([o]);
    v
}

#[test]
fn overlay_parses_with_defaults_and_validates() {
    let v = with_overlay(json!({}));
    let scene = parse_str(&v.to_string()).expect("parses").data;
    let zf_scene::Overlay::Text(t) = &scene.overlays[0] else {
        panic!("a text overlay");
    };
    assert_eq!((t.opacity, t.shadow), (1.0, true));
    validate(&scene).expect("valid");
    assert!(
        parse_str(&fixture().to_string())
            .unwrap()
            .data
            .overlays
            .is_empty()
    );
}

#[test]
fn overlay_colour_need_not_be_in_the_palette() {
    let v = with_overlay(json!({"color": "#123456"}));
    assert!(errors(&v).is_empty());
}

#[test]
fn overlay_type_error_has_full_path() {
    let e = errors(&with_overlay(json!({"size_px": "big"})));
    find(&e, "scene.parse", "/overlays/0/size_px");
    let e = errors(&with_overlay(json!({"bogus": 1})));
    find(&e, "scene.unknown_field", "/overlays/0/bogus");
}

#[test]
fn overlay_empty_text() {
    let e = errors(&with_overlay(json!({"text": "  "})));
    let i = find(&e, "scene.overlay.text_empty", "/overlays/0/text");
    assert!(!i.hint.is_empty());
}

#[test]
fn overlay_size_range() {
    for s in [23, 121] {
        find(
            &errors(&with_overlay(json!({"size_px": s}))),
            "scene.overlay.size_px",
            "/overlays/0/size_px",
        );
    }
    assert!(errors(&with_overlay(json!({"size_px": 24}))).is_empty());
    assert!(errors(&with_overlay(json!({"size_px": 120}))).is_empty());
}

#[test]
fn overlay_y_range() {
    for y in [-1.0, 1920.5] {
        find(
            &errors(&with_overlay(json!({"y_px": y}))),
            "scene.overlay.y_px",
            "/overlays/0/y_px",
        );
    }
    assert!(errors(&with_overlay(json!({"y_px": 0}))).is_empty());
    assert!(errors(&with_overlay(json!({"y_px": 1920}))).is_empty());
}

#[test]
fn overlay_time_order_and_duration() {
    for (a, b) in [(-0.5, 2.0), (3.0, 3.0), (4.0, 2.0), (1.0, 6.5)] {
        let e = errors(&with_overlay(json!({"start_s": a, "end_s": b})));
        let i = find(&e, "scene.overlay.time", "/overlays/0/end_s");
        assert!(i.hint.contains("duration"), "{}", i.hint);
    }
    assert!(errors(&with_overlay(json!({"start_s": 0, "end_s": 6}))).is_empty());
}

#[test]
fn overlay_opacity_range() {
    for o in [-0.1, 1.1] {
        find(
            &errors(&with_overlay(json!({"opacity": o}))),
            "scene.overlay.opacity",
            "/overlays/0/opacity",
        );
    }
}

#[test]
fn overlay_colour_must_be_hex() {
    for c in ["red", "#fff", "#gggggg"] {
        find(
            &errors(&with_overlay(json!({"color": c}))),
            "scene.overlay.color",
            "/overlays/0/color",
        );
    }
}

#[test]
fn overlay_id_unique_across_layers_and_overlays() {
    let layer_id = fixture()["layers"][0]["id"].as_str().unwrap().to_string();
    let e = errors(&with_overlay(json!({"id": layer_id})));
    find(&e, "scene.overlay.duplicate_id", "/overlays/0/id");
    let mut v = with_overlay(json!({}));
    let first = v["overlays"][0].clone();
    v["overlays"].as_array_mut().unwrap().push(first);
    find(&errors(&v), "scene.overlay.duplicate_id", "/overlays/1/id");
}

#[test]
fn overlay_in_an_app_ui_zone_warns_and_stays_valid() {
    let scene = parse_str(&with_overlay(json!({})).to_string())
        .unwrap()
        .data;
    let w = validate(&scene).expect("still valid").warnings;
    let i = w
        .iter()
        .find(|i| i.code == "scene.overlay.safe_zone")
        .expect("a safe-zone warning");
    assert_eq!(i.path, "/overlays/0/y_px");
    for n in [
        "TikTok",
        "Instagram Reels",
        "YouTube Shorts",
        "Facebook Reels",
    ] {
        assert!(i.message.contains(n), "{}", i.message);
    }
    assert!(i.hint.contains("x 120-780, y 288-1248"));
    let clear = parse_str(&with_overlay(json!({"y_px": 700})).to_string())
        .unwrap()
        .data;
    assert!(
        validate(&clear)
            .unwrap()
            .warnings
            .iter()
            .all(|i| i.code != "scene.overlay.safe_zone")
    );
}

fn with_hook(patch: Value) -> Value {
    let mut v = fixture();
    let mut o = json!({
        "type": "hook", "id": "hook", "text": "¿Sabías esto?", "y_px": 520, "size_px": 96,
        "color": "#fff1dc", "start_s": 0.0, "end_s": 3.0
    });
    for (k, val) in patch.as_object().unwrap() {
        o[k] = val.clone();
    }
    v["overlays"] = json!([o]);
    v
}

#[test]
fn hook_parses_with_defaults_and_validates() {
    let scene = parse_str(&with_hook(json!({})).to_string())
        .expect("parses")
        .data;
    let zf_scene::Overlay::Hook(h) = &scene.overlays[0] else {
        panic!("a hook overlay");
    };
    assert_eq!(h.entrance, zf_scene::Entrance::Pop);
    assert_eq!(h.outline, "#000000");
    assert_eq!(h.backing.as_deref(), Some("#000000"));
    assert_eq!(h.backing_opacity, 0.6);
    validate(&scene).expect("valid");
    for e in ["pop", "slam", "typewriter", "slide"] {
        assert!(errors(&with_hook(json!({"entrance": e}))).is_empty(), "{e}");
    }
    assert!(errors(&with_hook(json!({"backing": null}))).is_empty());
}

#[test]
fn hook_rejects_bad_fields_with_their_paths() {
    find(
        &errors(&with_hook(json!({"entrance": "spin"}))),
        "scene.unknown_value",
        "/overlays/0/entrance",
    );
    for s in [47, 161] {
        find(
            &errors(&with_hook(json!({"size_px": s}))),
            "scene.overlay.size_px",
            "/overlays/0/size_px",
        );
    }
    assert!(errors(&with_hook(json!({"size_px": 160}))).is_empty());
    for f in ["outline", "backing", "color"] {
        find(
            &errors(&with_hook(json!({f: "#fff"}))),
            "scene.overlay.color",
            &format!("/overlays/0/{f}"),
        );
    }
    find(
        &errors(&with_hook(json!({"backing_opacity": 1.5}))),
        "scene.overlay.opacity",
        "/overlays/0/backing_opacity",
    );
    find(
        &errors(&with_hook(json!({"text": " "}))),
        "scene.overlay.text_empty",
        "/overlays/0/text",
    );
    find(
        &errors(&with_hook(json!({"end_s": 9.0}))),
        "scene.overlay.time",
        "/overlays/0/end_s",
    );
}

/// Like `mutated`, but also creates the key when it is absent (for new optional fields).
fn with(pointer: &str, value: Value) -> Value {
    let mut v = fixture();
    let (parent, key) = pointer.rsplit_once('/').unwrap();
    let target = v
        .pointer_mut(parent)
        .unwrap_or_else(|| panic!("no {parent}"));
    match target {
        Value::Array(a) => a[key.parse::<usize>().unwrap()] = value,
        Value::Object(o) => {
            o.insert(key.to_string(), value);
        }
        _ => panic!("{parent} is not a container"),
    }
    v
}

#[test]
fn schema_names_the_lighting_fields() {
    let text = schema().to_string();
    for field in [
        "atmosphere",
        "depth",
        "shadow_strength",
        "normals",
        "bevel",
        "dome",
        "lit_dither",
        "reflect_base_y",
        "rim",
    ] {
        assert!(
            text.contains(&format!("\"{field}\"")),
            "schema lacks {field}"
        );
    }
}

#[test]
fn lighting_fields_are_accepted_when_valid() {
    let mut v = fixture();
    v["atmosphere"] = json!({ "color": "#6a7fb5", "strength": 0.6 });
    v["layers"][3]["depth"] = json!(0.8);
    v["layers"][11]["normals"] = json!("dome");
    v["layers"][11]["lit"] = json!(true);
    v["layers"][11]["lit_dither"] = json!(true);
    v["layers"][11]["reflect_base_y"] = json!(336.0);
    v["layers"][4]["lit_dither"] = json!(true);
    v["layers"][11]["rim"] = json!({ "color": "#ffd27a", "strength": 0.7 });
    v["lights"][2]["shadow_strength"] = json!(0.3);
    assert!(errors(&v).is_empty(), "{:#?}", errors(&v));
}

#[test]
fn point_light_radius_must_be_positive() {
    let e = errors(&mutated("/lights/2/radius", json!(0)));
    let i = find(&e, "scene.light.radius", "/lights/2/radius");
    assert!(i.hint.contains("radius"));
}

#[test]
fn point_light_intensity_must_not_be_negative() {
    let e = errors(&mutated("/lights/2/intensity", json!(-0.5)));
    find(&e, "scene.light.intensity", "/lights/2/intensity");
}

#[test]
fn ambient_and_directional_strength_are_in_0_to_1() {
    let e = errors(&mutated("/lights/0/strength", json!(1.5)));
    find(&e, "scene.light.strength", "/lights/0/strength");
    let e = errors(&mutated("/lights/1/strength", json!(-0.1)));
    find(&e, "scene.light.strength", "/lights/1/strength");
}

#[test]
fn directional_light_needs_a_direction() {
    let e = errors(&mutated("/lights/1/dir", json!([0, 0, 0])));
    find(&e, "scene.light.dir", "/lights/1/dir");
}

#[test]
fn flicker_frequency_must_not_be_negative() {
    let e = errors(&mutated("/lights/2/flicker/1/hz", json!(-1)));
    find(&e, "scene.light.flicker_hz", "/lights/2/flicker/1/hz");
}

#[test]
fn shadow_strength_is_in_0_to_1() {
    for bad in [json!(1.2), json!(-0.2)] {
        let e = errors(&with("/lights/2/shadow_strength", bad));
        find(
            &e,
            "scene.light.shadow_strength",
            "/lights/2/shadow_strength",
        );
    }
}

#[test]
fn layer_depth_is_in_0_to_1() {
    for (i, bad) in [(3, json!(1.5)), (6, json!(-1)), (11, json!(2))] {
        let e = errors(&with(&format!("/layers/{i}/depth"), bad));
        find(&e, "scene.layer.depth", &format!("/layers/{i}/depth"));
    }
}

#[test]
fn atmosphere_strength_is_in_0_to_1() {
    let e = errors(&with(
        "/atmosphere",
        json!({ "color": "#6a7fb5", "strength": 1.1 }),
    ));
    find(&e, "scene.atmosphere.strength", "/atmosphere/strength");
}

#[test]
fn atmosphere_and_rim_colours_follow_the_palette_rule() {
    let e = errors(&with(
        "/atmosphere",
        json!({ "color": "#123456", "strength": 0.5 }),
    ));
    find(&e, "scene.color.not_in_palette", "/atmosphere/color");
    let e = errors(&with(
        "/layers/11/rim",
        json!({ "color": 99, "strength": 0.5 }),
    ));
    find(&e, "scene.color.index_out_of_range", "/layers/11/rim/color");
}

#[test]
fn rim_strength_is_in_0_to_1() {
    let e = errors(&with(
        "/layers/11/rim",
        json!({ "color": "#ffd27a", "strength": 3 }),
    ));
    find(&e, "scene.rim.strength", "/layers/11/rim/strength");
}

// ---------------------------------------------------------------- loop and water simulation

/// The fixture with `canvas.loop` on.
fn looped() -> Value {
    let mut v = fixture();
    v["canvas"]["loop"] = json!(true);
    v
}

#[test]
fn loop_defaults_to_off_and_adds_no_warnings() {
    let scene = parse_str(&fixture().to_string()).unwrap().data;
    assert!(!scene.canvas.looped);
    assert_eq!(scene.canvas.loop_crossfade_s, 0.5);
    assert!(warnings(&fixture()).is_empty());
}

#[test]
fn loop_crossfade_must_be_above_zero_and_at_most_half_the_duration() {
    for bad in [0.0, -1.0, 3.1] {
        let mut v = looped();
        v["canvas"]["loop_crossfade_s"] = json!(bad);
        let e = errors(&v);
        let i = find(
            &e,
            "scene.canvas.loop_crossfade",
            "/canvas/loop_crossfade_s",
        );
        assert!(i.hint.contains("3"), "{}", i.hint);
    }
    for good in [0.5, 3.0] {
        let mut v = looped();
        v["canvas"]["loop_crossfade_s"] = json!(good);
        assert!(errors(&v).is_empty());
    }
}

#[test]
fn loop_needs_a_whole_number_of_frames() {
    let mut v = looped();
    v["canvas"]["duration_s"] = json!(5.01);
    let e = errors(&v);
    find(&e, "scene.canvas.loop_frames", "/canvas/duration_s");
    // Not looping, the same duration is fine.
    let mut v = fixture();
    v["canvas"]["duration_s"] = json!(5.01);
    assert!(errors(&v).is_empty());
}

#[test]
fn loop_snaps_flicker_twinkle_and_breath_with_warnings() {
    let w = warnings(&looped());
    let snapped: Vec<&Issue> = w
        .iter()
        .filter(|i| i.code == "scene.loop.snapped")
        .collect();
    // 7.3 Hz -> 44/6 Hz, 11.1 Hz -> 67/6 Hz; both twinkle range ends; breath 3.0 s is 2/6 already.
    let flicker = find(&w, "scene.loop.snapped", "/lights/2/flicker/0/hz");
    assert!(
        flicker.message.contains("7.3") && flicker.message.contains("7.3333"),
        "{}",
        flicker.message
    );
    find(&w, "scene.loop.snapped", "/lights/2/flicker/1/hz");
    find(&w, "scene.loop.snapped", "/layers/1/twinkle_hz_range/0");
    find(&w, "scene.loop.snapped", "/layers/1/twinkle_hz_range/1");
    assert!(
        !snapped.iter().any(|i| i.path.contains("breath")),
        "3.0 s already divides 6 s: {snapped:#?}"
    );
    assert!(snapped.iter().all(|i| !i.hint.is_empty()));

    let mut v = looped();
    v["layers"][11]["breath"]["period_s"] = json!(2.9);
    let w = warnings(&v);
    let b = find(&w, "scene.loop.snapped", "/layers/11/breath/period_s");
    assert!(
        b.message.contains("2.9") && b.message.contains("3"),
        "{}",
        b.message
    );
}

#[test]
fn loop_off_snaps_nothing() {
    let mut v = fixture();
    v["canvas"]["loop"] = json!(false);
    assert!(warnings(&v).is_empty());
}

#[test]
fn water_sim_fields_are_range_checked() {
    let cases: [(&str, Value, &str); 8] = [
        (
            "/layers/4/sim/grid_scale",
            json!(0),
            "scene.water.grid_scale",
        ),
        (
            "/layers/4/sim/grid_scale",
            json!(5),
            "scene.water.grid_scale",
        ),
        (
            "/layers/4/sim/wave_speed_px_s",
            json!(0.0),
            "scene.water.wave_speed",
        ),
        (
            "/layers/4/sim/damping_per_s",
            json!(-0.1),
            "scene.water.damping",
        ),
        ("/layers/4/sim/squash_far", json!(0.0), "scene.water.squash"),
        (
            "/layers/4/sim/squash_near",
            json!(-1.0),
            "scene.water.squash",
        ),
        (
            "/layers/4/sim/normal_strength",
            json!(-1.0),
            "scene.water.normal_strength",
        ),
        ("/layers/4/y1", json!(262.0), "scene.water.extent"),
    ];
    for (path, bad, code) in cases {
        let e = errors(&mutated(path, bad));
        let i = e
            .iter()
            .find(|i| i.code == code)
            .unwrap_or_else(|| panic!("no {code} for {path}: {e:#?}"));
        assert!(i.path.starts_with("/layers/4"), "{}", i.path);
        assert!(!i.hint.is_empty());
    }
    find(
        &errors(&mutated("/layers/4/sim/grid_scale", json!(5))),
        "scene.water.grid_scale",
        "/layers/4/sim/grid_scale",
    );
    for ok in [1, 4] {
        assert!(errors(&mutated("/layers/4/sim/grid_scale", json!(ok))).is_empty());
    }
}

#[test]
fn water_sim_that_would_blow_up_is_rejected() {
    // c * dt * grid_scale * sqrt(1 + squash^2) must stay below 1 for the explicit scheme.
    let e = errors(&mutated("/layers/4/sim/wave_speed_px_s", json!(200.0)));
    let i = find(&e, "scene.water.unstable", "/layers/4/sim/wave_speed_px_s");
    assert!(i.hint.contains("grid_scale"), "{}", i.hint);
    assert!(errors(&mutated("/layers/4/sim/wave_speed_px_s", json!(60.0))).is_empty());
}

#[test]
fn water_drops_are_range_checked() {
    for bad in [-0.1, 6.0, 7.5] {
        let e = errors(&mutated("/layers/4/drops/0/t_impact", json!(bad)));
        let i = find(&e, "scene.water.drop_time", "/layers/4/drops/0/t_impact");
        assert!(i.hint.contains('6'), "{}", i.hint);
    }
    assert!(errors(&mutated("/layers/4/drops/0/t_impact", json!(5.99))).is_empty());
    find(
        &errors(&mutated("/layers/4/drops/1/radius_px", json!(0.0))),
        "scene.water.drop_radius",
        "/layers/4/drops/1/radius_px",
    );
    find(
        &errors(&mutated("/layers/4/drops/2/fall_time_s", json!(0.0))),
        "scene.water.drop_fall",
        "/layers/4/drops/2/fall_time_s",
    );
}

#[test]
fn only_the_first_water_layer_is_simulated() {
    let mut v = fixture();
    let mut second = v["layers"][4].clone();
    second["id"] = json!("pond");
    second["reflection"]["columns"] = json!([]);
    v["layers"].as_array_mut().unwrap().insert(5, second);
    let w = warnings(&v);
    find(&w, "scene.water.extra_layer", "/layers/5");
}

fn with_audio(audio: Value) -> Value {
    let mut v = fixture();
    v["audio"] = audio;
    v
}

#[test]
fn audio_block_parses_with_defaults_and_validates() {
    let v = with_audio(json!({
        "music": { "style": "chiptune", "root": "F#", "mode": "dorian" },
        "ambience": [{ "id": "night", "want": "night forest with crickets" }],
        "cues": [{ "id": "thud", "want": "a wooden thud", "at_s": 2 }],
        "voice": [{ "id": "line", "file": "voice/line.wav", "at_s": 0.5, "preset": "monster" }]
    }));
    assert!(errors(&v).is_empty(), "{:#?}", errors(&v));
    let a = parse_str(&v.to_string()).unwrap().data.audio.unwrap();
    let m = a.music.unwrap();
    assert_eq!(m.style, zf_scene::MusicStyle::Chiptune);
    assert_eq!((m.tempo_bpm, m.gain_db), (None, -10.0));
    assert_eq!(a.ambience[0].gain_db, -14.0);
    assert_eq!((a.cues[0].dur_s, a.cues[0].gain_db), (1.0, -6.0));
    assert!(a.auto.enabled);
    assert_eq!(a.voice[0].preset, zf_scene::VoicePreset::Monster);
    // Without an audio block the scene has no soundtrack.
    assert!(
        parse_str(&fixture().to_string())
            .unwrap()
            .data
            .audio
            .is_none()
    );
}

#[test]
fn audio_rules_report_code_and_path() {
    let v = with_audio(json!({
        "music": { "root": "H", "tempo_bpm": 300, "gain_db": 3 },
        "ambience": [{ "id": "a", "want": " ", "start_s": 5, "end_s": 4 }],
        "cues": [
            { "id": "a", "want": "pop", "at_s": 9, "dur_s": 20 }
        ],
        "auto": { "gain_db": -50 },
        "voice": [{ "id": "v", "file": "", "at_s": -1, "gain_db": 13 }]
    }));
    let e = errors(&v);
    find(&e, "scene.audio.music.root", "/audio/music/root");
    find(&e, "scene.audio.music.tempo", "/audio/music/tempo_bpm");
    find(&e, "scene.audio.gain", "/audio/music/gain_db");
    find(&e, "scene.audio.want_empty", "/audio/ambience/0/want");
    find(&e, "scene.audio.time", "/audio/ambience/0/end_s");
    find(&e, "scene.audio.duplicate_id", "/audio/cues/0/id");
    find(&e, "scene.audio.time", "/audio/cues/0/at_s");
    find(&e, "scene.audio.cue.dur", "/audio/cues/0/dur_s");
    find(&e, "scene.audio.gain", "/audio/auto/gain_db");
    find(&e, "scene.audio.voice.file", "/audio/voice/0/file");
    find(&e, "scene.audio.time", "/audio/voice/0/at_s");
    find(&e, "scene.audio.gain", "/audio/voice/0/gain_db");
}

#[test]
fn music_sections_parse_and_inherit_unset_fields() {
    let v = with_audio(json!({
        "music": {
            "style": "ambient", "root": "C", "mode": "major", "crossfade_s": 0.5,
            "sections": [{ "start_s": 2, "style": "chiptune", "mode": "minor", "gain_db": -12 }]
        }
    }));
    assert!(errors(&v).is_empty(), "{:#?}", errors(&v));
    let m = parse_str(&v.to_string())
        .unwrap()
        .data
        .audio
        .unwrap()
        .music
        .unwrap();
    assert_eq!(m.crossfade_s, Some(0.5));
    let s = &m.sections[0];
    assert_eq!(s.start_s, 2.0);
    assert_eq!(s.style, Some(zf_scene::MusicStyle::Chiptune));
    assert_eq!((s.root.as_deref(), s.tempo_bpm), (None, None));
    let e = m.section_music(0);
    assert_eq!(e.style, zf_scene::MusicStyle::Chiptune);
    assert_eq!(
        (e.root.as_str(), e.mode, e.gain_db),
        ("C", zf_scene::Mode::Minor, -12.0)
    );
    assert!(e.sections.is_empty());
    // Music without sections serializes as before: no `sections` or `crossfade_s` keys.
    let plain = with_audio(json!({ "music": { "style": "ambient" } }));
    let m = parse_str(&plain.to_string())
        .unwrap()
        .data
        .audio
        .unwrap()
        .music
        .unwrap();
    let out = serde_json::to_value(&m).unwrap();
    assert!(
        out.get("sections").is_none() && out.get("crossfade_s").is_none(),
        "{out}"
    );
}

#[test]
fn music_section_rules_report_code_and_path() {
    let v = with_audio(json!({
        "music": {
            "crossfade_s": 9,
            "sections": [
                { "start_s": 0 },
                { "start_s": 3, "root": "H", "tempo_bpm": 10, "gain_db": 5 },
                { "start_s": 2 },
                { "start_s": 99 }
            ]
        }
    }));
    let e = errors(&v);
    find(
        &e,
        "scene.audio.music.crossfade",
        "/audio/music/crossfade_s",
    );
    find(
        &e,
        "scene.audio.music.section.start",
        "/audio/music/sections/0/start_s",
    );
    find(&e, "scene.audio.music.root", "/audio/music/sections/1/root");
    find(
        &e,
        "scene.audio.music.tempo",
        "/audio/music/sections/1/tempo_bpm",
    );
    find(&e, "scene.audio.gain", "/audio/music/sections/1/gain_db");
    find(
        &e,
        "scene.audio.music.section.start",
        "/audio/music/sections/2/start_s",
    );
    find(
        &e,
        "scene.audio.music.section.start",
        "/audio/music/sections/3/start_s",
    );
    let hint = &e
        .iter()
        .find(|i| i.path == "/audio/music/sections/2/start_s")
        .unwrap()
        .hint;
    assert!(hint.contains("increasing"), "{hint}");
}

#[test]
fn audio_unknown_preset_is_an_unknown_value() {
    let v = with_audio(json!({
        "voice": [{ "id": "v", "file": "a.wav", "at_s": 0, "preset": "chipmunk" }]
    }));
    find(&errors(&v), "scene.unknown_value", "/audio/voice/0/preset");
}
