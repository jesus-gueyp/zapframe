//! ffmpeg encoder: raw RGBA on stdin, optional PNG overlay, per-profile settings, metadata scrub.

use crate::FRAME_BYTES;
use schemars::JsonSchema;
use serde::Serialize;
use std::io::{BufRead, BufReader, Write};
use std::path::{Path, PathBuf};
use std::process::{Child, ChildStdin, Command, Stdio};
use std::thread::JoinHandle;
use std::time::Instant;
use zf_core::Issue;

/// Encode profile (PLAN section 5).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum Profile {
    Master,
    Social,
    Draft,
}

impl Profile {
    /// Output frame rate: 60 for every profile, drafts included (a draft shows the motion as the
    /// final export will).
    pub fn fps(self) -> u32 {
        60
    }

    /// Output size in pixels.
    pub fn size(self) -> (u32, u32) {
        match self {
            Profile::Draft => (540, 960),
            Profile::Master | Profile::Social => (1080, 1920),
        }
    }

    /// AAC bitrate in kbit/s (PLAN §5).
    pub fn audio_kbps(self) -> u32 {
        match self {
            Profile::Master => 320,
            Profile::Social => 256,
            Profile::Draft => 128,
        }
    }

    pub fn name(self) -> &'static str {
        match self {
            Profile::Master => "master",
            Profile::Social => "social",
            Profile::Draft => "draft",
        }
    }
}

/// An RGBA PNG sequence composited over the pixel layer.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, JsonSchema)]
pub struct OverlaySeq {
    pub dir: PathBuf,
    /// ffmpeg input pattern inside `dir`, e.g. `frame_%06d.png`.
    pub pattern: String,
    pub start_number: u32,
}

#[derive(Debug, Clone)]
pub struct EncodeSpec {
    pub profile: Profile,
    /// Frame rate of the frames pushed (the scene fps).
    pub fps: u32,
    /// Number of frames that will be pushed.
    pub frames: u32,
    pub overlay: Option<OverlaySeq>,
    /// The soundtrack (a 48 kHz WAV), muxed as AAC-LC stereo at the profile's bitrate.
    pub audio: Option<PathBuf>,
    pub out: PathBuf,
}

#[derive(Debug, Clone, Serialize, JsonSchema)]
pub struct EncodeReport {
    pub out: PathBuf,
    pub bytes: u64,
    pub encode_seconds: f64,
    /// The exact ffmpeg argv used, program first.
    pub argv: Vec<String>,
}

/// How to install ffmpeg on this OS.
pub fn install_hint() -> &'static str {
    if cfg!(target_os = "macos") {
        "install ffmpeg with `brew install ffmpeg`, or set ZAPFRAME_FFMPEG to its path"
    } else if cfg!(target_os = "windows") {
        "install ffmpeg with `winget install Gyan.FFmpeg` or `choco install ffmpeg`, or set ZAPFRAME_FFMPEG to its path"
    } else {
        "install ffmpeg with your package manager (e.g. `sudo apt install ffmpeg`), or set ZAPFRAME_FFMPEG to its path"
    }
}

/// Locate a tool: `$<env_var>` first, then PATH.
pub(crate) fn find_tool(env_var: &str, name: &str) -> Option<PathBuf> {
    if let Some(p) = std::env::var_os(env_var).filter(|p| !p.is_empty()) {
        let p = PathBuf::from(p);
        return p.is_file().then_some(p);
    }
    which::which(name).ok()
}

/// Second scrub pass: stream-copy the encoded file into a fresh MP4 with every global and
/// per-stream metadata entry dropped, then replace the original. Needed because some ffmpeg
/// versions (7.x) re-apply the stream `encoder` tag ("Lavc … libx264") after user metadata,
/// so the encode pass alone cannot guarantee a clean file. A stream copy has no encoder, so
/// nothing is re-added. Payload bytes are unchanged.
pub fn scrub_remux(path: &Path) -> Result<(), Issue> {
    let ffmpeg = find_ffmpeg()?;
    let tmp = path.with_extension("scrub.mp4");
    let out = std::process::Command::new(&ffmpeg)
        .args(["-v", "error", "-y", "-i"])
        .arg(path)
        .args([
            "-map",
            "0",
            "-c",
            "copy",
            "-map_metadata",
            "-1",
            "-map_metadata:s:v",
            "-1",
            "-map_metadata:s:a",
            "-1",
            "-metadata:s:v:0",
            "encoder=",
            "-fflags",
            "+bitexact",
            "-flags:v",
            "+bitexact",
            "-flags:a",
            "+bitexact",
            "-movflags",
            "+faststart",
            "-f",
            "mp4",
        ])
        .arg(&tmp)
        .output()
        .map_err(|e| ffmpeg_failure(&format!("scrub remux could not start: {e}"), &[]))?;
    if !out.status.success() {
        let _ = std::fs::remove_file(&tmp);
        let lines: Vec<String> = String::from_utf8_lossy(&out.stderr)
            .lines()
            .map(str::to_owned)
            .collect();
        return Err(ffmpeg_failure("scrub remux failed", &lines));
    }
    std::fs::rename(&tmp, path)
        .map_err(|e| ffmpeg_failure(&format!("cannot replace the encoded file: {e}"), &[]))
}

/// Locate ffmpeg: `$ZAPFRAME_FFMPEG`, then PATH.
pub fn find_ffmpeg() -> Result<PathBuf, Issue> {
    find_tool("ZAPFRAME_FFMPEG", "ffmpeg").ok_or_else(|| {
        Issue::new(
            "export.ffmpeg_missing",
            "",
            "ffmpeg was not found on PATH (or $ZAPFRAME_FFMPEG does not point to a file)",
            install_hint(),
        )
    })
}

const COLOR_CONVERT: &str = "scale=out_color_matrix=bt709:out_range=tv:flags=accurate_rnd+full_chroma_int,format=yuv420p,setparams=colorspace=bt709:color_primaries=bt709:color_trc=bt709:range=tv";

/// Build the ffmpeg argv (program name `ffmpeg` first) for a spec.
pub fn build_args(spec: &EncodeSpec) -> Vec<String> {
    let s = |v: &str| v.to_string();
    let out_fps = spec.profile.fps();
    let mut a: Vec<String> = [
        "ffmpeg",
        "-hide_banner",
        "-nostats",
        "-loglevel",
        "error",
        "-y",
    ]
    .iter()
    .map(|v| s(v))
    .collect();
    a.extend(
        [
            "-f",
            "rawvideo",
            "-pix_fmt",
            "rgba",
            "-s",
            "1080x1920",
            "-r",
        ]
        .iter()
        .map(|v| s(v)),
    );
    a.push(spec.fps.to_string());
    a.extend(["-i", "-"].iter().map(|v| s(v)));
    if let Some(ov) = &spec.overlay {
        a.extend(["-framerate".to_string(), spec.fps.to_string()]);
        a.extend(["-start_number".to_string(), ov.start_number.to_string()]);
        a.push(s("-i"));
        a.push(ov.dir.join(&ov.pattern).to_string_lossy().into_owned());
    }
    // The soundtrack is the last input.
    let audio_input = spec.audio.as_ref().map(|wav| {
        a.push(s("-i"));
        a.push(wav.to_string_lossy().into_owned());
        if spec.overlay.is_some() { 2 } else { 1 }
    });

    let pre = match spec.profile {
        Profile::Draft => format!("fps={out_fps},scale=540:960:flags=neighbor"),
        _ => format!("fps={out_fps}"),
    };
    if spec.overlay.is_some() {
        a.push(s("-filter_complex"));
        a.push(format!(
            "[0:v][1:v]overlay=format=auto:eof_action=pass,{pre},{COLOR_CONVERT}[v]"
        ));
        a.extend(["-map", "[v]"].iter().map(|v| s(v)));
    } else {
        a.push(s("-vf"));
        a.push(format!("{pre},{COLOR_CONVERT}"));
        if audio_input.is_some() {
            a.extend(["-map", "0:v"].iter().map(|v| s(v)));
        }
    }
    if let Some(i) = audio_input {
        a.extend(["-map".to_string(), format!("{i}:a")]);
        a.extend(["-c:a", "aac", "-b:a"].iter().map(|v| s(v)));
        a.push(format!("{}k", spec.profile.audio_kbps()));
        a.extend(["-ar", "48000", "-ac", "2"].iter().map(|v| s(v)));
    }

    a.extend(
        [
            "-c:v",
            "libx264",
            "-preset",
            "medium",
            "-profile:v",
            "high",
            "-pix_fmt",
            "yuv420p",
        ]
        .iter()
        .map(|v| s(v)),
    );
    let rate: &[&str] = match spec.profile {
        Profile::Master => &["-b:v", "16M", "-maxrate", "20M", "-bufsize", "20M"],
        Profile::Social => &["-b:v", "12M", "-maxrate", "16M", "-bufsize", "16M"],
        Profile::Draft => &["-crf", "28"],
    };
    a.extend(rate.iter().map(|v| s(v)));
    // Closed GOP, one keyframe per second of output.
    a.extend(
        ["-g", "-keyint_min"]
            .iter()
            .flat_map(|k| [s(k), out_fps.to_string()]),
    );
    a.extend(
        ["-sc_threshold", "0", "-x264-params", "open-gop=0"]
            .iter()
            .map(|v| s(v)),
    );
    a.extend(
        [
            "-colorspace",
            "bt709",
            "-color_primaries",
            "bt709",
            "-color_trc",
            "bt709",
            "-color_range",
            "tv",
        ]
        .iter()
        .map(|v| s(v)),
    );
    // Scrub (D8): no metadata, no encoder tags, no x264 SEI.
    a.extend(
        [
            "-map_metadata",
            "-1",
            "-metadata:s:v:0",
            "encoder=",
            "-fflags",
            "+bitexact",
            "-flags:v",
            "+bitexact+cgop",
            "-flags:a",
            "+bitexact",
            "-bsf:v",
            "filter_units=remove_types=6",
            "-movflags",
            "+faststart",
        ]
        .iter()
        .map(|v| s(v)),
    );
    // Explicit muxer: the output may be a `.partial` file whose extension ffmpeg cannot map.
    a.extend(["-f", "mp4"].iter().map(|v| s(v)));
    a.push(spec.out.to_string_lossy().into_owned());
    a
}

/// A running ffmpeg process fed with raw RGBA frames.
pub struct Encoder {
    child: Child,
    stdin: Option<ChildStdin>,
    stderr: Option<JoinHandle<Vec<String>>>,
    argv: Vec<String>,
    spec: EncodeSpec,
    pushed: u32,
    started: Instant,
    /// Set once `finish` has reaped the child; `Drop` then has nothing to clean up.
    finished: bool,
}

impl Drop for Encoder {
    /// Abandoned without `finish`: close the pipe, kill ffmpeg, reap it and join the reader.
    fn drop(&mut self) {
        if self.finished {
            return;
        }
        drop(self.stdin.take());
        let _ = self.child.kill();
        let _ = self.child.wait();
        if let Some(h) = self.stderr.take() {
            let _ = h.join();
        }
    }
}

fn tail(lines: &[String]) -> String {
    let n = lines.len().saturating_sub(12);
    lines[n..].join("\n")
}

fn ffmpeg_failure(detail: &str, lines: &[String]) -> Issue {
    Issue::new(
        "export.ffmpeg",
        "",
        format!("ffmpeg failed: {detail}\n{}", tail(lines)),
        "check that the ffmpeg build includes libx264 (`ffmpeg -encoders | grep libx264`), that the output directory is writable and that overlay frames are 1080x1920 RGBA PNGs",
    )
}

impl Encoder {
    pub fn start(spec: EncodeSpec) -> Result<Encoder, Vec<Issue>> {
        let ffmpeg = find_ffmpeg().map_err(|i| vec![i])?;
        if spec.fps == 0 || spec.frames == 0 {
            return Err(vec![Issue::new(
                "export.bad_spec",
                "",
                "fps and frames must be greater than zero",
                "pass the scene fps and its frame count",
            )]);
        }
        if let Some(ov) = &spec.overlay
            && !ov.dir.is_dir()
        {
            return Err(vec![Issue::new(
                "export.overlay_missing",
                "/overlay/dir",
                format!("overlay directory {} does not exist", ov.dir.display()),
                "render the overlay sequence before encoding",
            )]);
        }
        if let Some(dir) = spec.out.parent().filter(|d| !d.as_os_str().is_empty()) {
            std::fs::create_dir_all(dir).map_err(|e| {
                vec![Issue::new(
                    "export.io",
                    "/out",
                    format!("cannot create {}: {e}", dir.display()),
                    "choose a writable output directory",
                )]
            })?;
        }
        let argv = build_args(&spec);
        let mut child = Command::new(&ffmpeg)
            .args(&argv[1..])
            .stdin(Stdio::piped())
            .stdout(Stdio::null())
            .stderr(Stdio::piped())
            .spawn()
            .map_err(|e| {
                vec![Issue::new(
                    "export.ffmpeg",
                    "",
                    format!("cannot run {}: {e}", ffmpeg.display()),
                    install_hint(),
                )]
            })?;
        let stdin = child.stdin.take();
        let err = child.stderr.take().expect("stderr piped");
        let stderr = std::thread::spawn(move || {
            BufReader::new(err)
                .lines()
                .map_while(Result::ok)
                .collect::<Vec<_>>()
        });
        Ok(Encoder {
            child,
            stdin,
            stderr: Some(stderr),
            argv,
            spec,
            pushed: 0,
            started: Instant::now(),
            finished: false,
        })
    }

    /// Push one 1080x1920 RGBA frame.
    pub fn push_frame(&mut self, rgba: &[u8]) -> Result<(), Issue> {
        if rgba.len() != FRAME_BYTES {
            return Err(Issue::new(
                "export.bad_frame",
                "",
                format!("frame has {} bytes, expected {FRAME_BYTES}", rgba.len()),
                "frames must be raw RGBA8 1080x1920",
            ));
        }
        let Some(stdin) = self.stdin.as_mut() else {
            return Err(ffmpeg_failure("encoder already closed", &[]));
        };
        if let Err(e) = stdin.write_all(rgba) {
            self.stdin = None;
            let _ = self.child.wait();
            let lines = self
                .stderr
                .take()
                .and_then(|h| h.join().ok())
                .unwrap_or_default();
            return Err(ffmpeg_failure(&format!("pipe closed ({e})"), &lines));
        }
        self.pushed += 1;
        Ok(())
    }

    /// Close the pipe, wait for ffmpeg and report.
    pub fn finish(mut self) -> Result<EncodeReport, Vec<Issue>> {
        drop(self.stdin.take());
        let status = self
            .child
            .wait()
            .map_err(|e| vec![ffmpeg_failure(&format!("wait failed: {e}"), &[])])?;
        self.finished = true;
        let lines = self
            .stderr
            .take()
            .and_then(|h| h.join().ok())
            .unwrap_or_default();
        if !status.success() {
            return Err(vec![ffmpeg_failure(
                &format!("exit status {status}"),
                &lines,
            )]);
        }
        if self.pushed != self.spec.frames {
            return Err(vec![Issue::new(
                "export.frame_count",
                "",
                format!(
                    "pushed {} frames, expected {}",
                    self.pushed, self.spec.frames
                ),
                "push exactly EncodeSpec.frames frames before finish()",
            )]);
        }
        scrub_remux(&self.spec.out).map_err(|e| vec![e])?;
        let bytes = std::fs::metadata(&self.spec.out)
            .map(|m| m.len())
            .map_err(|e| vec![ffmpeg_failure(&format!("output missing: {e}"), &lines)])?;
        Ok(EncodeReport {
            out: self.spec.out.clone(),
            bytes,
            encode_seconds: self.started.elapsed().as_secs_f64(),
            argv: self.argv.clone(),
        })
    }
}
