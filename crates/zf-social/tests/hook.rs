//! Hook measurement on synthetic 1080x1920 60 fps MP4s. Skips without ffmpeg.

use std::path::{Path, PathBuf};
use std::process::Command;
use zf_social::hook::measure;

/// Encode a clip from lavfi inputs; None (after a message) when ffmpeg is unavailable or fails.
fn make(dir: &Path, name: &str, inputs: &[&str], extra: &[&str]) -> Option<PathBuf> {
    let ffmpeg = match zf_export::find_ffmpeg() {
        Ok(f) => f,
        Err(_) => {
            eprintln!("skipping: no ffmpeg");
            return None;
        }
    };
    let out = dir.join(name);
    let mut cmd = Command::new(ffmpeg);
    cmd.args(["-v", "error", "-y"]);
    for i in inputs {
        cmd.args(["-f", "lavfi", "-i", i]);
    }
    cmd.args(extra)
        .args(["-c:v", "libx264", "-pix_fmt", "yuv420p"])
        .arg(&out);
    let o = cmd.output().unwrap();
    if !o.status.success() {
        eprintln!("skipping: {}", String::from_utf8_lossy(&o.stderr));
        return None;
    }
    Some(out)
}

const STATIC: &str = "color=c=0x336699:s=1080x1920:r=60:d=2";
const MOVING: &str = "testsrc2=s=1080x1920:r=60:d=2";
const SINE: &str = "sine=frequency=440:duration=2";

#[test]
fn static_video_has_no_change_and_scores_low() {
    let dir = tempfile::tempdir().unwrap();
    let Some(v) = make(dir.path(), "s.mp4", &[STATIC], &[]) else {
        return;
    };
    let h = measure(&v, None).unwrap().data;
    assert_eq!(h.first_change_s, None);
    assert!(h.motion < 0.001, "{}", h.motion);
    assert!(h.contrast < 0.01, "{}", h.contrast);
    assert!(h.measured_score < 1.0, "{}", h.measured_score);
    assert_eq!(h.sound_dbfs, None);
    assert!(h.text.is_none());
    assert!(h.frames_sampled >= 44, "{}", h.frames_sampled);
    assert!(!h.notes.is_empty());
}

#[test]
fn moving_video_changes_early_and_scores_higher() {
    let dir = tempfile::tempdir().unwrap();
    let Some(s) = make(dir.path(), "s.mp4", &[STATIC], &[]) else {
        return;
    };
    let Some(m) = make(dir.path(), "m.mp4", &[MOVING], &[]) else {
        return;
    };
    let (st, mv) = (
        measure(&s, None).unwrap().data,
        measure(&m, None).unwrap().data,
    );
    assert!(mv.first_change_s.is_some_and(|t| t <= 0.3), "{mv:?}");
    assert!(mv.motion > st.motion);
    assert!(mv.contrast > 0.1, "{}", mv.contrast);
    assert!(mv.measured_score > st.measured_score + 3.0, "{mv:?}");
}

#[test]
fn colour_change_at_0_2_s_is_found() {
    let dir = tempfile::tempdir().unwrap();
    let Some(v) = make(
        dir.path(),
        "c.mp4",
        &[
            "color=c=black:s=1080x1920:r=60:d=0.2",
            "color=c=white:s=1080x1920:r=60:d=1.8",
        ],
        &["-filter_complex", "[0:v][1:v]concat=n=2:v=1:a=0"],
    ) else {
        return;
    };
    let h = measure(&v, None).unwrap().data;
    let t = h.first_change_s.unwrap();
    assert!((0.1..=0.3).contains(&t), "{t}");
}

/// A faint caption-sized box (400x40 px, under 1 % of the frame) popping in at 0.5 s is a visible
/// change, although the frame's mean difference stays tiny (found on a real render).
#[test]
fn a_small_text_box_appearing_is_a_visible_change() {
    let dir = tempfile::tempdir().unwrap();
    let Some(v) = make(
        dir.path(),
        "t.mp4",
        &["color=c=0x202838:s=1080x1920:r=60:d=2"],
        &[
            "-vf",
            "drawbox=x=340:y=1450:w=400:h=40:color=0x606878:t=fill:enable='gte(t,0.5)'",
        ],
    ) else {
        return;
    };
    let h = measure(&v, None).unwrap().data;
    let t = h.first_change_s.expect("the box is a visible change");
    assert!((0.45..=0.6).contains(&t), "{t}");
}

#[test]
fn sound_level_is_measured() {
    let dir = tempfile::tempdir().unwrap();
    let Some(v) = make(dir.path(), "a.mp4", &[STATIC, SINE], &["-shortest"]) else {
        return;
    };
    let h = measure(&v, None).unwrap().data;
    // ffmpeg's sine peaks at 1/8 of full scale: RMS about -21 dBFS (AAC priming lowers the first second).
    let db = h.sound_dbfs.expect("audio present");
    assert!((-27.0..=-18.0).contains(&db), "{db}");
}

#[test]
fn scene_text_is_reported() {
    let dir = tempfile::tempdir().unwrap();
    let Some(v) = make(dir.path(), "s.mp4", &[STATIC], &[]) else {
        return;
    };
    let scene = zf_scene::parse_str(
        &std::fs::read_to_string(
            Path::new(env!("CARGO_MANIFEST_DIR")).join("../../examples/scenes/m1-skeleton.json"),
        )
        .unwrap(),
    )
    .unwrap()
    .data;
    let h = measure(&v, Some(&scene)).unwrap().data;
    let t = h.text.unwrap();
    assert_eq!(t.id, "message");
    assert_eq!(t.start_s, 0.5);
}

#[test]
fn missing_file_is_reported() {
    let e = measure(Path::new("/nonexistent/x.mp4"), None).unwrap_err();
    assert_eq!(e[0].code, "hook.video_missing");
}

#[test]
fn garbage_file_is_a_decode_error() {
    let dir = tempfile::tempdir().unwrap();
    if zf_export::find_ffmpeg().is_err() {
        eprintln!("skipping: no ffmpeg");
        return;
    }
    let p = dir.path().join("bad.mp4");
    std::fs::write(&p, b"not a video").unwrap();
    assert_eq!(measure(&p, None).unwrap_err()[0].code, "hook.decode");
}
