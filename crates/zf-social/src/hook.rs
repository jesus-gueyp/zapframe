//! Hook report: signals measured in the first 1.5 s of an exported video.
//!
//! Frames are decoded with ffmpeg from the finished MP4, so the burned-in text overlays count.
//! Sampling is at 30 fps (45 frames): half the decode and compare cost of 60 fps, with a 33 ms
//! resolution that is far finer than the 0.3 s "instant" threshold of the score. Frames are
//! streamed one at a time (a 1080x1920 RGBA frame is 8.3 MB), never held all at once.

use serde::Serialize;
use std::io::Read;
use std::path::Path;
use std::process::{Command, Stdio};
use zf_core::{Issue, Outcome, Reported};
use zf_render::{FRAME_BYTES, frame_change};
use zf_scene::{Overlay, Scene, safe_zones};

/// Length of the measured window in seconds.
pub const WINDOW_S: f64 = 1.5;
/// Sampling rate of the measurement.
pub const SAMPLE_FPS: u32 = 30;
/// A frame differs visibly when its mean absolute RGB difference from the previous frame (0 to 1,
/// as `zf_render::frame_change`) reaches this: a change spread over the picture.
pub const VISIBLE_CHANGE: f32 = 0.005;
/// A pixel changed when one of its channels moved by at least this much (of 255) from the first
/// frame.
pub const PIXEL_CHANGE: u8 = 24;
/// ...and a frame differs visibly when this share of its pixels changed: a local change, such as
/// a caption popping in. Measured on a real render: twinkling stars move 0.01-0.03 % of the
/// pixels, a 48 px caption line about 0.4 %.
pub const VISIBLE_SHARE: f32 = 0.002;
/// Share of the pixels of two RGBA frames of the same size whose largest channel difference is
/// at least [`PIXEL_CHANGE`].
pub fn changed_share(a: &[u8], b: &[u8]) -> f32 {
    let (pa, _) = a.as_chunks::<4>();
    let (pb, _) = b.as_chunks::<4>();
    if pa.is_empty() {
        return 0.0;
    }
    let changed = pa
        .iter()
        .zip(pb)
        .filter(|(x, y)| (0..3).any(|c| x[c].abs_diff(y[c]) >= PIXEL_CHANGE))
        .count();
    changed as f32 / pa.len() as f32
}

/// Score curves (see [`score`]).
pub const INSTANT_S: f64 = 0.3;
pub const TEXT_BY_S: f64 = 1.0;
pub const MOTION_FULL: f32 = 0.02;
pub const CONTRAST_FULL: f32 = 0.2;
pub const SOUND_FULL_DBFS: f32 = -30.0;
pub const SOUND_ZERO_DBFS: f32 = -60.0;

/// The hook text found in the scene and where it may be covered.
#[derive(Debug, Clone, Serialize, schemars::JsonSchema)]
pub struct HookText {
    pub id: String,
    pub text: String,
    /// `hook` or `text`.
    pub kind: String,
    pub start_s: f64,
    pub size_px: u32,
    /// Network ids whose app UI may cover the text box (see `zf_scene::safe_zones`).
    pub covered_by: Vec<String>,
}

/// What zapframe measured in the opening seconds, and the score it derives from them.
#[derive(Debug, Clone, Default, Serialize, schemars::JsonSchema)]
pub struct HookSignals {
    /// 0 to 10, from the measured signals alone.
    pub measured_score: f32,
    /// First time a frame differs visibly from the first or previous frame; `None` when nothing
    /// changes in the window.
    pub first_change_s: Option<f64>,
    /// Mean change between consecutive sampled frames, 0 to 1.
    pub motion: f32,
    /// Mean RMS contrast (standard deviation of luma, 0 to 1) over the sampled frames.
    pub contrast: f32,
    /// The hook text (needs a scene).
    pub text: Option<HookText>,
    /// RMS level in dBFS of the first second of audio; `None` without an audio stream.
    pub sound_dbfs: Option<f32>,
    pub frames_sampled: u32,
    /// One plain sentence per signal that lowered the score.
    pub notes: Vec<String>,
}

/// Inputs of [`score`].
#[derive(Debug, Clone, Copy)]
pub struct ScoreInput<'a> {
    pub first_change_s: Option<f64>,
    pub motion: f32,
    pub contrast: f32,
    pub text: Option<&'a HookText>,
    pub sound_dbfs: Option<f32>,
}

fn unit(x: f64) -> f64 {
    x.clamp(0.0, 1.0)
}

/// The measured score, 0 to 10 (one decimal), and a note per signal that lost points.
/// Up to 2.5 first visible change (full at or before 0.3 s, linear to 0 at 1.5 s); 2.0 motion
/// (full at a mean change of 0.02); 1.5 contrast (full at 0.2); 2.5 text (needs a scene: shown by
/// 1.0 s, falling to 0 at 1.5 s, times the share of the four networks that do not cover it); 1.5
/// sound (full at -30 dBFS or louder, 0 at -60). The weights sum to 10.
pub fn score(i: &ScoreInput<'_>) -> (f32, Vec<String>) {
    let mut notes = Vec::new();
    let change = match i.first_change_s {
        None => {
            notes.push("Nothing visibly changes in the first 1.5 s.".to_string());
            0.0
        }
        Some(t) => {
            let p = 2.5 * unit((WINDOW_S - t) / (WINDOW_S - INSTANT_S));
            if t > INSTANT_S {
                notes.push(format!(
                    "The first visible change comes at {t:.2} s; at 0.3 s or earlier scores full."
                ));
            }
            p
        }
    };
    let motion = 2.0 * unit(f64::from(i.motion / MOTION_FULL));
    if motion < 2.0 {
        notes.push(format!(
            "Little movement in the first 1.5 s (mean change {:.3}).",
            i.motion
        ));
    }
    let contrast = 1.5 * unit(f64::from(i.contrast / CONTRAST_FULL));
    if contrast < 1.5 {
        notes.push(format!(
            "Low image contrast in the first 1.5 s ({:.2}).",
            i.contrast
        ));
    }
    let text = match i.text {
        None => {
            notes.push("No hook text was scored: pass --scene with a hook overlay.".to_string());
            0.0
        }
        Some(t) => {
            let timing = unit((WINDOW_S - t.start_s) / (WINDOW_S - TEXT_BY_S));
            let nets = safe_zones::SAFE_ZONES.len();
            let clear = nets - t.covered_by.len().min(nets);
            if t.start_s > TEXT_BY_S {
                notes.push(format!(
                    "The hook text appears at {:.2} s; by 1.0 s scores full.",
                    t.start_s
                ));
            }
            if !t.covered_by.is_empty() {
                notes.push(format!(
                    "The hook text may be covered by the app UI on: {}.",
                    t.covered_by.join(", ")
                ));
            }
            2.5 * timing * clear as f64 / nets as f64
        }
    };
    let sound = match i.sound_dbfs {
        None => {
            notes.push("There is no sound in the first second.".to_string());
            0.0
        }
        Some(db) => {
            if db < SOUND_FULL_DBFS {
                notes.push(format!(
                    "The first second is quiet ({db:.1} dBFS); -30 dBFS or louder scores full."
                ));
            }
            1.5 * unit(f64::from(
                (db - SOUND_ZERO_DBFS) / (SOUND_FULL_DBFS - SOUND_ZERO_DBFS),
            ))
        }
    };
    let total = (change + motion + contrast + text + sound).clamp(0.0, 10.0);
    (((total * 10.0).round() / 10.0) as f32, notes)
}

/// The hook overlay, else the first text overlay starting by 1.5 s, with the networks that may
/// cover it.
pub fn text_signal(overlays: &[Overlay]) -> Option<HookText> {
    let pick = overlays
        .iter()
        .find(|o| matches!(o, Overlay::Hook(_)))
        .or_else(|| {
            overlays
                .iter()
                .find(|o| matches!(o, Overlay::Text(t) if t.start_s <= WINDOW_S))
        })?;
    let (id, text, kind, start_s, size_px) = match pick {
        Overlay::Hook(h) => (&h.id, &h.text, "hook", h.start_s, h.size_px),
        Overlay::Text(t) => (&t.id, &t.text, "text", t.start_s, t.size_px),
    };
    Some(HookText {
        id: id.clone(),
        text: text.clone(),
        kind: kind.to_string(),
        start_s,
        size_px,
        covered_by: safe_zones::covered_by(pick)
            .iter()
            .map(|(z, _)| z.id.to_string())
            .collect(),
    })
}

fn issue(code: &str, video: &Path, msg: String, hint: &str) -> Issue {
    Issue::new(code, video.display().to_string(), msg, hint)
}

/// Standard deviation of luma (0 to 1) of an RGBA frame, sampling every 4th pixel.
fn rms_contrast(frame: &[u8]) -> f32 {
    let (mut n, mut sum, mut sq) = (0u64, 0f64, 0f64);
    for px in frame.as_chunks::<4>().0.iter().step_by(4) {
        let y = (0.2126 * f64::from(px[0]) + 0.7152 * f64::from(px[1]) + 0.0722 * f64::from(px[2]))
            / 255.0;
        n += 1;
        sum += y;
        sq += y * y;
    }
    let mean = sum / n.max(1) as f64;
    (sq / n.max(1) as f64 - mean * mean).max(0.0).sqrt() as f32
}

/// RMS dBFS of the first second of the file's audio; `None` when it has no audio.
fn sound_level(video: &Path) -> Option<f32> {
    let s = zf_audio::io::decode(video).ok()?;
    let n = s.l.len().min(zf_audio::SR as usize);
    if n == 0 {
        return None;
    }
    let sq: f64 = s.l[..n]
        .iter()
        .chain(&s.r[..n])
        .map(|v| f64::from(*v).powi(2))
        .sum();
    let rms = (sq / (2 * n) as f64).sqrt();
    Some(if rms <= 1e-6 {
        -120.0
    } else {
        (20.0 * rms.log10()) as f32
    })
}

/// Fill `buf` from `r`; false on a clean end of stream before the first byte.
fn read_frame(r: &mut impl Read, buf: &mut [u8]) -> std::io::Result<bool> {
    let mut got = 0;
    while got < buf.len() {
        let n = r.read(&mut buf[got..])?;
        if n == 0 {
            return Ok(false);
        }
        got += n;
    }
    Ok(true)
}

/// Measure the hook of `video` (an MP4), with the scene's overlays when `scene` is given.
pub fn measure(video: &Path, scene: Option<&Scene>) -> Outcome<HookSignals> {
    if !video.is_file() {
        return Err(vec![issue(
            "hook.video_missing",
            video,
            format!("{} does not exist", video.display()),
            "Pass the exported MP4 (render it first).",
        )]);
    }
    let ffmpeg = zf_export::find_ffmpeg().map_err(|i| vec![i])?;
    let decode_err = |msg: String| {
        vec![issue(
            "hook.decode",
            video,
            msg,
            "Check the file plays; re-export it if it is truncated.",
        )]
    };
    let mut child = Command::new(&ffmpeg)
        .args(["-v", "error", "-nostdin", "-t", "1.5", "-i"])
        .arg(video)
        .args([
            "-an",
            "-vf",
            &format!("fps={SAMPLE_FPS},scale=1080:1920:flags=neighbor"),
            "-pix_fmt",
            "rgba",
            "-f",
            "rawvideo",
            "-",
        ])
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .map_err(|e| decode_err(format!("cannot run ffmpeg: {e}")))?;
    let mut out = child.stdout.take().expect("piped stdout");
    let (mut first, mut prev, mut cur) = (
        vec![0u8; FRAME_BYTES],
        vec![0u8; FRAME_BYTES],
        vec![0u8; FRAME_BYTES],
    );
    let (mut frames, mut motion_sum, mut contrast_sum) = (0u32, 0f32, 0f32);
    let mut first_change = None;
    loop {
        match read_frame(&mut out, &mut cur) {
            Ok(true) => {}
            Ok(false) => break,
            Err(e) => return Err(decode_err(format!("cannot read ffmpeg output: {e}"))),
        }
        contrast_sum += rms_contrast(&cur);
        if frames > 0 {
            let step = frame_change(&prev, &cur);
            motion_sum += step;
            if first_change.is_none()
                && (step >= VISIBLE_CHANGE || changed_share(&first, &cur) >= VISIBLE_SHARE)
            {
                first_change = Some(f64::from(frames) / f64::from(SAMPLE_FPS));
            }
        } else {
            first.copy_from_slice(&cur);
        }
        std::mem::swap(&mut prev, &mut cur);
        frames += 1;
    }
    drop(out);
    let mut stderr = String::new();
    if let Some(mut e) = child.stderr.take() {
        let _ = e.read_to_string(&mut stderr);
    }
    let status = child
        .wait()
        .map_err(|e| decode_err(format!("ffmpeg did not finish: {e}")))?;
    if !status.success() || frames == 0 {
        let tail: Vec<&str> = stderr.lines().rev().take(5).collect();
        let tail = tail.into_iter().rev().collect::<Vec<_>>().join(" | ");
        return Err(decode_err(format!(
            "ffmpeg could not decode {}: {tail}",
            video.display()
        )));
    }
    let mut sig = HookSignals {
        first_change_s: first_change,
        motion: if frames > 1 {
            motion_sum / (frames - 1) as f32
        } else {
            0.0
        },
        contrast: contrast_sum / frames as f32,
        text: scene.and_then(|s| text_signal(&s.overlays)),
        sound_dbfs: sound_level(video),
        frames_sampled: frames,
        ..HookSignals::default()
    };
    (sig.measured_score, sig.notes) = score(&ScoreInput {
        first_change_s: sig.first_change_s,
        motion: sig.motion,
        contrast: sig.contrast,
        text: sig.text.as_ref(),
        sound_dbfs: sig.sound_dbfs,
    });
    Ok(Reported::clean(sig))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn text(start: f64, covered: &[&str]) -> HookText {
        HookText {
            id: "h".into(),
            text: "x".into(),
            kind: "hook".into(),
            start_s: start,
            size_px: 100,
            covered_by: covered.iter().map(|s| s.to_string()).collect(),
        }
    }

    fn input(t: Option<&HookText>) -> ScoreInput<'_> {
        ScoreInput {
            first_change_s: Some(0.0),
            motion: 0.02,
            contrast: 0.2,
            text: t,
            sound_dbfs: Some(-20.0),
        }
    }

    #[test]
    fn perfect_hook_scores_ten_with_no_notes() {
        let t = text(0.5, &[]);
        let (s, notes) = score(&input(Some(&t)));
        assert_eq!(s, 10.0);
        assert!(notes.is_empty(), "{notes:?}");
    }

    #[test]
    fn empty_signals_score_zero() {
        let (s, notes) = score(&ScoreInput {
            first_change_s: None,
            motion: 0.0,
            contrast: 0.0,
            text: None,
            sound_dbfs: None,
        });
        assert_eq!(s, 0.0);
        assert_eq!(notes.len(), 5);
    }

    #[test]
    fn changed_share_counts_pixels_over_the_threshold() {
        let a = vec![10u8; 4 * 100];
        let mut b = a.clone();
        b[0] = 10 + PIXEL_CHANGE; // pixel 0, red: changed
        b[4 + 2] = 10 + PIXEL_CHANGE - 1; // pixel 1, blue: under the threshold
        b[8 + 3] = 255; // pixel 2, alpha only: ignored
        assert!((changed_share(&a, &b) - 0.01).abs() < 1e-6);
        assert_eq!(changed_share(&[], &[]), 0.0);
    }

    #[test]
    fn first_change_curve_boundaries() {
        let sc = |c: Option<f64>| {
            let t = text(0.0, &[]);
            let mut i = input(Some(&t));
            i.first_change_s = c;
            score(&i).0
        };
        assert_eq!(sc(Some(0.3)), 10.0);
        assert_eq!(sc(Some(1.5)), 7.5);
        assert_eq!(sc(None), 7.5);
        assert!((sc(Some(0.9)) - 8.8).abs() < 0.06, "{}", sc(Some(0.9)));
    }

    #[test]
    fn text_timing_and_coverage_give_partial_credit() {
        let sc = |t: HookText| score(&input(Some(&t))).0;
        assert_eq!(sc(text(1.0, &[])), 10.0);
        assert_eq!(sc(text(1.5, &[])), 7.5);
        assert_eq!(sc(text(0.0, &["tiktok"])), 9.4);
        assert_eq!(sc(text(0.0, &["a", "b", "c", "d"])), 7.5);
        assert_eq!(score(&input(None)).0, 7.5);
    }

    #[test]
    fn sound_curve_boundaries() {
        let t = text(0.0, &[]);
        let sc = |db: Option<f32>| {
            let mut i = input(Some(&t));
            i.sound_dbfs = db;
            score(&i).0
        };
        assert_eq!(sc(Some(-30.0)), 10.0);
        assert_eq!(sc(Some(-45.0)), 9.3);
        assert_eq!(sc(Some(-60.0)), 8.5);
        assert_eq!(sc(None), 8.5);
    }

    #[test]
    fn motion_and_contrast_saturate() {
        let t = text(0.0, &[]);
        let mut i = input(Some(&t));
        i.motion = 1.0;
        i.contrast = 1.0;
        assert_eq!(score(&i).0, 10.0);
        i.motion = 0.01;
        assert_eq!(score(&i).0, 9.0);
    }

    fn overlay(v: serde_json::Value) -> Overlay {
        serde_json::from_value(v).unwrap()
    }

    #[test]
    fn hook_overlay_is_preferred_and_safe_zone_checked() {
        let t = overlay(serde_json::json!({
            "type": "text", "id": "t", "text": "Hi", "y_px": 700.0, "size_px": 48,
            "color": "#ffffff", "start_s": 0.0, "end_s": 1.0
        }));
        let h = overlay(serde_json::json!({
            "type": "hook", "id": "h", "text": "Hola", "y_px": 1450.0, "size_px": 64,
            "color": "#ffffff", "start_s": 0.4, "end_s": 2.0
        }));
        let s = text_signal(&[t.clone(), h]).unwrap();
        assert_eq!(
            (s.id.as_str(), s.kind.as_str(), s.start_s),
            ("h", "hook", 0.4)
        );
        assert_eq!(s.size_px, 64);
        assert_eq!(s.covered_by.len(), 4);
        let s = text_signal(&[t]).unwrap();
        assert_eq!((s.kind.as_str(), s.covered_by.len()), ("text", 0));
        assert!(text_signal(&[]).is_none());
    }

    #[test]
    fn late_text_overlay_is_ignored() {
        let t = overlay(serde_json::json!({
            "type": "text", "id": "t", "text": "Hi", "y_px": 700.0, "size_px": 48,
            "color": "#ffffff", "start_s": 2.0, "end_s": 3.0
        }));
        assert!(text_signal(&[t]).is_none());
    }

    #[test]
    fn example_scene_text_is_found() {
        let p =
            Path::new(env!("CARGO_MANIFEST_DIR")).join("../../examples/scenes/m1-skeleton.json");
        let scene = zf_scene::parse_str(&std::fs::read_to_string(p).unwrap())
            .unwrap()
            .data;
        let h = text_signal(&scene.overlays).unwrap();
        assert_eq!((h.kind.as_str(), h.id.as_str()), ("text", "message"));
        assert!(h.covered_by.len() == 4, "{:?}", h.covered_by);
    }
}
