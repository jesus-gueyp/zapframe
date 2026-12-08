//! Time windows, opacity and the scene fade on the GPU: hidden layers and lights leave the frame
//! exactly as if they were absent, partial levels are world-stable dithers between exact palette
//! colours, and scenes without the new fields render exactly as before. Skips without an adapter.

use serde_json::{Value, json};
use zf_render::{FRAME_BYTES, OUT_W, Renderer};
use zf_scene::{parse_str, validate};

const PALETTE: [&str; 6] = [
    "#000000", "#203040", "#c04030", "#30a050", "#f0e0a0", "#808080",
];

/// Sky over the whole canvas, a red rect `a` and a green rect `b` over the same area.
fn base() -> Value {
    json!({
        "version": 0, "name": "t", "seed": 1,
        "canvas": { "internal_w": 270, "internal_h": 480, "scale": 4, "fps": 30, "duration_s": 5.0 },
        "palette": PALETTE,
        "layers": [
            { "type": "sky_gradient", "id": "sky", "y0": 0, "y1": 480, "dither": "none",
              "gradient": [{ "y": 0, "color": 1 }, { "y": 480, "color": 1 }] },
            { "type": "rect", "id": "a", "x0": 40, "y0": 100, "x1": 230, "y1": 380, "color": 2 },
            { "type": "rect", "id": "b", "x0": 40, "y0": 100, "x1": 230, "y1": 380, "color": 3 }
        ]
    })
}

fn renderer(v: &Value) -> Option<Renderer> {
    let scene = parse_str(&v.to_string()).expect("parses").data;
    if let Err(e) = validate(&scene) {
        panic!("invalid scene: {e:#?}");
    }
    match Renderer::new(&scene) {
        Ok(r) => Some(r),
        Err(issues) if issues.iter().any(|i| i.code == "render.no_adapter") => {
            eprintln!("skipping: no GPU adapter");
            None
        }
        Err(issues) => panic!("renderer failed: {issues:?}"),
    }
}

/// Frame `n` as one `[r, g, b]` per internal cell (270x480).
fn cells(r: &mut Renderer, n: u32) -> Vec<[u8; 3]> {
    let mut out = vec![0u8; FRAME_BYTES];
    r.render_frame(n, &mut out).unwrap();
    let mut c = Vec::with_capacity(270 * 480);
    for y in 0..480usize {
        for x in 0..270usize {
            let i = ((y * 4) * OUT_W as usize + x * 4) * 4;
            c.push([out[i], out[i + 1], out[i + 2]]);
        }
    }
    c
}

fn rgb(hex: &str) -> [u8; 3] {
    let h = u32::from_str_radix(&hex[1..], 16).unwrap();
    [(h >> 16) as u8, (h >> 8) as u8, h as u8]
}

/// Cells inside the rect area.
fn area(c: &[[u8; 3]]) -> Vec<[u8; 3]> {
    (100..380)
        .flat_map(|y| (40..230).map(move |x| (x, y)))
        .map(|(x, y)| c[y * 270 + x])
        .collect()
}

fn share(c: &[[u8; 3]], col: [u8; 3]) -> f64 {
    c.iter().filter(|p| **p == col).count() as f64 / c.len() as f64
}

fn set(v: &mut Value, pointer: &str, value: Value) {
    let (parent, key) = pointer.rsplit_once('/').unwrap();
    v.pointer_mut(parent).unwrap()[key] = value;
}

#[test]
fn explicit_full_window_and_opacity_one_render_exactly_as_without_them() {
    let plain = base();
    let mut explicit = base();
    for i in 0..3 {
        set(&mut explicit, &format!("/layers/{i}/start_s"), json!(0.0));
        set(&mut explicit, &format!("/layers/{i}/end_s"), json!(5.0));
        set(&mut explicit, &format!("/layers/{i}/opacity"), json!(1.0));
    }
    let (Some(mut a), Some(mut b)) = (renderer(&plain), renderer(&explicit)) else {
        return;
    };
    for n in [0, 45, 119] {
        assert!(cells(&mut a, n) == cells(&mut b, n), "frame {n} differs");
    }
}

#[test]
fn a_layer_outside_its_window_is_absent_and_inside_it_is_drawn() {
    let mut v = base();
    set(&mut v, "/layers/2/start_s", json!(1.0));
    set(&mut v, "/layers/2/end_s", json!(2.0));
    let mut without = base();
    without["layers"].as_array_mut().unwrap().pop();
    let (Some(mut r), Some(mut w), Some(mut full)) =
        (renderer(&v), renderer(&without), renderer(&base()))
    else {
        return;
    };
    assert!(
        cells(&mut r, 15) == cells(&mut w, 15),
        "visible before start_s"
    );
    assert!(
        cells(&mut r, 45) == cells(&mut full, 45),
        "hidden inside window"
    );
    assert!(cells(&mut r, 60) == cells(&mut w, 60), "visible at end_s");
}

#[test]
fn opacity_is_a_stable_dither_between_the_layer_and_what_is_behind() {
    let mut v = base();
    set(&mut v, "/layers/2/opacity", json!(0.5));
    let Some(mut r) = renderer(&v) else { return };
    let f0 = cells(&mut r, 0);
    let a = area(&f0);
    let (green, red) = (share(&a, rgb(PALETTE[3])), share(&a, rgb(PALETTE[2])));
    assert!((green - 0.5).abs() < 0.02, "green share {green}");
    assert!((green + red - 1.0).abs() < 1e-9, "a pixel is neither layer");
    // World-stable: the same pattern on every frame.
    assert!(cells(&mut r, 90) == f0);
}

#[test]
fn opacity_keys_ramp_the_share_of_pixels() {
    let mut v = base();
    set(
        &mut v,
        "/layers/2/opacity",
        json!([{ "t": 0, "v": 0 }, { "t": 4, "v": 1 }]),
    );
    let Some(mut r) = renderer(&v) else { return };
    let g = |r: &mut Renderer, n| share(&area(&cells(r, n)), rgb(PALETTE[3]));
    assert_eq!(g(&mut r, 0), 0.0);
    let q = g(&mut r, 30);
    assert!((q - 0.25).abs() < 0.02, "share at 1 s {q}");
    let h = g(&mut r, 90);
    assert!((h - 0.75).abs() < 0.02, "share at 3 s {h}");
}

#[test]
fn a_fade_out_and_a_fade_in_over_the_same_seconds_dissolve_without_gaps() {
    let mut v = base();
    // `a` fades out over 1..2 s, `b` fades in over 1..2 s.
    set(&mut v, "/layers/1/end_s", json!(2.0));
    set(&mut v, "/layers/1/fade_s", json!(1.0));
    set(&mut v, "/layers/2/start_s", json!(1.0));
    set(&mut v, "/layers/2/fade_s", json!(1.0));
    let Some(mut r) = renderer(&v) else { return };
    for n in [30, 38, 45, 52, 59] {
        let a = area(&cells(&mut r, n));
        let (red, green) = (share(&a, rgb(PALETTE[2])), share(&a, rgb(PALETTE[3])));
        assert!(
            (red + green - 1.0).abs() < 1e-9,
            "frame {n}: the sky shows through"
        );
        let p = (f64::from(n) / 30.0 - 1.0).clamp(0.0, 1.0);
        assert!((green - p).abs() < 0.03, "frame {n}: green {green} vs {p}");
    }
}

#[test]
fn the_scene_fade_covers_the_frame_with_its_colour() {
    let mut v = base();
    v["fade"] = json!({ "color": 0, "in_s": 1.0, "out_s": 1.0 });
    let Some(mut r) = renderer(&v) else { return };
    let Some(mut plain) = renderer(&base()) else {
        return;
    };
    let black = rgb(PALETTE[0]);
    assert_eq!(share(&cells(&mut r, 0), black), 1.0);
    let mid = cells(&mut r, 15);
    let reference = cells(&mut plain, 15);
    let covered = share(&mid, black);
    assert!((covered - 0.5).abs() < 0.02, "covered {covered}");
    assert!(
        mid.iter()
            .zip(&reference)
            .all(|(m, p)| *m == black || m == p),
        "a pixel is neither the fade colour nor the picture"
    );
    assert!(cells(&mut r, 60) == cells(&mut plain, 60));
    let last = share(&cells(&mut r, 149), black);
    assert!(last > 0.95, "last frame covered {last}");
}

#[test]
fn a_light_outside_its_window_leaves_the_frame_as_without_it() {
    let lit = |light: Value| {
        let mut v = base();
        set(&mut v, "/layers/2/lit", json!(true));
        set(&mut v, "/layers/2/color", json!(5));
        let mut lights =
            vec![json!({ "type": "ambient", "id": "amb", "color": 4, "strength": 0.4 })];
        if !light.is_null() {
            lights.push(light);
        }
        v["lights"] = Value::Array(lights);
        v
    };
    let point = json!({ "type": "point", "id": "lamp", "x": 135, "y": 240, "color": 4,
        "radius": 120, "intensity": 1.5, "start_s": 2.0, "end_s": 3.0, "fade_s": 0.5 });
    let amb = json!({ "type": "ambient", "id": "amb2", "color": 4, "strength": 0.5,
        "start_s": 2.0 });
    let (Some(mut with), Some(mut without), Some(mut always), Some(mut a2)) = (
        renderer(&lit(point.clone())),
        renderer(&lit(Value::Null)),
        renderer(&lit({
            let mut p = point.clone();
            for k in ["start_s", "end_s", "fade_s"] {
                p.as_object_mut().unwrap().remove(k);
            }
            p
        })),
        renderer(&lit(amb)),
    ) else {
        return;
    };
    assert!(
        cells(&mut with, 30) == cells(&mut without, 30),
        "point light on early"
    );
    assert!(
        cells(&mut with, 75) == cells(&mut always, 75),
        "point light off inside"
    );
    assert!(
        cells(&mut with, 100) == cells(&mut without, 100),
        "point light on late"
    );
    assert!(
        cells(&mut a2, 30) == cells(&mut without, 30),
        "ambient light on early"
    );
    assert!(
        cells(&mut a2, 90) != cells(&mut without, 90),
        "ambient light off inside"
    );
}
