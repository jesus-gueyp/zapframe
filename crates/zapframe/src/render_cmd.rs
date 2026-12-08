//! `zapframe render` and `zapframe verify`: scene → GPU frames (+ HyperFrames text overlay) →
//! ffmpeg encode with metadata scrub → verification, plus a JSON report next to the video.
//! The render also measures its QA (flicker in static regions, the loop seam of a loop; see
//! `zf_render::QaMeter`) and its internal throughput; QA failures fail the render and `verify`.

use serde::Serialize;
use std::path::{Path, PathBuf};
use std::time::Instant;
use zf_core::{Issue, Outcome, Reported};
use zf_export::{
    EncodeReport, EncodeSpec, Encoder, Expect, Profile, VerifyReport, output_frame_count,
};
use zf_render::{AdapterReport, FLICKER_MAX, LOOP_SEAM_MAX, Qa, Renderer};
use zf_scene::Scene;

/// Frames timed for `Timings::internal_fps`.
const FPS_SAMPLE_FRAMES: u32 = 120;

/// Seconds spent in each stage.
#[derive(Debug, Clone, Serialize)]
pub struct Timings {
    /// Soundtrack build (earshot sounds come from the cache after the first run).
    pub audio_s: f64,
    pub overlay_s: f64,
    /// Rendering and encoding overlap (frames stream into ffmpeg as they are read back).
    pub render_encode_s: f64,
    /// Internal render throughput in frames per second: a second pass over the first
    /// `FPS_SAMPLE_FRAMES` frames without encode (composed, quantised, upscaled and read back),
    /// timed after the loop prewarm.
    pub internal_fps: f64,
    /// Wall time of that pass, prewarm included.
    pub internal_s: f64,
    pub verify_s: f64,
    pub total_s: f64,
}

/// Written to `<out>/<name>-<profile>.report.json` and returned as the command's `data`.
#[derive(Debug, Clone, Serialize)]
pub struct RenderReport {
    pub scene: String,
    pub profile: Profile,
    pub output: PathBuf,
    pub report_file: PathBuf,
    /// Frames rendered by the pixel layer (scene fps × duration).
    pub frames: u32,
    /// Frames in the delivered file: `frames * profile fps / scene fps`, rounded like ffmpeg's `fps` filter.
    pub output_frames: u32,
    /// BLAKE3 over every raw RGBA 1080x1920 pixel-layer frame, in order, before encoding.
    /// Identical across runs on the same machine (determinism check).
    pub frames_blake3: String,
    /// SHA-256 over the decoded overlay frames, when the scene has overlays.
    pub overlay_sha256: Option<String>,
    pub adapter: AdapterReport,
    pub timings: Timings,
    pub encode: EncodeReport,
    /// Flicker in static regions and, for a loop, the loop seam, measured over every frame.
    pub qa: Qa,
    /// The soundtrack muxed into the video, when the scene has an `audio` block.
    pub audio: Option<zf_audio::soundtrack::Soundtrack>,
    /// File checks plus the QA checks (`qa.flicker`, and `qa.loop_seam` for a loop).
    pub verify: VerifyReport,
}

fn issue(code: &str, path: impl Into<String>, msg: impl Into<String>, hint: &str) -> Issue {
    Issue::new(code, path, msg, hint)
}

/// Read, parse and validate a scene file (BOM tolerated), keeping warnings.
pub(crate) fn load_scene(path: &Path) -> Result<(Scene, Vec<Issue>), Vec<Issue>> {
    // `load_and_validate` owns the friendly I/O + validation errors; run it first.
    let summary = zf_scene::load_and_validate(path)?;
    let text = std::fs::read_to_string(path).map_err(|e| {
        vec![issue(
            "scene.io",
            path.display().to_string(),
            format!("cannot read {}: {e}", path.display()),
            "check the path and file permissions",
        )]
    })?;
    let text = text.strip_prefix('\u{feff}').unwrap_or(&text);
    let scene = zf_scene::parse_str(text)?.data;
    Ok((scene, summary.warnings))
}

pub struct RenderArgs<'a> {
    pub scene: &'a Path,
    pub out: &'a Path,
    pub profile: Profile,
    pub keep_work: bool,
}

/// What the render stages produce before verification.
struct Staged {
    overlay_s: f64,
    overlay: Option<zf_hyperframes::OverlayOutput>,
    frames: u32,
    frames_blake3: String,
    adapter: AdapterReport,
    render_encode_s: f64,
    encode: EncodeReport,
    qa: Qa,
    internal_fps: f64,
    internal_s: f64,
}

/// Stages 1 and 2: overlay, then GPU frames streamed into ffmpeg. The MP4 is written to
/// `partial` and renamed to `output` once the encoder finished; on any error `partial` is gone.
fn stage(
    scene: &Scene,
    profile: Profile,
    work: &Path,
    partial: &Path,
    output: &Path,
    audio: Option<&Path>,
) -> Result<Staged, Vec<Issue>> {
    // 1. Overlay (HyperFrames), only when the scene has overlays.
    let t_overlay = Instant::now();
    let overlay = if scene.overlays.is_empty() {
        None
    } else {
        let bin = zf_doctor::find_hyperframes().ok_or_else(|| {
            vec![issue(
                "overlay.hyperframes_missing",
                "/overlays",
                "the scene has text overlays but HyperFrames is not installed",
                "run `zapframe doctor` and follow the hyperframes hint",
            )]
        })?;
        zf_hyperframes::render_overlay(scene, work, &bin)?.data
    };
    let overlay_s = t_overlay.elapsed().as_secs_f64();

    // 2. Pixel layer on the GPU, streamed into ffmpeg.
    let t_render = Instant::now();
    let mut renderer = Renderer::new(scene)?;
    let frames = renderer.frame_count();
    let encoded = (|| {
        let mut encoder = Encoder::start(EncodeSpec {
            profile,
            fps: scene.canvas.fps,
            frames,
            overlay: overlay.as_ref().map(|o| o.seq.clone()),
            audio: audio.map(Path::to_path_buf),
            out: partial.to_path_buf(),
        })?;
        let mut hasher = blake3::Hasher::new();
        // An error here drops `encoder`, which kills ffmpeg.
        let qa = renderer.render_all_qa(&mut |_, rgba| {
            hasher.update(rgba);
            encoder.push_frame(rgba)
        })?;
        let mut encode = encoder.finish()?;
        std::fs::rename(partial, output).map_err(|e| {
            vec![issue(
                "render.io",
                output.display().to_string(),
                format!("cannot move the finished video into place: {e}"),
                "check permissions of --out",
            )]
        })?;
        encode.out = output.to_path_buf();
        Ok::<_, Vec<Issue>>((encode, hasher.finalize().to_hex().to_string(), qa))
    })();
    let (encode, frames_blake3, qa) = match encoded {
        Ok(v) => v,
        Err(e) => {
            let _ = std::fs::remove_file(partial);
            return Err(e);
        }
    };
    let render_encode_s = t_render.elapsed().as_secs_f64();
    // Throughput without the encoder in the way, sampled so it does not double the render time.
    let t_internal = Instant::now();
    let internal_fps = renderer.internal_fps(0..frames.min(FPS_SAMPLE_FRAMES))?;
    let internal_s = t_internal.elapsed().as_secs_f64();
    Ok(Staged {
        overlay_s,
        overlay,
        frames,
        frames_blake3,
        adapter: renderer.adapter(),
        render_encode_s,
        encode,
        qa,
        internal_fps,
        internal_s,
    })
}

pub fn render(args: RenderArgs<'_>) -> Outcome<RenderReport> {
    let t0 = Instant::now();
    let (scene, mut warnings) = load_scene(args.scene)?;
    if scene.canvas.fps != 60 && args.profile != Profile::Draft {
        return Err(vec![issue(
            "render.fps",
            "/canvas/fps",
            format!(
                "the {} profile is 60 fps but the scene is {} fps",
                args.profile.name(),
                scene.canvas.fps
            ),
            "set canvas.fps to 60, or render with --profile draft",
        )]);
    }
    std::fs::create_dir_all(args.out).map_err(|e| {
        vec![issue(
            "render.io",
            args.out.display().to_string(),
            format!("cannot create the output directory: {e}"),
            "pass a writable --out directory",
        )]
    })?;
    let stem = format!("{}-{}", scene.name, args.profile.name());
    let output = args.out.join(format!("{stem}.mp4"));
    let partial = args.out.join(format!("{stem}.mp4.partial"));
    let report_file = args.out.join(format!("{stem}.report.json"));
    let work = args.out.join(format!(".work-{stem}"));
    // Nothing from a previous run may be mistaken for this run's result.
    let _ = std::fs::remove_file(&report_file);
    let _ = std::fs::remove_file(&partial);
    let _ = std::fs::remove_dir_all(&work);

    // 0. Soundtrack, when the scene has one.
    let t_audio = Instant::now();
    let wav = work.join("soundtrack.wav");
    let sound = match crate::audio_cmd::soundtrack(&scene, args.scene, &wav) {
        Ok(s) => s,
        Err(e) => {
            if !args.keep_work {
                let _ = std::fs::remove_dir_all(&work);
            }
            return Err(e);
        }
    };
    let audio_s = t_audio.elapsed().as_secs_f64();
    let sound = sound.map(|r| {
        warnings.extend(r.warnings);
        r.data
    });
    let staged = stage(
        &scene,
        args.profile,
        &work,
        &partial,
        &output,
        sound.as_ref().map(|_| wav.as_path()),
    );
    if !args.keep_work {
        let _ = std::fs::remove_dir_all(&work);
    }
    let staged = staged?;
    let frames = staged.frames;
    let output_frames = output_frame_count(args.profile, scene.canvas.fps, frames);

    // 3. Verify the delivered file.
    let t_verify = Instant::now();
    let mut verify = zf_export::run_checks(
        &output,
        &Expect::with_output_frames(args.profile, output_frames).with_audio(sound.is_some()),
    )?;
    let qa_json = serde_json::to_value(&staged.qa).expect("qa serializes");
    for (id, ok, detail) in qa_checks(&qa_json) {
        verify.add_check(id, ok, detail);
    }
    let verify_s = t_verify.elapsed().as_secs_f64();

    let report = RenderReport {
        scene: scene.name.clone(),
        profile: args.profile,
        output,
        report_file: report_file.clone(),
        frames,
        output_frames,
        frames_blake3: staged.frames_blake3,
        overlay_sha256: staged.overlay.map(|o| o.sha256),
        adapter: staged.adapter,
        timings: Timings {
            audio_s,
            overlay_s: staged.overlay_s,
            render_encode_s: staged.render_encode_s,
            internal_fps: staged.internal_fps,
            internal_s: staged.internal_s,
            verify_s,
            total_s: t0.elapsed().as_secs_f64(),
        },
        encode: staged.encode,
        qa: staged.qa,
        audio: sound,
        verify,
    };
    let json = serde_json::to_string_pretty(&report).expect("report serializes");
    std::fs::write(&report_file, json).map_err(|e| {
        vec![issue(
            "render.io",
            report_file.display().to_string(),
            format!("cannot write the report: {e}"),
            "check free space and permissions of --out",
        )]
    })?;
    if !report.verify.passed {
        return Err(report.verify.issues());
    }
    Ok(Reported {
        data: report,
        warnings,
    })
}

/// The QA checks of a render's `qa` section (as written in the report): `qa.flicker`, and
/// `qa.loop_seam` when the clip loops. Each value is held to the current threshold.
fn qa_checks(qa: &serde_json::Value) -> Vec<(&'static str, bool, String)> {
    let mut checks = Vec::new();
    let num = |v: &serde_json::Value, k: &str| v.get(k).and_then(serde_json::Value::as_f64);
    if let Some(f) = qa.get("flicker") {
        let value = num(f, "value").unwrap_or(f64::INFINITY);
        checks.push((
            "qa.flicker",
            value <= FLICKER_MAX,
            format!(
                "{value:.5} of {} static cells changed palette colour (threshold {FLICKER_MAX})",
                num(f, "static_cells").unwrap_or(0.0)
            ),
        ));
    }
    if let Some(s) = qa.get("loop_seam").filter(|s| !s.is_null()) {
        let value = num(s, "value").unwrap_or(f64::INFINITY);
        checks.push((
            "qa.loop_seam",
            value <= LOOP_SEAM_MAX,
            format!(
                "the wrap changes {value:.2}x the typical frame step ({:.5} vs {:.5}; threshold {LOOP_SEAM_MAX})",
                num(s, "seam").unwrap_or(0.0),
                num(s, "typical").unwrap_or(0.0)
            ),
        ));
    }
    checks
}

/// The sibling render report of `mp4`, when there is one.
fn sibling_report(mp4: &Path) -> Option<serde_json::Value> {
    let report = mp4.with_extension("report.json");
    serde_json::from_str(&std::fs::read_to_string(report).ok()?).ok()
}

/// Verify a finished MP4. The expected output frame count comes from `--frames` or else from the
/// sibling render report; when that report holds the render's QA, its checks are verified too.
pub fn verify(mp4: &Path, profile: Profile, frames: Option<u32>) -> Outcome<VerifyReport> {
    let report = sibling_report(mp4);
    let from_report = report
        .as_ref()
        .and_then(|v| v.get("output_frames")?.as_u64())
        .map(|n| n as u32);
    let frames = frames.or(from_report).ok_or_else(|| {
        vec![issue(
            "verify.frames_unknown",
            mp4.display().to_string(),
            "the expected frame count is unknown",
            "pass --frames <n> (frames in the output file), or keep the .report.json written by `zapframe render` next to the video",
        )]
    })?;
    let audio = report
        .as_ref()
        .is_some_and(|v| v.get("audio").is_some_and(|a| !a.is_null()));
    let mut verify = zf_export::run_checks(
        mp4,
        &Expect::with_output_frames(profile, frames).with_audio(audio),
    )?;
    if let Some(qa) = report.as_ref().and_then(|v| v.get("qa")) {
        for (id, ok, detail) in qa_checks(qa) {
            verify.add_check(id, ok, detail);
        }
    }
    if verify.passed {
        Ok(Reported::clean(verify))
    } else {
        Err(verify.issues())
    }
}

pub fn human(r: &RenderReport) -> String {
    let audio = r.audio.as_ref().map_or_else(String::new, |a| {
        format!("\n  {}", crate::audio_cmd::human_line(a))
    });
    let text = format!(
        "rendered {} ({} frames, {}) on {} [{}{}]\n  overlay {:.1}s · render+encode {:.1}s · verify {:.1}s · total {:.1}s\n  internal render {:.0} fps · flicker {:.5} · loop seam {}\n  verify: {}\n  report: {}",
        r.output.display(),
        r.frames,
        r.profile.name(),
        r.adapter.name,
        r.adapter.backend,
        if r.adapter.software { ", software" } else { "" },
        r.timings.overlay_s,
        r.timings.render_encode_s,
        r.timings.verify_s,
        r.timings.total_s,
        r.timings.internal_fps,
        r.qa.flicker.value,
        r.qa.loop_seam
            .as_ref()
            .map_or("n/a".to_string(), |s| format!("{:.2}x", s.value)),
        r.verify.summary,
        r.report_file.display(),
    );
    format!("{text}{audio}")
}
