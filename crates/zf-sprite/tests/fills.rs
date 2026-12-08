//! Painterly fills: gradients, lit shapes and textures painted from a material ramp.

use serde_json::{Value, json};
use std::collections::BTreeSet;
use zf_sprite::{Expanded, Sprite, check, expand, validate};

/// Palette: 0 transparent-ish black, 1..=4 a blue ramp, 5..=7 a green ramp, 8 red, 9 white.
fn palette() -> Vec<String> {
    [
        "#000000", "#101830", "#203060", "#4060a0", "#80a0e0", "#103010", "#206020", "#40a040",
        "#ff0000", "#ffffff",
    ]
    .map(String::from)
    .to_vec()
}

fn sprite(v: Value) -> Sprite {
    serde_json::from_value(v).expect("sprite parses")
}

fn base(extra: Value) -> Value {
    let mut v = json!({
        "id": "s",
        "materials": {
            "sky": {"ramp": [1, 2, 3, 4]},
            "leaf": {"ramp": [5, 6, 7]}
        },
        "legend": {".": null, "r": 8, "w": 9}
    });
    for (k, x) in extra.as_object().unwrap() {
        v[k] = x.clone();
    }
    v
}

fn ex(v: Value) -> Expanded {
    expand(&sprite(v), &palette()).expect("expands")
}

fn codes(v: Value) -> Vec<(String, String)> {
    validate(&sprite(v), &palette())
        .into_iter()
        .map(|i| (i.code, i.path))
        .collect()
}

fn row(e: &Expanded, y: usize) -> Vec<Option<u32>> {
    (0..e.width).map(|x| e.at(x, y)).collect()
}

#[test]
fn vertical_gradient_runs_dark_to_light_with_ordered_dither_and_only_ramp_colours() {
    let e = ex(base(json!({
        "size": [8, 32],
        "fills": [{"type": "gradient", "material": "sky", "from": [0, 0], "to": [0, 32]}]
    })));
    assert_eq!((e.width, e.height), (8, 32));
    assert!(
        e.cells.iter().all(|c| matches!(c, Some(1..=4))),
        "every cell a sky shade"
    );
    assert!(row(&e, 0).iter().all(|c| *c == Some(1)), "top row darkest");
    assert!(
        row(&e, 31).iter().all(|c| *c == Some(4)),
        "bottom row lightest"
    );
    // Over one Bayer period (4 rows) the mean shade only grows.
    let mean = |b: usize| {
        (4 * b..4 * b + 4)
            .flat_map(|y| row(&e, y))
            .map(|c| f64::from(c.unwrap()))
            .sum::<f64>()
            / 32.0
    };
    for b in 1..8 {
        assert!(
            mean(b) >= mean(b - 1),
            "block {b} is not lighter than block {}",
            b - 1
        );
    }
    let mixed = (0..32).filter(|&y| row(&e, y).iter().collect::<BTreeSet<_>>().len() > 1);
    assert!(
        mixed.count() >= 6,
        "shades meet in a dither, not hard bands"
    );
    let groups: BTreeSet<_> = e
        .group_of
        .iter()
        .flatten()
        .map(|g| e.groups[*g].clone())
        .collect();
    assert_eq!(groups, BTreeSet::from(["sky".to_string()]));
    assert_eq!(
        e,
        ex(base(json!({
            "size": [8, 32],
            "fills": [{"type": "gradient", "material": "sky", "from": [0, 0], "to": [0, 32]}]
        }))),
        "deterministic"
    );
}

#[test]
fn dither_none_paints_hard_bands_and_shades_can_run_light_to_dark() {
    let e = ex(base(json!({
        "size": [4, 8],
        "fills": [{"type": "gradient", "material": "sky", "from": [0, 0], "to": [0, 8],
                   "shades": [3, 0], "dither": "none"}]
    })));
    for y in 0..8 {
        assert_eq!(
            row(&e, y).iter().collect::<BTreeSet<_>>().len(),
            1,
            "row {y} is one band"
        );
    }
    assert_eq!(e.at(0, 0), Some(4), "shade 3 at `from`");
    assert_eq!(e.at(0, 7), Some(1), "shade 0 at `to`");
}

#[test]
fn radial_gradient_grows_from_the_centre() {
    let e = ex(base(json!({
        "size": [21, 21],
        "fills": [{"type": "gradient", "material": "sky", "from": [10.5, 10.5], "to": [20.5, 10.5],
                   "radial": true, "shades": [3, 0]}]
    })));
    assert_eq!(e.at(10, 10), Some(4), "centre is shade 3");
    assert_eq!(e.at(0, 0), Some(1), "corner beyond the radius is shade 0");
    assert_eq!(e.at(10, 0), e.at(0, 10), "symmetric");
}

#[test]
fn lit_ellipse_is_light_toward_the_light_and_outlined_inside_its_edge() {
    let v = base(json!({
        "size": [24, 24],
        "fills": [{"type": "ellipse", "material": "sky", "center": [12, 12], "radius": [10, 10],
                   "light": [-1, -1], "outline": "sky.0"}]
    }));
    let e = ex(v.clone());
    let opaque = e.cells.iter().flatten().count();
    let area = std::f64::consts::PI * 100.0;
    assert!(
        (opaque as f64 - area).abs() < 0.1 * area,
        "{opaque} cells for a r=10 disc"
    );
    assert_eq!(e.at(0, 0), None, "outside the ellipse stays transparent");
    assert_eq!(e.at(12, 2), Some(1), "top edge cell is the outline");
    assert_eq!(e.at(12, 21), Some(1), "bottom edge cell is the outline");
    let mean = |xs: std::ops::Range<usize>, ys: std::ops::Range<usize>| {
        let v: Vec<f64> = ys
            .flat_map(|y| xs.clone().map(move |x| (x, y)))
            .filter_map(|(x, y)| e.at(x, y))
            .map(f64::from)
            .collect();
        v.iter().sum::<f64>() / v.len() as f64
    };
    assert!(
        mean(5..11, 5..11) > mean(13..19, 13..19) + 1.0,
        "top-left quadrant lit, bottom-right in shadow"
    );
    // Lit from the right instead: the right side is the light one.
    let mut v2 = v;
    v2["fills"][0]["light"] = json!([1, 0]);
    let e2 = ex(v2);
    assert!(e2.at(18, 12).unwrap() > e2.at(6, 12).unwrap());
}

#[test]
fn rounded_rect_cuts_its_corners_and_square_rect_fills_its_box() {
    let sq = ex(base(json!({
        "size": [12, 10],
        "fills": [{"type": "rect", "material": "leaf", "at": [1, 1], "size": [10, 8]}]
    })));
    assert_eq!(sq.cells.iter().flatten().count(), 80);
    assert_eq!(sq.at(0, 0), None);
    assert!(sq.at(1, 1).is_some() && sq.at(10, 8).is_some());
    assert!(
        sq.at(1, 1).unwrap() > sq.at(10, 8).unwrap(),
        "lit top-left, dark bottom-right"
    );
    let round = ex(base(json!({
        "size": [12, 10],
        "fills": [{"type": "rect", "material": "leaf", "at": [1, 1], "size": [10, 8], "radius": 3}]
    })));
    assert_eq!(round.at(1, 1), None, "rounded corner");
    assert!(round.at(5, 1).is_some() && round.at(1, 5).is_some());
}

#[test]
fn polygon_paints_the_cells_whose_centre_is_inside() {
    let e = ex(base(json!({
        "size": [20, 12],
        "fills": [{"type": "polygon", "material": "leaf", "points": [[10, 0], [20, 12], [0, 12]]}]
    })));
    assert!(e.at(10, 6).is_some(), "inside");
    assert_eq!(e.at(1, 1), None, "outside, above the left slope");
    assert_eq!(e.at(18, 2), None, "outside, above the right slope");
    assert!(
        (0..20).all(|x| e.at(x, 11).is_some()),
        "the base row is full"
    );
}

#[test]
fn noise_textures_are_seeded_clustered_and_ramp_only() {
    let mk = |pattern: &str, seed: u32| {
        ex(base(json!({
            "size": [40, 30],
            "fills": [{"type": "noise", "material": "leaf", "pattern": pattern, "scale": 4, "seed": seed}]
        })))
    };
    for p in ["foliage", "wood", "fabric"] {
        let a = mk(p, 1);
        assert_eq!(a, mk(p, 1), "{p}: same seed, same cells");
        assert!(
            a.cells.iter().all(|c| matches!(c, Some(5..=7))),
            "{p}: leaf shades only"
        );
        let used: BTreeSet<_> = a.cells.iter().flatten().collect();
        assert!(used.len() >= 2, "{p}: uses at least two shades");
    }
    assert_ne!(
        mk("foliage", 1),
        mk("foliage", 2),
        "another seed, another pattern"
    );
}

#[test]
fn texture_on_a_shape_varies_its_shading() {
    let plain = ex(base(json!({
        "size": [30, 30],
        "fills": [{"type": "ellipse", "material": "leaf", "center": [15, 15], "radius": [14, 14]}]
    })));
    let leafy = ex(base(json!({
        "size": [30, 30],
        "fills": [{"type": "ellipse", "material": "leaf", "center": [15, 15], "radius": [14, 14],
                   "texture": {"pattern": "foliage", "scale": 3, "seed": 4, "amount": 0.8}}]
    })));
    assert_eq!(
        plain.cells.iter().flatten().count(),
        leafy.cells.iter().flatten().count(),
        "texture changes shades, not the shape"
    );
    assert_ne!(plain.cells, leafy.cells);
}

#[test]
fn opaque_grid_cells_go_over_the_fills_and_null_cells_keep_them() {
    let e = ex(base(json!({
        "fills": [{"type": "gradient", "material": "sky", "from": [0, 0], "to": [0, 2], "dither": "none"}],
        "grid": ["r.w", "..."]
    })));
    assert_eq!(e.at(0, 0), Some(8));
    assert_eq!(e.at(2, 0), Some(9));
    assert!(matches!(e.at(1, 0), Some(1..=4)), "null keeps the fill");
    assert!(e.cells.iter().all(Option::is_some));
    assert_eq!(
        e.fills[0].visible, 4,
        "two of six cells covered by the grid"
    );
    assert_eq!(e.fills[0].painted, 6);
}

#[test]
fn parts_carry_their_own_size_and_fills_phased_in_sprite_space() {
    let e = ex(base(json!({
        "parts": [
            {"id": "body", "at": [0, 4], "size": [6, 6],
             "fills": [{"type": "rect", "material": "leaf", "at": [0, 0], "size": [6, 6]}]},
            {"id": "head", "at": [1, 0], "z": 1, "grid": ["rr", "rr"]}
        ]
    })));
    assert_eq!((e.width, e.height), (6, 10));
    assert!(e.at(0, 4).is_some() && e.at(5, 9).is_some());
    assert_eq!(e.at(1, 0), Some(8));
    let body = &e.parts.iter().find(|p| p.id == "body").unwrap();
    assert_eq!((body.width, body.height), (6, 6));
    assert_eq!(e.fills[0].path, "/parts/0/fills/0");
}

#[test]
fn mirror_repeats_the_painted_left_half() {
    let e = ex(base(json!({
        "size": [5, 4], "mirror": "x_centre",
        "fills": [{"type": "gradient", "material": "sky", "from": [0, 0], "to": [5, 0]}]
    })));
    assert_eq!(e.width, 9);
    for y in 0..4 {
        for x in 0..4 {
            assert_eq!(e.at(x, y), e.at(8 - x, y));
        }
    }
}

#[test]
fn a_full_screen_painterly_background_expands_quickly() {
    let t = std::time::Instant::now();
    let e = ex(base(json!({
        "size": [540, 960],
        "fills": [
            {"type": "gradient", "material": "sky", "from": [0, 0], "to": [0, 600], "dither": "bayer8"},
            {"type": "ellipse", "material": "leaf", "center": [270, 700], "radius": [300, 120],
             "texture": {"pattern": "foliage", "scale": 5, "seed": 3}},
            {"type": "polygon", "material": "sky", "points": [[0, 600], [200, 380], [420, 600]]},
            {"type": "noise", "material": "leaf", "region": [0, 760, 540, 200], "pattern": "foliage", "scale": 6}
        ]
    })));
    assert_eq!((e.width, e.height), (540, 960));
    assert!(e.cells.iter().all(Option::is_some));
    let ms = t.elapsed().as_millis();
    assert!(ms < 20_000, "{ms} ms");
}

#[test]
fn bad_fills_and_sizes_are_errors_with_paths() {
    let c = codes(base(json!({
        "size": [4, 4],
        "fills": [
            {"type": "gradient", "material": "skyy", "from": [0, 0], "to": [0, 4]},
            {"type": "ellipse", "material": "sky", "center": [2, 2], "radius": [0, 2], "shades": [0, 9]},
            {"type": "polygon", "material": "leaf", "points": [[0, 0], [1, 1]]},
            {"type": "rect", "material": "leaf", "at": [0, 0], "size": [2, 2], "outline": "bark.0"}
        ]
    })));
    for want in [
        ("scene.sprite.fill_material", "/fills/0/material"),
        ("scene.sprite.fill_value", "/fills/1/radius"),
        ("scene.sprite.fill_shades", "/fills/1/shades"),
        ("scene.sprite.fill_value", "/fills/2/points"),
        ("scene.sprite.unknown_material", "/fills/3/outline"),
    ] {
        assert!(
            c.iter().any(|(k, p)| (k.as_str(), p.as_str()) == want),
            "{want:?} in {c:?}"
        );
    }
    let c = codes(base(json!({"size": [3, 1], "grid": ["rr"]})));
    assert!(
        c.contains(&("scene.sprite.size_mismatch".into(), "/size".into())),
        "{c:?}"
    );
    let c = codes(base(json!({"size": [541, 10]})));
    assert!(
        c.contains(&("scene.sprite.size_range".into(), "/size".into())),
        "{c:?}"
    );
    let c = codes(base(
        json!({"size": [2, 2], "parts": [{"id": "a", "at": [0, 0], "grid": ["r"]}],
                                "fills": [{"type": "noise", "material": "leaf", "pattern": "wood"}]}),
    ));
    assert!(
        c.contains(&("scene.sprite.fills_with_parts".into(), "/fills".into())),
        "{c:?}"
    );
    assert!(
        c.contains(&("scene.sprite.size_with_parts".into(), "/size".into())),
        "{c:?}"
    );
    let c = codes(base(json!({"parts": [{"id": "a", "at": [0, 0]}]})));
    assert!(
        c.contains(&("scene.sprite.empty".into(), "/parts/0/grid".into())),
        "{c:?}"
    );
    let c = codes(base(json!({})));
    assert!(
        c.contains(&("scene.sprite.empty".into(), "/grid".into())),
        "{c:?}"
    );
    // The issue hint names the known materials.
    let issues = validate(
        &sprite(base(
            json!({"size": [2, 2], "fills": [{"type": "noise", "material": "x", "pattern": "wood"}]}),
        )),
        &palette(),
    );
    assert!(issues[0].hint.contains("leaf sky"), "{}", issues[0].hint);
}

#[test]
fn materials_painted_only_by_fills_count_as_used() {
    let s = sprite(base(json!({
        "size": [16, 16],
        "fills": [{"type": "gradient", "material": "sky", "from": [0, 0], "to": [0, 16]}],
        "grid": []
    })));
    let r = check(&s, &palette()).expect("checks");
    let codes: Vec<(&str, &str)> = r
        .warnings
        .iter()
        .map(|w| (w.code.as_str(), w.path.as_str()))
        .collect();
    assert!(
        !codes.contains(&("sprite.check.unused_material", "/materials/sky")),
        "{codes:?}"
    );
    assert!(
        codes.contains(&("sprite.check.unused_material", "/materials/leaf")),
        "{codes:?}"
    );
    let sky = r.materials.iter().find(|m| m.name == "sky").unwrap();
    assert_eq!(sky.shades_used, vec![0, 1, 2, 3]);
}

fn warnings(v: Value) -> Vec<(String, String)> {
    check(&sprite(v), &palette())
        .expect("checks")
        .warnings
        .into_iter()
        .map(|w| {
            assert!(!w.hint.is_empty(), "{} has a hint", w.code);
            (w.code, w.path)
        })
        .collect()
}

fn has(w: &[(String, String)], code: &str, path: &str) -> bool {
    w.iter().any(|(c, p)| c == code && p == path)
}

#[test]
fn check_flags_fills_cut_off_by_the_canvas_empty_or_hidden() {
    let w = warnings(base(json!({
        "size": [20, 20],
        "fills": [
            {"type": "gradient", "material": "sky", "from": [0, 0], "to": [0, 20]},
            {"type": "ellipse", "material": "leaf", "center": [18, 10], "radius": [6, 6]},
            {"type": "rect", "material": "leaf", "at": [30, 30], "size": [4, 4]}
        ]
    })));
    assert!(
        has(&w, "sprite.check.fill_out_of_bounds", "/fills/1"),
        "{w:?}"
    );
    assert!(has(&w, "sprite.check.fill_empty", "/fills/2"), "{w:?}");
    assert!(
        !has(&w, "sprite.check.fill_out_of_bounds", "/fills/2"),
        "empty is reported once: {w:?}"
    );
    assert!(
        !has(&w, "sprite.check.fill_out_of_bounds", "/fills/0"),
        "a gradient may start off-canvas"
    );

    let w = warnings(base(json!({
        "parts": [{"id": "p", "at": [0, 0], "size": [8, 8], "fills": [
            {"type": "gradient", "material": "sky", "from": [0, 0], "to": [0, 8]},
            {"type": "rect", "material": "leaf", "at": [0, 0], "size": [8, 8]}
        ]}]
    })));
    assert!(
        has(&w, "sprite.check.fill_hidden", "/parts/0/fills/0"),
        "{w:?}"
    );
}

#[test]
fn check_flags_shaded_fills_lit_from_opposite_sides() {
    let w = warnings(base(json!({
        "size": [30, 12],
        "fills": [
            {"type": "ellipse", "material": "leaf", "center": [6, 6], "radius": [5, 5]},
            {"type": "ellipse", "material": "sky", "center": [20, 6], "radius": [5, 5], "light": [1, 1]}
        ]
    })));
    assert!(
        has(&w, "sprite.check.fill_light", "/fills/1/light"),
        "{w:?}"
    );
}

#[test]
fn a_clean_painterly_sprite_has_no_fill_warnings() {
    let w = warnings(base(json!({
        "size": [30, 20],
        "fills": [
            {"type": "gradient", "material": "sky", "from": [0, 0], "to": [0, 20]},
            {"type": "ellipse", "material": "leaf", "center": [15, 12], "radius": [8, 6]}
        ]
    })));
    assert!(
        w.iter().all(|(c, _)| !c.starts_with("sprite.check.fill_")),
        "{w:?}"
    );
}
