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
    // Drafts are 60 fps like the final export: every scene frame is delivered.
    assert_eq!(a["data"]["output_frames"], 300);
    assert_eq!(a["data"]["verify"]["passed"], true);
    assert!(a["data"]["overlay_sha256"].is_null());
    // Render QA: flicker measured over every frame pair, no seam for a clip that does not loop,
    // and the QA check joins the file checks.
    let qa = &a["data"]["qa"];
    assert_eq!(qa["flicker"]["pairs"], 299, "{qa}");
    assert_eq!(qa["flicker"]["passed"], true, "{qa}");
    assert!(qa["loop_seam"].is_null(), "{qa}");
    assert_eq!(qa["passed"], true);
    let checks = a["data"]["verify"]["checks"].as_array().unwrap();
    assert!(
        checks
            .iter()
            .any(|c| c["id"] == "qa.flicker" && c["ok"] == true)
    );
    assert!(!checks.iter().any(|c| c["id"] == "qa.loop_seam"));
    assert!(a["data"]["timings"]["internal_fps"].as_f64().unwrap() > 0.0);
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
    // A 30 fps scene is delivered at the draft's 60 fps: each frame shown twice.
    assert_eq!(v["data"]["output_frames"], 300);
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
            "301".as_ref(),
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

/// A still grey wall under a point light that flickers by 0.5 % at 30 Hz, over a 64-grey ramp: the
/// light moves the wall's colour by far less than a display step, yet its ramp dither crawls.
fn crawling_wall(dir: &Path) -> PathBuf {
    let palette: Vec<String> = (0..64)
        .map(|i| format!("#{0:02x}{0:02x}{0:02x}", i * 4))
        .collect();
    let scene = serde_json::json!({
        "version": 0, "name": "crawl", "seed": 1,
        "canvas": { "internal_w": 270, "internal_h": 480, "scale": 4, "fps": 60, "duration_s": 5 },
        "palette": palette,
        "layers": [{ "type": "rect", "id": "wall", "x0": 0, "y0": 0, "x1": 270, "y1": 480,
                     "color": "#808080", "lit": true }],
        "lights": [
            { "type": "ambient", "id": "amb", "color": "#fcfcfc", "strength": 0.3 },
            { "type": "point", "id": "lamp", "x": 135, "y": 240, "color": "#fcfcfc",
              "radius": 600, "intensity": 1.0, "height_px": 200,
              "flicker": [{ "amp": 0.005, "hz": 30, "phase": std::f64::consts::FRAC_PI_2 }] }
        ]
    });
    let path = dir.join("crawl.json");
    std::fs::write(&path, scene.to_string()).unwrap();
    path
}

#[test]
fn a_flickering_render_fails_qa_and_verify_reports_it() {
    let dir = tempfile::tempdir().unwrap();
    let out = dir.path().join("out");
    let (code, v) = render_draft(&crawling_wall(dir.path()), &out, &[]);
    if skip(&v) {
        return;
    }
    assert_eq!(code, 1, "{v}");
    let errors = v["errors"].as_array().unwrap();
    assert!(errors.iter().any(|e| e["code"] == "qa.flicker"), "{v}");
    // The report is still written, with the measurement.
    let report: serde_json::Value = serde_json::from_str(
        &std::fs::read_to_string(out.join("crawl-draft.report.json")).expect("report written"),
    )
    .unwrap();
    assert_eq!(report["qa"]["flicker"]["passed"], false);
    assert!(report["qa"]["flicker"]["value"].as_f64().unwrap() > 0.015);
    // `verify` holds the file to the render's QA through the sibling report.
    let mp4 = out.join("crawl-draft.mp4");
    let (code, v) = run(
        &[
            "verify".as_ref(),
            "--profile".as_ref(),
            "draft".as_ref(),
            mp4.as_os_str(),
        ],
        &[],
    );
    assert_eq!(code, 1, "{v}");
    let codes: Vec<&str> = v["errors"]
        .as_array()
        .unwrap()
        .iter()
        .map(|e| e["code"].as_str().unwrap())
        .collect();
    assert_eq!(codes, ["qa.flicker"], "{v}");
}

/// Decode an RGB PNG: (width, height, pixels).
fn read_png(p: &Path) -> (u32, u32, Vec<u8>) {
    let d = png::Decoder::new(std::io::BufReader::new(std::fs::File::open(p).unwrap()));
    let mut r = d.read_info().unwrap();
    let mut buf = vec![0u8; r.output_buffer_size().unwrap()];
    let info = r.next_frame(&mut buf).unwrap();
    buf.truncate(info.buffer_size());
    (info.width, info.height, buf)
}

#[test]
fn frame_writes_the_renderers_frame_as_png() {
    let dir = tempfile::tempdir().unwrap();
    let scene_path = scene_file(dir.path(), 30, 5.0);
    let out = dir.path().join("f.png");
    let (code, v) = run(
        &[
            "frame".as_ref(),
            scene_path.as_os_str(),
            "--at".as_ref(),
            "2.5".as_ref(),
            "--out".as_ref(),
            out.as_os_str(),
        ],
        &[],
    );
    if code != 0 {
        if skip(&v) {
            return;
        }
        panic!("frame failed: {v}");
    }
    assert_eq!(v["data"]["frame"], 75);
    assert_eq!(v["data"]["size"], serde_json::json!([1080, 1920]));
    let (w, h, px) = read_png(&out);
    assert_eq!((w, h), (1080, 1920));
    assert!(px.iter().any(|&b| b != px[0]), "frame is blank");

    // Same bytes as the renderer's frame 75, which is what `render` encodes.
    let scene = zf_scene::parse_str(&std::fs::read_to_string(&scene_path).unwrap())
        .unwrap()
        .data;
    let mut r = zf_render::Renderer::new(&scene).unwrap();
    let mut rgba = vec![0u8; zf_render::FRAME_BYTES];
    r.render_frame(75, &mut rgba).unwrap();
    let rgb: Vec<u8> = rgba.chunks(4).flat_map(|p| [p[0], p[1], p[2]]).collect();
    assert!(rgb == px, "PNG differs from the renderer's frame");

    // `--scale 1` is one pixel per scene cell: the default frame sampled every `scale` pixels.
    let small = dir.path().join("s.png");
    let (code, v) = run(
        &[
            "frame".as_ref(),
            scene_path.as_os_str(),
            "--at".as_ref(),
            "2.5".as_ref(),
            "--out".as_ref(),
            small.as_os_str(),
            "--scale".as_ref(),
            "1".as_ref(),
        ],
        &[],
    );
    assert_eq!(code, 0, "{v}");
    let (sw, sh, spx) = read_png(&small);
    assert_eq!((sw, sh), (270, 480));
    let s = 4usize;
    for (x, y) in [(0usize, 0usize), (100, 200), (269, 479)] {
        let a = (y * sw as usize + x) * 3;
        let b = (y * s * 1080 + x * s) * 3;
        assert_eq!(spx[a..a + 3], px[b..b + 3]);
    }

    // Out of the clip is a usage error with a hint.
    let (code, v) = run(
        &[
            "frame".as_ref(),
            scene_path.as_os_str(),
            "--at".as_ref(),
            "5".as_ref(),
            "--out".as_ref(),
            small.as_os_str(),
        ],
        &[],
    );
    assert_eq!(code, 1);
    assert_eq!(v["errors"][0]["code"], "frame.at");
}

/// The fixture with its text overlay kept (5 s at 30 fps).
fn overlay_scene_file(dir: &Path) -> PathBuf {
    let root = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../..");
    let mut scene: serde_json::Value = serde_json::from_str(
        &std::fs::read_to_string(root.join("examples/scenes/m1-skeleton.json")).unwrap(),
    )
    .unwrap();
    scene["canvas"]["fps"] = serde_json::json!(30);
    scene["canvas"]["duration_s"] = serde_json::json!(5.0);
    scene["overlays"][0]["end_s"] = serde_json::json!(4.5);
    let path = dir.join("overlay-scene.json");
    std::fs::write(&path, scene.to_string()).unwrap();
    path
}

fn frame_args<'a>(scene: &'a Path, out: &'a Path, extra: &[&'a str]) -> Vec<&'a std::ffi::OsStr> {
    let mut a: Vec<&std::ffi::OsStr> = vec![
        "frame".as_ref(),
        scene.as_os_str(),
        "--at".as_ref(),
        "2.5".as_ref(),
        "--out".as_ref(),
        out.as_os_str(),
    ];
    a.extend(extra.iter().map(|s| std::ffi::OsStr::new(*s)));
    a
}

#[test]
fn frame_with_overlays_needs_hyperframes_and_says_how_to_get_it() {
    let dir = tempfile::tempdir().unwrap();
    let scene = overlay_scene_file(dir.path());
    let out = dir.path().join("o.png");
    let missing = dir.path().join("no-hyperframes");
    let (code, v) = run(
        &frame_args(&scene, &out, &["--overlays"]),
        &[("ZAPFRAME_HYPERFRAMES", &missing)],
    );
    assert_eq!(code, 1, "{v}");
    assert_eq!(v["errors"][0]["code"], "overlay.hyperframes_missing", "{v}");
    assert!(!v["errors"][0]["hint"].as_str().unwrap().is_empty());
    assert!(!out.exists(), "no PNG on error");
}

#[test]
fn frame_with_overlays_composes_the_text_over_the_pixel_layer() {
    let dir = tempfile::tempdir().unwrap();
    let scene = overlay_scene_file(dir.path());
    let (plain, composed) = (dir.path().join("p.png"), dir.path().join("c.png"));
    let (code, v) = run(&frame_args(&scene, &composed, &["--overlays"]), &[]);
    if code != 0 {
        let c = v["errors"][0]["code"].as_str().unwrap_or("");
        if skip(&v) || c == "overlay.hyperframes_missing" {
            eprintln!("skipping: {c}");
            return;
        }
        panic!("frame --overlays failed: {v}");
    }
    assert_eq!(v["data"]["overlays"], 1, "{v}");
    let (code, v) = run(&frame_args(&scene, &plain, &[]), &[]);
    assert_eq!(code, 0, "{v}");
    assert_eq!(v["data"]["overlays"], 0, "{v}");
    let ((w, h, a), (_, _, b)) = (read_png(&plain), read_png(&composed));
    assert_eq!((w, h), (1080, 1920));
    let differs = |y0: u32, y1: u32| {
        (y0..y1)
            .flat_map(|y| (0..w).map(move |x| ((y * w + x) * 3) as usize))
            .filter(|&i| a[i..i + 3] != b[i..i + 3])
            .count()
    };
    assert!(
        differs(1400, 1500) > 500,
        "the caption is drawn around y 1450"
    );
    assert_eq!(
        differs(0, 1300),
        0,
        "the frame changed away from the caption"
    );
}
