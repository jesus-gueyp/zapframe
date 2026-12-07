//! `zapframe draft --no-preview` end to end: draft video, contact sheet and HyperFrames project.
//! Skips when this machine has no GPU adapter or no ffmpeg.

use std::path::{Path, PathBuf};
use std::process::Command;

/// The fixture scene (it has a text overlay over the whole clip) at `fps` and `duration_s`.
fn scene_file(dir: &Path, fps: u32, duration_s: f64) -> PathBuf {
    let root = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../..");
    let mut scene: serde_json::Value = serde_json::from_str(
        &std::fs::read_to_string(root.join("examples/scenes/m1-skeleton.json")).unwrap(),
    )
    .unwrap();
    scene["canvas"]["fps"] = serde_json::json!(fps);
    scene["canvas"]["duration_s"] = serde_json::json!(duration_s);
    for o in scene["overlays"].as_array_mut().unwrap() {
        o["start_s"] = serde_json::json!(0.0);
        o["end_s"] = serde_json::json!(duration_s);
    }
    let path = dir.join("scene.json");
    std::fs::write(&path, scene.to_string()).unwrap();
    path
}

fn run(args: &[&std::ffi::OsStr]) -> (i32, serde_json::Value) {
    let o = Command::new(env!("CARGO_BIN_EXE_zapframe"))
        .arg("--json")
        .args(args)
        .env_remove("T3CODE_THREAD_ID")
        .output()
        .unwrap();
    let v: serde_json::Value = serde_json::from_slice(&o.stdout).unwrap();
    (o.status.code().unwrap(), v)
}

fn skip(v: &serde_json::Value) -> bool {
    let c = v["errors"][0]["code"].as_str().unwrap_or("");
    let skip = c == "render.no_adapter" || c == "export.ffmpeg_missing";
    if skip {
        eprintln!("skipping: {c}");
    }
    skip
}

#[test]
fn draft_of_a_window_writes_a_60fps_video_contact_sheet_and_project() {
    let dir = tempfile::tempdir().unwrap();
    let scene = scene_file(dir.path(), 30, 5.0);
    let out = dir.path().join("out");
    let (code, v) = run(&[
        "draft".as_ref(),
        scene.as_os_str(),
        "--out".as_ref(),
        out.as_os_str(),
        "--start".as_ref(),
        "1".as_ref(),
        "--end".as_ref(),
        "2.5".as_ref(),
        "--no-preview".as_ref(),
    ]);
    if skip(&v) {
        return;
    }
    assert_eq!(code, 0, "{v}");
    let d = &v["data"];
    // 1..2.5 s at 30 fps is 45 frames, delivered at 60 fps.
    assert_eq!(d["frames"], 45);
    assert_eq!(d["output_frames"], 90);
    assert_eq!(d["start_s"], 1.0);
    assert_eq!(d["end_s"], 2.5);
    assert!(d["preview"].is_null());
    assert_eq!(d["t3"], false);
    assert_eq!(d["verify"]["passed"], true);
    let project = out.join("m1-skeleton-draft");
    assert_eq!(Path::new(d["project_dir"].as_str().unwrap()), project);
    assert!(project.join("pixel.mp4").is_file());
    assert!(!project.join("pixel.mp4.partial").exists());
    let png = std::fs::read(project.join("contact.png")).unwrap();
    // PNG header: 3x2 tiles of 270x480.
    assert_eq!(&png[1..4], b"PNG");
    assert_eq!(u32::from_be_bytes(png[16..20].try_into().unwrap()), 810);
    assert_eq!(u32::from_be_bytes(png[20..24].try_into().unwrap()), 960);
    let html = std::fs::read_to_string(project.join("index.html")).unwrap();
    assert!(html.contains("src=\"pixel.mp4\""));
    assert!(html.contains("data-duration=\"1.5\""));
    assert!(html.contains("window.__timelines['draft'] = tl;"));
    // The overlay starts before the window: shown at once.
    assert!(
        html.contains("tl.set('#ov0', { opacity: 0.85 }, 0);"),
        "{html}"
    );
}

#[test]
fn draft_window_outside_the_clip_fails_with_a_code() {
    let dir = tempfile::tempdir().unwrap();
    let scene = scene_file(dir.path(), 60, 5.0);
    let out = dir.path().join("out");
    let (code, v) = run(&[
        "draft".as_ref(),
        scene.as_os_str(),
        "--out".as_ref(),
        out.as_os_str(),
        "--end".as_ref(),
        "6".as_ref(),
        "--no-preview".as_ref(),
    ]);
    assert_eq!(code, 1);
    assert_eq!(v["errors"][0]["code"], "draft.window");
}
