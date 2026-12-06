//! Bokeh and glass layers: parsing, every validation rule with its code, path and hint, the loop
//! snapping of their periods and the schema.

use serde_json::{Value, json};
use zf_core::Issue;
use zf_scene::{Layer, glass_cycle, parse_str, schema, validate};

/// A valid looping scene with a bokeh layer (0), a glass layer (1) and a directional light.
fn base() -> Value {
    json!({
        "version": 0, "name": "glass", "seed": 1,
        "canvas": { "internal_w": 270, "internal_h": 480, "scale": 4, "fps": 60, "duration_s": 10.0, "loop": true },
        "palette": ["#000000", "#222222", "#444444", "#666666", "#888888", "#aaaaaa", "#cccccc", "#ffffff"],
        "layers": [
            { "type": "bokeh", "id": "city", "seed": 7, "count": 40,
              "x_range": [0, 270], "y_range": [200, 400], "radius_px": [3, 10],
              "warm": [5, 6], "cool": [3], "warm_ratio": 0.6, "brightness": [0.3, 0.9],
              "twinkle": { "amp": 0.2, "hz_range": [0.1, 0.3] },
              "drift": { "amp_px": 2, "period_s": 10 } },
            { "type": "glass", "id": "pane", "x0": 20, "y0": 30, "x1": 250, "y1": 400, "seed": 3,
              "beads": { "density": 0.5, "radius_px": [1.5, 4.5] },
              "drops": { "count": 6, "radius_px": [4, 6], "speed_px_s": [50, 90] },
              "tint": 2, "highlight": 7, "light": "moon" }
        ],
        "lights": [
            { "type": "directional", "id": "moon", "dir": [-0.4, -0.8, 0.5], "color": 7, "strength": 0.5 }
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

fn expect(v: &Value, code: &str, path: &str) {
    let e = errors(v);
    let i = e
        .iter()
        .find(|i| i.code == code && i.path == path)
        .unwrap_or_else(|| panic!("no {code} at {path} in {e:#?}"));
    assert!(!i.hint.is_empty(), "{code} has a hint");
}

#[test]
fn the_base_scene_is_valid_without_warnings_and_defaults_fill_in() {
    assert!(errors(&base()).is_empty(), "{:#?}", errors(&base()));
    let r = parse_str(&base().to_string())
        .and_then(|r| validate(&r.data).map(|v| (r.data, v)))
        .unwrap();
    assert!(r.1.warnings.is_empty(), "{:#?}", r.1.warnings);
    let Layer::Glass(g) = &r.0.layers[1] else {
        panic!()
    };
    assert_eq!(
        (g.refract, g.gain, g.rim, g.darken, g.refill_s),
        (2.5, 1.3, 0.45, 0.0, 5.0)
    );
    assert!(g.mist.is_none(), "no mist unless asked");
    let d = g.drops.as_ref().unwrap();
    assert_eq!((d.trail_width, d.streak, d.residue), (0.8, 0.0, 0.0));
    assert_eq!(glass_cycle(g, 10.0, true), 10.0);
    let Layer::Bokeh(b) = &r.0.layers[0] else {
        panic!()
    };
    assert_eq!((b.softness, b.depth), (0.45, 0.0));
}

#[test]
fn bokeh_fields_are_checked() {
    expect(
        &at("/layers/0/count", json!(0)),
        "scene.bokeh.count",
        "/layers/0/count",
    );
    expect(
        &at("/layers/0/count", json!(257)),
        "scene.bokeh.count",
        "/layers/0/count",
    );
    expect(
        &at("/layers/0/x_range", json!([9, 3])),
        "scene.bokeh.region",
        "/layers/0/x_range",
    );
    expect(
        &at("/layers/0/radius_px", json!([0.5, 3])),
        "scene.bokeh.radius",
        "/layers/0/radius_px",
    );
    let mut none = at("/layers/0/warm", json!([]));
    none["layers"][0]["cool"] = json!([]);
    expect(&none, "scene.bokeh.colors", "/layers/0");
    expect(
        &at("/layers/0/warm_ratio", json!(1.5)),
        "scene.bokeh.warm_ratio",
        "/layers/0/warm_ratio",
    );
    expect(
        &at("/layers/0/brightness", json!([0.5, 3])),
        "scene.bokeh.brightness",
        "/layers/0/brightness",
    );
    expect(
        &at("/layers/0/softness", json!(0)),
        "scene.bokeh.softness",
        "/layers/0/softness",
    );
    expect(
        &at(
            "/layers/0/twinkle",
            json!({ "amp": 2, "hz_range": [0.1, 0.2] }),
        ),
        "scene.bokeh.twinkle",
        "/layers/0/twinkle",
    );
    expect(
        &at("/layers/0/drift", json!({ "amp_px": 2, "period_s": 0 })),
        "scene.bokeh.drift",
        "/layers/0/drift",
    );
    expect(
        &at("/layers/0/warm", json!([99])),
        "scene.color.index_out_of_range",
        "/layers/0/warm/0",
    );
    expect(
        &at("/layers/0/depth", json!(2)),
        "scene.layer.depth",
        "/layers/0/depth",
    );
}

#[test]
fn glass_fields_are_checked() {
    expect(
        &at("/layers/1/x1", json!(10)),
        "scene.glass.pane",
        "/layers/1",
    );
    expect(
        &at(
            "/layers/1/beads",
            json!({ "density": 2, "radius_px": [1, 3] }),
        ),
        "scene.glass.density",
        "/layers/1/beads/density",
    );
    expect(
        &at(
            "/layers/1/beads",
            json!({ "density": 0.5, "radius_px": [0.2, 3] }),
        ),
        "scene.glass.bead_radius",
        "/layers/1/beads/radius_px",
    );
    expect(
        &at(
            "/layers/1/beads",
            json!({ "density": 0.5, "radius_px": [1, 1] }),
        ),
        "scene.glass.beads_count",
        "/layers/1/beads/radius_px",
    );
    expect(
        &at(
            "/layers/1/beads",
            json!({ "density": 0.5, "radius_px": [1, 3], "grow_s": 0 }),
        ),
        "scene.glass.grow",
        "/layers/1/beads/grow_s",
    );
    expect(
        &at("/layers/1/cycle_s", json!(0)),
        "scene.glass.cycle",
        "/layers/1/cycle_s",
    );
    expect(
        &at("/layers/1/refill_s", json!(-1)),
        "scene.glass.refill",
        "/layers/1/refill_s",
    );
    expect(
        &at("/layers/1/refract", json!(9)),
        "scene.glass.refract",
        "/layers/1/refract",
    );
    expect(
        &at("/layers/1/gain", json!(0)),
        "scene.glass.gain",
        "/layers/1/gain",
    );
    for f in ["tint_amount", "darken", "rim"] {
        expect(
            &at(&format!("/layers/1/{f}"), json!(1.5)),
            "scene.glass.mix",
            &format!("/layers/1/{f}"),
        );
    }
    expect(
        &at("/layers/1/light", json!("nope")),
        "scene.glass.light",
        "/layers/1/light",
    );
    expect(
        &at("/layers/1/tint", json!("#123456")),
        "scene.color.not_in_palette",
        "/layers/1/tint",
    );
}

#[test]
fn glass_drop_fields_are_checked() {
    let drops = |patch: Value| {
        let mut d = base()["layers"][1]["drops"].clone();
        for (k, v) in patch.as_object().unwrap() {
            d[k] = v.clone();
        }
        at("/layers/1/drops", d)
    };
    expect(
        &drops(json!({ "count": 40 })),
        "scene.glass.drops_count",
        "/layers/1/drops/count",
    );
    expect(
        &drops(json!({ "radius_px": [1, 3] })),
        "scene.glass.drop_radius",
        "/layers/1/drops/radius_px",
    );
    expect(
        &drops(json!({ "speed_px_s": [0, 3] })),
        "scene.glass.drop_speed",
        "/layers/1/drops/speed_px_s",
    );
    expect(
        &drops(json!({ "stutter": 0.95 })),
        "scene.glass.drop_motion",
        "/layers/1/drops/stutter",
    );
    expect(
        &drops(json!({ "wobble_px": 9 })),
        "scene.glass.drop_motion",
        "/layers/1/drops/wobble_px",
    );
    expect(
        &drops(json!({ "hang_s": -1 })),
        "scene.glass.drop_motion",
        "/layers/1/drops/hang_s",
    );
    // 370 px at 20 px/s cannot leave the pane within 10 s.
    expect(
        &drops(json!({ "speed_px_s": [20, 40] })),
        "scene.glass.drops_slow",
        "/layers/1/drops/speed_px_s",
    );
}

#[test]
fn a_loop_snaps_bokeh_and_glass_periods() {
    let mut v = at(
        "/layers/0/twinkle",
        json!({ "amp": 0.2, "hz_range": [0.15, 0.3] }),
    );
    v["layers"][0]["drift"]["period_s"] = json!(4);
    v["layers"][1]["cycle_s"] = json!(4);
    v["layers"][1]["drops"] = Value::Null;
    let scene = parse_str(&v.to_string()).unwrap().data;
    let w = validate(&scene).unwrap().warnings;
    let paths: Vec<&str> = w.iter().map(|i| i.path.as_str()).collect();
    for p in [
        "/layers/0/twinkle/hz_range/0",
        "/layers/0/drift/period_s",
        "/layers/1/cycle_s",
    ] {
        assert!(paths.contains(&p), "{p} in {paths:?}");
    }
    assert!(w.iter().all(|i| i.code == "scene.loop.snapped"));
    let Layer::Glass(g) = &scene.layers[1] else {
        panic!()
    };
    assert_eq!(glass_cycle(g, 10.0, true), 10.0 / 3.0);
}

#[test]
fn the_schema_names_the_new_layers() {
    let s = schema().to_string();
    for word in [
        "bokeh",
        "glass",
        "refract",
        "twinkle",
        "hang_s",
        "highlight",
    ] {
        assert!(s.contains(word), "{word}");
    }
}

#[test]
fn mist_and_trail_fields_default_and_are_checked() {
    let v = at("/layers/1/mist", json!({ "color": 3 }));
    assert!(errors(&v).is_empty(), "{:#?}", errors(&v));
    let scene = parse_str(&v.to_string()).unwrap().data;
    let Layer::Glass(g) = &scene.layers[1] else {
        panic!()
    };
    let m = g.mist.as_ref().expect("mist parses");
    assert_eq!((m.amount, m.density), (0.3, 1.0));
    expect(
        &at("/layers/1/mist", json!({ "color": 3, "amount": 1.5 })),
        "scene.glass.mist",
        "/layers/1/mist/amount",
    );
    expect(
        &at("/layers/1/mist", json!({ "color": 3, "density": -0.1 })),
        "scene.glass.mist",
        "/layers/1/mist/density",
    );
    expect(
        &at("/layers/1/mist", json!({ "color": "#123456" })),
        "scene.color.not_in_palette",
        "/layers/1/mist/color",
    );
    let drops = |k: &str, val: Value| {
        let mut d = base()["layers"][1]["drops"].clone();
        d[k] = val;
        at("/layers/1/drops", d)
    };
    for (k, bad) in [
        ("trail_width", json!(0.1)),
        ("trail_width", json!(2)),
        ("streak", json!(1.2)),
        ("residue", json!(-1)),
        ("residue", json!(31)),
    ] {
        expect(
            &drops(k, bad),
            "scene.glass.trail",
            &format!("/layers/1/drops/{k}"),
        );
    }
    let ok = drops("streak", json!(0.7));
    assert!(errors(&ok).is_empty(), "{:#?}", errors(&ok));
    let s = schema().to_string();
    for word in ["mist", "trail_width", "streak", "residue"] {
        assert!(s.contains(word), "{word} in the schema");
    }
}
