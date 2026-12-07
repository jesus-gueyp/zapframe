//! `soundtrack::build` end to end on the lake-drop fixture, with procedural sounds only (earshot
//! off) so it runs anywhere ffmpeg is installed.

use std::path::{Path, PathBuf};
use zf_audio::soundtrack::{Options, build};
use zf_audio::{SR, Stereo, io, loudness};

fn scene(audio: serde_json::Value, looped: bool) -> zf_scene::Scene {
    let root =
        PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../examples/scenes/lake-drop.json");
    let mut v: serde_json::Value =
        serde_json::from_str(&std::fs::read_to_string(root).unwrap()).unwrap();
    v["audio"] = audio;
    v["canvas"]["loop"] = serde_json::json!(looped);
    zf_scene::parse_str(&v.to_string()).unwrap().data
}

fn opts(dir: &Path) -> Options {
    Options {
        scene_dir: dir.to_path_buf(),
        cache_dir: dir.join("cache"),
        earshot: None,
    }
}

fn have_ffmpeg() -> bool {
    let ok = zf_export::find_ffmpeg().is_ok();
    if !ok {
        eprintln!("skipping: no ffmpeg");
    }
    ok
}

#[test]
fn full_soundtrack_is_normalized_and_lists_its_parts() {
    if !have_ffmpeg() {
        return;
    }
    let dir = tempfile::tempdir().unwrap();
    // A 2 s voiced test clip: a 140 Hz buzz with a vowel-ish resonance.
    let clip: Vec<f32> = (0..2 * SR as usize)
        .map(|i| {
            let t = i as f32 / SR as f32;
            0.3 * ((2.0 * std::f32::consts::PI * 140.0 * t).sin().signum())
                * (2.0 * std::f32::consts::PI * 3.0 * t).sin().abs()
        })
        .collect();
    io::write_wav(&dir.path().join("line.wav"), &Stereo::from_mono(&clip)).unwrap();
    let s = scene(
        serde_json::json!({
            "music": { "style": "ambient" },
            "ambience": [{ "id": "night", "want": "a quiet lake at night", "gain_db": -18 }],
            "cues": [{ "id": "thud", "want": "a wooden thud", "at_s": 1.5 }],
            "voice": [{ "id": "line", "file": "line.wav", "at_s": 2, "preset": "deep" }]
        }),
        false,
    );
    let r = build(&s, &opts(dir.path())).unwrap();
    let (mix, st) = r.data;
    assert_eq!(mix.len(), zf_audio::samples(6.0));
    assert!(
        (st.loudness.integrated_lufs - loudness::TARGET_LUFS).abs() < 0.3,
        "{st:?}"
    );
    assert!(
        st.loudness.true_peak_dbtp <= loudness::CEILING_DBTP + 0.05,
        "{st:?}"
    );
    assert_eq!(r.warnings[0].code, "audio.earshot_missing");
    let ids: Vec<(&str, &str, &str)> = st
        .parts
        .iter()
        .map(|p| (p.id.as_str(), p.kind, p.source))
        .collect();
    assert!(ids.contains(&("music", "music", "procedural")), "{ids:?}");
    assert!(ids.contains(&("night", "ambience", "procedural")));
    assert!(ids.contains(&("thud", "cue", "procedural")));
    assert!(ids.contains(&("auto:drops", "auto", "procedural")));
    assert!(ids.contains(&("line", "voice", "file")));
    assert_eq!(st.tempo_bpm, Some(72.0));
    // Deterministic.
    assert_eq!(build(&s, &opts(dir.path())).unwrap().data.0, mix);
}

#[test]
fn looping_scene_snaps_the_tempo_and_keeps_the_length() {
    if !have_ffmpeg() {
        return;
    }
    let dir = tempfile::tempdir().unwrap();
    let s = scene(
        serde_json::json!({ "music": { "style": "chiptune", "tempo_bpm": 100 } }),
        true,
    );
    let (mix, st) = build(&s, &opts(dir.path())).unwrap().data;
    assert_eq!(mix.len(), zf_audio::samples(6.0));
    // 100 bpm over 6 s is 2.5 bars: snapped to a whole number of bars.
    let bars = st.tempo_bpm.unwrap() * 6.0 / 240.0;
    assert!((bars - bars.round()).abs() < 1e-9, "{st:?}");
}

#[test]
fn missing_voice_clip_fails_with_a_code_and_path() {
    let dir = tempfile::tempdir().unwrap();
    let s = scene(
        serde_json::json!({ "voice": [{ "id": "v", "file": "nope.wav", "at_s": 0 }] }),
        false,
    );
    let e = build(&s, &opts(dir.path())).unwrap_err();
    assert_eq!(
        (e[0].code.as_str(), e[0].path.as_str()),
        ("audio.voice_missing", "/audio/voice/0/file")
    );
}

#[test]
fn auto_off_and_nothing_else_is_silent() {
    let dir = tempfile::tempdir().unwrap();
    let s = scene(serde_json::json!({ "auto": { "enabled": false } }), false);
    assert_eq!(
        build(&s, &opts(dir.path())).unwrap_err()[0].code,
        "audio.silent"
    );
}
