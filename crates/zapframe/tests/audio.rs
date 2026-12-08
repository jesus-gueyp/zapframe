//! `zapframe audio` (soundtrack and voice A/B) and the soundtrack in `draft`, end to end with
//! procedural sounds only (`ZAPFRAME_EARSHOT` points to a missing file). Skips without ffmpeg.

use std::path::{Path, PathBuf};
use std::process::Command;

fn root() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../..")
}

/// The m1-skeleton fixture with `audio` (and its voice clip, when given) at 5 s.
fn scene_file(dir: &Path, audio: serde_json::Value) -> PathBuf {
    let mut scene: serde_json::Value = serde_json::from_str(
        &std::fs::read_to_string(root().join("examples/scenes/m1-skeleton.json")).unwrap(),
    )
    .unwrap();
    scene["canvas"]["fps"] = serde_json::json!(30);
    scene["canvas"]["duration_s"] = serde_json::json!(5.0);
    for o in scene["overlays"].as_array_mut().unwrap() {
        o["start_s"] = serde_json::json!(0.0);
        o["end_s"] = serde_json::json!(5.0);
    }
    scene["audio"] = audio;
    let path = dir.join("scene.json");
    std::fs::write(&path, scene.to_string()).unwrap();
    path
}

fn run(args: &[&std::ffi::OsStr]) -> (i32, serde_json::Value) {
    let o = Command::new(env!("CARGO_BIN_EXE_zapframe"))
        .arg("--json")
        .args(args)
        .env("ZAPFRAME_EARSHOT", "/nonexistent/earshot")
        .env_remove("T3CODE_THREAD_ID")
        .output()
        .unwrap();
    let v: serde_json::Value = serde_json::from_slice(&o.stdout).unwrap();
    (o.status.code().unwrap(), v)
}

fn have_ffmpeg() -> bool {
    let ok = Command::new("ffmpeg").arg("-version").output().is_ok();
    if !ok {
        eprintln!("skipping: no ffmpeg");
    }
    ok
}

/// A 1.5 s buzzy test "voice" written as WAV by ffmpeg.
fn voice_clip(dir: &Path) -> PathBuf {
    let p = dir.join("line.wav");
    let st = Command::new("ffmpeg")
        .args(["-v", "error", "-y", "-f", "lavfi", "-i"])
        .arg("aevalsrc=0.3*sin(2*PI*140*t)*abs(sin(2*PI*3*t))+0.1*sin(2*PI*700*t)*abs(sin(2*PI*3*t)):s=48000:d=1.5")
        .arg(&p)
        .status()
        .unwrap();
    assert!(st.success());
    p
}

#[test]
fn audio_command_writes_a_normalized_soundtrack() {
    if !have_ffmpeg() {
        return;
    }
    let dir = tempfile::tempdir().unwrap();
    voice_clip(dir.path());
    let scene = scene_file(
        dir.path(),
        serde_json::json!({
            "music": { "style": "chiptune" },
            "cues": [{ "id": "tap", "want": "a click", "at_s": 1 }],
            "voice": [{ "id": "line", "file": "line.wav", "at_s": 2, "preset": "robot" }]
        }),
    );
    let out = dir.path().join("out");
    let (code, v) = run(&[
        "audio".as_ref(),
        scene.as_os_str(),
        "--out".as_ref(),
        out.as_os_str(),
    ]);
    assert_eq!(code, 0, "{v}");
    let d = &v["data"];
    assert_eq!(
        Path::new(d["wav"].as_str().unwrap()),
        out.join("m1-skeleton.wav")
    );
    assert!(out.join("m1-skeleton.wav").is_file());
    let lufs = d["soundtrack"]["loudness"]["integrated_lufs"]
        .as_f64()
        .unwrap();
    assert!((lufs + 15.0).abs() < 0.3, "{lufs}");
    assert!(
        d["soundtrack"]["loudness"]["true_peak_dbtp"]
            .as_f64()
            .unwrap()
            <= -1.45
    );
    let warned = v["warnings"].as_array().unwrap();
    assert!(
        warned.iter().any(|w| w["code"] == "audio.earshot_missing"),
        "{v}"
    );
    let kinds: Vec<&str> = d["soundtrack"]["parts"]
        .as_array()
        .unwrap()
        .iter()
        .map(|p| p["kind"].as_str().unwrap())
        .collect();
    assert_eq!(kinds, ["music", "cue", "voice"]);
    // The cue fell back to a procedural sound: its part and a warning say so.
    assert_eq!(
        d["soundtrack"]["parts"][1]["source"],
        "procedural (fallback)"
    );
    assert!(
        warned
            .iter()
            .any(|w| w["code"] == "audio.fallback" && w["path"] == "/audio/cues/0/want"),
        "{v}"
    );
    // The human output lists it too.
    let o = Command::new(env!("CARGO_BIN_EXE_zapframe"))
        .args([
            "audio".as_ref(),
            scene.as_os_str(),
            "--out".as_ref(),
            out.as_os_str(),
        ])
        .env("ZAPFRAME_EARSHOT", "/nonexistent/earshot")
        .output()
        .unwrap();
    let text = String::from_utf8_lossy(&o.stdout);
    assert!(
        text.lines()
            .any(|l| l.contains("tap") && l.contains("procedural (fallback)")),
        "{text}"
    );
}

#[test]
fn audio_command_without_an_audio_block_fails_with_a_code() {
    let dir = tempfile::tempdir().unwrap();
    let scene = scene_file(dir.path(), serde_json::Value::Null);
    let (code, v) = run(&["audio".as_ref(), scene.as_os_str()]);
    assert_eq!(code, 1);
    assert_eq!(v["errors"][0]["code"], "audio.none");
}

#[test]
fn ab_runs_a_clip_through_every_preset() {
    if !have_ffmpeg() {
        return;
    }
    let dir = tempfile::tempdir().unwrap();
    let clip = voice_clip(dir.path());
    let out = dir.path().join("ab");
    let (code, v) = run(&[
        "audio".as_ref(),
        "--ab".as_ref(),
        clip.as_os_str(),
        "--out".as_ref(),
        out.as_os_str(),
    ]);
    assert_eq!(code, 0, "{v}");
    let takes = v["data"]["takes"].as_array().unwrap();
    let names: Vec<&str> = takes
        .iter()
        .map(|t| t["preset"].as_str().unwrap())
        .collect();
    assert_eq!(names, ["none", "deep", "high", "radio", "monster", "robot"]);
    for t in takes {
        assert!(Path::new(t["wav"].as_str().unwrap()).is_file());
        assert!(
            (t["loudness"]["integrated_lufs"].as_f64().unwrap() + 15.0).abs() < 0.5,
            "{t}"
        );
    }
    assert!(out.join("line-monster.wav").is_file());
}

#[test]
fn draft_of_a_scene_with_audio_carries_the_window_of_the_mix() {
    if !have_ffmpeg() {
        return;
    }
    let dir = tempfile::tempdir().unwrap();
    let scene = scene_file(dir.path(), serde_json::json!({ "music": {} }));
    let out = dir.path().join("out");
    let (code, v) = run(&[
        "draft".as_ref(),
        scene.as_os_str(),
        "--out".as_ref(),
        out.as_os_str(),
        "--start".as_ref(),
        "1".as_ref(),
        "--end".as_ref(),
        "3".as_ref(),
        "--no-preview".as_ref(),
    ]);
    let c = v["errors"][0]["code"].as_str().unwrap_or("");
    if c == "render.no_adapter" {
        eprintln!("skipping: {c}");
        return;
    }
    assert_eq!(code, 0, "{v}");
    let d = &v["data"];
    assert_eq!(d["audio"]["parts"][0]["kind"], "music");
    assert!(
        d["verify"]["checks"]
            .as_array()
            .unwrap()
            .iter()
            .any(|c| c["id"] == "audio" && c["ok"] == true)
    );
    let project = out.join("m1-skeleton-draft");
    let html = std::fs::read_to_string(project.join("index.html")).unwrap();
    assert!(
        html.contains("data-has-audio=\"true\"") && !html.contains(" muted "),
        "{html}"
    );
    // The draft's audio is the 2 s window.
    let o = Command::new("ffprobe")
        .args([
            "-v",
            "error",
            "-select_streams",
            "a:0",
            "-show_entries",
            "stream=duration",
            "-of",
            "csv=p=0",
        ])
        .arg(project.join("pixel.mp4"))
        .output()
        .unwrap();
    let dur: f64 = String::from_utf8_lossy(&o.stdout).trim().parse().unwrap();
    assert!((dur - 2.0).abs() < 0.05, "{dur}");
}

/// With `ZAPFRAME_EARSHOT_LISTEN=1` every earshot sound is matched against its words; a fake
/// earshot stands in (no listening models needed).
#[cfg(unix)]
#[test]
fn audio_command_listens_to_earshot_sounds_when_listening_is_available() {
    use std::os::unix::fs::PermissionsExt;
    if !have_ffmpeg() {
        return;
    }
    let dir = tempfile::tempdir().unwrap();
    let tone = voice_clip(dir.path());
    let fake = dir.path().join("earshot");
    std::fs::write(
        &fake,
        format!(
            "#!/bin/sh\nout=\"\"; prev=\"\"\nfor a in \"$@\"; do [ \"$prev\" = \"-o\" ] && out=\"$a\"; prev=\"$a\"; done\n\
             if [ \"$1\" = make ]; then cp '{}' \"$out\"; echo '{{\"sound\": \"door/shut\", \"takes\": [{{\"onset_s\": 0, \"peak_s\": 0.1}}]}}'; fi\n\
             if [ \"$1\" = match ]; then echo '{{\"z\": 0.4, \"verdict\": \"no match\", \"closest_vocab\": [{{\"term\": \"a buzzing voice\"}}]}}'; fi\n",
            tone.display()
        ),
    )
    .unwrap();
    std::fs::set_permissions(&fake, std::fs::Permissions::from_mode(0o755)).unwrap();
    let scene = scene_file(
        dir.path(),
        serde_json::json!({ "cues": [{ "id": "door", "want": "a heavy wooden door thud", "at_s": 1 }] }),
    );
    let out = dir.path().join("out");
    let o = Command::new(env!("CARGO_BIN_EXE_zapframe"))
        .args([
            "--json".as_ref(),
            "audio".as_ref(),
            scene.as_os_str(),
            "--out".as_ref(),
            out.as_os_str(),
        ])
        .env("ZAPFRAME_EARSHOT", &fake)
        .env("ZAPFRAME_EARSHOT_LISTEN", "1")
        .env("ZAPFRAME_HOME", dir.path().join("home"))
        .output()
        .unwrap();
    let v: serde_json::Value = serde_json::from_slice(&o.stdout).unwrap();
    assert_eq!(o.status.code(), Some(0), "{v}");
    let part = &v["data"]["soundtrack"]["parts"][0];
    assert_eq!(part["source"], "earshot", "{v}");
    assert_eq!(part["listen"]["verdict"], "no match");
    assert!(part["levels"]["peak_dbfs"].is_number(), "{part}");
    assert!(
        v["warnings"]
            .as_array()
            .unwrap()
            .iter()
            .any(|w| w["code"] == "audio.listen.mismatch" && w["path"] == "/audio/cues/0/want"),
        "{v}"
    );
}
