//! `zapframe sprite import` end to end, with small synthetic references generated here.

use image::{Rgb, RgbImage, Rgba, RgbaImage};
use serde_json::{Value, json};
use std::path::{Path, PathBuf};
use std::process::Command;

const PALETTE: [&str; 8] = [
    "#101018", "#7a1c1c", "#c03030", "#f08080", "#1c3c9c", "#f0f0f0", "#30a040", "#e0c030",
];

fn zapframe(args: &[&std::ffi::OsStr]) -> (i32, Value) {
    let o = Command::new(env!("CARGO_BIN_EXE_zapframe"))
        .arg("--json")
        .args(args)
        .output()
        .expect("run zapframe");
    let v = serde_json::from_slice(&o.stdout).unwrap_or(Value::Null);
    (o.status.code().expect("exit code"), v)
}

fn scene(dir: &Path) -> PathBuf {
    let v = json!({
        "version": 0,
        "name": "import-test",
        "canvas": { "internal_w": 270, "internal_h": 480, "scale": 4, "fps": 30, "duration_s": 2.0 },
        "seed": 1,
        "palette": PALETTE,
        "layers": [
            { "type": "rect", "id": "ground", "x0": 0, "y0": 0, "x1": 270, "y1": 480, "color": 0 }
        ]
    });
    let p = dir.join("scene.json");
    std::fs::write(&p, v.to_string()).unwrap();
    p
}

/// A red disc (radius 40 in a 120 px square, lighter to the right) on white, with a blue
/// horizontal band across its upper third.
fn disc() -> RgbImage {
    RgbImage::from_fn(120, 120, |x, y| {
        let (dx, dy) = (x as f64 - 60.0, y as f64 - 60.0);
        if dx * dx + dy * dy > 1600.0 {
            Rgb([255, 255, 255])
        } else if (35..50).contains(&y) {
            Rgb([30, 60, 160])
        } else {
            let t = (x as f64 - 20.0) / 80.0;
            Rgb([
                (120.0 + 120.0 * t) as u8,
                (30.0 + 100.0 * t) as u8,
                (30.0 + 100.0 * t) as u8,
            ])
        }
    })
}

struct Run {
    code: i32,
    v: Value,
    sprite: Value,
}

fn import_args(dir: &Path, image: &Path, extra: &[&str]) -> (PathBuf, Run) {
    let scene = scene(dir);
    let out = dir.join("sprite.json");
    let mut args: Vec<&std::ffi::OsStr> = vec![
        "sprite".as_ref(),
        "import".as_ref(),
        image.as_os_str(),
        "--scene".as_ref(),
        scene.as_os_str(),
        "--out".as_ref(),
        out.as_os_str(),
    ];
    args.extend(extra.iter().map(|s| std::ffi::OsStr::new(*s)));
    let (code, v) = zapframe(&args);
    let sprite = std::fs::read_to_string(&out)
        .ok()
        .and_then(|t| serde_json::from_str(&t).ok())
        .unwrap_or(Value::Null);
    (scene, Run { code, v, sprite })
}

fn save_png(dir: &Path, img: &RgbImage) -> PathBuf {
    let p = dir.join("ref.png");
    img.save(&p).unwrap();
    p
}

fn grid(s: &Value) -> Vec<String> {
    s["grid"]
        .as_array()
        .unwrap()
        .iter()
        .map(|r| r.as_str().unwrap().to_string())
        .collect()
}

#[test]
fn removes_the_background_and_matches_the_target_height() {
    let dir = tempfile::tempdir().unwrap();
    let img = save_png(dir.path(), &disc());
    let (_, r) = import_args(dir.path(), &img, &["--height", "20", "--outline", "none"]);
    assert_eq!(r.code, 0, "{}", r.v);
    assert_eq!(r.v["data"]["background"], "flood");
    let g = grid(&r.sprite);
    assert_eq!(g.len(), 20);
    assert!(
        (19..=21).contains(&g[0].len()),
        "disc is about as wide as tall"
    );
    // The corners are background, the middle is subject.
    assert_eq!(g[0].chars().next(), Some('.'));
    assert_eq!(g[19].chars().last(), Some('.'));
    assert_ne!(g[10].chars().nth(10), Some('.'));
    assert_eq!(r.sprite["legend"]["."], Value::Null);
}

#[test]
fn every_colour_comes_from_the_palette_and_the_result_passes_check() {
    let dir = tempfile::tempdir().unwrap();
    let img = save_png(dir.path(), &disc());
    let (scene_path, r) = import_args(dir.path(), &img, &["--height", "24"]);
    assert_eq!(r.code, 0, "{}", r.v);
    for (k, val) in r.sprite["legend"].as_object().unwrap() {
        if k != "." {
            assert!(val.as_u64().unwrap() < PALETTE.len() as u64, "{k}: {val}");
        }
    }
    // The white background is never mapped to the near-white palette entry (5).
    assert!(
        !r.v["data"]["colors"]
            .as_array()
            .unwrap()
            .contains(&json!(5))
    );
    // Outline auto: a palette colour darker than the darkest subject colour.
    assert_eq!(r.sprite["outline"]["color"], 0);
    assert_eq!(r.v["data"]["height"], 26);

    // Paste into a scene copy and run the real QA commands on it.
    let mut s: Value =
        serde_json::from_str(&std::fs::read_to_string(&scene_path).unwrap()).unwrap();
    s["sprites"] = json!([r.sprite]);
    s["layers"].as_array_mut().unwrap().push(json!(
        { "type": "sprite_instance", "id": "disc", "sprite": "ref", "x": 100, "y": 200, "anchor": "bottom_left" }
    ));
    let pasted = dir.path().join("pasted.json");
    std::fs::write(&pasted, s.to_string()).unwrap();
    let (code, v) = zapframe(&["sprite".as_ref(), "check".as_ref(), pasted.as_os_str()]);
    assert_eq!(code, 0, "{v}");
}

#[test]
fn the_default_id_comes_from_the_file_name_and_id_overrides_it() {
    let dir = tempfile::tempdir().unwrap();
    let img = save_png(dir.path(), &disc());
    let (_, r) = import_args(dir.path(), &img, &["--height", "12"]);
    assert_eq!(r.sprite["id"], "ref");
    let (_, r) = import_args(dir.path(), &img, &["--height", "12", "--id", "ball"]);
    assert_eq!(r.sprite["id"], "ball");
}

#[test]
fn output_is_deterministic() {
    let dir = tempfile::tempdir().unwrap();
    let img = save_png(dir.path(), &disc());
    let args = ["--height", "30", "--materials", "--colors", "4"];
    let (_, a) = import_args(dir.path(), &img, &args);
    let first = std::fs::read(dir.path().join("sprite.json")).unwrap();
    let (_, b) = import_args(dir.path(), &img, &args);
    let second = std::fs::read(dir.path().join("sprite.json")).unwrap();
    assert_eq!(a.code, 0);
    assert_eq!(b.code, 0);
    assert_eq!(first, second);
    assert_eq!(a.v["data"], b.v["data"]);
}

#[test]
fn materials_are_ramps_sorted_dark_to_light() {
    let dir = tempfile::tempdir().unwrap();
    let img = save_png(dir.path(), &disc());
    let (_, r) = import_args(
        dir.path(),
        &img,
        &["--height", "30", "--materials", "--outline", "none"],
    );
    assert_eq!(r.code, 0, "{}", r.v);
    let mats = r.sprite["materials"].as_object().unwrap();
    assert!(
        mats.len() >= 2,
        "reds and blue are separate materials: {mats:?}"
    );
    let lum = |i: u64| {
        let h = PALETTE[i as usize];
        let c = |k: usize| f64::from(u8::from_str_radix(&h[1 + 2 * k..3 + 2 * k], 16).unwrap());
        0.2126 * c(0) + 0.7152 * c(1) + 0.0722 * c(2)
    };
    let mut ramps = 0;
    for (name, m) in mats {
        let ramp: Vec<u64> = m["ramp"]
            .as_array()
            .unwrap()
            .iter()
            .map(|v| v.as_u64().unwrap())
            .collect();
        if ramp.len() >= 2 {
            ramps += 1;
        }
        assert!(
            ramp.windows(2).all(|w| lum(w[0]) <= lum(w[1])),
            "{name}: {ramp:?} not dark to light"
        );
    }
    assert!(ramps >= 1, "the reds form a ramp of 2 or more shades");
    // The legend refers to `material.shade`, never to bare indices.
    for (k, val) in r.sprite["legend"].as_object().unwrap() {
        if k != "." {
            let s = val.as_str().unwrap();
            let (m, shade) = s.split_once('.').unwrap();
            assert!(mats[m]["ramp"].as_array().unwrap().len() > shade.parse::<usize>().unwrap());
        }
    }
    assert!(!r.v["data"]["materials"].as_array().unwrap().is_empty());
}

#[test]
fn colors_limits_the_number_of_colours() {
    let dir = tempfile::tempdir().unwrap();
    let img = save_png(dir.path(), &disc());
    let (_, r) = import_args(
        dir.path(),
        &img,
        &["--height", "30", "--outline", "none", "--colors", "2"],
    );
    assert_eq!(r.code, 0, "{}", r.v);
    assert!(r.v["data"]["colors"].as_array().unwrap().len() <= 2);
}

#[test]
fn facing_left_mirrors_the_result() {
    let dir = tempfile::tempdir().unwrap();
    // A lopsided shape: a red bar with a blue block on its left end.
    let img = RgbImage::from_fn(100, 40, |x, y| match (x, y) {
        (10..20, 10..30) => Rgb([30, 60, 160]),
        (10..90, 10..30) => Rgb([192, 48, 48]),
        _ => Rgb([255, 255, 255]),
    });
    let p = save_png(dir.path(), &img);
    let args = ["--height", "10", "--outline", "none"];
    let (_, right) = import_args(
        dir.path(),
        &p,
        &[&args[..], &["--facing", "right"]].concat(),
    );
    let (_, left) = import_args(dir.path(), &p, &[&args[..], &["--facing", "left"]].concat());
    assert_eq!(right.code, 0, "{}", right.v);
    assert_eq!(left.v["data"]["flipped"], true);
    let (gr, gl) = (grid(&right.sprite), grid(&left.sprite));
    let mirrored: Vec<String> = gr.iter().map(|r| r.chars().rev().collect()).collect();
    assert_eq!(gl, mirrored);
    assert_ne!(gl, gr);
}

#[test]
fn jpeg_input_works() {
    let dir = tempfile::tempdir().unwrap();
    let p = dir.path().join("ref.jpg");
    disc().save(&p).unwrap();
    let (_, r) = import_args(dir.path(), &p, &["--height", "20", "--outline", "none"]);
    assert_eq!(r.code, 0, "{}", r.v);
    assert_eq!(r.v["data"]["background"], "flood");
    assert_eq!(grid(&r.sprite).len(), 20);
    assert_eq!(grid(&r.sprite)[0].chars().next(), Some('.'));
}

#[test]
fn alpha_is_used_when_the_image_has_transparency() {
    let dir = tempfile::tempdir().unwrap();
    // A white square on a transparent ground: flood fill would remove it, alpha keeps it.
    let img = RgbaImage::from_fn(60, 60, |x, y| {
        if (10..50).contains(&x) && (10..50).contains(&y) {
            Rgba([255, 255, 255, 255])
        } else {
            Rgba([255, 255, 255, 0])
        }
    });
    let p = dir.path().join("ref.png");
    img.save(&p).unwrap();
    let (_, r) = import_args(dir.path(), &p, &["--height", "8", "--outline", "none"]);
    assert_eq!(r.code, 0, "{}", r.v);
    assert_eq!(r.v["data"]["background"], "alpha");
    assert_eq!(r.v["data"]["colors"], json!([5]));
    assert_eq!(grid(&r.sprite).len(), 8);
    assert!(grid(&r.sprite).iter().all(|row| !row.contains('.')));
}

#[test]
fn bg_key_removes_that_colour_and_none_keeps_everything() {
    let dir = tempfile::tempdir().unwrap();
    // A green ground with a red square that touches the border (flood fill from the border would
    // still find the green; the key must too) and an enclosed green hole.
    let img = RgbImage::from_fn(60, 60, |x, y| {
        if (0..30).contains(&x) && (0..60).contains(&y) {
            if (10..14).contains(&x) && (10..14).contains(&y) {
                Rgb([40, 160, 64])
            } else {
                Rgb([192, 48, 48])
            }
        } else {
            Rgb([40, 160, 64])
        }
    });
    let p = save_png(dir.path(), &img);
    let (_, keyed) = import_args(
        dir.path(),
        &p,
        &["--height", "12", "--outline", "none", "--bg", "#28a040"],
    );
    assert_eq!(keyed.code, 0, "{}", keyed.v);
    assert_eq!(keyed.v["data"]["background"], "key");
    assert_eq!(keyed.v["data"]["colors"], json!([2]));
    let (_, none) = import_args(
        dir.path(),
        &p,
        &["--height", "12", "--outline", "none", "--bg", "none"],
    );
    assert_eq!(none.v["data"]["background"], "none");
    assert!(
        none.v["data"]["colors"]
            .as_array()
            .unwrap()
            .contains(&json!(6))
    );
    assert!(grid(&none.sprite).iter().all(|row| !row.contains('.')));
}

#[test]
fn interior_orphans_are_removed() {
    let dir = tempfile::tempdir().unwrap();
    // A big red square with a 1-cell yellow speck in the middle once pixelized (4 px per cell).
    let img = RgbImage::from_fn(80, 80, |x, y| {
        if (40..44).contains(&x) && (40..44).contains(&y) {
            Rgb([224, 192, 48])
        } else if (8..72).contains(&x) && (8..72).contains(&y) {
            Rgb([192, 48, 48])
        } else {
            Rgb([255, 255, 255])
        }
    });
    let p = save_png(dir.path(), &img);
    let (_, r) = import_args(dir.path(), &p, &["--height", "16", "--outline", "none"]);
    assert_eq!(r.code, 0, "{}", r.v);
    // Source 4 px = 1 cell at 64 px -> 16 cells: the speck is exactly one cell and gets absorbed.
    assert_eq!(r.v["data"]["colors"], json!([2]), "{}", r.sprite);
    assert!(r.v["data"]["cleaned"].as_u64().unwrap() >= 1);
}

#[test]
fn preview_writes_a_comparison_png() {
    let dir = tempfile::tempdir().unwrap();
    let img = save_png(dir.path(), &disc());
    let prev = dir.path().join("cmp.png");
    let (_, r) = import_args(
        dir.path(),
        &img,
        &["--height", "20", "--preview", prev.to_str().unwrap()],
    );
    assert_eq!(r.code, 0, "{}", r.v);
    let d = png::Decoder::new(std::io::BufReader::new(std::fs::File::open(&prev).unwrap()));
    let info = d.read_info().unwrap();
    // 22 cells at the largest scale (16): the panels are 352 px tall, reference and result side by side.
    assert_eq!(info.info().height, 22 * 16);
    assert!(info.info().width > 2 * 20 * 16);
}

#[test]
fn bad_input_is_reported_with_a_hint() {
    let dir = tempfile::tempdir().unwrap();
    let img = save_png(dir.path(), &disc());
    for extra in [
        vec!["--height", "20", "--bg", "blue"],
        vec!["--height", "0"],
        vec!["--height", "20", "--colors", "0"],
        vec!["--height", "20", "--outline", "99"],
    ] {
        let (_, r) = import_args(dir.path(), &img, &extra);
        assert_ne!(r.code, 0, "{extra:?}");
        assert_eq!(r.v["ok"], false);
        assert!(!r.v["errors"][0]["hint"].as_str().unwrap().is_empty());
    }
    let (_, r) = import_args(
        dir.path(),
        &dir.path().join("missing.png"),
        &["--height", "9"],
    );
    assert_ne!(r.code, 0);
    assert_eq!(r.v["errors"][0]["code"], "sprite.import.io");
    let junk = dir.path().join("junk.png");
    std::fs::write(&junk, b"not an image").unwrap();
    let (_, r) = import_args(dir.path(), &junk, &["--height", "9"]);
    assert_eq!(r.v["errors"][0]["code"], "sprite.import.image");
    let white = save_png(
        dir.path(),
        &RgbImage::from_pixel(20, 20, Rgb([255, 255, 255])),
    );
    let (_, r) = import_args(dir.path(), &white, &["--height", "9"]);
    assert_eq!(r.v["errors"][0]["code"], "sprite.import.empty");
}

/// Golden hashes of `sprite import` output, taken before video references shared its pipeline:
/// the file bytes for the disc reference must not change.
#[test]
fn import_output_is_unchanged_by_the_shared_palette_pipeline() {
    let dir = tempfile::tempdir().unwrap();
    let img = save_png(dir.path(), &disc());
    let cases: [(&[&str], &str); 3] = [
        (
            &["--height", "24"],
            "cdfe88d7a3ca28ea8807e1c53027798bdf02462d16d2d2a13cd26f054ba2de1c",
        ),
        (
            &["--height", "24", "--materials"],
            "a10447932ed3a058abd49456e984e3e2f6282779168f469bf6978521a223b29a",
        ),
        (
            &[
                "--height", "16", "--colors", "3", "--facing", "left", "--bg", "none",
            ],
            "ebab35006a672958f0dc75804c4aa98700803db20aa2bb43b1df21d62e52214a",
        ),
    ];
    for (args, want) in cases {
        let (_, r) = import_args(dir.path(), &img, args);
        assert_eq!(r.code, 0, "{}", r.v);
        let bytes = std::fs::read(dir.path().join("sprite.json")).unwrap();
        let got = blake3::hash(&bytes).to_hex().to_string();
        assert_eq!(got, want, "{args:?}");
    }
}

/// A 540x960 landscape: a sky gradient over green hills, every pixel a full-screen backdrop.
fn landscape(w: u32, h: u32) -> RgbImage {
    RgbImage::from_fn(w, h, |x, y| {
        let hill = h as f64 * 0.6 + 40.0 * (x as f64 / 60.0).sin();
        if (y as f64) < hill {
            let t = y as f64 / hill;
            Rgb([(30.0 + 200.0 * t) as u8, (60.0 + 150.0 * t) as u8, 200])
        } else {
            Rgb([40, (120.0 + 60.0 * ((x + y) % 7) as f64 / 7.0) as u8, 50])
        }
    })
}

#[test]
fn imports_a_full_screen_background_up_to_960_cells_high() {
    let dir = tempfile::tempdir().unwrap();
    let img = save_png(dir.path(), &landscape(540, 960));
    let args = ["--height", "960", "--bg", "none", "--outline", "none"];
    let (_, a) = import_args(dir.path(), &img, &args);
    assert_eq!(a.code, 0, "{}", a.v);
    assert_eq!(a.v["data"]["width"], 540);
    assert_eq!(a.v["data"]["height"], 960);
    let g = grid(&a.sprite);
    assert_eq!(g.len(), 960);
    assert!(g.iter().all(|r| r.chars().count() == 540));
    let (_, b) = import_args(dir.path(), &img, &args);
    assert_eq!(a.sprite, b.sprite, "deterministic");

    // Over 960 cells high, or wider than the 540 px canvas, is refused with the limits in the hint.
    let (_, r) = import_args(dir.path(), &img, &["--height", "961", "--bg", "none"]);
    assert_eq!(r.v["errors"][0]["code"], "sprite.import.height");
    assert!(r.v["errors"][0]["hint"].as_str().unwrap().contains("960"));
    let wide = save_png(dir.path(), &landscape(600, 300));
    let (_, r) = import_args(dir.path(), &wide, &["--height", "300", "--bg", "none"]);
    assert_eq!(r.v["errors"][0]["code"], "sprite.import.width");
    assert!(r.v["errors"][0]["hint"].as_str().unwrap().contains("540"));
}
