//! HyperFrames bridge: the overlay layer (a transparent text composition rendered to an RGBA PNG
//! sequence with the pinned `hyperframes` CLI) and the draft preview (a project that plays the
//! draft video under the live text, served by `hyperframes preview`).
//!
//! Every `hyperframes` process runs with its telemetry and update check turned off.

mod composition;

use sha2::{Digest, Sha256};
use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;
use zf_core::{Issue, Outcome, Reported};
use zf_export::OverlaySeq;
use zf_scene::{Entrance, Overlay, Scene};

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

/// A `hyperframes` command with telemetry and the update check off.
fn hyperframes(bin: &Path) -> Command {
    let mut c = Command::new(bin);
    c.env("HYPERFRAMES_NO_TELEMETRY", "1")
        .env("DO_NOT_TRACK", "1")
        .env("HYPERFRAMES_NO_UPDATE_CHECK", "1");
    c
}

/// Write the self-contained overlay project into `dir` (created if needed).
pub fn write_project(scene: &Scene, dir: &Path) -> Result<(), Issue> {
    write_files(scene, dir, &composition::Layout::overlay(scene))
}

/// Write a draft preview project into `dir` (created if needed): `video` (a file name inside
/// `dir`, 60 fps) plays scene time `start_s..end_s` under the live overlays. When the scene has a
/// `hook`, one more composition per entrance (`variants/hook-pop.html`, ...) shows every hook
/// with that entrance, to compare them in the Studio; their paths inside `dir` are returned. The
/// draft compositions also carry the app UI zones of each network as guide tracks.
pub fn write_draft_project(
    scene: &Scene,
    dir: &Path,
    video: &str,
    start_s: f64,
    end_s: f64,
) -> Result<Vec<String>, Issue> {
    fn layout<'a>(
        id: &'a str,
        video: &'a str,
        (start_s, end_s): (f64, f64),
        entrance: Option<Entrance>,
        root: &'a str,
    ) -> composition::Layout<'a> {
        composition::Layout {
            id,
            video: Some(video),
            start_s,
            end_s,
            fps: 60,
            entrance,
            zones: true,
            root,
        }
    }
    let window = (start_s, end_s);
    write_files(scene, dir, &layout("draft", video, window, None, ""))?;
    // Variants of an earlier draft must not outlive the hook. They sit in a folder: the root may
    // hold only one composition.
    let variants = dir.join("variants");
    let _ = fs::remove_dir_all(&variants);
    let has_hook = scene.overlays.iter().any(|o| matches!(o, Overlay::Hook(_)));
    if !has_hook {
        return Ok(Vec::new());
    }
    fs::create_dir_all(&variants).map_err(|err| io_issue(&variants, "create", &err))?;
    let mut files = Vec::new();
    for e in Entrance::ALL {
        let id = format!("hook-{}", e.name());
        let file = format!("variants/{id}.html");
        let path = dir.join(&file);
        fs::write(
            &path,
            composition::html(scene, &layout(&id, video, window, Some(e), "../")),
        )
        .map_err(|err| io_issue(&path, "write", &err))?;
        files.push(file);
    }
    Ok(files)
}

fn write_files(scene: &Scene, dir: &Path, layout: &composition::Layout<'_>) -> Result<(), Issue> {
    let fonts = dir.join("fonts");
    fs::create_dir_all(&fonts).map_err(|e| io_issue(&fonts, "create", &e))?;
    let index = composition::html(scene, layout);
    let meta = format!(r#"{{"id":"{0}","name":"{0}"}}"#, layout.id);
    let files: [(std::path::PathBuf, &[u8]); 6] = [
        (dir.join("index.html"), index.as_bytes()),
        (dir.join("gsap.min.js"), composition::GSAP.as_bytes()),
        (fonts.join(composition::FONT_FILE), composition::FONT),
        (fonts.join("OFL.txt"), composition::FONT_LICENSE),
        (dir.join("meta.json"), meta.as_bytes()),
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
    let out = hyperframes(hyperframes_bin)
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

/// The scene's overlays at one time `at_s`, as a straight-alpha RGBA image of 1080x1920 (row
/// major, 4 bytes per pixel), from `hyperframes snapshot` on the same overlay project `render`
/// renders; `None` when the scene has none (HyperFrames is then not needed).
pub fn snapshot_overlay(
    scene: &Scene,
    work_dir: &Path,
    hyperframes_bin: &Path,
    at_s: f64,
) -> Outcome<Option<Vec<u8>>> {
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
            "Run `zapframe doctor` and follow the hyperframes hint, or drop --overlays to get the pixel layer alone.",
        )]
    };
    if !hyperframes_bin.is_file() {
        return Err(missing());
    }
    let project = work_dir.join("overlay");
    let shots = work_dir.join("overlay-snapshot");
    if shots.exists() {
        fs::remove_dir_all(&shots).map_err(|e| vec![io_issue(&shots, "clear", &e)])?;
    }
    write_project(scene, &project).map_err(|i| vec![i])?;
    let failed = |m: String| {
        vec![Issue::new(
            "overlay.render",
            project.display().to_string(),
            m,
            "Run `hyperframes snapshot` on the overlay work directory by hand, or `zapframe doctor`, to see the full error.",
        )]
    };
    let out = hyperframes(hyperframes_bin)
        .arg("snapshot")
        .arg(&project)
        .args([
            "--at",
            &at_s.to_string(),
            "--no-end",
            "--keep",
            "--json",
            "-o",
        ])
        .arg(&shots)
        .output()
        .map_err(|e| {
            if e.kind() == std::io::ErrorKind::NotFound {
                missing()
            } else {
                failed(format!("cannot run {}: {e}", hyperframes_bin.display()))
            }
        })?;
    let stdout = String::from_utf8_lossy(&out.stdout);
    let report: Option<serde_json::Value> = stdout
        .find('{')
        .and_then(|i| serde_json::from_str(&stdout[i..]).ok());
    let shot = report
        .as_ref()
        .and_then(|r| r["frames"][0]["path"].as_str())
        .map(PathBuf::from);
    let Some(shot) = shot.filter(|_| out.status.success()) else {
        let stderr = String::from_utf8_lossy(&out.stderr);
        let tail: Vec<&str> = stderr.lines().filter(|l| !l.trim().is_empty()).collect();
        let tail = tail[tail.len().saturating_sub(8)..].join("\n");
        return Err(failed(format!(
            "hyperframes snapshot failed ({}): {tail}",
            out.status
        )));
    };
    let rgba = decode_rgba(&shot).map_err(failed)?;
    Ok(Reported::clean(Some(rgba)))
}

/// An 8-bit RGBA PNG of 1080x1920 as raw bytes.
fn decode_rgba(path: &Path) -> Result<Vec<u8>, String> {
    let bad = |e: &dyn std::fmt::Display| format!("cannot decode {}: {e}", path.display());
    let file = fs::File::open(path).map_err(|e| bad(&e))?;
    let mut dec = png::Decoder::new(std::io::BufReader::new(file));
    dec.set_transformations(png::Transformations::EXPAND);
    let mut reader = dec.read_info().map_err(|e| bad(&e))?;
    let mut buf = vec![
        0;
        reader
            .output_buffer_size()
            .ok_or_else(|| bad(&"too large"))?
    ];
    let info = reader.next_frame(&mut buf).map_err(|e| bad(&e))?;
    if info.color_type != png::ColorType::Rgba
        || info.bit_depth != png::BitDepth::Eight
        || (info.width, info.height) != (1080, 1920)
    {
        return Err(bad(&format!(
            "expected a 1080x1920 RGBA8 image, got {}x{} {:?}/{:?}",
            info.width, info.height, info.color_type, info.bit_depth
        )));
    }
    buf.truncate(info.buffer_size());
    Ok(buf)
}

/// A running `hyperframes preview` server for a project.
#[derive(Debug, Clone, serde::Serialize, PartialEq)]
pub struct Preview {
    /// `started`, or `reused` when a server for the project was already running.
    pub state: String,
    /// The HyperFrames Studio page for the project.
    pub studio_url: String,
    pub server_url: String,
    pub port: u16,
    pub pid: u32,
    pub log_path: Option<PathBuf>,
}

fn preview_issue(code: &str, dir: &Path, msg: String) -> Vec<Issue> {
    vec![Issue::new(
        code,
        dir.display().to_string(),
        msg,
        "Run `hyperframes preview <dir> --json` by hand, or `zapframe doctor`, to see the full error.",
    )]
}

/// Run `hyperframes preview <dir> <args> --json` and return its `result` object.
fn preview_call(bin: &Path, dir: &Path, args: &[&str]) -> Result<serde_json::Value, Vec<Issue>> {
    if !bin.is_file() {
        return Err(preview_issue(
            "preview.hyperframes_missing",
            dir,
            format!("hyperframes binary not found at {}", bin.display()),
        ));
    }
    let out = hyperframes(bin)
        .arg("preview")
        .arg(dir)
        .args(args)
        .arg("--json")
        .output()
        .map_err(|e| {
            preview_issue(
                "preview.start",
                dir,
                format!("cannot run {}: {e}", bin.display()),
            )
        })?;
    parse_preview_json(&String::from_utf8_lossy(&out.stdout))
        .map_err(|m| preview_issue("preview.start", dir, format!("{m} ({})", out.status)))
}

/// The `result` of a `hyperframes preview --json` reply, or why it failed.
fn parse_preview_json(stdout: &str) -> Result<serde_json::Value, String> {
    // The reply is the last JSON line; anything before it is log noise.
    let line = stdout
        .lines()
        .rev()
        .find(|l| l.trim_start().starts_with('{'))
        .ok_or_else(|| format!("hyperframes preview printed no JSON: {}", stdout.trim()))?;
    let v: serde_json::Value =
        serde_json::from_str(line).map_err(|e| format!("unreadable preview reply: {e}"))?;
    if v.get("ok").and_then(serde_json::Value::as_bool) != Some(true) {
        return Err(format!("hyperframes preview failed: {line}"));
    }
    v.get("result")
        .cloned()
        .ok_or_else(|| format!("preview reply has no result: {line}"))
}

fn preview_from(result: &serde_json::Value) -> Result<Preview, String> {
    let s = |k: &str| {
        result
            .get(k)
            .and_then(serde_json::Value::as_str)
            .map(str::to_string)
            .ok_or_else(|| format!("preview reply lacks `{k}`"))
    };
    let n = |k: &str| {
        result
            .get(k)
            .and_then(serde_json::Value::as_u64)
            .ok_or_else(|| format!("preview reply lacks `{k}`"))
    };
    Ok(Preview {
        state: s("state")?,
        studio_url: s("studioUrl")?,
        server_url: s("serverUrl")?,
        port: u16::try_from(n("port")?).map_err(|_| "preview port out of range".to_string())?,
        pid: u32::try_from(n("pid")?).map_err(|_| "preview pid out of range".to_string())?,
        log_path: s("logPath").ok().map(PathBuf::from),
    })
}

/// Start (or reuse) a background preview server for the project in `dir`; it serves the Studio
/// without opening a browser. `port` is a preferred port.
pub fn start_preview(bin: &Path, dir: &Path, port: Option<u16>) -> Result<Preview, Vec<Issue>> {
    let port = port.map(|p| p.to_string());
    let mut args = vec!["--background", "--no-open"];
    if let Some(p) = &port {
        args.extend(["--port", p]);
    }
    let result = preview_call(bin, dir, &args)?;
    preview_from(&result).map_err(|m| preview_issue("preview.start", dir, m))
}

/// Stop the preview server of `dir`. Returns `true` when one was running.
pub fn stop_preview(bin: &Path, dir: &Path) -> Result<bool, Vec<Issue>> {
    let result = preview_call(bin, dir, &["--stop"])?;
    Ok(result.get("state").and_then(serde_json::Value::as_str) == Some("stopped"))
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
        let h = composition::html(&s, &composition::Layout::overlay(&s));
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
        assert!(
            !composition::html(&s, &composition::Layout::overlay(&s)).contains("text-shadow: 0")
        );
    }

    #[test]
    fn draft_layout_embeds_the_video_and_shifts_overlays_into_the_window() {
        let s = scene(
            serde_json::json!([
                {"type":"text","id":"early","text":"gone","y_px":900,"size_px":48,"color":"#ffffff","start_s":0,"end_s":1},
                {"type":"text","id":"cut","text":"cut","y_px":900,"size_px":48,"color":"#ffffff","start_s":1,"end_s":6},
                {"type":"text","id":"inside","text":"in","y_px":900,"size_px":48,"color":"#ffffff","start_s":3,"end_s":4}
            ]),
            8.0,
            30,
        );
        let l = composition::Layout {
            id: "draft",
            video: Some("pixel.mp4"),
            start_s: 2.0,
            end_s: 5.0,
            fps: 60,
            entrance: None,
            zones: false,
            root: "",
        };
        let h = composition::html(&s, &l);
        for needle in [
            "data-composition-id=\"draft\"",
            "data-fps=\"60\"",
            "data-duration=\"3\"",
            "<video id=\"px\" class=\"clip\" src=\"pixel.mp4\" data-start=\"0\" data-duration=\"3\"",
            "image-rendering: pixelated",
            "background: #000",
            // Cut on both edges: shown at once, hidden at the window end.
            "tl.set('#ov1', { opacity: 1 }, 0);",
            "tl.set('#ov1', { opacity: 0 }, 3);",
            // Fully inside: fades kept, shifted by the window start.
            "tl.fromTo('#ov2', { opacity: 0 }, { opacity: 1, duration: 0.15, ease: 'none' }, 1);",
            "tl.to('#ov2', { opacity: 0, duration: 0.15, ease: 'none' }, 1.85);",
            "window.__timelines['draft'] = tl;",
        ] {
            assert!(h.contains(needle), "missing `{needle}` in:\n{h}");
        }
        assert!(
            !h.contains("gone"),
            "an overlay outside the window is left out"
        );
    }

    #[test]
    fn preview_reply_is_parsed_past_log_noise() {
        let out = "booting\n{\"schemaVersion\":1,\"operation\":\"start\",\"ok\":true,\"result\":{\"state\":\"reused\",\"port\":3002,\"pid\":83902,\"serverUrl\":\"http://127.0.0.1:3002\",\"studioUrl\":\"http://127.0.0.1:3002/#project/hfp\",\"ready\":true}}\n";
        let p = preview_from(&parse_preview_json(out).unwrap()).unwrap();
        assert_eq!(p.state, "reused");
        assert_eq!(p.port, 3002);
        assert_eq!(p.pid, 83902);
        assert_eq!(p.studio_url, "http://127.0.0.1:3002/#project/hfp");
        assert_eq!(p.log_path, None);
    }

    #[test]
    fn failed_or_missing_preview_reply_is_an_error() {
        assert!(parse_preview_json("").unwrap_err().contains("no JSON"));
        let e = parse_preview_json(r#"{"ok":false,"error":{"message":"port busy"}}"#).unwrap_err();
        assert!(e.contains("port busy"));
    }

    #[test]
    fn missing_binary_fails_preview_with_a_code() {
        let e = start_preview(Path::new("/nonexistent/bin"), Path::new("/tmp"), None).unwrap_err();
        assert_eq!(e[0].code, "preview.hyperframes_missing");
    }

    fn hook_scene(entrance: &str) -> Scene {
        scene(
            serde_json::json!([{"type":"hook","id":"h","text":"Hi!","y_px":520,"size_px":96,"color":"#ffd166","entrance":entrance,"start_s":0.5,"end_s":3}]),
            6.0,
            60,
        )
    }

    #[test]
    fn hook_has_outline_backing_and_each_entrance() {
        let cases = [
            (
                "pop",
                "tl.fromTo('#ov0 .hk-box', { scale: 0 }, { scale: 1, duration: 0.35, ease: 'back.out(2.2)' }, 0.5);",
            ),
            (
                "slam",
                "tl.fromTo('#ov0 .hk-box', { scale: 2.2 }, { scale: 1, duration: 0.18, ease: 'power4.in' }, 0.5);",
            ),
            (
                "typewriter",
                "tl.set('#ov0 .ch:nth-child(3)', { opacity: 1 }, 0.625);",
            ),
            (
                "slide",
                "tl.fromTo('#ov0 .hk-box', { x: -1080 }, { x: 0, duration: 0.4, ease: 'power3.out' }, 0.5);",
            ),
        ];
        for (e, needle) in cases {
            let s = hook_scene(e);
            let h = composition::html(&s, &composition::Layout::overlay(&s));
            for n in [
                needle,
                "data-entrance=\"",
                "background: rgba(0, 0, 0, 0.6)",
                "6px 0px 0 #000000",
                "tl.set('#ov0', { opacity: 1 }, 0.5);",
                "tl.to('#ov0', { opacity: 0, duration: 0.15, ease: 'none' }, 2.85);",
            ] {
                assert!(h.contains(n), "{e}: missing `{n}` in:\n{h}");
            }
        }
        // Slam lands with a shake that settles at x 0.
        let s = hook_scene("slam");
        let h = composition::html(&s, &composition::Layout::overlay(&s));
        assert!(
            h.contains("tl.to('#ov0 .hk-box', { x: 0, duration: 0.05, ease: 'none' }, 0.83);"),
            "{h}"
        );
        // The rendered overlay carries no zone guides.
        assert!(!h.contains("class=\"clip zone\""));
        // Typewriter: one span per letter.
        let s = hook_scene("typewriter");
        let h = composition::html(&s, &composition::Layout::overlay(&s));
        assert!(h.contains(
            "<span class=\"ch\">H</span><span class=\"ch\">i</span><span class=\"ch\">!</span>"
        ));
    }

    #[test]
    fn draft_project_writes_one_variant_per_entrance_only_with_a_hook() {
        let dir = tempfile::tempdir().unwrap();
        let s = hook_scene("pop");
        let files = write_draft_project(&s, dir.path(), "pixel.mp4", 0.0, 6.0).unwrap();
        assert_eq!(
            files,
            [
                "variants/hook-pop.html",
                "variants/hook-slam.html",
                "variants/hook-typewriter.html",
                "variants/hook-slide.html"
            ]
        );
        let slide = std::fs::read_to_string(dir.path().join("variants/hook-slide.html")).unwrap();
        // Assets resolve from the folder; the zones ride along as guide tracks.
        for n in [
            "src=\"../pixel.mp4\"",
            "src=\"../gsap.min.js\"",
            "url('../fonts/PixelifySans.ttf')",
            "id=\"zone-tiktok\" class=\"clip zone\"",
        ] {
            assert!(slide.contains(n), "missing `{n}`");
        }
        assert!(slide.contains("data-composition-id=\"hook-slide\""));
        assert!(slide.contains("window.__timelines['hook-slide'] = tl;"));
        assert!(slide.contains("data-entrance=\"slide\""));
        // A scene without a hook clears stale variants.
        let plain = scene(serde_json::json!([]), 6.0, 60);
        assert!(
            write_draft_project(&plain, dir.path(), "pixel.mp4", 0.0, 6.0)
                .unwrap()
                .is_empty()
        );
        assert!(!dir.path().join("variants").exists());
    }
}
