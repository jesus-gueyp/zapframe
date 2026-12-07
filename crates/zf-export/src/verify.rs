//! Output verification (S3): container and codec checks via ffprobe, metadata checks via the
//! box walker.

use crate::boxes::{BoxInfo, walk_boxes};
use crate::encode::{Profile, find_tool, install_hint};
use schemars::JsonSchema;
use serde::Serialize;
use std::path::{Path, PathBuf};
use std::process::Command;
use zf_core::{Issue, Outcome, Reported};

/// What a finished file must look like.
#[derive(Debug, Clone)]
pub struct Expect {
    pub profile: Profile,
    pub width: u32,
    pub height: u32,
    pub fps: u32,
    pub frames: u32,
    /// The file must carry a soundtrack. Audio checks also run whenever the file has one.
    pub audio: bool,
    /// Check loudness and true peak of the audio (off for a draft of a window of the clip).
    pub loudness: bool,
}

impl Expect {
    /// The same expectation, requiring a soundtrack.
    pub fn with_audio(mut self, audio: bool) -> Self {
        self.audio = audio;
        self
    }

    /// The same expectation, with or without the loudness and true-peak checks.
    pub fn with_loudness(mut self, loudness: bool) -> Self {
        self.loudness = loudness;
        self
    }

    /// `frames_at_60fps` is the scene frame count at 60 fps; every profile delivers 60 fps.
    pub fn for_profile(profile: Profile, frames_at_60fps: u32) -> Self {
        let (width, height) = profile.size();
        let frames = frames_at_60fps;
        Self {
            profile,
            width,
            height,
            fps: profile.fps(),
            frames,
            audio: false,
            loudness: true,
        }
    }

    /// `frames` is the expected number of frames in the output file itself.
    pub fn with_output_frames(profile: Profile, frames: u32) -> Self {
        let (width, height) = profile.size();
        Self {
            profile,
            width,
            height,
            fps: profile.fps(),
            frames,
            audio: false,
            loudness: true,
        }
    }
}

/// Frames the encoder's `fps` filter emits for `frames` scene frames at `scene_fps`:
/// `frames * profile_fps / scene_fps` rounded half up (ffmpeg's default `round=near`; exact
/// halves go up). Checked with ffprobe: 301 @60 -> 301, 151 @30 -> 302, 25 @24 -> 63.
pub fn output_frame_count(profile: Profile, scene_fps: u32, frames: u32) -> u32 {
    if scene_fps == 0 {
        return 0;
    }
    ((frames as u64 * profile.fps() as u64 * 2 + scene_fps as u64) / (scene_fps as u64 * 2)) as u32
}

#[derive(Debug, Clone, Serialize, JsonSchema)]
pub struct Check {
    pub id: String,
    pub ok: bool,
    pub detail: String,
}

#[derive(Debug, Clone, Serialize, JsonSchema)]
pub struct VerifyReport {
    pub file: PathBuf,
    pub passed: bool,
    pub summary: String,
    pub checks: Vec<Check>,
}

impl VerifyReport {
    /// One error issue per failed check: `verify.<check_id>`, or the id itself for a render QA
    /// check (`qa.flicker`, `qa.loop_seam`).
    pub fn issues(&self) -> Vec<Issue> {
        self.checks
            .iter()
            .filter(|c| !c.ok)
            .map(|c| {
                let code = if c.id.starts_with("qa.") {
                    c.id.clone()
                } else {
                    format!("verify.{}", c.id)
                };
                Issue::new(code, "", format!("{}: {}", c.id, c.detail), hint_for(&c.id))
            })
            .collect()
    }

    /// Append a check (a render QA check, for example) and update `passed` and `summary`.
    pub fn add_check(&mut self, id: &str, ok: bool, detail: impl Into<String>) {
        push(&mut self.checks, id, ok, detail);
        (self.passed, self.summary) = summarize(&self.checks);
    }
}

/// `passed` and the one-line summary of a list of checks.
fn summarize(checks: &[Check]) -> (bool, String) {
    let failed: Vec<&str> = checks
        .iter()
        .filter(|c| !c.ok)
        .map(|c| c.id.as_str())
        .collect();
    let summary = if failed.is_empty() {
        format!("all {} checks passed", checks.len())
    } else {
        format!(
            "{} of {} checks failed: {}",
            failed.len(),
            checks.len(),
            failed.join(", ")
        )
    };
    (failed.is_empty(), summary)
}

fn hint_for(id: &str) -> &'static str {
    match id {
        "denylist" | "metadata_boxes" | "mdat_sei" => {
            "re-export with `zapframe render`; the scrub flags remove encoder tags and the x264 SEI"
        }
        "faststart" => {
            "re-export with `zapframe render`; it muxes with +faststart so moov precedes mdat"
        }
        "color_tags" => "re-export with `zapframe render`; it tags BT.709 limited range",
        "frames" | "fps" | "size" => {
            "verify with the same --profile used to render, and check the scene fps and duration"
        }
        "codec" | "profile" | "pix_fmt" => "re-export with `zapframe render` (H.264 High, yuv420p)",
        "audio" => {
            "re-export with `zapframe render` from a scene with an `audio` block (AAC-LC 48 kHz stereo)"
        }
        "loudness" | "true_peak" => {
            "re-export with `zapframe render`: it normalizes the mix to -15 LUFS with a -1.5 dBTP limiter"
        }
        "qa.flicker" => {
            "palette pixels change where the picture does not: look for dither or quantisation noise \
             (a barely moving light or surface over a fine palette ramp) and see `qa.flicker` in the report"
        }
        "qa.loop_seam" => {
            "the last frame does not flow into the first: make every motion periodic over the clip \
             (canvas.loop) or lengthen canvas.loop_crossfade_s; see `qa.loop_seam` in the report"
        }
        _ => "re-export with `zapframe render` and verify again",
    }
}

/// Delivery loudness window (PLAN: -16…-14 LUFS) and true-peak limit (≤ -1 dBTP).
pub const LOUDNESS_LUFS: (f64, f64) = (-16.0, -14.0);
pub const TRUE_PEAK_MAX_DBTP: f64 = -1.0;

/// Integrated loudness and true peak of the first audio stream, measured by ffmpeg's `ebur128`
/// filter on the decoded file (independent of the meter that normalized the mix).
pub fn measure_loudness(path: &Path) -> Result<(f64, f64), String> {
    let ffmpeg = crate::find_ffmpeg().map_err(|e| e.message)?;
    let out = Command::new(ffmpeg)
        .args(["-hide_banner", "-nostats", "-nostdin", "-i"])
        .arg(path)
        .args([
            "-map",
            "0:a:0",
            "-af",
            "ebur128=peak=true:framelog=quiet",
            "-f",
            "null",
            "-",
        ])
        .output()
        .map_err(|e| e.to_string())?;
    let err = String::from_utf8_lossy(&out.stderr);
    let last = |key: &str| {
        err.lines()
            .rev()
            .find_map(|l| l.trim().strip_prefix(key))
            .and_then(|v| v.split_whitespace().next()?.parse::<f64>().ok())
    };
    match (out.status.success(), last("I:"), last("Peak:")) {
        (true, Some(i), Some(p)) => Ok((i, p)),
        _ => Err(err
            .lines()
            .last()
            .unwrap_or("no ebur128 summary")
            .to_string()),
    }
}

fn audio_checks(probe: &Path, path: &Path, expect: &Expect, checks: &mut Vec<Check>) {
    let stream = Command::new(probe)
        .args([
            "-v",
            "error",
            "-select_streams",
            "a:0",
            "-show_entries",
            "stream=codec_name,profile,sample_rate,channels",
            "-of",
            "json",
        ])
        .arg(path)
        .output()
        .ok()
        .and_then(|o| serde_json::from_slice::<serde_json::Value>(&o.stdout).ok())
        .and_then(|v| v["streams"].get(0).cloned());
    let Some(a) = stream else {
        if expect.audio {
            push(
                checks,
                "audio",
                false,
                "no audio stream, expected AAC-LC 48 kHz stereo",
            );
        }
        return;
    };
    let (codec, prof) = (
        a["codec_name"].as_str().unwrap_or(""),
        a["profile"].as_str().unwrap_or(""),
    );
    let rate = a["sample_rate"].as_str().unwrap_or("");
    let ch = a["channels"].as_u64().unwrap_or(0);
    push(
        checks,
        "audio",
        codec == "aac" && prof == "LC" && rate == "48000" && ch == 2,
        format!("{codec} {prof} {rate} Hz {ch} ch, expected aac LC 48000 Hz 2 ch"),
    );
    if !expect.loudness {
        return;
    }
    match measure_loudness(path) {
        Ok((i, tp)) => {
            let (lo, hi) = LOUDNESS_LUFS;
            push(
                checks,
                "loudness",
                (lo..=hi).contains(&i),
                format!("{i:.1} LUFS integrated, expected {lo}..{hi}"),
            );
            push(
                checks,
                "true_peak",
                tp <= TRUE_PEAK_MAX_DBTP,
                format!("{tp:.1} dBTP, expected <= {TRUE_PEAK_MAX_DBTP}"),
            );
        }
        Err(e) => {
            for id in ["loudness", "true_peak"] {
                push(checks, id, false, format!("cannot measure: {e}"));
            }
        }
    }
}

const DENYLIST: &[&str] = &[
    "lavf",
    "lavc",
    "x264",
    "ffmpeg",
    "openai",
    "anthropic",
    "claude",
    "midjourney",
    "stable diffusion",
    "generated",
    "generator",
    "prompt",
    "c2pa",
    "jumbf",
    "trainedalgorithmicmedia",
    "digitalsourcetype",
    "hyperframes",
    "zapframe",
];

fn push(checks: &mut Vec<Check>, id: &str, ok: bool, detail: impl Into<String>) {
    checks.push(Check {
        id: id.to_string(),
        ok,
        detail: detail.into(),
    });
}

fn find_sub(hay: &[u8], needle: &[u8]) -> Option<usize> {
    if needle.is_empty() || hay.len() < needle.len() {
        return None;
    }
    hay.windows(needle.len()).position(|w| w == needle)
}

/// Printable-ASCII runs of at least 4 bytes, lowercased. Binary tables (stsz, stco, avcC, ...)
/// rarely form such runs, so numeric payloads cannot spell a denylisted word by accident.
fn ascii_runs(bytes: &[u8]) -> Vec<Vec<u8>> {
    let mut runs = Vec::new();
    let mut cur: Vec<u8> = Vec::new();
    for &b in bytes.iter().chain(std::iter::once(&0u8)) {
        if (0x20..=0x7e).contains(&b) {
            cur.push(b.to_ascii_lowercase());
        } else {
            if cur.len() >= 4 {
                runs.push(std::mem::take(&mut cur));
            }
            cur.clear();
        }
    }
    runs
}

/// Denylist tokens found inside the text runs (`ai` only as a whole word within a run).
fn denylist_hits(runs: &[Vec<u8>]) -> Vec<&'static str> {
    let mut hits: Vec<&'static str> = DENYLIST
        .iter()
        .copied()
        .filter(|t| runs.iter().any(|r| find_sub(r, t.as_bytes()).is_some()))
        .collect();
    if runs.iter().any(|r| has_word_ai(r)) {
        hits.push("ai");
    }
    hits
}

/// The x264 SEI signature inside an mdat payload.
fn has_x264_sei(mdat: &[u8]) -> bool {
    find_sub(mdat, b"x264 - core").is_some()
}

/// Whole-word, case-insensitive `ai` (input already lowercased).
fn has_word_ai(hay: &[u8]) -> bool {
    hay.windows(2).enumerate().any(|(i, w)| {
        w == b"ai"
            && (i == 0 || !hay[i - 1].is_ascii_alphanumeric())
            && hay.get(i + 2).is_none_or(|b| !b.is_ascii_alphanumeric())
    })
}

/// True when the bytes hold a run of at least 4 printable ASCII characters with a letter.
fn has_text(bytes: &[u8]) -> bool {
    let mut run = 0usize;
    let mut letter = false;
    for &b in bytes {
        if (0x20..=0x7e).contains(&b) {
            run += 1;
            letter |= b.is_ascii_alphabetic();
            if run >= 4 && letter {
                return true;
            }
        } else {
            run = 0;
            letter = false;
        }
    }
    false
}

fn ffprobe_missing() -> Issue {
    Issue::new(
        "export.ffprobe_missing",
        "",
        "ffprobe was not found on PATH (or $ZAPFRAME_FFPROBE does not point to a file)",
        format!("ffprobe ships with ffmpeg: {}", install_hint()),
    )
}

/// Locate ffprobe: `$ZAPFRAME_FFPROBE`, then PATH, then next to an explicitly chosen
/// `$ZAPFRAME_FFMPEG`.
pub fn find_ffprobe() -> Result<std::path::PathBuf, Issue> {
    find_tool("ZAPFRAME_FFPROBE", "ffprobe")
        .or_else(|| {
            let ff = std::env::var_os("ZAPFRAME_FFMPEG")?;
            let p = Path::new(&ff).with_file_name(if cfg!(windows) {
                "ffprobe.exe"
            } else {
                "ffprobe"
            });
            p.is_file().then_some(p)
        })
        .ok_or_else(ffprobe_missing)
}

fn parse_rate(v: &str) -> Option<f64> {
    match v.split_once('/') {
        Some((n, d)) => {
            let (n, d): (f64, f64) = (n.parse().ok()?, d.parse().ok()?);
            (d != 0.0).then_some(n / d)
        }
        None => v.parse().ok(),
    }
}

/// Run every S3 check. `Err` only when the tooling itself cannot run; failed checks are
/// reported in the returned `VerifyReport`.
pub fn run_checks(path: &Path, expect: &Expect) -> Result<VerifyReport, Vec<Issue>> {
    let probe = find_ffprobe().map_err(|e| vec![e])?;
    let data = std::fs::read(path).map_err(|e| {
        vec![Issue::new(
            "verify.unreadable",
            "",
            format!("cannot read {}: {e}", path.display()),
            "pass the path of an exported MP4",
        )]
    })?;
    let out = Command::new(&probe)
        .args([
            "-v",
            "error",
            "-count_frames",
            "-select_streams",
            "v:0",
            "-show_entries",
            "stream=codec_name,profile,pix_fmt,width,height,avg_frame_rate,color_space,color_primaries,color_transfer,nb_read_frames",
            "-of",
            "json",
        ])
        .arg(path)
        .output()
        .map_err(|e| {
            vec![Issue::new(
                "verify.ffprobe",
                "",
                format!("cannot run {}: {e}", probe.display()),
                install_hint(),
            )]
        })?;
    let stream = if out.status.success() {
        serde_json::from_slice::<serde_json::Value>(&out.stdout)
            .ok()
            .and_then(|v| v["streams"].get(0).cloned())
    } else {
        None
    };
    let Some(stream) = stream else {
        return Err(vec![Issue::new(
            "verify.ffprobe",
            "",
            format!(
                "ffprobe could not read a video stream: {}",
                String::from_utf8_lossy(&out.stderr).trim()
            ),
            "the file is not a valid MP4; re-export with `zapframe render`",
        )]);
    };
    let text = |k: &str| stream[k].as_str().unwrap_or("").to_string();
    let mut checks = Vec::new();

    let codec = text("codec_name");
    push(
        &mut checks,
        "codec",
        codec == "h264",
        format!("codec_name={codec}, expected h264"),
    );
    let profile = text("profile");
    push(
        &mut checks,
        "profile",
        profile == "High",
        format!("profile={profile}, expected High"),
    );
    let pix = text("pix_fmt");
    push(
        &mut checks,
        "pix_fmt",
        pix == "yuv420p",
        format!("pix_fmt={pix}, expected yuv420p"),
    );
    let (w, h) = (
        stream["width"].as_u64().unwrap_or(0),
        stream["height"].as_u64().unwrap_or(0),
    );
    push(
        &mut checks,
        "size",
        w == expect.width as u64 && h == expect.height as u64,
        format!("{w}x{h}, expected {}x{}", expect.width, expect.height),
    );
    let rate = text("avg_frame_rate");
    let fps = parse_rate(&rate).unwrap_or(0.0);
    push(
        &mut checks,
        "fps",
        (fps - expect.fps as f64).abs() < 0.01,
        format!("avg_frame_rate={rate}, expected {}", expect.fps),
    );
    let frames: u64 = text("nb_read_frames").parse().unwrap_or(0);
    push(
        &mut checks,
        "frames",
        frames == expect.frames as u64,
        format!("{frames} frames, expected {}", expect.frames),
    );
    let (cs, cp, ct) = (
        text("color_space"),
        text("color_primaries"),
        text("color_transfer"),
    );
    push(
        &mut checks,
        "color_tags",
        cs == "bt709" && cp == "bt709" && ct == "bt709",
        format!("colorspace={cs}, primaries={cp}, transfer={ct}, expected bt709 for all"),
    );

    audio_checks(&probe, path, expect, &mut checks);

    match walk_boxes(&data) {
        Err(e) => {
            for id in ["faststart", "metadata_boxes", "denylist", "mdat_sei"] {
                push(&mut checks, id, false, format!("box tree unreadable: {e}"));
            }
        }
        Ok(boxes) => {
            let top: Vec<&BoxInfo> = boxes.iter().filter(|b| b.depth == 0).collect();
            let pos = |k: &[u8; 4]| top.iter().position(|b| b.kind == *k);
            let (moov, mdat) = (pos(b"moov"), pos(b"mdat"));
            push(
                &mut checks,
                "faststart",
                matches!((moov, mdat), (Some(a), Some(b)) if a < b),
                format!(
                    "top-level order: {}",
                    top.iter().map(|b| b.name()).collect::<Vec<_>>().join(", ")
                ),
            );

            let mut flagged = Vec::new();
            for b in &boxes {
                let k = b.name();
                let carries = match k.as_str() {
                    // The `hdlr` of an empty `meta` (`mdir`/`appl`) is ffmpeg scaffolding, not a tag.
                    "udta" | "meta" | "ilst" => boxes.iter().any(|c| {
                        !c.container
                            && c.kind != *b"hdlr"
                            && c.start >= b.payload_start
                            && c.end <= b.end
                            && has_text(&data[c.payload_start..c.end])
                    }),
                    "XMP_" | "uuid" | "jumb" | "c2pa" => has_text(&data[b.payload_start..b.end]),
                    _ => false,
                };
                if carries {
                    flagged.push(b.path.clone());
                }
            }
            push(
                &mut checks,
                "metadata_boxes",
                flagged.is_empty(),
                if flagged.is_empty() {
                    "no udta/meta/XMP_/uuid/jumb/c2pa box carries text".to_string()
                } else {
                    format!("boxes carry text: {}", flagged.join(", "))
                },
            );

            let mut runs: Vec<Vec<u8>> = Vec::new();
            for b in &top {
                if b.kind != *b"mdat" {
                    runs.extend(ascii_runs(&data[b.start..b.end]));
                }
            }
            let hits = denylist_hits(&runs);
            push(
                &mut checks,
                "denylist",
                hits.is_empty(),
                if hits.is_empty() {
                    "no denylisted string outside mdat".to_string()
                } else {
                    format!("denylisted strings outside mdat: {}", hits.join(", "))
                },
            );

            let sei = top
                .iter()
                .filter(|b| b.kind == *b"mdat")
                .any(|b| has_x264_sei(&data[b.payload_start..b.end]));
            push(
                &mut checks,
                "mdat_sei",
                !sei,
                if sei {
                    "mdat contains the x264 SEI signature `x264 - core`".to_string()
                } else {
                    "mdat has no x264 SEI signature".to_string()
                },
            );
        }
    }

    let (passed, summary) = summarize(&checks);
    Ok(VerifyReport {
        file: path.to_path_buf(),
        passed,
        summary,
        checks,
    })
}

/// Verify a finished MP4. Any failed check is an error issue `verify.<check_id>`.
pub fn verify(path: &Path, expect: &Expect) -> Outcome<VerifyReport> {
    let report = run_checks(path, expect)?;
    if report.passed {
        Ok(Reported::clean(report))
    } else {
        Err(report.issues())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn hits(bytes: &[u8]) -> Vec<&'static str> {
        denylist_hits(&ascii_runs(bytes))
    }

    #[test]
    fn binary_table_bytes_do_not_trigger_ai() {
        // stsz-like payload: sample sizes 0x00006169 ("ai" in ASCII) and friends.
        let stsz = [
            0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 3, 0, 0, 0x61, 0x69, 0, 0, 0x61, 0x69, 0, 0, 0x01,
            0x00,
        ];
        assert!(hits(&stsz).is_empty());
    }

    #[test]
    fn udta_text_triggers() {
        let mut b = vec![0u8, 0, 0, 1];
        b.extend_from_slice(b"Generated by AI");
        let h = hits(&b);
        assert!(h.contains(&"generated"), "{h:?}");
        assert!(h.contains(&"ai"), "{h:?}");
        assert_eq!(hits(b"\0\0made by ai\0"), vec!["ai"]);
    }

    #[test]
    fn x264_sei_in_mdat_still_triggers() {
        let mut mdat = vec![0u8, 0, 0, 1, 6, 5];
        mdat.extend_from_slice(b"x264 - core 164 r3095");
        assert!(has_x264_sei(&mdat));
        assert!(!has_x264_sei(&[0u8, 0, 0, 1, 0x65, 0x88]));
        // The denylist scan never sees mdat, so it does not double report.
        assert!(hits(b"\0\0\0\0free").is_empty());
    }

    #[test]
    fn added_checks_update_the_summary_and_qa_issues_keep_their_id() {
        let mut r = VerifyReport {
            file: PathBuf::from("x.mp4"),
            passed: true,
            summary: String::new(),
            checks: Vec::new(),
        };
        r.add_check("frames", true, "ok");
        assert!(r.passed);
        assert_eq!(r.summary, "all 1 checks passed");
        r.add_check("qa.flicker", false, "0.5 of 10 static cells");
        assert!(!r.passed);
        assert_eq!(r.summary, "1 of 2 checks failed: qa.flicker");
        let issues = r.issues();
        assert_eq!(issues.len(), 1);
        assert_eq!(issues[0].code, "qa.flicker");
        assert!(issues[0].hint.contains("dither"));
    }

    #[test]
    fn output_frame_counts() {
        assert_eq!(output_frame_count(Profile::Draft, 60, 301), 301);
        assert_eq!(output_frame_count(Profile::Draft, 30, 150), 300);
        assert_eq!(output_frame_count(Profile::Master, 60, 600), 600);
        assert_eq!(output_frame_count(Profile::Draft, 24, 25), 63);
    }
}
