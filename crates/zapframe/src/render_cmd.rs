//! `zapframe render` and `zapframe verify`: scene → GPU frames (+ HyperFrames text overlay) →
//! ffmpeg encode with metadata scrub → verification, plus a JSON report next to the video.

use serde::Serialize;
use std::path::{Path, PathBuf};
use std::time::Instant;
use zf_core::{Issue, Outcome, Reported};
use zf_export::{
    EncodeReport, EncodeSpec, Encoder, Expect, Profile, VerifyReport, output_frame_count,
};
use zf_render::{AdapterReport, Renderer};
use zf_scene::Scene;

/// Seconds spent in each stage.
#[derive(Debug, Clone, Serialize)]
pub struct Timings {
    pub overlay_s: f64,
    /// Rendering and encoding overlap (frames stream into ffmpeg as they are read back).
    pub render_encode_s: f64,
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
    pub verify: VerifyReport,
}

fn issue(code: &str, path: impl Into<String>, msg: impl Into<String>, hint: &str) -> Issue {
    Issue::new(code, path, msg, hint)
}

/// Read, parse and validate a scene file (BOM tolerated), keeping warnings.
fn load_scene(path: &Path) -> Result<(Scene, Vec<Issue>), Vec<Issue>> {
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
}

/// Stages 1 and 2: overlay, then GPU frames streamed into ffmpeg. The MP4 is written to
/// `partial` and renamed to `output` once the encoder finished; on any error `partial` is gone.
fn stage(
    scene: &Scene,
    profile: Profile,
    work: &Path,
    partial: &Path,
    output: &Path,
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
            out: partial.to_path_buf(),
        })?;
        let mut hasher = blake3::Hasher::new();
        // An error here drops `encoder`, which kills ffmpeg.
        renderer.render_all(&mut |_, rgba| {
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
        Ok::<_, Vec<Issue>>((encode, hasher.finalize().to_hex().to_string()))
    })();
    let (encode, frames_blake3) = match encoded {
        Ok(v) => v,
        Err(e) => {
            let _ = std::fs::remove_file(partial);
            return Err(e);
        }
    };
    Ok(Staged {
        overlay_s,
        overlay,
        frames,
        frames_blake3,
        adapter: renderer.adapter(),
        render_encode_s: t_render.elapsed().as_secs_f64(),
        encode,
    })
}

pub fn render(args: RenderArgs<'_>) -> Outcome<RenderReport> {
    let t0 = Instant::now();
    let (scene, warnings) = load_scene(args.scene)?;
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

    let staged = stage(&scene, args.profile, &work, &partial, &output);
    if !args.keep_work {
        let _ = std::fs::remove_dir_all(&work);
    }
    let staged = staged?;
    let frames = staged.frames;
    let output_frames = output_frame_count(args.profile, scene.canvas.fps, frames);

    // 3. Verify the delivered file.
    let t_verify = Instant::now();
    let verify = zf_export::run_checks(
        &output,
        &Expect::with_output_frames(args.profile, output_frames),
    )?;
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
            overlay_s: staged.overlay_s,
            render_encode_s: staged.render_encode_s,
            verify_s,
            total_s: t0.elapsed().as_secs_f64(),
        },
        encode: staged.encode,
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

/// Expected output frame count for `verify` when `--frames` is not given: read
/// `output_frames` from the sibling render report.
fn frames_from_report(mp4: &Path) -> Option<u32> {
    let report = mp4.with_extension("report.json");
    let v: serde_json::Value = serde_json::from_str(&std::fs::read_to_string(report).ok()?).ok()?;
    v.get("output_frames")?.as_u64().map(|n| n as u32)
}

pub fn verify(mp4: &Path, profile: Profile, frames: Option<u32>) -> Outcome<VerifyReport> {
    let frames = frames.or_else(|| frames_from_report(mp4)).ok_or_else(|| {
        vec![issue(
            "verify.frames_unknown",
            mp4.display().to_string(),
            "the expected frame count is unknown",
            "pass --frames <n> (frames in the output file), or keep the .report.json written by `zapframe render` next to the video",
        )]
    })?;
    zf_export::verify(mp4, &Expect::with_output_frames(profile, frames))
}

pub fn human(r: &RenderReport) -> String {
    format!(
        "rendered {} ({} frames, {}) on {} [{}{}]\n  overlay {:.1}s · render+encode {:.1}s · verify {:.1}s · total {:.1}s\n  verify: {}\n  report: {}",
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
        r.verify.summary,
        r.report_file.display(),
    )
}
