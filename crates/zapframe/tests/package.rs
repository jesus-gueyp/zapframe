//! `zapframe package` end to end with a synthetic social MP4. Skips when ffmpeg is missing.

use serde_json::json;
use std::path::{Path, PathBuf};
use std::process::Command;

fn zapframe(args: &[&str]) -> (i32, serde_json::Value) {
    let o = Command::new(env!("CARGO_BIN_EXE_zapframe"))
        .args(args)
        .output()
        .unwrap();
    let v: serde_json::Value = serde_json::from_slice(&o.stdout)
        .unwrap_or_else(|e| panic!("not JSON ({e}): {}", String::from_utf8_lossy(&o.stdout)));
    (o.status.code().unwrap(), v)
}

/// A project with the example scene and a synthetic social MP4; None without ffmpeg.
fn project(tmp: &Path) -> Option<PathBuf> {
    let ffmpeg = match zf_export::find_ffmpeg() {
        Ok(f) => f,
        Err(_) => {
            eprintln!("skipping: ffmpeg not found");
            return None;
        }
    };
    let dir = tmp.join("proj");
    let d = dir.to_str().unwrap();
    assert_eq!(zapframe(&["--json", "init", d, "--name", "x"]).0, 0);
    let root = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../..");
    std::fs::create_dir_all(dir.join("scenes")).unwrap();
    let scene = dir.join("scenes/main.json");
    std::fs::copy(root.join("examples/scenes/m1-skeleton.json"), &scene).unwrap();
    let (code, v) = zapframe(&[
        "--json",
        "project",
        "scene",
        scene.to_str().unwrap(),
        "--dir",
        d,
    ]);
    assert_eq!(code, 0, "{v}");
    std::fs::create_dir_all(dir.join("out")).unwrap();
    let ok = Command::new(ffmpeg)
        .args([
            "-y",
            "-v",
            "error",
            "-f",
            "lavfi",
            "-i",
            "color=c=blue:s=1080x1920:d=2",
            "-r",
            "60",
            "-f",
            "lavfi",
            "-i",
            "sine=d=2",
            "-shortest",
            "-pix_fmt",
            "yuv420p",
        ])
        .arg(dir.join("out/m1-skeleton-social.mp4"))
        .status()
        .unwrap()
        .success();
    assert!(ok);
    Some(dir)
}

fn copy_json(dir: &Path, mutate: impl FnOnce(&mut serde_json::Value)) -> PathBuf {
    let t =
        json!({"title": "A title", "description": "Hello", "hashtags": ["#pixelart", "#navidad"]});
    let net = json!({"es": t, "en": t});
    let mut v = json!({
        "networks": {"tiktok": net, "instagram_reels": net, "youtube_shorts": net, "facebook_reels": net},
        "hook": {"score": 8, "rationale": "clear"},
        "cover_s": 1.0
    });
    mutate(&mut v);
    let p = dir.join("copy.json");
    std::fs::write(&p, v.to_string()).unwrap();
    p
}

fn package(dir: &Path, copy: &Path, extra: &[&str]) -> (i32, serde_json::Value) {
    let mut a = vec![
        "--json",
        "package",
        "--dir",
        dir.to_str().unwrap(),
        "--copy",
        copy.to_str().unwrap(),
    ];
    a.extend_from_slice(extra);
    zapframe(&a)
}

#[test]
fn packs_four_networks() {
    let tmp = tempfile::tempdir().unwrap();
    let Some(dir) = project(tmp.path()) else {
        return;
    };
    let copy = copy_json(&dir, |_| {});
    let (code, v) = package(&dir, &copy, &[]);
    assert_eq!(code, 0, "{v}");
    assert_eq!(v["ok"], true);
    for id in [
        "tiktok",
        "instagram_reels",
        "youtube_shorts",
        "facebook_reels",
    ] {
        let n = dir.join("out/package").join(id);
        assert!(
            n.join("caption.es.txt").is_file() && n.join("cover.png").is_file(),
            "{id}"
        );
    }
    assert_eq!(v["data"]["networks"].as_array().unwrap().len(), 4);
    // Either the hook was measured or the warning says it was not.
    let w: Vec<&str> = v["warnings"]
        .as_array()
        .unwrap()
        .iter()
        .filter_map(|i| i["code"].as_str())
        .collect();
    assert!(w.contains(&"package.master_missing"), "{w:?}");
    assert!(
        !v["errors"]
            .as_array()
            .unwrap()
            .iter()
            .any(|i| i["code"].as_str().unwrap().starts_with("hook."))
    );
    // --network narrows the pack and a rerun into the same folder works.
    let (code, v) = package(
        &dir,
        &copy,
        &[
            "--network",
            "tiktok",
            "--out",
            dir.join("one").to_str().unwrap(),
        ],
    );
    assert_eq!(code, 0, "{v}");
    assert_eq!(v["data"]["networks"].as_array().unwrap().len(), 1);
    assert_eq!(package(&dir, &copy, &[]).0, 0);
}

#[test]
fn unverified_limits_warn_and_bad_hashtags_fail() {
    let tmp = tempfile::tempdir().unwrap();
    let Some(dir) = project(tmp.path()) else {
        return;
    };
    let copy = copy_json(&dir, |v| {
        v["networks"]["instagram_reels"]["es"]["hashtags"] =
            json!(["#a", "#b", "#c", "#d", "#e", "#f"]);
        v["networks"]["youtube_shorts"]["en"]["title"] = json!("t".repeat(101));
    });
    let (code, v) = package(&dir, &copy, &[]);
    assert_eq!(code, 0, "{v}");
    let w: Vec<&str> = v["warnings"]
        .as_array()
        .unwrap()
        .iter()
        .filter_map(|i| i["code"].as_str())
        .collect();
    assert!(
        w.contains(&"package.copy.too_many_hashtags") && w.contains(&"package.copy.title_too_long"),
        "{w:?}"
    );

    let copy = copy_json(&dir, |v| {
        v["networks"]["tiktok"]["es"]["hashtags"] = json!(["no hash"])
    });
    let (code, v) = package(&dir, &copy, &["--out", dir.join("bad").to_str().unwrap()]);
    assert_eq!(code, 1, "{v}");
    assert_eq!(v["errors"][0]["code"], "package.copy.hashtag_format");
    assert!(!dir.join("bad").exists());
}

#[test]
fn missing_video_and_schema() {
    let tmp = tempfile::tempdir().unwrap();
    let Some(dir) = project(tmp.path()) else {
        return;
    };
    std::fs::remove_file(dir.join("out/m1-skeleton-social.mp4")).unwrap();
    let copy = copy_json(&dir, |_| {});
    let (code, v) = package(&dir, &copy, &[]);
    assert_eq!(code, 1);
    assert_eq!(v["errors"][0]["code"], "package.video_missing");
    let (code, v) = zapframe(&["--json", "schema", "copy"]);
    assert_eq!(code, 0);
    assert!(v["data"].to_string().contains("networks"));
}
