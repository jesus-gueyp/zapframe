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
        listen: false,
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
    assert!(ids.contains(&("night", "ambience", "procedural (fallback)")));
    assert!(ids.contains(&("thud", "cue", "procedural (fallback)")));
    assert!(ids.contains(&("auto:drops", "auto", "procedural (fallback)")));
    assert!(ids.contains(&("line", "voice", "file")));
    // One warning per part that fell back, at the part's own path.
    let fell: Vec<&str> = r
        .warnings
        .iter()
        .filter(|w| w.code == "audio.fallback")
        .map(|w| w.path.as_str())
        .collect();
    assert_eq!(
        fell,
        [
            "/audio/ambience/0/want",
            "/audio/cues/0/want",
            "/audio/auto"
        ],
        "{:#?}",
        r.warnings
    );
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

/// A fake earshot: a shell script whose `make` runs `body` with `$out` set to the `-o` path and
/// prints `meta` as its JSON result.
#[cfg(unix)]
fn fake_earshot(dir: &Path, body: &str, meta: &str) -> PathBuf {
    fake_earshot_listening(dir, body, meta, "")
}

/// [`fake_earshot`] whose `match` appends its arguments to `<dir>/matches` and prints `heard`
/// (or fails like an earshot without the listen extra when `heard` is empty).
#[cfg(unix)]
fn fake_earshot_listening(dir: &Path, body: &str, meta: &str, heard: &str) -> PathBuf {
    use std::os::unix::fs::PermissionsExt;
    let p = dir.join("earshot");
    let matches = dir.join("matches");
    let on_match = if heard.is_empty() {
        "echo 'earshot match: error: needs torch' >&2\nexit 2".to_string()
    } else {
        format!(
            "echo \"$@\" >> '{}'\ncat <<'EOF'\n{heard}\nEOF",
            matches.display()
        )
    };
    std::fs::write(
        &p,
        format!(
            "#!/bin/sh\nout=\"\"; prev=\"\"\nfor a in \"$@\"; do [ \"$prev\" = \"-o\" ] && out=\"$a\"; prev=\"$a\"; done\nif [ \"$1\" = make ]; then\n{body}\ncat <<'EOF'\n{meta}\nEOF\nfi\nif [ \"$1\" = match ]; then\n{on_match}\nfi\nexit 0\n"
        ),
    )
    .unwrap();
    std::fs::set_permissions(&p, std::fs::Permissions::from_mode(0o755)).unwrap();
    p
}

#[cfg(unix)]
const META: &str = r#"{"sound": "fake/tone", "takes": [{"onset_s": 0.0, "peak_s": 0.1}]}"#;

#[cfg(unix)]
fn cue_scene() -> zf_scene::Scene {
    scene(
        serde_json::json!({
            "cues": [{ "id": "sip", "want": "a sip of tea", "at_s": 1, "dur_s": 0.5 }],
            "auto": { "enabled": false }
        }),
        false,
    )
}

#[cfg(unix)]
#[test]
fn earshot_exit_0_without_a_usable_file_is_a_failure_and_falls_back() {
    if !have_ffmpeg() {
        return;
    }
    let dir = tempfile::tempdir().unwrap();
    let silent = dir.path().join("silent.wav");
    io::write_wav(&silent, &Stereo::silence(4800)).unwrap();
    for (body, reason) in [
        ("true", "wrote no file"),
        ("printf 'not audio' > \"$out\"", "cannot be decoded"),
        (&format!("cp '{}' \"$out\"", silent.display()), "is silent"),
    ] {
        let case = tempfile::tempdir().unwrap();
        let o = Options {
            earshot: Some(fake_earshot(case.path(), body, META)),
            ..opts(case.path())
        };
        let r = build(&cue_scene(), &o).unwrap();
        let failed = r
            .warnings
            .iter()
            .find(|w| w.code == "audio.earshot_failed")
            .unwrap_or_else(|| panic!("{body}: {:#?}", r.warnings));
        assert_eq!(failed.path, "/audio/cues/0/want", "{body}");
        assert!(
            failed.message.contains("\"a sip of tea\"") && failed.message.contains(reason),
            "{body}: {}",
            failed.message
        );
        assert!(r.warnings.iter().any(|w| w.code == "audio.fallback"));
        assert_eq!(r.data.1.parts[0].source, "procedural (fallback)", "{body}");
        // Sounds and their results sit at the top of the cache (`recipes/` holds recipe files).
        let cached = std::fs::read_dir(case.path().join("cache"))
            .map(|d| d.filter(|e| e.as_ref().unwrap().path().is_file()).count())
            .unwrap_or(0);
        assert_eq!(cached, 0, "{body}: a failed sound is not cached");
    }
}

#[cfg(unix)]
#[test]
fn a_good_earshot_sound_is_used_then_cached() {
    if !have_ffmpeg() {
        return;
    }
    let dir = tempfile::tempdir().unwrap();
    let tone = dir.path().join("tone.wav");
    let t: Vec<f32> = (0..9600).map(|i| 0.3 * (i as f32 * 0.05).sin()).collect();
    io::write_wav(&tone, &Stereo::from_mono(&t)).unwrap();
    let o = Options {
        earshot: Some(fake_earshot(
            dir.path(),
            &format!("cp '{}' \"$out\"", tone.display()),
            META,
        )),
        ..opts(dir.path())
    };
    let r = build(&cue_scene(), &o).unwrap();
    assert!(r.warnings.is_empty(), "{:#?}", r.warnings);
    assert_eq!(
        (r.data.1.parts[0].source, r.data.1.parts[0].detail.as_str()),
        ("earshot", "fake/tone")
    );
    let again = build(&cue_scene(), &o).unwrap();
    assert_eq!(again.data.1.parts[0].source, "earshot_cache");
}

#[cfg(unix)]
fn tone(dir: &Path) -> PathBuf {
    let p = dir.join("tone.wav");
    let t: Vec<f32> = (0..9600).map(|i| 0.3 * (i as f32 * 0.05).sin()).collect();
    io::write_wav(&p, &Stereo::from_mono(&t)).unwrap();
    p
}

#[cfg(unix)]
#[test]
fn a_want_earshot_lacks_is_made_from_a_shipped_recipe_and_cached() {
    if !have_ffmpeg() {
        return;
    }
    let dir = tempfile::tempdir().unwrap();
    let args = dir.path().join("args");
    let body = format!(
        "printf '%s\\n' \"$@\" > '{}'\ncp '{}' \"$out\"",
        args.display(),
        tone(dir.path()).display()
    );
    let meta = r#"{"sound": "recipe/sip", "takes": [{"onset_s": 0.0, "peak_s": 0.1}]}"#;
    let o = Options {
        earshot: Some(fake_earshot(dir.path(), &body, meta)),
        ..opts(dir.path())
    };
    // "a sip of tea" is the cue of `cue_scene`.
    let r = build(&cue_scene(), &o).unwrap();
    assert!(r.warnings.is_empty(), "{:#?}", r.warnings);
    assert_eq!(r.data.1.parts[0].detail, "recipe/sip");
    let called: Vec<String> = std::fs::read_to_string(&args)
        .unwrap()
        .lines()
        .map(str::to_string)
        .collect();
    let at = called
        .iter()
        .position(|a| a == "--recipe")
        .expect("--recipe passed");
    let file = PathBuf::from(&called[at + 1]);
    let sip = zf_audio::recipes::RECIPES
        .iter()
        .find(|r| r.name == "sip")
        .unwrap();
    assert_eq!(std::fs::read_to_string(&file).unwrap(), sip.json);
    // The words still go along, after `--`, so a `want` starting with `-` is never an option.
    assert_eq!(
        &called[called.len() - 2..],
        ["--", "a sip of tea"],
        "{called:?}"
    );
    // Cached like any earshot sound.
    std::fs::remove_file(&args).unwrap();
    let again = build(&cue_scene(), &o).unwrap();
    assert_eq!(again.data.1.parts[0].source, "earshot_cache");
    assert!(!args.exists(), "earshot not called again");
}

#[cfg(unix)]
#[test]
fn words_earshot_did_not_understand_are_a_warning() {
    if !have_ffmpeg() {
        return;
    }
    let dir = tempfile::tempdir().unwrap();
    let meta =
        r#"{"sound": "cup/set", "unknown": ["tea"], "takes": [{"onset_s": 0.0, "peak_s": 0.1}]}"#;
    let o = Options {
        earshot: Some(fake_earshot(
            dir.path(),
            &format!("cp '{}' \"$out\"", tone(dir.path()).display()),
            meta,
        )),
        ..opts(dir.path())
    };
    let s = scene(
        serde_json::json!({
            "cues": [{ "id": "cup", "want": "a cup of tea", "at_s": 1 }],
            "auto": { "enabled": false }
        }),
        false,
    );
    let r = build(&s, &o).unwrap();
    let w = r
        .warnings
        .iter()
        .find(|w| w.code == "audio.earshot_guess")
        .unwrap_or_else(|| panic!("{:#?}", r.warnings));
    assert_eq!(w.path, "/audio/cues/0/want");
    assert!(
        w.message.contains("tea") && w.message.contains("cup/set"),
        "{}",
        w.message
    );
    // From the cache too.
    let again = build(&s, &o).unwrap();
    assert!(
        again
            .warnings
            .iter()
            .any(|w| w.code == "audio.earshot_guess")
    );
}

#[test]
fn every_part_reports_its_levels_and_quiet_parts_warn() {
    if !have_ffmpeg() {
        return;
    }
    let dir = tempfile::tempdir().unwrap();
    let s = scene(
        serde_json::json!({
            "music": { "style": "chiptune" },
            "cues": [
                { "id": "knock", "want": "a wooden knock", "at_s": 2 },
                { "id": "whisper", "want": "a wooden knock", "at_s": 4, "gain_db": -40 }
            ],
            "auto": { "enabled": false }
        }),
        false,
    );
    let r = build(&s, &opts(dir.path())).unwrap();
    let parts = &r.data.1.parts;
    let music = &parts[0].levels;
    assert!(
        music.peak_dbfs > -12.0 && music.peak_dbfs <= 1.0,
        "{music:?}"
    );
    assert!(music.rms_dbfs < music.peak_dbfs);
    // Only the end of its 1 s fade-out reads as silence: shorter than a dropout.
    assert!(
        music.silences.iter().all(|[a, b]| b - a < 0.5 && *a > 5.0),
        "{music:?}"
    );
    let knock = &parts[1].levels;
    let onset = knock.onset_s.unwrap();
    assert!((onset - 2.0).abs() < 0.05, "onset {onset}");
    assert!(knock.peak_dbfs > -30.0, "{knock:?}");
    // The -40 dB cue under the music is probably inaudible: a level warning at its path.
    let quiet = r
        .warnings
        .iter()
        .find(|w| w.code == "audio.part.level")
        .unwrap_or_else(|| panic!("{:#?}", r.warnings));
    assert_eq!(quiet.path, "/audio/cues/1");
    assert!(quiet.message.contains("whisper"), "{}", quiet.message);
    assert!(
        !r.warnings
            .iter()
            .any(|w| w.path == "/audio/cues/0" || w.path == "/audio/music")
    );
}

#[cfg(unix)]
#[test]
fn a_bed_with_a_dropout_warns_and_lists_the_silence() {
    if !have_ffmpeg() {
        return;
    }
    let dir = tempfile::tempdir().unwrap();
    // 6 s of noise-like tone with 1.5 s of silence in the middle.
    let bed: Vec<f32> = (0..6 * SR as usize)
        .map(|i| {
            let t = i as f32 / SR as f32;
            if (2.0..3.5).contains(&t) {
                0.0
            } else {
                0.3 * (i as f32 * 0.07).sin() * (i as f32 * 0.013).cos()
            }
        })
        .collect();
    let wav = dir.path().join("bed.wav");
    io::write_wav(&wav, &Stereo::from_mono(&bed)).unwrap();
    let o = Options {
        earshot: Some(fake_earshot(
            dir.path(),
            &format!("cp '{}' \"$out\"", wav.display()),
            META,
        )),
        ..opts(dir.path())
    };
    let s = scene(
        serde_json::json!({
            "ambience": [{ "id": "wind", "want": "wind in the trees" }],
            "auto": { "enabled": false }
        }),
        false,
    );
    let r = build(&s, &o).unwrap();
    let lv = &r.data.1.parts[0].levels;
    assert!(
        lv.silences
            .iter()
            .any(|&[a, b]| (a - 2.0).abs() < 0.1 && (b - 3.5).abs() < 0.1),
        "{lv:?}"
    );
    let w = r
        .warnings
        .iter()
        .find(|w| w.code == "audio.part.dropout")
        .unwrap_or_else(|| panic!("{:#?}", r.warnings));
    assert_eq!(w.path, "/audio/ambience/0");
}

#[cfg(unix)]
#[test]
fn listening_checks_each_made_sound_against_its_want() {
    if !have_ffmpeg() {
        return;
    }
    let dir = tempfile::tempdir().unwrap();
    let make = format!("cp '{}' \"$out\"", tone(dir.path()).display());
    let poor = r#"{"query": "a sip of tea", "z": 0.7, "verdict": "no match", "closest_vocab": [{"term": "water pouring", "z": 3.1}]}"#;
    let o = Options {
        earshot: Some(fake_earshot_listening(dir.path(), &make, META, poor)),
        listen: true,
        ..opts(dir.path())
    };
    let r = build(&cue_scene(), &o).unwrap();
    let part = &r.data.1.parts[0];
    let heard = part.listen.as_ref().expect("listened");
    assert_eq!((heard.verdict.as_str(), heard.z), ("no match", 0.7));
    assert_eq!(heard.heard_as.as_deref(), Some("water pouring"));
    let w = r
        .warnings
        .iter()
        .find(|w| w.code == "audio.listen.mismatch")
        .unwrap_or_else(|| panic!("{:#?}", r.warnings));
    assert_eq!(w.path, "/audio/cues/0/want");
    assert!(
        w.message.contains("0.7") && w.message.contains("water pouring"),
        "{}",
        w.message
    );
    let matches = dir.path().join("matches");
    let called = std::fs::read_to_string(&matches).unwrap();
    assert!(
        called.starts_with("match --json -- ") && called.trim_end().ends_with("a sip of tea"),
        "{called}"
    );
    // The verdict is cached with the sound: no second listen.
    std::fs::remove_file(&matches).unwrap();
    let again = build(&cue_scene(), &o).unwrap();
    assert!(
        again
            .warnings
            .iter()
            .any(|w| w.code == "audio.listen.mismatch")
    );
    assert!(!matches.exists());

    // A good match: no warning.
    let dir = tempfile::tempdir().unwrap();
    let good = r#"{"query": "a sip of tea", "z": 3.4, "verdict": "strong", "closest_vocab": []}"#;
    let o = Options {
        earshot: Some(fake_earshot_listening(dir.path(), &make, META, good)),
        listen: true,
        ..opts(dir.path())
    };
    let r = build(&cue_scene(), &o).unwrap();
    assert!(r.warnings.is_empty(), "{:#?}", r.warnings);
    assert_eq!(r.data.1.parts[0].listen.as_ref().unwrap().verdict, "strong");
}

#[cfg(unix)]
#[test]
fn without_listening_nothing_is_matched_and_a_failed_match_only_warns() {
    if !have_ffmpeg() {
        return;
    }
    let dir = tempfile::tempdir().unwrap();
    let make = format!("cp '{}' \"$out\"", tone(dir.path()).display());
    let poor = r#"{"query": "x", "z": 0.1, "verdict": "no match", "closest_vocab": []}"#;
    let o = Options {
        earshot: Some(fake_earshot_listening(dir.path(), &make, META, poor)),
        ..opts(dir.path())
    };
    let r = build(&cue_scene(), &o).unwrap();
    assert!(r.data.1.parts[0].listen.is_none());
    assert!(!dir.path().join("matches").exists(), "match never runs");

    // listen on, but earshot's match fails: one warning, the sound is still used.
    let dir = tempfile::tempdir().unwrap();
    let o = Options {
        earshot: Some(fake_earshot(dir.path(), &make, META)),
        listen: true,
        ..opts(dir.path())
    };
    let r = build(&cue_scene(), &o).unwrap();
    assert_eq!(r.data.1.parts[0].source, "earshot");
    let w = r
        .warnings
        .iter()
        .find(|w| w.code == "audio.listen.failed")
        .unwrap_or_else(|| panic!("{:#?}", r.warnings));
    assert!(w.message.contains("needs torch"), "{}", w.message);
}

/// Peak level of the mix between `a` and `b` seconds.
fn peak(m: &Stereo, a: f64, b: f64) -> f32 {
    let (i, j) = ((a * SR as f64) as usize, (b * SR as f64) as usize);
    m.l[i..j]
        .iter()
        .chain(&m.r[i..j])
        .fold(0.0f32, |p, v| p.max(v.abs()))
}

/// RMS level of the mix between `a` and `b` seconds: unlike the peak, the loudness limiter barely
/// moves it.
fn rms(m: &Stereo, a: f64, b: f64) -> f32 {
    let (i, j) = ((a * SR as f64) as usize, (b * SR as f64) as usize);
    let sum: f32 = m.l[i..j].iter().chain(&m.r[i..j]).map(|v| v * v).sum();
    (sum / (2 * (j - i)) as f32).sqrt()
}

#[test]
fn auto_beds_play_only_inside_their_layer_window() {
    let dir = tempfile::tempdir().unwrap();
    let mut s = scene(serde_json::json!({ "auto": { "enabled": true } }), false);
    let fire = |extra: serde_json::Value| {
        let mut f = serde_json::json!({ "type": "fire", "id": "fire", "x0": 100, "y0": 200,
            "x1": 170, "y1": 320, "grid": [32, 48],
            "source": { "x": 135, "half_width_px": 8, "strength": 1.0 }, "ramp": [0] });
        for (k, v) in extra.as_object().unwrap() {
            f[k] = v.clone();
        }
        serde_json::from_value::<zf_scene::Layer>(f).unwrap()
    };
    // A fire that burns out at 2 s: silence after its window.
    s.layers = vec![fire(serde_json::json!({ "end_s": 2.0 }))];
    let (m, _) = build(&s, &opts(dir.path())).unwrap().data;
    assert!(peak(&m, 0.2, 1.6) > 0.01, "the bed plays inside the window");
    assert_eq!(peak(&m, 2.05, 6.0), 0.0, "the bed plays after end_s");
    // One that dissolves in from 3 s over 1 s: silence before, a ramp up over the fade.
    s.layers = vec![fire(serde_json::json!({ "start_s": 3.0, "fade_s": 1.0 }))];
    let (m, _) = build(&s, &opts(dir.path())).unwrap().data;
    assert_eq!(peak(&m, 0.0, 2.95), 0.0, "the bed plays before start_s");
    assert!(rms(&m, 3.0, 3.3) < rms(&m, 4.5, 5.0) * 0.5, "no fade in");
}
