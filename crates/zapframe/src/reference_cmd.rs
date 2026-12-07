//! `zapframe sprite reference`: a reference video becomes key poses (DSL sprites sharing one
//! palette), the real timing of its holds and moves, a contact sheet and a motion graph.
//!
//! ffmpeg decodes the video once at a low analysis resolution into raw RGB; everything after that
//! (background plate, masks, metrics, segments, pose choice, import) is deterministic Rust in
//! `zf_sprite::video` and `zf_sprite::import_set`.

use crate::sprite_cmd::{default_id, io_issue, load_scene, parse_background, write_png};
use serde::Serialize;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use zf_core::{Issue, Outcome, Reported};
use zf_sprite::video::{self, FrameMetric, Kind, PoseCandidate, PoseRole, Rgb, Segment};

/// Longest side of the analysis frames, in pixels.
const ANALYSIS_SIDE: usize = 480;
/// Most sampled frames one run analyses.
const MAX_FRAMES: usize = 360;
const GROUND: Rgb = [0x70, 0x70, 0x70];
const BACKDROP: Rgb = [0x2a, 0x2a, 0x30];
const DARK: Rgb = [0x16, 0x18, 0x20];
const HOLD: Rgb = [0x5a, 0x8c, 0xdc];
const MOVE: Rgb = [0xe6, 0x96, 0x32];
const POSE: Rgb = [0xff, 0x00, 0xff];
const INK: Rgb = [0xe6, 0xe2, 0xd6];
const THUMB: usize = 120;
/// Mean share of the frame a `--bg auto` flood may leave as subject before the median plate
/// takes over.
const AUTO_MAX_COVERAGE: f64 = 0.6;
/// Warn about a moving camera when it is off its resting view in more than this share of frames.
const CAMERA_MOTION_WARN: f64 = 0.25;
const SHEET_MAX: usize = 48;

// ------------------------------------------------------------------ tools

fn find_ffmpeg() -> Result<PathBuf, Vec<Issue>> {
    zf_export::find_ffmpeg().map_err(|e| vec![e])
}

fn find_ffprobe() -> Result<PathBuf, Vec<Issue>> {
    zf_export::find_ffprobe().map_err(|e| vec![e])
}

fn tool_failed(video: &Path, what: &str, stderr: &[u8]) -> Vec<Issue> {
    let text = String::from_utf8_lossy(stderr);
    let tail: Vec<&str> = text.lines().rev().take(3).collect();
    vec![Issue::new(
        "sprite.reference.unreadable",
        video.display().to_string(),
        format!(
            "{what} failed for {}: {}",
            video.display(),
            tail.into_iter().rev().collect::<Vec<_>>().join(" | ")
        ),
        "Pass an existing video file ffmpeg can decode (mp4, mov, webm, mkv, gif, ...); check it with `ffprobe`.",
    )]
}

/// Reference videos are untrusted user files: only local file reads are allowed, so a playlist
/// disguised as a video cannot fetch URLs.
const PROTOCOLS: [&str; 2] = ["-protocol_whitelist", "file"];
/// Single-file container demuxers a reference may use (the first name ffprobe reports). The
/// checked one is passed to ffmpeg with `-f`, so the decode cannot pick another demuxer (a
/// playlist such as hls, dash or concat reads other files or URLs named inside the input).
const ALLOWED_FORMATS: [&str; 9] = [
    "mov", "matroska", "gif", "avi", "mpegts", "mpeg", "flv", "ogg", "apng",
];

/// The input as an explicit `file:` URL, so a name starting with `-` or a scheme is never read
/// as an option or a remote URL.
fn file_input(video: &Path) -> std::ffi::OsString {
    let abs = std::path::absolute(video).unwrap_or_else(|_| video.to_path_buf());
    let mut s = std::ffi::OsString::from("file:");
    s.push(abs.as_os_str());
    s
}

struct Probe {
    /// Container duration in seconds, when the file states one.
    duration: Option<f64>,
    /// The checked demuxer, one of [`ALLOWED_FORMATS`].
    demuxer: &'static str,
}

fn probe(video: &Path) -> Result<Probe, Vec<Issue>> {
    let ffprobe = find_ffprobe()?;
    let out = Command::new(&ffprobe)
        .args(["-v", "error", "-select_streams", "v:0"])
        .args(PROTOCOLS)
        .args([
            "-show_entries",
            "stream=codec_type:format=duration,format_name",
        ])
        .args(["-of", "json"])
        .arg(file_input(video))
        .output()
        .map_err(|e| {
            io_issue(
                "sprite.reference.unreadable",
                &ffprobe,
                format!("cannot run {}: {e}", ffprobe.display()),
                zf_export::install_hint(),
            )
        })?;
    if !out.status.success() {
        return Err(tool_failed(video, "ffprobe", &out.stderr));
    }
    let v: serde_json::Value = serde_json::from_slice(&out.stdout).unwrap_or_default();
    let format = v["format"]["format_name"].as_str().unwrap_or_default();
    let first = format.split(',').next().unwrap_or_default();
    let Some(demuxer) = ALLOWED_FORMATS.iter().copied().find(|f| *f == first) else {
        return Err(vec![Issue::new(
            "sprite.reference.unreadable",
            video.display().to_string(),
            format!(
                "{} is a `{format}` file, not a single-file video container (playlists read other files or URLs)",
                video.display()
            ),
            "Pass the video file itself (mp4, mov, webm, mkv, gif, avi, ts, flv, ogg, apng).",
        )]);
    };
    if v["streams"].as_array().is_none_or(Vec::is_empty) {
        return Err(vec![Issue::new(
            "sprite.reference.unreadable",
            video.display().to_string(),
            format!("{} has no video stream", video.display()),
            "Pass a video file, not audio or an image.",
        )]);
    }
    let duration = v["format"]["duration"]
        .as_str()
        .and_then(|d| d.parse::<f64>().ok())
        .filter(|d| d.is_finite() && *d > 0.0);
    Ok(Probe { duration, demuxer })
}

/// The ffmpeg input and filter options shared by the size probe and the decode.
fn input_args(
    video: &Path,
    demuxer: &str,
    fps: f64,
    start: f64,
    len: Option<f64>,
) -> Vec<std::ffi::OsString> {
    let m = ANALYSIS_SIDE;
    let mut a: Vec<std::ffi::OsString> = vec!["-v".into(), "error".into(), "-nostdin".into()];
    if start > 0.0 {
        a.extend(["-ss".into(), format!("{start}").into()]);
    }
    a.extend(PROTOCOLS.map(Into::into));
    a.extend(["-f".into(), demuxer.into(), "-i".into(), file_input(video)]);
    if let Some(l) = len {
        a.extend(["-t".into(), format!("{l}").into()]);
    }
    a.extend([
        "-an".into(),
        "-sn".into(),
        "-vf".into(),
        format!(
            "fps={fps},scale=w='if(gt(iw,ih),min({m},iw),-2)':h='if(gt(iw,ih),-2,min({m},ih))':flags=area"
        )
        .into(),
    ]);
    a
}

struct Decoded {
    w: usize,
    h: usize,
    frames: Vec<Vec<Rgb>>,
}

fn decode(
    ffmpeg: &Path,
    video: &Path,
    demuxer: &str,
    fps: f64,
    start: f64,
    len: Option<f64>,
) -> Result<Decoded, Vec<Issue>> {
    let empty = |why: &str| {
        vec![Issue::new(
            "sprite.reference.range",
            "--start/--end",
            format!("no frames decoded from {}{why}", video.display()),
            "Pick a --start before the end of the video and an --end after --start.",
        )]
    };
    let run = |extra: &[&str]| {
        Command::new(ffmpeg)
            .args(input_args(video, demuxer, fps, start, len))
            .args(extra)
            .stdin(Stdio::null())
            .output()
            .map_err(|e| {
                io_issue(
                    "sprite.reference.unreadable",
                    ffmpeg,
                    format!("cannot run {}: {e}", ffmpeg.display()),
                    zf_export::install_hint(),
                )
            })
    };
    // The first frame, as PNG, tells the real analysis size (ffmpeg applies rotation metadata).
    let probe = run(&["-frames:v", "1", "-f", "image2pipe", "-c:v", "png", "-"])?;
    if !probe.status.success() {
        return Err(tool_failed(video, "ffmpeg", &probe.stderr));
    }
    if probe.stdout.is_empty() {
        return Err(empty(" in that time range"));
    }
    let first = image::load_from_memory(&probe.stdout)
        .map_err(|e| tool_failed(video, "reading the first frame", e.to_string().as_bytes()))?;
    let (w, h) = (first.width() as usize, first.height() as usize);
    let cap = (MAX_FRAMES + 1).to_string();
    let raw = run(&[
        "-frames:v",
        &cap,
        "-f",
        "rawvideo",
        "-pix_fmt",
        "rgb24",
        "-",
    ])?;
    if !raw.status.success() {
        return Err(tool_failed(video, "ffmpeg", &raw.stderr));
    }
    let frames: Vec<Vec<Rgb>> = raw
        .stdout
        .chunks_exact(w * h * 3)
        .map(|f| f.as_chunks::<3>().0.to_vec())
        .collect();
    if frames.is_empty() {
        return Err(empty(""));
    }
    if frames.len() > MAX_FRAMES {
        return Err(vec![Issue::new(
            "sprite.reference.range",
            "--fps",
            format!(
                "more than {MAX_FRAMES} sampled frames ({:.1} s at {fps} fps)",
                MAX_FRAMES as f64 / fps
            ),
            "Lower --fps or narrow the range with --start and --end.",
        )]);
    }
    if frames.len() < 2 {
        return Err(vec![Issue::new(
            "sprite.reference.range",
            "--start/--end",
            "the range holds fewer than 2 sampled frames, so no motion can be measured",
            "Widen --start/--end or raise --fps.",
        )]);
    }
    Ok(Decoded { w, h, frames })
}

// ------------------------------------------------------------------- data

#[derive(Debug, Serialize)]
pub struct PoseData {
    pub index: usize,
    pub sprite: String,
    pub file: PathBuf,
    /// Seconds into the video.
    pub t: f64,
    pub sample: usize,
    pub role: PoseRole,
    pub segment: usize,
    /// Size in cells, outline included.
    pub width: usize,
    pub height: usize,
}

#[derive(Debug, Serialize)]
pub struct ReferenceData {
    pub dir: PathBuf,
    pub timing: PathBuf,
    pub contact: PathBuf,
    pub motion: PathBuf,
    pub sampled_fps: f64,
    pub start: f64,
    pub duration: f64,
    pub frames: usize,
    pub background: String,
    /// Share of sampled frames in which the camera is off its resting view (pan, tilt, zoom, shake).
    pub camera_motion: f64,
    pub segments: Vec<Segment>,
    pub poses: Vec<PoseData>,
    /// Palette indices of the legend every pose shares, and the shared outline colour.
    pub colors: Vec<u32>,
    pub outline: Option<u32>,
}

pub struct ReferenceArgs<'a> {
    pub video: &'a Path,
    pub scene: &'a Path,
    pub out: &'a Path,
    pub fps: f64,
    pub start: Option<f64>,
    pub end: Option<f64>,
    pub height: usize,
    pub bg: &'a str,
    pub poses: usize,
    pub id: Option<&'a str>,
    pub outline: &'a str,
    pub materials: bool,
    pub colors: Option<usize>,
    pub flip: bool,
}

fn bad(code: &str, path: &str, msg: String, hint: &str) -> Vec<Issue> {
    vec![Issue::new(code, path, msg, hint)]
}

// --------------------------------------------------------------- the run

pub fn reference(a: ReferenceArgs<'_>) -> Outcome<ReferenceData> {
    // Cheap argument checks first, so they report without ffmpeg.
    if !(0.5..=60.0).contains(&a.fps) {
        return Err(bad(
            "sprite.reference.fps",
            "--fps",
            format!("--fps {} is outside 0.5..60", a.fps),
            "Pass a sampling rate between 0.5 and 60 frames per second; 12 is a good default.",
        ));
    }
    let start = a.start.unwrap_or(0.0);
    if !start.is_finite() || start < 0.0 || a.end.is_some_and(|e| !e.is_finite() || e <= start) {
        return Err(bad(
            "sprite.reference.range",
            "--start/--end",
            format!(
                "the range {start}..{} is empty",
                a.end.map_or("end".to_string(), |e| e.to_string())
            ),
            "Pass --start >= 0 and --end greater than --start, in seconds.",
        ));
    }
    if !(1..=32).contains(&a.poses) {
        return Err(bad(
            "sprite.reference.poses",
            "--poses",
            format!("--poses {} is outside 1..32", a.poses),
            "Pass a number of key poses between 1 and 32.",
        ));
    }
    let median = a.bg == "median";
    let background = if median {
        zf_sprite::Background::None
    } else {
        parse_background(a.bg, "sprite.reference.bg").map_err(|mut v| {
            v[0].message = format!("`{}` is not `median`, `auto`, `none` or `#rrggbb`", a.bg);
            v[0].hint =
                "Pass --bg median (static camera), auto, none or the background colour as #rrggbb."
                    .into();
            v
        })?
    };
    let outline = match a.outline {
        "auto" => zf_sprite::OutlineChoice::Auto,
        "none" => zf_sprite::OutlineChoice::None,
        s => zf_sprite::OutlineChoice::Colour(s.to_string()),
    };
    let scene = load_scene(a.scene)?;
    let ffmpeg = find_ffmpeg()?;
    let probed = probe(a.video)?;
    if let Some(d) = probed.duration
        && start >= d
    {
        return Err(bad(
            "sprite.reference.range",
            "--start",
            format!("--start {start} is past the end of the video ({d:.2} s)"),
            "Pick a --start inside the video.",
        ));
    }
    let len = a.end.map(|e| e - start);
    let dec = decode(&ffmpeg, a.video, probed.demuxer, a.fps, start, len)?;
    let (w, h, n) = (dec.w, dec.h, dec.frames.len());
    let camera_motion = video::camera_motion(&dec.frames, w, h);

    // Subject masks. `auto` floods the background from the borders on every frame; where that
    // leaves most of the frame as subject (no plain background, dithering, compression noise),
    // it falls back to the median plate.
    let plate_masks = |frames: &[Vec<Rgb>]| -> Vec<Vec<bool>> {
        let plate = video::median_plate(frames);
        frames
            .iter()
            .map(|f| video::plate_mask(f, &plate, w, h))
            .collect()
    };
    let mut used_bg = a.bg.to_string();
    let mut fallback = false;
    let mut masks: Vec<Vec<bool>> = if median {
        plate_masks(&dec.frames)
    } else {
        let flood: Vec<Vec<bool>> = dec
            .frames
            .iter()
            .map(|f| {
                let img = frame_image(f, w, h, None);
                zf_sprite::subject_mask(&img, background).0
            })
            .collect();
        let coverage = flood
            .iter()
            .map(|m| m.iter().filter(|&&b| b).count() as f64 / (w * h).max(1) as f64)
            .sum::<f64>()
            / n.max(1) as f64;
        if a.bg == "auto" && coverage > AUTO_MAX_COVERAGE {
            fallback = true;
            used_bg = "median".to_string();
            plate_masks(&dec.frames)
        } else {
            flood
        }
    };
    let metrics = video::measure(&dec.frames, &mut masks, w, h, a.fps, start);
    if metrics.iter().all(|m| m.bbox.is_none()) {
        return Err(bad(
            "sprite.reference.no_subject",
            "<video>",
            format!("no subject found in {}", a.video.display()),
            if median {
                "The median background plate needs a static camera and a subject that moves; try --bg auto, --bg none or --bg #rrggbb with the background colour."
            } else {
                "Try --bg median for a static camera, or --bg #rrggbb with the background colour."
            },
        ));
    }
    let (segments, th) = video::segment(&metrics, a.fps, start, h);
    let cands = video::pick_poses(&masks, &metrics, &segments, w, a.poses);
    if cands.is_empty() {
        return Err(bad(
            "sprite.reference.no_subject",
            "<video>",
            "the subject never rests or moves with a clear silhouette".to_string(),
            "Try another --bg mode or a range where the subject is visible.",
        ));
    }

    // Poses: one scale for all, the tallest takes --height.
    let tallest = cands
        .iter()
        .filter_map(|c| metrics[c.sample].bbox)
        .map(|b| b[3] - b[1] + 1)
        .max()
        .unwrap_or(1);
    let prefix = a.id.map_or_else(|| default_id(a.video), str::to_string);
    let images: Vec<zf_sprite::Image> = cands
        .iter()
        .map(|c| {
            frame_image(
                &dec.frames[c.sample],
                w,
                h,
                median.then(|| &masks[c.sample]),
            )
        })
        .collect();
    let items: Vec<(String, &zf_sprite::Image, usize)> = cands
        .iter()
        .zip(&images)
        .enumerate()
        .map(|(k, (c, img))| {
            let bh = metrics[c.sample].bbox.map_or(1, |b| b[3] - b[1] + 1);
            let cells = (a.height as f64 * bh as f64 / tallest as f64).round() as usize;
            (format!("{prefix}_{:02}", k + 1), img, cells.max(1))
        })
        .collect();
    let imported = zf_sprite::import_set(
        &items,
        &scene.palette,
        &zf_sprite::ImportOptions {
            id: prefix.clone(),
            height: a.height,
            background,
            outline,
            materials: a.materials,
            colors: a.colors,
            flip: a.flip,
        },
    )?;

    // Output.
    let dir = a.out;
    std::fs::create_dir_all(dir).map_err(|e| {
        io_issue(
            "sprite.reference.io",
            dir,
            format!("cannot create {}: {e}", dir.display()),
            "Pass a writable `--out` directory.",
        )
    })?;
    let write = |path: &Path, bytes: &[u8]| {
        std::fs::write(path, bytes).map_err(|e| {
            io_issue(
                "sprite.reference.io",
                path,
                format!("cannot write {}: {e}", path.display()),
                "Pass a writable `--out` directory.",
            )
        })
    };
    let mut poses = Vec::new();
    for (k, ((c, r), (id, _, _))) in cands.iter().zip(&imported).zip(&items).enumerate() {
        let file = dir.join(format!("{id}.json"));
        let mut text = serde_json::to_string_pretty(&r.sprite).map_err(|e| {
            io_issue(
                "sprite.reference.io",
                &file,
                format!("cannot serialize the sprite: {e}"),
                "This is a bug; report it.",
            )
        })?;
        text.push('\n');
        write(&file, text.as_bytes())?;
        poses.push(PoseData {
            index: k + 1,
            sprite: id.clone(),
            file,
            t: metrics[c.sample].t,
            sample: c.sample,
            role: c.role,
            segment: c.segment,
            width: r.expanded.width,
            height: r.expanded.height,
        });
    }
    let mut colors: Vec<u32> = imported
        .iter()
        .flat_map(|r| r.colors.iter().copied())
        .collect();
    colors.sort_unstable();
    colors.dedup();
    let shared_outline = imported.first().and_then(|r| r.outline);

    let contact = dir.join("contact.png");
    let motion = dir.join("motion.png");
    let (cw, ch, cpx) = contact_sheet(&dec, &metrics, &segments, &cands);
    write_png(&contact, cw, ch, &flat(&cpx))?;
    let (mw, mh, mpx) = motion_graph(&metrics, &segments, &cands, &th, a.fps, start);
    write_png(&motion, mw, mh, &flat(&mpx))?;

    let duration = metrics[n - 1].t - metrics[0].t;
    let timing = dir.join("timing.json");
    let doc = serde_json::json!({
        "version": 1,
        "source": a.video.file_name().map(|f| f.to_string_lossy().into_owned()),
        "sampled_fps": a.fps,
        "start": start,
        "duration": (duration * 10_000.0).round() / 10_000.0,
        "frame_count": n,
        "analysis_size": [w, h],
        "background": used_bg,
        "camera_motion": camera_motion,
        "thresholds": th,
        "frames": metrics.iter().map(|m| {
            let mut v = serde_json::to_value(m).expect("metric serializes");
            v["segment"] = video::segment_of(&segments, m.index).into();
            v
        }).collect::<Vec<_>>(),
        "segments": segments,
        "poses": poses,
        "palette": { "colors": colors, "outline": shared_outline },
        "files": { "contact": "contact.png", "motion": "motion.png" },
    });
    let mut text = serde_json::to_string_pretty(&doc).expect("timing serializes");
    text.push('\n');
    write(&timing, text.as_bytes())?;

    let mut warnings = Vec::new();
    if fallback {
        warnings.push(Issue::new(
            "sprite.reference.bg_fallback",
            "--bg",
            "the background is not plain enough to flood fill, so the median background plate was used",
            "Check contact.png for a ghost or a hole where the subject rests longest; pass --bg #rrggbb with the background colour, or film on a plain background.",
        ));
    }
    if camera_motion > CAMERA_MOTION_WARN {
        warnings.push(Issue::new(
            "sprite.reference.camera_motion",
            "<video>",
            format!(
                "the camera moves in {:.0}% of the sampled frames, so the measured motion and timing describe the camera, not the subject",
                camera_motion * 100.0
            ),
            "Use the video as a visual guide for poses and design the timing by hand, or film again with the camera fixed (no pan, zoom or shake).",
        ));
    }
    if !segments.iter().any(|s| s.kind == Kind::Move) {
        warnings.push(Issue::new(
            "sprite.reference.static",
            "<video>",
            "no motion above the noise floor was found",
            "Check --start/--end and --bg; for a moving camera the median background plate cannot isolate the subject.",
        ));
    }
    Ok(Reported {
        data: ReferenceData {
            dir: dir.to_path_buf(),
            timing,
            contact,
            motion,
            sampled_fps: a.fps,
            start,
            duration,
            frames: n,
            background: used_bg,
            camera_motion,
            segments,
            poses,
            colors,
            outline: shared_outline,
        },
        warnings,
    })
}

fn flat(px: &[Rgb]) -> Vec<u8> {
    px.iter().flatten().copied().collect()
}

/// A decoded frame as an import image; `mask` makes everything outside the subject transparent.
fn frame_image(frame: &[Rgb], w: usize, h: usize, mask: Option<&Vec<bool>>) -> zf_sprite::Image {
    zf_sprite::Image {
        width: w,
        height: h,
        rgba: frame
            .iter()
            .enumerate()
            .map(|(i, p)| {
                [
                    p[0],
                    p[1],
                    p[2],
                    if mask.is_none_or(|m| m[i]) { 255 } else { 0 },
                ]
            })
            .collect(),
    }
}

pub fn human(d: &ReferenceData) -> String {
    let mut s = format!(
        "{} samples at {} fps over {:.2} s from {:.2} s, background {}: {} segments, {} key poses -> {}\n",
        d.frames,
        d.sampled_fps,
        d.duration,
        d.start,
        d.background,
        d.segments.len(),
        d.poses.len(),
        d.dir.display()
    );
    for g in &d.segments {
        let kind = match g.kind {
            Kind::Hold => "hold",
            Kind::Move => "move",
        };
        s.push_str(&format!(
            "  {kind} {:.2}-{:.2} s ({:.2} s)",
            g.t_start, g.t_end, g.duration
        ));
        if let Some(m) = &g.motion {
            s.push_str(&format!(
                ", peak at {:.2} s, {}",
                m.peak_time, m.description
            ));
        }
        s.push('\n');
    }
    for p in &d.poses {
        s.push_str(&format!(
            "  pose {} {:?} at {:.2} s: {}x{} cells -> {}\n",
            p.index,
            p.role,
            p.t,
            p.width,
            p.height,
            p.file.display()
        ));
    }
    s.push_str(&format!(
        "  timing {}, contact sheet {}, motion graph {}",
        d.timing.display(),
        d.contact.display(),
        d.motion.display()
    ));
    s
}

// ---------------------------------------------------------------- drawing

struct Canvas {
    w: usize,
    h: usize,
    px: Vec<Rgb>,
}

impl Canvas {
    fn new(w: usize, h: usize, fill: Rgb) -> Self {
        Self {
            w,
            h,
            px: vec![fill; w * h],
        }
    }

    fn set(&mut self, x: isize, y: isize, c: Rgb) {
        if x >= 0 && y >= 0 && (x as usize) < self.w && (y as usize) < self.h {
            self.px[y as usize * self.w + x as usize] = c;
        }
    }

    fn rect(&mut self, x: isize, y: isize, w: usize, h: usize, c: Rgb) {
        for yy in y..y + h as isize {
            for xx in x..x + w as isize {
                self.set(xx, yy, c);
            }
        }
    }

    fn frame(&mut self, x: isize, y: isize, w: usize, h: usize, t: usize, c: Rgb) {
        self.rect(x, y, w, t, c);
        self.rect(x, y + h as isize - t as isize, w, t, c);
        self.rect(x, y, t, h, c);
        self.rect(x + w as isize - t as isize, y, t, h, c);
    }

    fn text(&mut self, x: isize, y: isize, s: &str, scale: usize, c: Rgb) {
        let mut cx = x;
        for ch in s.chars() {
            for (row, bits) in glyph(ch).iter().enumerate() {
                for col in 0..3 {
                    if bits >> (2 - col) & 1 == 1 {
                        self.rect(
                            cx + (col * scale) as isize,
                            y + (row * scale) as isize,
                            scale,
                            scale,
                            c,
                        );
                    }
                }
            }
            cx += (4 * scale) as isize;
        }
    }
}

/// 3x5 pixel font for the characters labels use: digits, `.`, `P` and `s`.
fn glyph(c: char) -> [u8; 5] {
    match c {
        '0' => [0b111, 0b101, 0b101, 0b101, 0b111],
        '1' => [0b010, 0b110, 0b010, 0b010, 0b111],
        '2' => [0b111, 0b001, 0b111, 0b100, 0b111],
        '3' => [0b111, 0b001, 0b111, 0b001, 0b111],
        '4' => [0b101, 0b101, 0b111, 0b001, 0b001],
        '5' => [0b111, 0b100, 0b111, 0b001, 0b111],
        '6' => [0b111, 0b100, 0b111, 0b101, 0b111],
        '7' => [0b111, 0b001, 0b010, 0b010, 0b010],
        '8' => [0b111, 0b101, 0b111, 0b101, 0b111],
        '9' => [0b111, 0b101, 0b111, 0b001, 0b111],
        '.' => [0, 0, 0, 0, 0b010],
        'P' => [0b111, 0b101, 0b111, 0b100, 0b100],
        's' => [0b011, 0b100, 0b010, 0b001, 0b110],
        _ => [0; 5],
    }
}

fn text_width(s: &str, scale: usize) -> usize {
    (s.chars().count() * 4).saturating_sub(1) * scale
}

/// Area average of `src` (`w x h`) down to `tw x th`.
fn box_resize(src: &[Rgb], w: usize, h: usize, tw: usize, th: usize) -> Vec<Rgb> {
    let mut out = Vec::with_capacity(tw * th);
    for y in 0..th {
        let (y0, y1) = (y * h / th, ((y + 1) * h).div_ceil(th).max(y * h / th + 1));
        for x in 0..tw {
            let (x0, x1) = (x * w / tw, ((x + 1) * w).div_ceil(tw).max(x * w / tw + 1));
            let (mut acc, mut n) = ([0u32; 3], 0u32);
            for sy in y0..y1.min(h) {
                for sx in x0..x1.min(w) {
                    for (a, v) in acc.iter_mut().zip(src[sy * w + sx]) {
                        *a += u32::from(v);
                    }
                    n += 1;
                }
            }
            let n = n.max(1);
            out.push([(acc[0] / n) as u8, (acc[1] / n) as u8, (acc[2] / n) as u8]);
        }
    }
    out
}

fn kind_colour(k: Kind) -> Rgb {
    match k {
        Kind::Hold => HOLD,
        Kind::Move => MOVE,
    }
}

/// Sampled frames in a grid, a stripe on top of each coloured by its segment (blue hold, orange
/// move), the timestamp under it, key poses framed in magenta and labelled `P<n>`.
fn contact_sheet(
    dec: &Decoded,
    metrics: &[FrameMetric],
    segments: &[Segment],
    poses: &[PoseCandidate],
) -> (usize, usize, Vec<Rgb>) {
    let n = metrics.len();
    let mut shown: Vec<usize> = (0..n.min(SHEET_MAX))
        .map(|k| k * n / n.min(SHEET_MAX))
        .collect();
    shown.extend(poses.iter().map(|p| p.sample));
    shown.sort_unstable();
    shown.dedup();
    let (tw, th) = if dec.w >= dec.h {
        (THUMB, (THUMB * dec.h / dec.w).max(1))
    } else {
        ((THUMB * dec.w / dec.h).max(1), THUMB)
    };
    let (cell_w, cell_h) = (THUMB + 8, THUMB + 4 + 16 + 8);
    let cols = shown.len().clamp(1, 8);
    let rows = shown.len().div_ceil(cols);
    let mut c = Canvas::new(cols * cell_w, rows * cell_h, BACKDROP);
    for (k, &i) in shown.iter().enumerate() {
        let (ox, oy) = ((k % cols * cell_w) as isize, (k / cols * cell_h) as isize);
        let seg = &segments[video::segment_of(segments, i)];
        let pose = poses.iter().position(|p| p.sample == i);
        c.rect(ox + 4, oy + 4, THUMB, 4, kind_colour(seg.kind));
        c.rect(ox + 4, oy + 8, THUMB, THUMB, GROUND);
        let thumb = box_resize(&dec.frames[i], dec.w, dec.h, tw, th);
        let (px, py) = (
            ox + 4 + ((THUMB - tw) / 2) as isize,
            oy + 8 + ((THUMB - th) / 2) as isize,
        );
        for y in 0..th {
            for x in 0..tw {
                c.set(px + x as isize, py + y as isize, thumb[y * tw + x]);
            }
        }
        let label = match pose {
            Some(p) => format!("P{} {:.2}", p + 1, metrics[i].t),
            None => format!("{:.2}", metrics[i].t),
        };
        c.rect(ox + 4, oy + 8 + THUMB as isize, THUMB, 14, DARK);
        c.text(
            ox + 6,
            oy + 8 + THUMB as isize + 2,
            &label,
            2,
            if pose.is_some() { POSE } else { INK },
        );
        if pose.is_some() {
            c.frame(ox + 1, oy + 1, cell_w - 2, cell_h - 2, 3, POSE);
        }
    }
    (c.w, c.h, c.px)
}

/// Energy over time as bars, segments shaded (blue hold, orange move), the move thresholds as
/// lines, the peak of every move in yellow, key poses in magenta, a time axis in seconds.
fn motion_graph(
    metrics: &[FrameMetric],
    segments: &[Segment],
    poses: &[PoseCandidate],
    th: &video::Thresholds,
    fps: f64,
    start: f64,
) -> (usize, usize, Vec<Rgb>) {
    const W: usize = 960;
    const H: usize = 300;
    const LEFT: usize = 12;
    const TOP: usize = 20;
    const BOTTOM: usize = 28;
    let (pw, ph) = (W - 2 * LEFT, H - TOP - BOTTOM);
    let mut c = Canvas::new(W, H, DARK);
    let t0 = start;
    let span = (metrics.len() - 1) as f64 / fps;
    let x_of = |t: f64| LEFT as isize + (((t - t0) / span) * pw as f64).round() as isize;
    let y_base = (TOP + ph) as isize;
    let top = metrics
        .iter()
        .map(|m| m.energy)
        .fold(0.0, f64::max)
        .max(th.enter * 1.5)
        .max(1e-6);
    let y_of = |e: f64| y_base - ((e / top).min(1.0) * ph as f64).round() as isize;
    for s in segments {
        let (x0, x1) = (x_of(s.t_start), x_of(s.t_end));
        let tint = kind_colour(s.kind);
        let shade = [tint[0] / 4 + 10, tint[1] / 4 + 10, tint[2] / 4 + 10];
        c.rect(x0, TOP as isize, (x1 - x0).max(1) as usize, ph, shade);
        c.rect(x0, TOP as isize - 6, (x1 - x0).max(1) as usize, 4, tint);
    }
    for m in &metrics[1..] {
        let (x0, x1) = (x_of(m.t - 1.0 / fps), x_of(m.t));
        let y = y_of(m.energy);
        c.rect(
            x0,
            y,
            ((x1 - x0) as usize).saturating_sub(1).max(1),
            (y_base - y) as usize,
            INK,
        );
    }
    for (v, col) in [
        (th.enter, [0x5a, 0xc8, 0x78]),
        (th.exit, [0x3a, 0x88, 0x50]),
    ] {
        let y = y_of(v);
        for x in (LEFT..LEFT + pw).step_by(4) {
            c.rect(x as isize, y, 2, 1, col);
        }
    }
    for s in segments.iter().filter(|s| s.kind == Kind::Move) {
        if let Some(m) = &s.motion {
            c.rect(x_of(m.peak_time), TOP as isize, 1, ph, [0xff, 0xe0, 0x40]);
        }
    }
    for (k, p) in poses.iter().enumerate() {
        let x = x_of(metrics[p.sample].t);
        c.rect(x, TOP as isize - 6, 1, ph + 6, POSE);
        c.text(x + 3, 2, &format!("P{}", k + 1), 2, POSE);
    }
    c.rect(LEFT as isize, y_base, pw, 1, INK);
    let step = [0.1, 0.25, 0.5, 1.0, 2.0, 5.0, 10.0, 30.0, 60.0]
        .into_iter()
        .find(|s| s / span * pw as f64 >= 60.0)
        .unwrap_or(60.0);
    let decimals = if step >= 1.0 {
        0
    } else if (step * 10.0).fract() == 0.0 {
        1
    } else {
        2
    };
    let mut t = (t0 / step).ceil() * step;
    while t <= t0 + span + 1e-9 {
        let x = x_of(t);
        c.rect(x, y_base, 1, 4, INK);
        let label = format!("{t:.decimals$}s");
        c.text(
            (x - (text_width(&label, 2) / 2) as isize).max(2),
            y_base + 8,
            &label,
            2,
            INK,
        );
        t += step;
    }
    (W, H, c.px)
}
