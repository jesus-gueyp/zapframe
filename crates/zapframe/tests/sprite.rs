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
    assert_eq!(v["data"]["panels"], json!(["dark", "light"]));
    // Two panels (no lights), each (cells + 2 * 2 margin) * scale.
    assert_eq!(png_size(&out), (2 * (11 + 4) * 5, (10 + 4) * 5));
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
