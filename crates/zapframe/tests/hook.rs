//! `zapframe hook-report` end to end on a synthetic MP4. Skips without ffmpeg.

use std::path::Path;
use std::process::Command;

fn run(args: &[&std::ffi::OsStr]) -> (i32, serde_json::Value) {
    let o = Command::new(env!("CARGO_BIN_EXE_zapframe"))
        .arg("--json")
        .args(args)
        .output()
        .unwrap();
    (
        o.status.code().unwrap(),
        serde_json::from_slice(&o.stdout).unwrap(),
    )
}

fn video(dir: &Path) -> Option<std::path::PathBuf> {
    let Ok(ffmpeg) = zf_export::find_ffmpeg() else {
        eprintln!("skipping: no ffmpeg");
        return None;
    };
    let out = dir.join("v.mp4");
    let ok = Command::new(ffmpeg)
        .args(["-v", "error", "-y", "-f", "lavfi", "-i"])
        .arg("testsrc2=s=1080x1920:r=60:d=2")
        .args(["-c:v", "libx264", "-pix_fmt", "yuv420p"])
        .arg(&out)
        .status()
        .unwrap()
        .success();
    ok.then_some(out)
}

#[test]
fn hook_report_with_scene() {
    let dir = tempfile::tempdir().unwrap();
    let Some(v) = video(dir.path()) else { return };
    let scene =
        Path::new(env!("CARGO_MANIFEST_DIR")).join("../../examples/scenes/m1-skeleton.json");
    let (code, e) = run(&[
        "hook-report".as_ref(),
        v.as_os_str(),
        "--scene".as_ref(),
        scene.as_os_str(),
    ]);
    assert_eq!(code, 0, "{e}");
    assert_eq!(e["ok"], true);
    let d = &e["data"];
    assert!(d["measured_score"].as_f64().unwrap() > 0.0);
    assert!(d["first_change_s"].as_f64().unwrap() <= 0.3);
    assert_eq!(d["text"]["id"], "message");
    assert!(d["sound_dbfs"].is_null());
    assert!(d["notes"].is_array());
}

#[test]
fn hook_report_without_scene_works() {
    let dir = tempfile::tempdir().unwrap();
    let Some(v) = video(dir.path()) else { return };
    let (code, e) = run(&["hook-report".as_ref(), v.as_os_str()]);
    assert_eq!(code, 0, "{e}");
    assert!(e["data"]["text"].is_null());
}

#[test]
fn missing_video_exits_1() {
    let (code, e) = run(&["hook-report".as_ref(), "/nonexistent/x.mp4".as_ref()]);
    assert_eq!(code, 1);
    assert_eq!(e["ok"], false);
    assert_eq!(e["errors"][0]["code"], "hook.video_missing");
}
