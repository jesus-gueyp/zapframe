//! Pack writing with a synthetic MP4. Skips when ffmpeg is missing.

use serde_json::json;
use std::path::{Path, PathBuf};
use zf_social::copy::CopyFile;
use zf_social::hook::HookSignals;
use zf_social::networks;
use zf_social::pack::{self, PackInput};

fn synthetic_mp4(dir: &Path) -> Option<PathBuf> {
    let ffmpeg = match zf_export::find_ffmpeg() {
        Ok(f) => f,
        Err(_) => {
            eprintln!("skipping: ffmpeg not found");
            return None;
        }
    };
    let p = dir.join("v.mp4");
    let ok = std::process::Command::new(ffmpeg)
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
        .arg(&p)
        .status()
        .unwrap()
        .success();
    assert!(ok, "ffmpeg could not build the fixture");
    Some(p)
}

fn copy_file() -> CopyFile {
    let t = |n: &str| json!({"title": format!("Title {n}"), "description": format!("Desc {n}"), "hashtags": ["#pixelart", "#navidad"]});
    let net = json!({"es": t("es"), "en": t("en")});
    serde_json::from_value(json!({
        "networks": {"tiktok": net, "instagram_reels": net, "youtube_shorts": net, "facebook_reels": net},
        "hook": {"score": 8.0, "rationale": "Strong first frame"},
        "cover_s": 1.0
    }))
    .unwrap()
}

fn write(video: &Path, out: &Path, copy: &CopyFile) -> zf_core::Outcome<pack::Written> {
    let nets: Vec<_> = networks::NETWORKS.iter().collect();
    let signals = HookSignals {
        measured_score: 6.0,
        ..HookSignals::default()
    };
    pack::write(&PackInput {
        social: video,
        master: None,
        duration_s: 2.0,
        scene: None,
        networks: &nets,
        copy,
        signals: &signals,
        ending: Some("loop"),
        call_to_action: Some("share"),
        warnings: &[],
        out,
    })
}

#[test]
fn writes_the_pack_and_reruns() {
    let dir = tempfile::tempdir().unwrap();
    let Some(video) = synthetic_mp4(dir.path()) else {
        return;
    };
    let out = dir.path().join("pack");
    let w = write(&video, &out, &copy_file()).unwrap().data;
    assert_eq!(w.combined_score, 7.0);
    for n in networks::NETWORKS.iter() {
        let d = out.join(n.id);
        for f in [
            "caption.es.txt",
            "caption.en.txt",
            "strategy.md",
            "cover.png",
        ] {
            assert!(d.join(f).is_file(), "{}/{f}", n.id);
        }
        let cap = std::fs::read_to_string(d.join("caption.es.txt")).unwrap();
        assert!(
            cap.contains("#pixelart #navidad") && cap.starts_with("Desc es\n\n"),
            "{cap}"
        );
        let png = std::fs::read(d.join("cover.png")).unwrap();
        assert_eq!(&png[..4], b"\x89PNG");
        let strat = std::fs::read_to_string(d.join("strategy.md")).unwrap();
        for h in [
            "## Retention and completion",
            "## Rewatch and loop",
            "## Shares and saves",
            "## Posting window",
            "## Cover frame",
            "## Captions and on-screen text",
            "## Trending audio",
            "## Disclosure",
        ] {
            assert!(strat.contains(h), "{} lacks {h}", n.id);
        }
        assert!(strat.contains("seamless loop") && strat.contains("2026-12-08"));
    }
    assert!(out.join("youtube_shorts/title.es.txt").is_file());
    assert!(!out.join("tiktok/title.es.txt").exists());
    let report = std::fs::read_to_string(out.join("hook-report.md")).unwrap();
    assert!(report.contains("Strong first frame") && report.contains("(6.0 + 8.0) / 2"));
    let idx: serde_json::Value =
        serde_json::from_str(&std::fs::read_to_string(out.join("package.json")).unwrap()).unwrap();
    assert_eq!(idx["checked"], "2026-12-08");
    assert_eq!(idx["networks"].as_array().unwrap().len(), 4);
    assert!(Path::new(idx["social_video"].as_str().unwrap()).is_absolute());
    // A file zapframe did not write survives a rerun.
    std::fs::write(out.join("mine.txt"), "keep").unwrap();
    write(&video, &out, &copy_file()).unwrap();
    assert!(out.join("mine.txt").is_file());
}

#[test]
fn refuses_a_foreign_folder() {
    let dir = tempfile::tempdir().unwrap();
    let Some(video) = synthetic_mp4(dir.path()) else {
        return;
    };
    let out = dir.path().join("foreign");
    std::fs::create_dir(&out).unwrap();
    std::fs::write(out.join("a.txt"), "x").unwrap();
    let e = write(&video, &out, &copy_file()).unwrap_err();
    assert_eq!(e[0].code, "package.out_not_empty");
    assert!(!out.join("tiktok").exists());
    // An empty folder is fine.
    let empty = dir.path().join("empty");
    std::fs::create_dir(&empty).unwrap();
    assert!(write(&video, &empty, &copy_file()).is_ok());
}

#[test]
fn cover_time_falls_back() {
    let mut c = copy_file();
    c.cover_s = None;
    assert_eq!(pack::cover_time(&c, None), 0.5);
    c.cover_s = Some(1.5);
    assert_eq!(pack::cover_time(&c, None), 1.5);
}
