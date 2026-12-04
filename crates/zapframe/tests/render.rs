//! `zapframe render` end to end on a scene without overlays (no HyperFrames needed).
//! Skips when this machine has no GPU adapter or no ffmpeg.

use std::path::{Path, PathBuf};
use std::process::Command;

/// A short no-overlay scene file derived from the fixture, at `fps` and `duration_s`.
fn scene_file(dir: &Path, fps: u32, duration_s: f64) -> PathBuf {
    let root = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../..");
    let mut scene: serde_json::Value = serde_json::from_str(
        &std::fs::read_to_string(root.join("examples/scenes/m1-skeleton.json")).unwrap(),
    )
    .unwrap();
    scene["overlays"] = serde_json::json!([]);
    scene["canvas"]["fps"] = serde_json::json!(fps);
    scene["canvas"]["duration_s"] = serde_json::json!(duration_s);
    let path = dir.join("scene.json");
    std::fs::write(&path, scene.to_string()).unwrap();
    path
}

/// Run `zapframe --json <args>`; returns (exit code, envelope).
fn run(args: &[&std::ffi::OsStr], envs: &[(&str, &Path)]) -> (i32, serde_json::Value) {
    let mut cmd = Command::new(env!("CARGO_BIN_EXE_zapframe"));
    cmd.arg("--json").args(args);
    for (k, v) in envs {
        cmd.env(k, v);
    }
    let o = cmd.output().unwrap();
    let v: serde_json::Value = serde_json::from_slice(&o.stdout).unwrap();
    (o.status.code().unwrap(), v)
}

fn render_draft(scene: &Path, out: &Path, envs: &[(&str, &Path)]) -> (i32, serde_json::Value) {
    run(
        &[
            "render".as_ref(),
            "--profile".as_ref(),
            "draft".as_ref(),
            "--out".as_ref(),
            out.as_os_str(),
            scene.as_os_str(),
        ],
        envs,
    )
}

/// True (after a message) when the machine cannot render here.
fn skip(v: &serde_json::Value) -> bool {
    let c = v["errors"][0]["code"].as_str().unwrap_or("");
    let skip = c == "render.no_adapter" || c == "export.ffmpeg_missing";
    if skip {
        eprintln!("skipping: {c}");
    }
    skip
}

#[test]
fn render_draft_without_overlays_verifies_and_is_deterministic() {
    let dir = tempfile::tempdir().unwrap();
    let scene_path = scene_file(dir.path(), 60, 5.0);
    let (code, a) = render_draft(&scene_path, &dir.path().join("a"), &[]);
    if code != 0 {
        if skip(&a) {
            return;
        }
        panic!("render failed: {a}");
    }
    assert_eq!(a["data"]["frames"], 300);
    assert_eq!(a["data"]["output_frames"], 150);
    assert_eq!(a["data"]["verify"]["passed"], true);
    assert!(a["data"]["overlay_sha256"].is_null());
    let (_, b) = render_draft(&scene_path, &dir.path().join("b"), &[]);
    assert_eq!(a["data"]["frames_blake3"], b["data"]["frames_blake3"]);
    // No scratch left behind: no work dir, no partial MP4.
    let names: Vec<String> = std::fs::read_dir(dir.path().join("a"))
        .unwrap()
        .map(|e| e.unwrap().file_name().to_string_lossy().into_owned())
        .collect();
    assert!(
        names
            .iter()
            .all(|n| !n.starts_with(".work-") && !n.ends_with(".partial")),
        "{names:?}"
    );
}

#[test]
fn render_draft_of_a_30fps_scene_verifies() {
    let dir = tempfile::tempdir().unwrap();
    let scene_path = scene_file(dir.path(), 30, 5.0);
    let out = dir.path().join("out");
    let (code, v) = render_draft(&scene_path, &out, &[]);
    if code != 0 {
        if skip(&v) {
            return;
        }
        panic!("render failed: {v}");
    }
    assert_eq!(v["data"]["frames"], 150);
    assert_eq!(v["data"]["output_frames"], 150);
    assert_eq!(v["data"]["verify"]["passed"], true);
    // `verify` reads output_frames from the sibling report.
    let mp4 = out.join("m1-skeleton-draft.mp4");
    let (code, v) = run(
        &[
            "verify".as_ref(),
            "--profile".as_ref(),
            "draft".as_ref(),
            mp4.as_os_str(),
        ],
        &[],
    );
    assert_eq!(code, 0, "{v}");
    // `--frames` is the expected output frame count: the wrong one fails with exit 1.
    let (code, v) = run(
        &[
            "verify".as_ref(),
            "--profile".as_ref(),
            "draft".as_ref(),
            "--frames".as_ref(),
            "151".as_ref(),
            mp4.as_os_str(),
        ],
        &[],
    );
    assert_eq!(code, 1, "{v}");
    assert_eq!(v["errors"][0]["code"], "verify.frames");
}

/// A fake ffprobe that reports a stream nothing like the expectation.
#[cfg(unix)]
#[test]
fn verify_failure_still_writes_the_report_and_exits_1() {
    use std::os::unix::fs::PermissionsExt;
    let dir = tempfile::tempdir().unwrap();
    let scene_path = scene_file(dir.path(), 30, 5.0);
    let stub = dir.path().join("ffprobe-stub");
    std::fs::write(
        &stub,
        "#!/bin/sh\necho '{\"streams\":[{\"codec_name\":\"vp9\",\"width\":1,\"height\":1,\"nb_read_frames\":\"1\"}]}'\n",
    )
    .unwrap();
    std::fs::set_permissions(&stub, std::fs::Permissions::from_mode(0o755)).unwrap();
    let out = dir.path().join("out");
    let (code, v) = render_draft(&scene_path, &out, &[("ZAPFRAME_FFPROBE", stub.as_path())]);
    if skip(&v) {
        return;
    }
    assert_eq!(code, 1, "{v}");
    let report: serde_json::Value = serde_json::from_str(
        &std::fs::read_to_string(out.join("m1-skeleton-draft.report.json"))
            .expect("report written"),
    )
    .unwrap();
    assert_eq!(report["verify"]["passed"], false);
    assert!(out.join("m1-skeleton-draft.mp4").is_file());
    assert!(!out.join("m1-skeleton-draft.mp4.partial").exists());
    assert!(
        v["errors"]
            .as_array()
            .unwrap()
            .iter()
            .any(|e| e["code"] == "verify.codec")
    );
}
