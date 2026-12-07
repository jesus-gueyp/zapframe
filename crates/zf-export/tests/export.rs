use std::path::Path;
use std::process::Command;
use zf_export::{
    EncodeSpec, Encoder, Expect, FRAME_H, FRAME_W, OverlaySeq, Profile, run_checks, verify,
    walk_boxes,
};

fn have_ffmpeg() -> bool {
    let ok = ["ffmpeg", "ffprobe"].iter().all(|t| {
        Command::new(t)
            .arg("-version")
            .output()
            .is_ok_and(|o| o.status.success())
    });
    if !ok {
        eprintln!("skipping: ffmpeg/ffprobe not installed");
    }
    ok
}

/// Solid colour bars whose colours change with the frame index.
fn bars(i: u32) -> Vec<u8> {
    let mut row = Vec::with_capacity(FRAME_W * 4);
    for x in 0..FRAME_W {
        let bar = (x / 135) as u32;
        let v = bar * 32 + i * 3;
        row.extend_from_slice(&[
            (v % 256) as u8,
            ((v * 5) % 256) as u8,
            ((v * 11) % 256) as u8,
            255,
        ]);
    }
    let mut f = Vec::with_capacity(FRAME_W * FRAME_H * 4);
    for _ in 0..FRAME_H {
        f.extend_from_slice(&row);
    }
    f
}

fn encode(profile: Profile, frames: u32, overlay: Option<OverlaySeq>, out: &Path) {
    let mut enc = Encoder::start(EncodeSpec {
        profile,
        fps: 60,
        frames,
        overlay,
        audio: None,
        out: out.to_path_buf(),
    })
    .unwrap_or_else(|e| panic!("start: {e:?}"));
    for i in 0..frames {
        enc.push_frame(&bars(i)).unwrap();
    }
    let report = enc.finish().unwrap_or_else(|e| panic!("finish: {e:?}"));
    assert!(report.bytes > 0);
    assert!(
        report
            .argv
            .iter()
            .any(|a| a == "filter_units=remove_types=6")
    );
}

fn assert_verifies(out: &Path, profile: Profile, frames: u32) {
    let expect = Expect::for_profile(profile, frames);
    let report = run_checks(out, &expect).unwrap();
    assert!(report.passed, "{:#?}", report.checks);
    assert!(verify(out, &expect).is_ok());
}

fn profile_roundtrip(profile: Profile, name: &str) {
    if !have_ffmpeg() {
        return;
    }
    let dir = tempfile::tempdir().unwrap();
    let out = dir.path().join(format!("{name}.mp4"));
    encode(profile, 120, None, &out);
    assert_verifies(&out, profile, 120);
    if profile == Profile::Master
        && let Some(keep) = std::env::var_os("ZF_EXPORT_TEST_KEEP")
    {
        std::fs::copy(&out, Path::new(&keep).join("master.mp4")).unwrap();
    }
}

#[test]
fn master_encodes_and_verifies() {
    profile_roundtrip(Profile::Master, "master");
}

#[test]
fn social_encodes_and_verifies() {
    profile_roundtrip(Profile::Social, "social");
}

#[test]
fn draft_encodes_and_verifies() {
    profile_roundtrip(Profile::Draft, "draft");
}

#[test]
fn wrong_expectation_fails_with_coded_issues() {
    if !have_ffmpeg() {
        return;
    }
    let dir = tempfile::tempdir().unwrap();
    let out = dir.path().join("draft.mp4");
    encode(Profile::Draft, 60, None, &out);
    let errs = verify(&out, &Expect::for_profile(Profile::Master, 60)).unwrap_err();
    let codes: Vec<_> = errs.iter().map(|i| i.code.as_str()).collect();
    // Draft and master are both 60 fps; only the size differs.
    assert!(codes.contains(&"verify.size"), "{codes:?}");
    assert!(!codes.contains(&"verify.fps"), "{codes:?}");
    assert!(errs.iter().all(|i| !i.hint.is_empty()));
}

fn pixel(mp4: &Path, frame: u32, x: u32, y: u32) -> [u8; 3] {
    let out = Command::new("ffmpeg")
        .args(["-v", "error", "-i"])
        .arg(mp4)
        .args([
            "-vf",
            &format!("select=eq(n\\,{frame}),format=rgb24,crop=1:1:{x}:{y}"),
            "-frames:v",
            "1",
            "-f",
            "rawvideo",
            "-pix_fmt",
            "rgb24",
            "-",
        ])
        .output()
        .unwrap();
    assert_eq!(
        out.stdout.len(),
        3,
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
    [out.stdout[0], out.stdout[1], out.stdout[2]]
}

#[test]
fn overlay_is_composited() {
    if !have_ffmpeg() {
        return;
    }
    let dir = tempfile::tempdir().unwrap();
    let seq = dir.path().join("overlay");
    std::fs::create_dir(&seq).unwrap();
    // Transparent RGBA PNGs with an opaque red band across y 800..1100 (drawbox leaves alpha 0).
    let st = Command::new("ffmpeg")
        .args(["-v", "error", "-f", "lavfi", "-i"])
        .arg("color=c=red:s=1080x300:r=60,format=rgba,pad=1080:1920:0:800:color=black@0.0")
        .args(["-frames:v", "60", "-start_number", "0"])
        .arg(seq.join("frame_%06d.png"))
        .status()
        .unwrap();
    assert!(st.success());
    let overlay = OverlaySeq {
        dir: seq,
        pattern: "frame_%06d.png".into(),
        start_number: 0,
    };

    let plain = dir.path().join("plain.mp4");
    let comp = dir.path().join("comp.mp4");
    encode(Profile::Draft, 60, None, &plain);
    encode(Profile::Draft, 60, Some(overlay), &comp);
    assert_verifies(&comp, Profile::Draft, 60);

    // Draft is 540x960: (270, 475) lies inside the band, (270, 100) outside it.
    let (a, b) = (pixel(&plain, 10, 270, 475), pixel(&comp, 10, 270, 475));
    assert_ne!(a, b, "overlay did not change the sampled pixel");
    assert!(
        b[0] > 180 && b[1] < 80 && b[2] < 80,
        "expected red, got {b:?}"
    );
    let (a, b) = (pixel(&plain, 10, 270, 100), pixel(&comp, 10, 270, 100));
    for c in 0..3 {
        assert!(
            (a[c] as i32 - b[c] as i32).abs() < 40,
            "outside band changed: {a:?} {b:?}"
        );
    }
}

#[test]
fn unscrubbed_ffmpeg_output_fails_verify() {
    if !have_ffmpeg() {
        return;
    }
    let dir = tempfile::tempdir().unwrap();
    let out = dir.path().join("plain.mp4");
    let st = Command::new("ffmpeg")
        .args([
            "-v",
            "error",
            "-f",
            "lavfi",
            "-i",
            "testsrc=s=540x960:r=30:d=2",
        ])
        .args([
            "-c:v",
            "libx264",
            "-pix_fmt",
            "yuv420p",
            "-movflags",
            "+faststart",
        ])
        .arg(&out)
        .status()
        .unwrap();
    assert!(st.success());
    let report = run_checks(&out, &Expect::for_profile(Profile::Draft, 120)).unwrap();
    let failed = |id: &str| report.checks.iter().any(|c| c.id == id && !c.ok);
    assert!(failed("denylist"), "{:#?}", report.checks);
    assert!(failed("mdat_sei"), "{:#?}", report.checks);
    let denylist = report.checks.iter().find(|c| c.id == "denylist").unwrap();
    assert!(denylist.detail.contains("lavf"), "{}", denylist.detail);
    assert!(!report.passed);
}

#[test]
fn box_walker_finds_moov_before_mdat() {
    if !have_ffmpeg() {
        return;
    }
    let dir = tempfile::tempdir().unwrap();
    let out = dir.path().join("draft.mp4");
    encode(Profile::Draft, 30, None, &out);
    let data = std::fs::read(&out).unwrap();
    let boxes = walk_boxes(&data).unwrap();
    let first = |k: &str| {
        boxes
            .iter()
            .find(|b| b.depth == 0 && b.name() == k)
            .unwrap()
            .start
    };
    assert!(first("moov") < first("mdat"));
    assert!(boxes.iter().any(|b| b.path == "moov/trak/mdia/minf/stbl"));
}

/// A stereo WAV of a 220 Hz sine at `amp` (generated by ffmpeg).
fn sine_wav(dir: &Path, amp: f64, seconds: f64) -> std::path::PathBuf {
    let p = dir.join(format!("sine-{amp}.wav"));
    let st = Command::new("ffmpeg")
        .args(["-v", "error", "-y", "-f", "lavfi", "-i"])
        .arg(format!(
            "aevalsrc={amp}*sin(2*PI*220*t)|{amp}*sin(2*PI*220*t):s=48000:d={seconds}"
        ))
        .arg(&p)
        .status()
        .unwrap();
    assert!(st.success());
    p
}

fn encode_with_audio(profile: Profile, frames: u32, wav: &Path, out: &Path) -> Vec<String> {
    let mut enc = Encoder::start(EncodeSpec {
        profile,
        fps: 60,
        frames,
        overlay: None,
        audio: Some(wav.to_path_buf()),
        out: out.to_path_buf(),
    })
    .unwrap_or_else(|e| panic!("start: {e:?}"));
    for i in 0..frames {
        enc.push_frame(&bars(i)).unwrap();
    }
    enc.finish()
        .unwrap_or_else(|e| panic!("finish: {e:?}"))
        .argv
}

#[test]
fn soundtrack_is_muxed_as_aac_and_its_loudness_checked() {
    if !have_ffmpeg() {
        return;
    }
    let dir = tempfile::tempdir().unwrap();
    // 0.19 amplitude 220 Hz sine in both channels: about -15.4 LUFS, peak about -14 dBTP.
    let wav = sine_wav(dir.path(), 0.19, 2.0);
    let out = dir.path().join("a.mp4");
    let argv = encode_with_audio(Profile::Social, 120, &wav, &out);
    assert!(argv.windows(2).any(|w| w == ["-b:a", "256k"]), "{argv:?}");
    assert!(argv.windows(2).any(|w| w == ["-map", "1:a"]), "{argv:?}");
    let expect = Expect::for_profile(Profile::Social, 120).with_audio(true);
    let r = run_checks(&out, &expect).unwrap();
    assert!(r.passed, "{:#?}", r.checks);
    for id in ["audio", "loudness", "true_peak"] {
        assert!(r.checks.iter().any(|c| c.id == id), "{id}");
    }

    // Too quiet: the loudness check fails with its code; without loudness checks it passes.
    let quiet = sine_wav(dir.path(), 0.02, 2.0);
    let out2 = dir.path().join("q.mp4");
    encode_with_audio(Profile::Draft, 120, &quiet, &out2);
    let e = verify(
        &out2,
        &Expect::for_profile(Profile::Draft, 120).with_audio(true),
    )
    .unwrap_err();
    assert!(e.iter().any(|i| i.code == "verify.loudness"), "{e:#?}");
    let draft = Expect::for_profile(Profile::Draft, 120)
        .with_audio(true)
        .with_loudness(false);
    assert!(run_checks(&out2, &draft).unwrap().passed);
}

#[test]
fn missing_soundtrack_fails_when_expected() {
    if !have_ffmpeg() {
        return;
    }
    let dir = tempfile::tempdir().unwrap();
    let out = dir.path().join("v.mp4");
    encode(Profile::Draft, 60, None, &out);
    let e = verify(
        &out,
        &Expect::for_profile(Profile::Draft, 60).with_audio(true),
    )
    .unwrap_err();
    assert_eq!(e[0].code, "verify.audio");
}
