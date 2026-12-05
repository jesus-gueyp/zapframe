//! HyperFrames overlay layer: writes a transparent text composition and renders it to an RGBA PNG
//! sequence with the pinned `hyperframes` CLI.

mod composition;

use sha2::{Digest, Sha256};
use std::fs;
use std::path::Path;
use std::process::Command;
use zf_core::{Issue, Outcome, Reported};
use zf_export::OverlaySeq;
use zf_scene::Scene;

/// File name pattern HyperFrames writes (1-based).
const PATTERN: &str = "frame_%06d.png";

#[derive(Debug, Clone)]
pub struct OverlayOutput {
    pub seq: OverlaySeq,
    /// SHA-256 over all overlay frames, decoded to raw RGBA.
    pub sha256: String,
}

fn io_issue(path: &Path, what: &str, e: &std::io::Error) -> Issue {
    Issue::new(
        "overlay.io",
        path.display().to_string(),
        format!("cannot {what} {}: {e}", path.display()),
        "Check that the work directory is writable and has free space.",
    )
}

/// Write the self-contained HyperFrames project into `dir` (created if needed).
pub fn write_project(scene: &Scene, dir: &Path) -> Result<(), Issue> {
    let fonts = dir.join("fonts");
    fs::create_dir_all(&fonts).map_err(|e| io_issue(&fonts, "create", &e))?;
    let index = composition::html(scene);
    let files: [(std::path::PathBuf, &[u8]); 6] = [
        (dir.join("index.html"), index.as_bytes()),
        (dir.join("gsap.min.js"), composition::GSAP.as_bytes()),
        (fonts.join(composition::FONT_FILE), composition::FONT),
        (fonts.join("OFL.txt"), composition::FONT_LICENSE),
        (dir.join("meta.json"), br#"{"id":"overlay","name":"overlay"}"#),
        (dir.join("hyperframes.json"), br#"{"paths":{"blocks":"compositions","components":"compositions/components","assets":"assets"}}"#),
    ];
    for (path, bytes) in files {
        fs::write(&path, bytes).map_err(|e| io_issue(&path, "write", &e))?;
    }
    Ok(())
}

/// Render the scene's overlays to an RGBA PNG sequence; `None` when the scene has none.
pub fn render_overlay(
    scene: &Scene,
    work_dir: &Path,
    hyperframes_bin: &Path,
) -> Outcome<Option<OverlayOutput>> {
    if scene.overlays.is_empty() {
        return Ok(Reported::clean(None));
    }
    let missing = || {
        vec![Issue::new(
            "overlay.hyperframes_missing",
            hyperframes_bin.display().to_string(),
            format!(
                "hyperframes binary not found at {}",
                hyperframes_bin.display()
            ),
            "Install it with `npm install --prefix <data_dir>/node hyperframes@0.9.104`.",
        )]
    };
    if !hyperframes_bin.is_file() {
        return Err(missing());
    }
    let project = work_dir.join("overlay");
    let frames = project.join("frames");
    if frames.exists() {
        fs::remove_dir_all(&frames).map_err(|e| vec![io_issue(&frames, "clear", &e)])?;
    }
    write_project(scene, &project).map_err(|i| vec![i])?;

    let fps = scene.canvas.fps;
    let out = Command::new(hyperframes_bin)
        .arg("render")
        .arg(&project)
        .args(["--format", "png-sequence", "-f", &fps.to_string(), "-o"])
        .arg(&frames)
        .arg("--quiet")
        .output()
        .map_err(|e| {
            if e.kind() == std::io::ErrorKind::NotFound {
                missing()
            } else {
                vec![Issue::new(
                    "overlay.render",
                    hyperframes_bin.display().to_string(),
                    format!("cannot run {}: {e}", hyperframes_bin.display()),
                    "Check that the hyperframes binary is executable and Node is installed.",
                )]
            }
        })?;
    if !out.status.success() {
        let stderr = String::from_utf8_lossy(&out.stderr);
        let tail: Vec<&str> = stderr.lines().filter(|l| !l.trim().is_empty()).collect();
        let tail = tail[tail.len().saturating_sub(8)..].join("\n");
        return Err(vec![Issue::new(
            "overlay.render",
            project.display().to_string(),
            format!("hyperframes render failed ({}): {tail}", out.status),
            "Run `hyperframes render` on the overlay work directory by hand, or `zapframe doctor`, to see the full error.",
        )]);
    }

    let expected = (scene.canvas.duration_s * f64::from(fps)).round() as u32;
    let sha256 = hash_frames(&frames, expected)?;
    Ok(Reported::clean(Some(OverlayOutput {
        seq: OverlaySeq {
            dir: frames,
            pattern: PATTERN.to_string(),
            start_number: 1,
        },
        sha256,
    })))
}

fn frames_issue(dir: &Path, msg: String) -> Vec<Issue> {
    vec![Issue::new(
        "overlay.frames",
        dir.display().to_string(),
        msg,
        "Re-run the render; if it persists, check disk space and that the overlay composition duration matches the scene.",
    )]
}

/// SHA-256 of frames `1..=expected`, each decoded to raw RGBA8, in order.
fn hash_frames(dir: &Path, expected: u32) -> Result<String, Vec<Issue>> {
    let found = fs::read_dir(dir)
        .map_err(|e| vec![io_issue(dir, "read", &e)])?
        .filter_map(Result::ok)
        .filter(|e| {
            let n = e.file_name();
            let n = n.to_string_lossy();
            n.starts_with("frame_") && n.ends_with(".png")
        })
        .count();
    if found != expected as usize {
        return Err(frames_issue(
            dir,
            format!("expected {expected} overlay frames, found {found}"),
        ));
    }
    let mut hasher = Sha256::new();
    for n in 1..=expected {
        let path = dir.join(format!("frame_{n:06}.png"));
        let file = fs::File::open(&path).map_err(|_| {
            frames_issue(dir, format!("overlay frame {} is missing", path.display()))
        })?;
        let mut dec = png::Decoder::new(std::io::BufReader::new(file));
        dec.set_transformations(png::Transformations::EXPAND);
        let bad = |e: &dyn std::fmt::Display| {
            frames_issue(dir, format!("cannot decode {}: {e}", path.display()))
        };
        let mut reader = dec.read_info().map_err(|e| bad(&e))?;
        let mut buf = vec![
            0;
            reader
                .output_buffer_size()
                .ok_or_else(|| bad(&"too large"))?
        ];
        let info = reader.next_frame(&mut buf).map_err(|e| bad(&e))?;
        if info.color_type != png::ColorType::Rgba || info.bit_depth != png::BitDepth::Eight {
            return Err(bad(&format!(
                "expected RGBA8, got {:?}/{:?}",
                info.color_type, info.bit_depth
            )));
        }
        hasher.update(&buf[..info.buffer_size()]);
    }
    Ok(hasher
        .finalize()
        .iter()
        .map(|b| format!("{b:02x}"))
        .collect())
}

#[cfg(test)]
mod tests {
    use super::*;

    pub(crate) fn scene(overlays: serde_json::Value, duration: f64, fps: u32) -> Scene {
        let v = serde_json::json!({
            "version": 0, "name": "t", "seed": 1,
            "canvas": {"internal_w": 270, "internal_h": 480, "scale": 4, "fps": fps, "duration_s": duration},
            "palette": ["#000000", "#ffffff"],
            "layers": [{"type": "rect", "id": "bg", "x0": 0, "y0": 0, "x1": 270, "y1": 480, "color": 0}],
            "overlays": overlays,
        });
        serde_json::from_value(v).expect("scene")
    }

    #[test]
    fn no_overlays_gives_none_without_running_anything() {
        let s = scene(serde_json::json!([]), 5.0, 60);
        let r =
            render_overlay(&s, Path::new("/nonexistent"), Path::new("/nonexistent/bin")).unwrap();
        assert!(r.data.is_none());
    }

    #[test]
    fn missing_binary_is_reported_with_install_hint() {
        let s = scene(
            serde_json::json!([{"type":"text","id":"a","text":"x","y_px":900,"size_px":48,"color":"#ffffff","start_s":0,"end_s":1}]),
            5.0,
            60,
        );
        let e = render_overlay(&s, Path::new("/tmp"), Path::new("/nonexistent/bin")).unwrap_err();
        assert_eq!(e[0].code, "overlay.hyperframes_missing");
        assert!(
            e[0].hint
                .contains("npm install --prefix <data_dir>/node hyperframes@0.9.104")
        );
    }

    #[test]
    fn composition_html_has_the_key_attributes() {
        let s = scene(
            serde_json::json!([{"type":"text","id":"cap","text":"¡Descanso & <té>!","y_px":1450,"size_px":48,"color":"#fff1dc","opacity":0.85,"start_s":1,"end_s":4}]),
            5.0,
            60,
        );
        let h = composition::html(&s);
        for needle in [
            "data-composition-id=\"overlay\"",
            "data-width=\"1080\"",
            "data-height=\"1920\"",
            "data-fps=\"60\"",
            "data-duration=\"5\"",
            "background: transparent",
            "left: 120px; width: 840px",
            "transform: translateY(-50%)",
            "top: 1450px; font-size: 48px; color: #fff1dc;",
            "text-shadow: 0 3px 12px",
            "¡Descanso &amp; &lt;té&gt;!",
            "gsap.timeline({ paused: true })",
            "tl.fromTo('#ov0', { opacity: 0 }, { opacity: 0.85, duration: 0.15, ease: 'none' }, 1);",
            "tl.to('#ov0', { opacity: 0, duration: 0.15, ease: 'none' }, 3.85);",
            "window.__timelines['overlay'] = tl;",
            "fonts/PixelifySans.ttf",
        ] {
            assert!(h.contains(needle), "missing `{needle}` in:\n{h}");
        }
    }

    #[test]
    fn shadow_false_omits_text_shadow() {
        let s = scene(
            serde_json::json!([{"type":"text","id":"a","text":"x","y_px":900,"size_px":48,"color":"#ffffff","shadow":false,"start_s":0,"end_s":1}]),
            5.0,
            30,
        );
        assert!(!composition::html(&s).contains("text-shadow: 0"));
    }
}
