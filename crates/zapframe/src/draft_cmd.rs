//! `zapframe draft`: the fast review loop. Renders the pixel layer of the whole clip (or a
//! `--start`/`--end` window) at 540x960 and 60 fps, with no overlay render and no QA passes, into
//! a HyperFrames project that plays it under the live text overlays, writes a contact sheet, and
//! serves the project with `hyperframes preview` in the background. Inside T3 Code
//! (`T3CODE_THREAD_ID` set) the report says so, and the agent opens `studio_url` in the side panel.

use serde::Serialize;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::time::Instant;
use zf_core::{Issue, Outcome, Reported};
use zf_export::{
    EncodeReport, EncodeSpec, Encoder, Expect, Profile, VerifyReport, output_frame_count,
};
use zf_hyperframes::Preview;
use zf_render::{AdapterReport, Renderer};

use crate::render_cmd::load_scene;

/// The draft video's file name inside the project.
const VIDEO: &str = "pixel.mp4";
const CONTACT: &str = "contact.png";
/// Contact sheet grid: 3 columns by 2 rows of 270x480 tiles.
const TILES: u32 = 6;

#[derive(Debug, Clone, Serialize)]
pub struct DraftTimings {
    /// Soundtrack build (earshot sounds come from the cache after the first run).
    pub audio_s: f64,
    /// Rendering and encoding overlap (frames stream into ffmpeg).
    pub render_encode_s: f64,
    pub contact_s: f64,
    pub verify_s: f64,
    pub preview_s: f64,
    pub total_s: f64,
}

#[derive(Debug, Clone, Serialize)]
pub struct DraftReport {
    pub scene: String,
    /// The HyperFrames project served by the preview.
    pub project_dir: PathBuf,
    pub video: PathBuf,
    pub contact_sheet: PathBuf,
    /// Scene time shown, snapped to the scene's frames.
    pub start_s: f64,
    pub end_s: f64,
    /// Pixel-layer frames rendered (scene fps).
    pub frames: u32,
    /// Frames in the draft video (60 fps).
    pub output_frames: u32,
    pub adapter: AdapterReport,
    pub encode: EncodeReport,
    pub timings: DraftTimings,
    pub verify: VerifyReport,
    /// The soundtrack muxed into the draft (the window's part of the full mix), when the scene has
    /// an `audio` block.
    pub audio: Option<zf_audio::soundtrack::Soundtrack>,
    /// When the scene has a hook: one composition per entrance (`hook-pop.html`, ...) in the
    /// project, listed in the Studio's Compositions panel to compare them.
    pub hook_variants: Vec<String>,
    /// The preview server, unless `--no-preview` or HyperFrames is unavailable (then a warning).
    pub preview: Option<Preview>,
    /// Running inside T3 Code: the agent opens `preview.studio_url` in the side panel.
    pub t3: bool,
}

#[derive(Debug, Clone, Serialize)]
pub struct StopReport {
    pub project_dir: PathBuf,
    /// Whether a preview server was running.
    pub stopped: bool,
}

pub struct DraftArgs<'a> {
    pub scene: &'a Path,
    pub out: &'a Path,
    pub start: Option<f64>,
    pub end: Option<f64>,
    pub preview: bool,
    pub port: Option<u16>,
}

fn issue(code: &str, path: impl Into<String>, msg: impl Into<String>, hint: &str) -> Issue {
    Issue::new(code, path, msg, hint)
}

fn io(path: &Path, what: &str, e: &std::io::Error) -> Vec<Issue> {
    vec![issue(
        "draft.io",
        path.display().to_string(),
        format!("cannot {what} {}: {e}", path.display()),
        "check free space and permissions of --out",
    )]
}

/// The project directory of a scene's draft.
fn project_dir(out: &Path, name: &str) -> PathBuf {
    out.join(format!("{name}-draft"))
}

/// The frame range of the window, or why it is invalid.
fn window(
    start: Option<f64>,
    end: Option<f64>,
    fps: u32,
    duration_s: f64,
    frames: u32,
) -> Result<std::ops::Range<u32>, Vec<Issue>> {
    let (s, e) = (start.unwrap_or(0.0), end.unwrap_or(duration_s));
    let bad = |msg: String| {
        vec![issue(
            "draft.window",
            "",
            msg,
            "pass 0 <= --start < --end <= the scene's duration_s",
        )]
    };
    if !(s.is_finite() && e.is_finite()) || s < 0.0 || e > duration_s || s >= e {
        return Err(bad(format!(
            "window {s}..{e} s is not inside the clip (0..{duration_s} s)"
        )));
    }
    let f0 = (s * f64::from(fps)).round() as u32;
    let f1 = ((e * f64::from(fps)).round() as u32).min(frames);
    if f1 <= f0 {
        return Err(bad(format!(
            "window {s}..{e} s holds no frame at {fps} fps"
        )));
    }
    Ok(f0..f1)
}

/// Six evenly spaced frames of the draft, tiled 3x2 at 270x480.
fn contact_sheet(video: &Path, frames: u32, out: &Path) -> Result<(), Vec<Issue>> {
    let ffmpeg = zf_export::find_ffmpeg().map_err(|i| vec![i])?;
    let step = frames.div_ceil(TILES).max(1);
    let vf = format!("select='not(mod(n\\,{step}))',scale=270:480:flags=neighbor,tile=3x2");
    let o = Command::new(&ffmpeg)
        .args(["-v", "error", "-y", "-i"])
        .arg(video)
        .args(["-vf", &vf, "-frames:v", "1", "-update", "1"])
        .arg(out)
        .output()
        .map_err(|e| io(&ffmpeg, "run", &e))?;
    if !o.status.success() {
        return Err(vec![issue(
            "draft.contact_sheet",
            out.display().to_string(),
            format!(
                "ffmpeg could not write the contact sheet: {}",
                String::from_utf8_lossy(&o.stderr).trim()
            ),
            "run `zapframe doctor` to check ffmpeg",
        )]);
    }
    Ok(())
}

pub fn draft(args: DraftArgs<'_>) -> Outcome<DraftReport> {
    let t0 = Instant::now();
    let (scene, mut warnings) = load_scene(args.scene)?;
    let c = &scene.canvas;
    let total = (c.duration_s * f64::from(c.fps)).round() as u32;
    let range = window(args.start, args.end, c.fps, c.duration_s, total)?;
    let dir = project_dir(args.out, &scene.name);
    std::fs::create_dir_all(&dir).map_err(|e| io(&dir, "create", &e))?;
    let video = dir.join(VIDEO);
    let partial = dir.join(format!("{VIDEO}.partial"));
    let contact = dir.join(CONTACT);
    let _ = std::fs::remove_file(&partial);

    // 0. The full mix, cut to the window.
    let t_audio = Instant::now();
    let wav = dir.join("soundtrack.wav");
    let _ = std::fs::remove_file(&wav);
    let sound = match crate::audio_cmd::mix(&scene, args.scene)? {
        None => None,
        Some(r) => {
            warnings.extend(r.warnings);
            let (mut mix, report) = r.data;
            let at = |f: u32| zf_audio::samples(f64::from(f) / f64::from(c.fps));
            let (a, b) = (at(range.start), at(range.end).min(mix.len()));
            mix.l = mix.l[a..b].to_vec();
            mix.r = mix.r[a..b].to_vec();
            crate::audio_cmd::write(&wav, &mix)?;
            Some(report)
        }
    };
    let audio_s = t_audio.elapsed().as_secs_f64();

    // 1. Pixel layer only, streamed into ffmpeg at the draft size and 60 fps.
    let t_render = Instant::now();
    let mut renderer = Renderer::new(&scene)?;
    let frames = range.len() as u32;
    let encoded = (|| {
        let mut encoder = Encoder::start(EncodeSpec {
            profile: Profile::Draft,
            fps: c.fps,
            frames,
            overlay: None,
            audio: sound.as_ref().map(|_| wav.clone()),
            out: partial.clone(),
        })?;
        renderer.render_frames(range.clone(), &mut |_, rgba| encoder.push_frame(rgba))?;
        let mut encode = encoder.finish()?;
        std::fs::rename(&partial, &video).map_err(|e| io(&video, "move into place", &e))?;
        encode.out = video.clone();
        Ok::<_, Vec<Issue>>(encode)
    })();
    let encode = encoded.inspect_err(|_| {
        let _ = std::fs::remove_file(&partial);
    })?;
    let render_encode_s = t_render.elapsed().as_secs_f64();
    let output_frames = output_frame_count(Profile::Draft, c.fps, frames);

    // 2. Contact sheet and the file checks (no QA passes in a draft).
    let t_contact = Instant::now();
    contact_sheet(&video, output_frames, &contact)?;
    let contact_s = t_contact.elapsed().as_secs_f64();
    let t_verify = Instant::now();
    let verify = zf_export::run_checks(
        &video,
        &Expect::with_output_frames(Profile::Draft, output_frames)
            .with_audio(sound.is_some())
            .with_loudness(false),
    )?;
    let verify_s = t_verify.elapsed().as_secs_f64();
    if !verify.passed {
        return Err(verify.issues());
    }

    // 3. The HyperFrames project and its preview server.
    let (start_s, end_s) = (
        f64::from(range.start) / f64::from(c.fps),
        f64::from(range.end) / f64::from(c.fps),
    );
    let hook_variants = zf_hyperframes::write_draft_project(&scene, &dir, VIDEO, start_s, end_s)
        .map_err(|i| vec![i])?;
    let t_preview = Instant::now();
    let preview = if args.preview {
        match zf_doctor::find_hyperframes() {
            None => {
                warnings.push(issue(
                    "preview.unavailable",
                    dir.display().to_string(),
                    "HyperFrames is not installed, so the preview server was not started",
                    "run `zapframe doctor` and follow the hyperframes hint, then run the draft again",
                ));
                None
            }
            Some(bin) => Some(zf_hyperframes::start_preview(&bin, &dir, args.port)?),
        }
    } else {
        None
    };
    let preview_s = t_preview.elapsed().as_secs_f64();

    Ok(Reported {
        data: DraftReport {
            scene: scene.name.clone(),
            project_dir: dir,
            video,
            contact_sheet: contact,
            start_s,
            end_s,
            frames,
            output_frames,
            adapter: renderer.adapter(),
            encode,
            timings: DraftTimings {
                audio_s,
                render_encode_s,
                contact_s,
                verify_s,
                preview_s,
                total_s: t0.elapsed().as_secs_f64(),
            },
            verify,
            audio: sound,
            hook_variants,
            preview,
            t3: std::env::var_os("T3CODE_THREAD_ID").is_some(),
        },
        warnings,
    })
}

/// Stop the preview server of a scene's draft project.
pub fn stop(scene: &Path, out: &Path) -> Outcome<StopReport> {
    let (scene, _) = load_scene(scene)?;
    let dir = project_dir(out, &scene.name);
    let bin = zf_doctor::find_hyperframes().ok_or_else(|| {
        vec![issue(
            "preview.hyperframes_missing",
            dir.display().to_string(),
            "HyperFrames is not installed",
            "run `zapframe doctor` and follow the hyperframes hint",
        )]
    })?;
    let stopped = zf_hyperframes::stop_preview(&bin, &dir)?;
    Ok(Reported::clean(StopReport {
        project_dir: dir,
        stopped,
    }))
}

pub fn human(r: &DraftReport) -> String {
    let mut s = format!(
        "draft {} ({:.2}-{:.2} s, {} frames at 540x960 60 fps) on {}\n  render+encode {:.1}s · contact {:.1}s · verify {:.1}s · preview {:.1}s · total {:.1}s\n  contact sheet: {}",
        r.video.display(),
        r.start_s,
        r.end_s,
        r.output_frames,
        r.adapter.name,
        r.timings.render_encode_s,
        r.timings.contact_s,
        r.timings.verify_s,
        r.timings.preview_s,
        r.timings.total_s,
        r.contact_sheet.display(),
    );
    if !r.hook_variants.is_empty() {
        s.push_str(&format!(
            "\n  hook variants (Studio compositions): {}",
            r.hook_variants.join(", ")
        ));
    }
    if let Some(p) = &r.preview {
        s.push_str(&format!("\n  preview ({}): {}", p.state, p.studio_url));
        if r.t3 {
            s.push_str("\n  T3 Code detected: the agent opens the preview in the side panel");
        }
    }
    s
}

pub fn human_stop(r: &StopReport) -> String {
    if r.stopped {
        format!("preview stopped: {}", r.project_dir.display())
    } else {
        format!("no preview was running for {}", r.project_dir.display())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn window_defaults_to_the_whole_clip() {
        assert_eq!(window(None, None, 60, 5.0, 300).unwrap(), 0..300);
    }

    #[test]
    fn window_snaps_to_frames() {
        assert_eq!(window(Some(1.0), Some(2.5), 30, 5.0, 150).unwrap(), 30..75);
    }

    #[test]
    fn window_outside_the_clip_is_rejected() {
        for (s, e) in [
            (Some(-1.0), None),
            (None, Some(6.0)),
            (Some(3.0), Some(2.0)),
        ] {
            let err = window(s, e, 60, 5.0, 300).unwrap_err();
            assert_eq!(err[0].code, "draft.window");
        }
    }
}
