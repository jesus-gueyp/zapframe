//! `zapframe sprite preview` and `sprite check` end to end.

use serde_json::{Value, json};
use std::path::{Path, PathBuf};
use std::process::Command;

fn zapframe(args: &[&std::ffi::OsStr]) -> (i32, Value) {
    let o = Command::new(env!("CARGO_BIN_EXE_zapframe"))
        .arg("--json")
        .args(args)
        .output()
        .expect("run zapframe");
    let v = serde_json::from_slice(&o.stdout).unwrap_or(Value::Null);
    (o.status.code().expect("exit code"), v)
}

fn fixture() -> Value {
    let p = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("../../examples/scenes/test/sprite-dsl.json");
    serde_json::from_str(&std::fs::read_to_string(p).unwrap()).unwrap()
}

fn write(dir: &Path, v: &Value) -> PathBuf {
    let p = dir.join("scene.json");
    std::fs::write(&p, v.to_string()).unwrap();
    p
}

fn os(s: &str) -> &std::ffi::OsStr {
    s.as_ref()
}

fn png_size(p: &Path) -> (u32, u32) {
    let d = png::Decoder::new(std::io::BufReader::new(std::fs::File::open(p).unwrap()));
    let info = d.read_info().unwrap();
    (info.info().width, info.info().height)
}

#[test]
fn preview_writes_a_contact_sheet_of_the_expected_size() {
    let dir = tempfile::tempdir().unwrap();
    let scene = write(dir.path(), &fixture());
    let out = dir.path().join("sheet.png");
    let (code, v) = zapframe(&[
        os("sprite"),
        os("preview"),
        scene.as_os_str(),
        os("--sprite"),
        os("robot"),
        os("--out"),
        out.as_os_str(),
        os("--scale"),
        os("5"),
    ]);
    assert_eq!(code, 0, "{v}");
    // robot: 5 columns mirrored with a centre column = 9, +2 for the outline = 11; 8 rows + 2 = 10.
    assert_eq!(v["data"]["width"], 11);
    assert_eq!(v["data"]["height"], 10);
    assert_eq!(v["data"]["panels"], json!(["silhouette", "dark", "light"]));
    assert_eq!(v["data"]["breath_frames"], 0);
    // Three panels (no lights), each (cells + 2 * 2 margin) * scale.
    assert_eq!(png_size(&out), (3 * (11 + 4) * 5, (10 + 4) * 5));
}

#[test]
fn preview_unknown_sprite_lists_the_known_ones() {
    let dir = tempfile::tempdir().unwrap();
    let scene = write(dir.path(), &fixture());
    let out = dir.path().join("sheet.png");
    let (code, v) = zapframe(&[
        os("sprite"),
        os("preview"),
        scene.as_os_str(),
        os("--sprite"),
        os("nope"),
        os("--out"),
        out.as_os_str(),
    ]);
    assert_eq!(code, 1);
    assert_eq!(v["errors"][0]["code"], "sprite.unknown");
    assert!(v["errors"][0]["hint"].as_str().unwrap().contains("robot"));
    assert!(!out.exists());
}

#[test]
fn check_reports_orphans_as_warnings() {
    let dir = tempfile::tempdir().unwrap();
    let mut scene = fixture();
    // A lone pixel in the corner: nothing of its colour group touches it.
    scene["sprites"][0]["grid"][0] = json!("e..ss");
    let scene = write(dir.path(), &scene);
    let (code, v) = zapframe(&[os("sprite"), os("check"), scene.as_os_str()]);
    assert_eq!(code, 0, "{v}");
    assert_eq!(v["ok"], true);
    let w = v["warnings"].as_array().unwrap();
    let orphan = w
        .iter()
        .find(|w| w["code"] == "sprite.check.orphan_pixels")
        .expect("orphan warning");
    assert_eq!(orphan["path"], "/sprites/0");
    assert_eq!(v["data"]["sprites"][0]["orphans"][0], json!([1, 1]));
}

#[test]
fn check_of_a_clean_sprite_has_no_warnings_and_an_invalid_one_exits_1() {
    let dir = tempfile::tempdir().unwrap();
    let scene = write(dir.path(), &fixture());
    let (code, v) = zapframe(&[
        os("sprite"),
        os("check"),
        scene.as_os_str(),
        os("--sprite"),
        os("robot"),
    ]);
    assert_eq!(code, 0, "{v}");
    assert_eq!(v["warnings"], json!([]));
    assert_eq!(v["data"]["sprites"][0]["anchors"]["foot"], json!([5, 8]));

    let mut bad = fixture();
    bad["sprites"][0]["anchors"]["foot"] = json!([99, 0]);
    let scene = write(dir.path(), &bad);
    let (code, v) = zapframe(&[os("sprite"), os("check"), scene.as_os_str()]);
    assert_eq!(code, 1);
    assert_eq!(v["errors"][0]["code"], "scene.sprite.anchor_range");
    assert_eq!(v["errors"][0]["path"], "/sprites/0/anchors/foot");
}

fn parts_fixture() -> Value {
    let p = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("../../examples/scenes/test/sprite-parts.json");
    serde_json::from_str(&std::fs::read_to_string(p).unwrap()).unwrap()
}

fn preview(dir: &Path, scene: &Value) -> (i32, Value, PathBuf) {
    let scene = write(dir, scene);
    let out = dir.join("sheet.png");
    let (code, v) = zapframe(&[
        os("sprite"),
        os("preview"),
        scene.as_os_str(),
        os("--sprite"),
        os("cat"),
        os("--out"),
        out.as_os_str(),
        os("--scale"),
        os("4"),
    ]);
    (code, v, out)
}

#[test]
fn parts_fixture_checks_clean_and_previews_with_a_silhouette_panel() {
    let dir = tempfile::tempdir().unwrap();
    let (code, v, out) = preview(dir.path(), &parts_fixture());
    assert_eq!(code, 0, "{v}");
    // 17x18 parts bounding box + 2 outline = 19x20; the fixture has no lights.
    assert_eq!(
        (v["data"]["width"].as_u64(), v["data"]["height"].as_u64()),
        (Some(19), Some(20))
    );
    assert_eq!(v["data"]["panels"], json!(["silhouette", "dark", "light"]));
    // The breath of the instance needs margin for its displacement: 1 px amplitude -> margin 2.
    assert_eq!(png_size(&out), (3 * (19 + 4) * 4, (20 + 4) * 4));
    let scene = write(dir.path(), &parts_fixture());
    let (code, v) = zapframe(&[os("sprite"), os("check"), scene.as_os_str()]);
    assert_eq!(code, 0, "{v}");
    // Eyes and nose are `details`: no orphan warnings.
    assert_eq!(v["warnings"], json!([]));
}

#[test]
fn lit_preview_has_a_breath_strip_and_the_same_size_panels() {
    let dir = tempfile::tempdir().unwrap();
    let mut scene = parts_fixture();
    scene["lights"] = json!([
        { "type": "ambient", "id": "amb", "color": "#8c88a0", "strength": 0.4 },
        { "type": "directional", "id": "key", "dir": [0.5, -0.4, 0.8], "color": "#ffe070", "strength": 0.8 }
    ]);
    let (code, v, out) = preview(dir.path(), &scene);
    assert_eq!(code, 0, "{v}");
    if v["warnings"]
        .as_array()
        .unwrap()
        .iter()
        .any(|w| w["code"] == "sprite.preview.lit_unavailable")
    {
        eprintln!("skipping: no GPU adapter for the lit panel");
        return;
    }
    assert_eq!(
        v["data"]["panels"],
        json!(["silhouette", "dark", "light", "lit"])
    );
    assert_eq!(v["data"]["breath_frames"], 4);
    // 4 panels over 2 rows, all (cells + 2 * margin) * scale.
    assert_eq!(png_size(&out), (4 * (19 + 4) * 4, 2 * (20 + 4) * 4));
}

#[test]
fn lit_preview_works_with_a_full_64_colour_palette() {
    let dir = tempfile::tempdir().unwrap();
    let mut scene = parts_fixture();
    scene["lights"] = json!([
        { "type": "ambient", "id": "amb", "color": "#8c88a0", "strength": 0.4 },
        { "type": "directional", "id": "key", "dir": [0.5, -0.4, 0.8], "color": "#ffe070", "strength": 0.8 }
    ]);
    // Pad the palette to the 64-colour maximum with distinct colours nothing uses.
    let pal = scene["palette"].as_array_mut().unwrap();
    let mut n = 0u32;
    while pal.len() < 64 {
        let c = json!(format!(
            "#{:02x}{:02x}{:02x}",
            3 + n * 4,
            200 - n * 3,
            17 + n * 2
        ));
        if !pal.contains(&c) {
            pal.push(c);
        }
        n += 1;
    }
    let (code, v, out) = preview(dir.path(), &scene);
    assert_eq!(code, 0, "{v}");
    let codes: Vec<&str> = v["warnings"]
        .as_array()
        .unwrap()
        .iter()
        .filter_map(|w| w["code"].as_str())
        .collect();
    if codes.contains(&"sprite.preview.lit_unavailable") && !v.to_string().contains("palette") {
        eprintln!("skipping: no GPU adapter for the lit panel");
        return;
    }
    assert_eq!(
        v["data"]["panels"],
        json!(["silhouette", "dark", "light", "lit"]),
        "{v}"
    );
    assert_eq!(png_size(&out), (4 * (19 + 4) * 4, 2 * (20 + 4) * 4));
}

#[test]
fn breath_rows_count_the_authored_grid_when_there_is_an_outline() {
    use zf_render::{FRAME_BYTES, OUT_W, Renderer};
    // One column, rows a b c d (palette 1..4) with an outline (palette 0): final rows are
    // outline, a, b, c, d, outline. `rows: [1, 2]` means b and c, authored rows 1 and 2.
    let scene = r##"{
  "version": 0, "name": "breath", "seed": 1,
  "canvas": { "internal_w": 270, "internal_h": 480, "scale": 4, "fps": 60, "duration_s": 5 },
  "palette": ["#000000", "#ff0000", "#00ff00", "#0000ff", "#ffff00"],
  "layers": [ { "type": "sprite_instance", "id": "s", "sprite": "s", "x": 10, "y": 100,
                 "anchor": "top_left",
                 "breath": { "rows": [1, 2], "amplitude_px": 2, "period_s": 1.0 } } ],
  "sprites": [ { "id": "s", "legend": { "a": 1, "b": 2, "c": 3, "d": 4 },
                  "outline": { "color": 0 }, "grid": ["a", "b", "c", "d"] } ]
}"##;
    let scene = zf_scene::parse_str(scene).expect("parses").data;
    let mut r = match Renderer::new(&scene) {
        Ok(r) => r,
        Err(i) if i.iter().any(|i| i.code == "render.no_adapter") => {
            eprintln!("skipping: no GPU adapter");
            return;
        }
        Err(i) => panic!("{i:?}"),
    };
    let mut frame = vec![0u8; FRAME_BYTES];
    let pal: [[u8; 3]; 5] = [
        [0, 0, 0],
        [255, 0, 0],
        [0, 255, 0],
        [0, 0, 255],
        [255, 255, 0],
    ];
    let column = |frame: &[u8]| -> Vec<[u8; 3]> {
        (0..6)
            .map(|row| {
                let at = (((100 + row) * 4 + 2) * OUT_W as usize + 11 * 4 + 2) * 4;
                [frame[at], frame[at + 1], frame[at + 2]]
            })
            .collect()
    };
    r.render_frame(0, &mut frame).unwrap();
    assert_eq!(
        column(&frame),
        [0, 1, 2, 3, 4, 0].map(|i| pal[i]),
        "rest pose"
    );
    // Frame 30: full displacement 2. The moving block (final rows 2..=3 = b, c) goes up 2 and
    // the rows it vacates repeat its last row; the outline rows outside the range stay.
    r.render_frame(30, &mut frame).unwrap();
    assert_eq!(column(&frame), [2, 3, 3, 3, 4, 0].map(|i| pal[i]), "peak");
}

#[test]
fn preview_adds_a_panel_per_part_variant() {
    let dir = tempfile::tempdir().unwrap();
    let mut scene = parts_fixture();
    let head = scene["sprites"][0]["parts"][1].clone();
    let rows = head["grid"].as_array().unwrap().clone();
    // Same size as the head, with the pupils (`e`) replaced by fur (`o`).
    let closed: Vec<String> = rows
        .iter()
        .map(|r| r.as_str().unwrap().replace('e', "o"))
        .collect();
    scene["sprites"][0]["parts"][1]["variants"] = json!([
        { "id": "eyes_closed", "grid": closed },
        { "id": "same", "grid": rows }
    ]);
    let (code, v, out) = preview(dir.path(), &scene);
    assert_eq!(code, 0, "{v}");
    assert_eq!(
        v["data"]["variant_panels"],
        json!(["head.eyes_closed", "head.same"])
    );
    // The second row holds the two variant panels, each as large as a dark panel.
    let (cell_w, cell_h) = ((19 + 4) * 4, (20 + 4) * 4);
    assert_eq!(png_size(&out), (3 * cell_w, 2 * cell_h));
    // A sprite without variants keeps its sheet and an empty list.
    let (code, v, _) = preview(dir.path(), &parts_fixture());
    assert_eq!(code, 0, "{v}");
    assert_eq!(v["data"]["variant_panels"], json!([]));
}

/// Regression: back hair attached to the `body` bone shows twice when the head turns.
#[test]
fn check_flags_back_hair_on_the_body_bone_and_its_uncovering_at_the_head_turn() {
    let p = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("../zf-sprite/tests/fixtures/back-hair-on-body.json");
    let (code, v) = zapframe(&[os("sprite"), os("check"), p.as_os_str()]);
    assert_eq!(code, 0, "{v}");
    let w: Vec<(String, String)> = v["warnings"]
        .as_array()
        .unwrap()
        .iter()
        .map(|w| {
            assert!(!w["hint"].as_str().unwrap().is_empty());
            (
                w["code"].as_str().unwrap().to_string(),
                w["path"].as_str().unwrap().to_string(),
            )
        })
        .collect();
    for want in [
        ("sprite.check.part_off_bone", "/sprites/0/bones/2/parent"),
        (
            "sprite.check.part_uncovered",
            "/layers/1/keyframes/0/keys/1",
        ),
    ] {
        assert!(
            w.iter().any(|(c, p)| (c.as_str(), p.as_str()) == want),
            "{want:?} in {w:?}"
        );
    }
    let msg = v["warnings"]
        .as_array()
        .unwrap()
        .iter()
        .find(|w| w["code"] == "sprite.check.part_uncovered")
        .unwrap()["message"]
        .as_str()
        .unwrap()
        .to_string();
    assert!(msg.starts_with("instance `girl`:"), "{msg}");
}

#[test]
fn the_painterly_example_validates_and_every_sprite_checks_clean() {
    let p =
        PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../examples/scenes/test/painterly.json");
    let (code, v) = zapframe(&[os("validate"), p.as_os_str()]);
    assert_eq!(code, 0, "{v}");
    let (code, v) = zapframe(&[os("sprite"), os("check"), p.as_os_str()]);
    assert_eq!(code, 0, "{v}");
    assert_eq!(v["warnings"], json!([]), "{v}");
    let scene: Value = serde_json::from_str(&std::fs::read_to_string(&p).unwrap()).unwrap();
    let sky = &scene["sprites"][0];
    assert_eq!(
        sky["size"],
        json!([540, 620]),
        "a full-width painted backdrop"
    );
    assert!(sky.get("grid").is_none(), "painted from fills alone");
}
