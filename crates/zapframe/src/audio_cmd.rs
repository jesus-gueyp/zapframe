//! The soundtrack in the CLI: built for `render` and `draft` (muxed into the video), and on its own
//! by `zapframe audio` (a WAV plus a report, or an A/B set of every voice preset on one clip).

use serde::Serialize;
use std::path::{Path, PathBuf};
use zf_audio::soundtrack::{Options, Soundtrack, build};
use zf_core::{Issue, Outcome, Reported};
use zf_scene::{Scene, VoicePreset};

use crate::render_cmd::load_scene;

fn io(path: &Path, what: &str, e: &std::io::Error) -> Vec<Issue> {
    vec![Issue::new(
        "audio.io",
        path.display().to_string(),
        format!("cannot {what} {}: {e}", path.display()),
        "check free space and permissions of --out",
    )]
}

/// Build the scene's mix, or `None` when the scene has no `audio` block.
pub fn mix(
    scene: &Scene,
    scene_path: &Path,
) -> Result<Option<Reported<(zf_audio::Stereo, Soundtrack)>>, Vec<Issue>> {
    if scene.audio.is_none() {
        return Ok(None);
    }
    let earshot = zf_doctor::find_earshot();
    let opts = Options {
        scene_dir: scene_path
            .parent()
            .map_or_else(|| PathBuf::from("."), Path::to_path_buf),
        cache_dir: zf_audio::earshot::default_cache_dir(),
        listen: earshot.is_some() && zf_doctor::earshot_listens(),
        earshot,
    };
    build(scene, &opts).map(Some)
}

/// Write `s` to `wav`, creating its folder.
pub fn write(wav: &Path, s: &zf_audio::Stereo) -> Result<(), Vec<Issue>> {
    if let Some(dir) = wav.parent() {
        std::fs::create_dir_all(dir).map_err(|e| io(dir, "create", &e))?;
    }
    zf_audio::io::write_wav(wav, s).map_err(|e| io(wav, "write", &e))
}

/// Build the scene's soundtrack into `wav`, or `None` when the scene has no `audio` block.
pub fn soundtrack(
    scene: &Scene,
    scene_path: &Path,
    wav: &Path,
) -> Result<Option<Reported<Soundtrack>>, Vec<Issue>> {
    let Some(Reported {
        data: (mix, report),
        warnings,
    }) = mix(scene, scene_path)?
    else {
        return Ok(None);
    };
    write(wav, &mix)?;
    Ok(Some(Reported {
        data: report,
        warnings,
    }))
}

#[derive(Debug, Clone, Serialize)]
pub struct AudioReport {
    pub scene: String,
    /// The normalized mix (48 kHz stereo 32-bit float WAV).
    pub wav: PathBuf,
    pub soundtrack: Soundtrack,
}

/// `zapframe audio <scene>`: the soundtrack alone.
pub fn audio(scene_path: &Path, out: &Path) -> Outcome<AudioReport> {
    let (scene, mut warnings) = load_scene(scene_path)?;
    let wav = out.join(format!("{}.wav", scene.name));
    let r = soundtrack(&scene, scene_path, &wav)?.ok_or_else(|| {
        vec![Issue::new(
            "audio.none",
            "/audio",
            "the scene has no `audio` block",
            "Add an `audio` block (music, ambience, cues or voice) to the scene.",
        )]
    })?;
    warnings.extend(r.warnings);
    Ok(Reported {
        data: AudioReport {
            scene: scene.name,
            wav,
            soundtrack: r.data,
        },
        warnings,
    })
}

#[derive(Debug, Clone, Serialize)]
pub struct AbTake {
    pub preset: &'static str,
    pub wav: PathBuf,
    pub loudness: zf_audio::loudness::Loudness,
}

#[derive(Debug, Clone, Serialize)]
pub struct AbReport {
    pub clip: PathBuf,
    pub takes: Vec<AbTake>,
}

/// `zapframe audio --ab <clip>`: the clip through every voice preset, each normalized to the same
/// loudness so the comparison is fair, as `<out>/<clip stem>-<preset>.wav`.
pub fn ab(clip: &Path, out: &Path) -> Outcome<AbReport> {
    let dry = zf_audio::io::decode_mono(clip).map_err(|e| vec![e])?;
    std::fs::create_dir_all(out).map_err(|e| io(out, "create", &e))?;
    let stem = clip
        .file_stem()
        .map_or_else(|| "clip".to_string(), |s| s.to_string_lossy().into_owned());
    let mut takes = Vec::new();
    for preset in VoicePreset::ALL {
        let mut wet = zf_audio::voice::apply(preset, &dry);
        let loudness = zf_audio::loudness::normalize(&mut wet).map_err(|e| vec![e])?;
        let wav = out.join(format!("{stem}-{}.wav", preset.name()));
        zf_audio::io::write_wav(&wav, &wet).map_err(|e| io(&wav, "write", &e))?;
        takes.push(AbTake {
            preset: preset.name(),
            wav,
            loudness,
        });
    }
    Ok(Reported::clean(AbReport {
        clip: clip.to_path_buf(),
        takes,
    }))
}

pub fn human(r: &AudioReport) -> String {
    let l = &r.soundtrack.loudness;
    let mut s = format!(
        "soundtrack {} ({:.1} LUFS, {:.1} dBTP) in {:.1}s",
        r.wav.display(),
        l.integrated_lufs,
        l.true_peak_dbtp,
        r.soundtrack.seconds
    );
    for p in &r.soundtrack.parts {
        let lv = &p.levels;
        let onset = lv
            .onset_s
            .map_or_else(|| "-".to_string(), |t| format!("{t:.2}s"));
        let mut line = format!(
            "\n  {:<9} {:<20} {:<21} {:<22} peak {:>4.0} dBFS  onset {onset}",
            p.kind, p.id, p.source, p.detail, lv.peak_dbfs
        );
        if !lv.silences.is_empty() {
            line.push_str(&format!("  silences {}", lv.silences.len()));
        }
        if let Some(h) = &p.listen {
            line.push_str(&format!("  heard: {} (z {:.1})", h.verdict, h.z));
        }
        s.push_str(&line);
    }
    s
}

pub fn human_ab(r: &AbReport) -> String {
    let mut s = format!("voice presets on {}:", r.clip.display());
    for t in &r.takes {
        s.push_str(&format!("\n  {:<8} {}", t.preset, t.wav.display()));
    }
    s
}

/// One line on the soundtrack for `render`: loudness, and the parts that fell back to a procedural
/// sound, if any.
pub fn human_line(st: &Soundtrack) -> String {
    let fell: Vec<&str> = st
        .parts
        .iter()
        .filter(|p| p.source == zf_audio::soundtrack::FALLBACK)
        .map(|p| p.id.as_str())
        .collect();
    let mut s = format!(
        "audio: {} parts, {:.1} LUFS, {:.1} dBTP",
        st.parts.len(),
        st.loudness.integrated_lufs,
        st.loudness.true_peak_dbtp
    );
    if !fell.is_empty() {
        s.push_str(&format!(" · procedural fallback: {}", fell.join(", ")));
    }
    s
}
