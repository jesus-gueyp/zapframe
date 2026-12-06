//! Particles, fire and cloth: parsing, every validation rule with its code, path and hint, the
//! wind snapping of a loop and the driven-light reference.

use serde_json::{Value, json};
use zf_core::Issue;
use zf_scene::{Layer, ParticleKind, parse_str, schema, validate};

/// A valid scene with one particle layer (0), one fire (1), one cloth (2) and a driven light.
fn base() -> Value {
    json!({
        "version": 0, "name": "fx", "seed": 1,
        "canvas": { "internal_w": 270, "internal_h": 480, "scale": 4, "fps": 60, "duration_s": 6.0 },
        "palette": ["#000000", "#222222", "#444444", "#666666", "#888888", "#aaaaaa", "#cccccc", "#ffffff"],
        "layers": [
            { "type": "particles", "id": "embers", "kind": "embers", "ramp": [7, 6, 5],
              "emitter": { "shape": "rect", "x0": 100, "y0": 300, "x1": 170, "y1": 310 } },
            { "type": "fire", "id": "fire", "x0": 90, "y0": 200, "x1": 180, "y1": 320,
              "source": { "x": 135, "half_width_px": 8, "strength": 1.0 },
              "ramp": [2, 3, 4, 5], "smoke": { "colors": [3, 4] } },
            { "type": "cloth", "id": "flag", "x": 200, "y": 150, "cols": 12, "rows": 12, "spacing_px": 3.5,
              "pin": "left_column", "colors": [6, 7] }
        ],
        "lights": [
            { "type": "point", "id": "glow", "x": 135, "y": 300, "color": 5, "radius": 100,
              "intensity": 1.0, "driven_by": "fire" }
        ]
    })
}

fn at(pointer: &str, value: Value) -> Value {
    let mut v = base();
    let (parent, key) = pointer.rsplit_once('/').unwrap();
    match v
        .pointer_mut(parent)
        .unwrap_or_else(|| panic!("no {parent}"))
    {
        Value::Array(a) => a[key.parse::<usize>().unwrap()] = value,
        Value::Object(o) => {
            o.insert(key.to_string(), value);
        }
        _ => panic!("{parent} is not a container"),
    }
    v
}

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

/// The issue with `code` at `path`, which must carry a hint.
fn expect(v: &Value, code: &str, path: &str) -> Issue {
    let e = errors(v);
    let i = e
        .iter()
        .find(|i| i.code == code && i.path == path)
        .unwrap_or_else(|| panic!("no {code} at {path} in {e:#?}"));
    assert!(!i.hint.is_empty(), "{code} has a hint");
    i.clone()
}

#[test]
fn the_base_scene_is_valid_and_parses_to_the_new_layers() {
    assert!(errors(&base()).is_empty(), "{:#?}", errors(&base()));
    assert!(warnings(&base()).is_empty());
    let scene = parse_str(&base().to_string()).unwrap().data;
    assert!(matches!(&scene.layers[0], Layer::Particles(p) if p.kind == ParticleKind::Embers));
    assert!(matches!(&scene.layers[1], Layer::Fire(f) if f.grid == [64, 96]));
    assert!(matches!(&scene.layers[2], Layer::Cloth(c) if c.cols == 12));
}

#[test]
fn particle_presets_fill_what_the_layer_leaves_out() {
    let scene = parse_str(&base().to_string()).unwrap().data;
    let Layer::Particles(p) = &scene.layers[0] else {
        panic!()
    };
    let prm = p.params();
    assert_eq!(
        (prm.rate, prm.life, prm.size, prm.emissive),
        (40.0, [1.5, 3.0], 1, true)
    );
    assert_eq!(prm.slots(), 120);
    let v = at("/layers/0/rate_per_s", json!(100));
    let scene = parse_str(&v.to_string()).unwrap().data;
    let Layer::Particles(p) = &scene.layers[0] else {
        panic!()
    };
    assert_eq!(
        p.params().slots(),
        300,
        "explicit fields override the preset"
    );
    for (kind, trail, emissive) in [("rain", 5, false), ("snow", 0, false), ("sparks", 0, true)] {
        let v = at("/layers/0/kind", json!(kind));
        let scene = parse_str(&v.to_string()).unwrap().data;
        let Layer::Particles(p) = &scene.layers[0] else {
            panic!()
        };
        assert_eq!(
            (p.params().trail, p.params().emissive),
            (trail, emissive),
            "{kind}"
        );
    }
}

#[test]
fn particle_fields_are_checked() {
    expect(
        &at("/layers/0/ramp", json!([])),
        "scene.particles.ramp",
        "/layers/0/ramp",
    );
    expect(
        &at("/layers/0/ramp", json!([1, 2, 3, 4, 5, 6, 7, 1, 2])),
        "scene.particles.ramp",
        "/layers/0/ramp",
    );
    expect(
        &at(
            "/layers/0/emitter",
            json!({ "shape": "rect", "x0": 5, "y0": 0, "x1": 5, "y1": 4 }),
        ),
        "scene.particles.emitter",
        "/layers/0/emitter",
    );
    expect(
        &at("/layers/0/rate_per_s", json!(0)),
        "scene.particles.rate",
        "/layers/0/rate_per_s",
    );
    expect(
        &at("/layers/0/life_s", json!([2, 1])),
        "scene.particles.life",
        "/layers/0/life_s",
    );
    expect(
        &at("/layers/0/life_s", json!([0, 1])),
        "scene.particles.life",
        "/layers/0/life_s",
    );
    expect(
        &at("/layers/0/vx_px_s", json!([3, -3])),
        "scene.particles.velocity",
        "/layers/0/vx_px_s",
    );
    expect(
        &at("/layers/0/vy_px_s", json!([1, 0])),
        "scene.particles.velocity",
        "/layers/0/vy_px_s",
    );
    expect(
        &at("/layers/0/drag_per_s", json!(-1)),
        "scene.particles.physics",
        "/layers/0/drag_per_s",
    );
    expect(
        &at("/layers/0/size_px", json!(3)),
        "scene.particles.size",
        "/layers/0/size_px",
    );
    expect(
        &at("/layers/0/trail_px", json!(40)),
        "scene.particles.trail",
        "/layers/0/trail_px",
    );
    let i = expect(
        &at("/layers/0/rate_per_s", json!(5000)),
        "scene.particles.count",
        "/layers/0/rate_per_s",
    );
    assert!(i.message.contains("2048"), "{}", i.message);
    expect(
        &at("/layers/0/wind", json!({ "accel_px_s2": 10, "gust": -1 })),
        "scene.particles.wind",
        "/layers/0/wind/gust",
    );
    expect(
        &at("/layers/0/wind", json!({ "gust_hz": -0.5 })),
        "scene.particles.wind",
        "/layers/0/wind/gust_hz",
    );
    expect(
        &at("/layers/0/ramp/0", json!(99)),
        "scene.color.index_out_of_range",
        "/layers/0/ramp/0",
    );
}

#[test]
fn fire_fields_are_checked() {
    expect(
        &at("/layers/1/grid", json!([4, 96])),
        "scene.fire.grid",
        "/layers/1/grid",
    );
    expect(
        &at("/layers/1/grid", json!([64, 200])),
        "scene.fire.grid",
        "/layers/1/grid",
    );
    expect(
        &at("/layers/1/x1", json!(90)),
        "scene.fire.region",
        "/layers/1",
    );
    expect(
        &at("/layers/1/source/x", json!(300)),
        "scene.fire.source",
        "/layers/1/source/x",
    );
    expect(
        &at("/layers/1/source/half_width_px", json!(0)),
        "scene.fire.source",
        "/layers/1/source/half_width_px",
    );
    expect(
        &at("/layers/1/source/strength", json!(2.5)),
        "scene.fire.source",
        "/layers/1/source/strength",
    );
    expect(
        &at("/layers/1/source/jitter", json!(1.5)),
        "scene.fire.source",
        "/layers/1/source/jitter",
    );
    expect(
        &at("/layers/1/ramp", json!([2])),
        "scene.fire.ramp",
        "/layers/1/ramp",
    );
    expect(
        &at("/layers/1/smoke/colors", json!([])),
        "scene.fire.smoke",
        "/layers/1/smoke/colors",
    );
    expect(
        &at("/layers/1/smoke/opacity", json!(1.5)),
        "scene.fire.smoke",
        "/layers/1/smoke",
    );
    for f in [
        "buoyancy",
        "vorticity",
        "cooling_per_s",
        "drag_per_s",
        "viscosity",
    ] {
        expect(
            &at(&format!("/layers/1/{f}"), json!(-1)),
            "scene.fire.param",
            &format!("/layers/1/{f}"),
        );
    }
    expect(
        &at("/layers/1/smoke/start_px", json!(-3)),
        "scene.fire.smoke",
        "/layers/1/smoke",
    );
    for (f, v) in [("flame_min", json!(1.5)), ("lick", json!(-1))] {
        expect(
            &at(&format!("/layers/1/{f}"), v),
            "scene.fire.param",
            &format!("/layers/1/{f}"),
        );
    }
    // The defaults keep the flame as it was before these two fields existed.
    assert!(errors(&at("/layers/1/flame_min", json!(0.2))).is_empty());
    assert!(errors(&at("/layers/1/lick", json!(0.8))).is_empty());
    expect(
        &at("/layers/1/smoke/colors/0", json!(77)),
        "scene.color.index_out_of_range",
        "/layers/1/smoke/colors/0",
    );
    // A dead fire (strength 0) is valid: it is the "fire out" case.
    assert!(errors(&at("/layers/1/source/strength", json!(0))).is_empty());
}

#[test]
fn detailed_smoke_fields_are_checked() {
    expect(
        &at("/layers/1/smoke/detail", json!(0)),
        "scene.fire.smoke.detail",
        "/layers/1/smoke/detail",
    );
    expect(
        &at("/layers/1/smoke/detail", json!(5)),
        "scene.fire.smoke.detail",
        "/layers/1/smoke/detail",
    );
    for (f, v) in [
        ("turbulence_px_s", json!(-1)),
        ("turbulence_px_s", json!(401)),
        ("turbulence_scale_px", json!(1)),
        ("wind_px_s", json!(500)),
        ("dissipation_per_s", json!(-0.5)),
        ("top_dissipation_per_s", json!(-2)),
        ("ragged", json!(1.5)),
        ("self_shadow", json!(-0.1)),
        ("warm_px", json!(0)),
        ("warm_strength", json!(2)),
    ] {
        expect(
            &at(&format!("/layers/1/smoke/{f}"), v),
            "scene.fire.smoke.param",
            &format!("/layers/1/smoke/{f}"),
        );
    }
    expect(
        &at("/layers/1/smoke/warm_color", json!(77)),
        "scene.color.index_out_of_range",
        "/layers/1/smoke/warm_color",
    );
    // Every field is opt-in: a valid detailed smoke has no errors, and its absence is the default.
    let ok = at(
        "/layers/1/smoke",
        json!({ "colors": [3, 4], "detail": 3, "turbulence_px_s": 60, "wind_px_s": -20,
                "ragged": 0.5, "self_shadow": 0.5, "warm_color": 2, "dither": true }),
    );
    assert!(errors(&ok).is_empty(), "{:?}", errors(&ok));
}

#[test]
fn cloth_fields_are_checked() {
    expect(
        &at("/layers/2/cols", json!(1)),
        "scene.cloth.size",
        "/layers/2",
    );
    expect(
        &at("/layers/2/rows", json!(17)),
        "scene.cloth.size",
        "/layers/2",
    );
    expect(
        &at("/layers/2/spacing_px", json!(0)),
        "scene.cloth.spacing",
        "/layers/2/spacing_px",
    );
    expect(
        &at("/layers/2/colors", json!([])),
        "scene.cloth.colors",
        "/layers/2/colors",
    );
    expect(
        &at("/layers/2/stiffness", json!(0)),
        "scene.cloth.stiffness",
        "/layers/2/stiffness",
    );
    expect(
        &at("/layers/2/stiffness", json!(1.5)),
        "scene.cloth.stiffness",
        "/layers/2/stiffness",
    );
    expect(
        &at("/layers/2/damping_per_s", json!(-1)),
        "scene.cloth.physics",
        "/layers/2/damping_per_s",
    );
    expect(
        &at(
            "/layers/2/wind",
            json!({ "accel_px_s2": 10, "gust_hz": -2 }),
        ),
        "scene.cloth.wind",
        "/layers/2/wind/gust_hz",
    );
    expect(
        &at("/layers/2/colors/1", json!(40)),
        "scene.color.index_out_of_range",
        "/layers/2/colors/1",
    );
    for pin in [
        "top_row",
        "left_column",
        "top_corners",
        "top_left",
        "top_right",
    ] {
        assert!(errors(&at("/layers/2/pin", json!(pin))).is_empty(), "{pin}");
    }
    let e = errors(&at("/layers/2/pin", json!("middle")));
    assert!(e[0].path.starts_with("/layers/2"), "{e:#?}");
}

#[test]
fn parse_errors_inside_the_new_layers_name_their_field() {
    let e = errors(&at("/layers/1/source/strength", json!("hot")));
    assert_eq!(e[0].path, "/layers/1/source/strength", "{e:#?}");
    let e = errors(&at("/layers/0/emitter", json!({ "shape": "ring" })));
    assert!(e[0].path.starts_with("/layers/0"), "{e:#?}");
    let e = errors(&at("/layers/2/colours", json!([1])));
    assert_eq!(e[0].code, "scene.unknown_field");
    assert_eq!(e[0].path, "/layers/2/colours");
}

#[test]
fn a_light_can_only_be_driven_by_a_fire_layer() {
    let i = expect(
        &at("/lights/0/driven_by", json!("embers")),
        "scene.light.driven_by",
        "/lights/0/driven_by",
    );
    assert!(i.hint.contains("fire"), "{}", i.hint);
    expect(
        &at("/lights/0/driven_by", json!("nothing")),
        "scene.light.driven_by",
        "/lights/0/driven_by",
    );
    // No fire layers at all: the hint says where to add one.
    let mut v = base();
    v["layers"].as_array_mut().unwrap().remove(1);
    let i = expect(&v, "scene.light.driven_by", "/lights/0/driven_by");
    assert!(i.hint.contains("add one"), "{}", i.hint);
    // Not driven at all is fine.
    let mut v = base();
    v["lights"][0].as_object_mut().unwrap().remove("driven_by");
    assert!(errors(&v).is_empty());
}

#[test]
fn a_loop_snaps_wind_gusts_onto_the_period_grid() {
    let mut v = base();
    v["canvas"]["loop"] = json!(true);
    v["layers"][0]["wind"] = json!({ "accel_px_s2": 8, "gust": 0.5, "gust_hz": 0.31 });
    v["layers"][2]["wind"] = json!({ "accel_px_s2": 100, "gust": 0.5, "gust_hz": 0.5 });
    let w = warnings(&v);
    let p = w
        .iter()
        .find(|i| i.path == "/layers/0/wind/gust_hz")
        .expect("particle gust snaps");
    assert_eq!(p.code, "scene.loop.snapped");
    assert!(
        p.message.contains("0.31") && p.message.contains("0.3333"),
        "{}",
        p.message
    );
    // 0.5 Hz is already 3 / 6 s: no warning for the cloth.
    assert!(
        !w.iter().any(|i| i.path == "/layers/2/wind/gust_hz"),
        "{w:#?}"
    );
    // Not looping: nothing snaps.
    v["canvas"]["loop"] = json!(false);
    assert!(warnings(&v).is_empty());
}

#[test]
fn the_schema_names_the_new_layers_and_their_fields() {
    let text = schema().to_string();
    for field in [
        "particles",
        "fire",
        "cloth",
        "embers",
        "sparks",
        "rain",
        "snow",
        "emitter",
        "ramp",
        "rate_per_s",
        "trail_px",
        "ground_y",
        "emissive",
        "source",
        "half_width_px",
        "smoke",
        "start_px",
        "detail",
        "turbulence_px_s",
        "turbulence_scale_px",
        "wind_px_s",
        "dissipation_per_s",
        "top_dissipation_per_s",
        "ragged",
        "self_shadow",
        "warm_color",
        "warm_px",
        "warm_strength",
        "dither",
        "buoyancy",
        "vorticity",
        "pin",
        "left_column",
        "top_corners",
        "stiffness",
        "gust_hz",
        "driven_by",
    ] {
        assert!(
            text.contains(&format!("\"{field}\"")),
            "schema lacks {field}"
        );
    }
    assert!(
        text.contains("Emitter of embers, sparks, rain or snow"),
        "doc comments reach the schema"
    );
}
