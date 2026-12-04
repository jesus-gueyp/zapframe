//! `zapframe render` end to end on a scene without overlays (no HyperFrames needed).
//! Skips when this machine has no GPU adapter or no ffmpeg.

use std::process::Command;

#[test]
fn render_draft_without_overlays_verifies_and_is_deterministic() {
    let root = std::path::PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../..");
    let mut scene: serde_json::Value = serde_json::from_str(
        &std::fs::read_to_string(root.join("examples/scenes/m1-skeleton.json")).unwrap(),
    )
    .unwrap();
    scene["overlays"] = serde_json::json!([]);
    scene["canvas"]["duration_s"] = serde_json::json!(5.0);
    let dir = tempfile::tempdir().unwrap();
    let scene_path = dir.path().join("scene.json");
    std::fs::write(&scene_path, scene.to_string()).unwrap();

    let run = |out: &str| {
        let o = Command::new(env!("CARGO_BIN_EXE_zapframe"))
            .args(["--json", "render", "--profile", "draft", "--out"])
            .arg(dir.path().join(out))
            .arg(&scene_path)
            .output()
            .unwrap();
        let v: serde_json::Value = serde_json::from_slice(&o.stdout).unwrap();
        (o.status.code().unwrap(), v)
    };
    let (code, a) = run("a");
    if code != 0 {
        let c = a["errors"][0]["code"].as_str().unwrap_or("");
        if c == "render.no_adapter" || c == "export.ffmpeg_missing" {
            eprintln!("skipping: {c}");
            return;
        }
        panic!("render failed: {a}");
    }
    assert_eq!(a["data"]["frames"], 300);
    assert_eq!(a["data"]["verify"]["passed"], true);
    assert!(a["data"]["overlay_sha256"].is_null());
    let (_, b) = run("b");
    assert_eq!(a["data"]["frames_blake3"], b["data"]["frames_blake3"]);
}
