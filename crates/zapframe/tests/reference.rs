//! `zapframe sprite reference` end to end on small videos synthesised with ffmpeg here.
//! Tests that need ffmpeg skip (like the export tests) when it is not installed.

use serde_json::{Value, json};
use std::path::{Path, PathBuf};
use std::process::Command;

const PALETTE: [&str; 8] = [
    "#101018", "#7a1c1c", "#c03030", "#f08080", "#1c3c9c", "#f0f0f0", "#30a040", "#e0c030",
];
const BG: &str = "0x203040";
/// One sample at the default 12 fps.
const SAMPLE: f64 = 1.0 / 12.0;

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

fn zapframe(args: &[&std::ffi::OsStr], env: &[(&str, &str)]) -> (i32, Value) {
    let o = Command::new(env!("CARGO_BIN_EXE_zapframe"))
        .arg("--json")
        .args(args)
        .envs(env.iter().copied())
        .output()
        .expect("run zapframe");
    let v = serde_json::from_slice(&o.stdout).unwrap_or(Value::Null);
    (o.status.code().expect("exit code"), v)
}

fn scene(dir: &Path) -> PathBuf {
    let v = json!({
        "version": 0,
        "name": "reference-test",
        "canvas": { "internal_w": 270, "internal_h": 480, "scale": 4, "fps": 30, "duration_s": 2.0 },
        "seed": 1,
        "palette": PALETTE,
        "layers": [
            { "type": "rect", "id": "ground", "x0": 0, "y0": 0, "x1": 270, "y1": 480, "color": 0 }
        ]
    });
    let p = dir.join("scene.json");
    std::fs::write(&p, v.to_string()).unwrap();
    p
}

/// A 40x60 red shape (with a yellow patch from `patch_at` seconds on) on a plain background,
/// 320x240. Its x is `40 + 100 * smoothstep(first move) + 100 * smoothstep(second move)`; each
/// move lasts 0.4 s and starts at `moves[i]`. `back` makes the second move return to the start.
fn make_video(path: &Path, dur: f64, moves: [f64; 2], back: bool, patch_at: f64) {
    // A back-and-forth video moves 200 px out and 200 px back; a one-way one moves 100 + 100.
    let (out, ret) = if back { (200, -200) } else { (100, 100) };
    let x = format!(
        "st(0,clip((t-{})/0.4,0,1));st(1,clip((t-{})/0.4,0,1));\
         40+{out}*ld(0)*ld(0)*(3-2*ld(0))+({ret})*ld(1)*ld(1)*(3-2*ld(1))",
        moves[0], moves[1]
    );
    let out = Command::new("ffmpeg")
        .args(["-v", "error", "-y"])
        .args(["-f", "lavfi", "-i"])
        .arg(format!("color=c={BG}:s=320x240:r=30:d={dur}"))
        .args(["-f", "lavfi", "-i"])
        .arg(format!(
            "color=c=0xd03030:s=40x60:r=30:d={dur},drawbox=x=10:y=8:w=14:h=14:color=0xe0c030:t=fill:enable='gte(t,{patch_at})'"
        ))
        .args(["-filter_complex"])
        .arg(format!("[0][1]overlay=x='{x}':y=100:eval=frame,format=yuv420p"))
        .arg(path)
        .output()
        .expect("run ffmpeg");
    assert!(
        out.status.success(),
        "ffmpeg: {}",
        String::from_utf8_lossy(&out.stderr)
    );
}

struct Run {
    code: i32,
    v: Value,
    out: PathBuf,
}

fn reference(dir: &Path, video: &Path, extra: &[&str]) -> Run {
    let scene = scene(dir);
    let out = dir.join("out");
    let mut args: Vec<&std::ffi::OsStr> = vec![
        "sprite".as_ref(),
        "reference".as_ref(),
        video.as_os_str(),
        "--scene".as_ref(),
        scene.as_os_str(),
        "--out".as_ref(),
        out.as_os_str(),
    ];
    args.extend(extra.iter().map(|s| std::ffi::OsStr::new(*s)));
    let (code, v) = zapframe(&args, &[]);
    Run { code, v, out }
}

fn kinds(r: &Run) -> Vec<String> {
    r.v["data"]["segments"]
        .as_array()
        .unwrap()
        .iter()
        .map(|s| s["kind"].as_str().unwrap().to_string())
        .collect()
}

fn near(v: &Value, want: f64) {
    let got = v.as_f64().unwrap();
    assert!(
        (got - want).abs() <= SAMPLE + 1e-6,
        "{got} is not within one sample of {want}"
    );
}

fn read_json(p: &Path) -> Value {
    serde_json::from_str(&std::fs::read_to_string(p).unwrap()).unwrap()
}

/// Hold at 40, move 0.6-1.0, hold at 140, move 1.6-2.0, hold at 240; the patch shows from 1.2 s.
fn staircase(dir: &Path, name: &str) -> PathBuf {
    let p = dir.join(name);
    make_video(&p, 3.2, [0.6, 1.6], false, 1.2);
    p
}

fn assert_staircase(r: &Run) {
    assert_eq!(r.code, 0, "{}", r.v);
    assert_eq!(
        kinds(r),
        ["hold", "move", "hold", "move", "hold"],
        "{}",
        r.v["data"]["segments"]
    );
    let s = &r.v["data"]["segments"];
    for (i, (a, b)) in [(0.6, 1.0), (1.6, 2.0)].into_iter().enumerate() {
        let m = &s[1 + 2 * i];
        near(&m["t_start"], a);
        near(&m["t_end"], b);
        near(&m["duration"], 0.4);
        let peak = m["motion"]["peak_time"].as_f64().unwrap();
        assert!((a + 0.1..=b - 0.1).contains(&peak), "peak {peak}");
        assert!(
            m["motion"]["description"]
                .as_str()
                .unwrap()
                .contains("accelerating")
        );
    }
    // A smoothstep is symmetric: it peaks mid-move.
    assert_eq!(s[1]["motion"]["ease"], "ease-in-out");
}

#[test]
fn mp4_with_median_background_segments_holds_and_moves() {
    if !have_ffmpeg() {
        return;
    }
    let dir = tempfile::tempdir().unwrap();
    let video = staircase(dir.path(), "stairs.mp4");
    let r = reference(dir.path(), &video, &["--bg", "median"]);
    assert_staircase(&r);
    assert_eq!(r.v["data"]["background"], "median");
    // One key pose per hold, time-ordered, each with its own sprite file.
    let poses = r.v["data"]["poses"].as_array().unwrap();
    assert_eq!(poses.len(), 3, "{poses:?}");
    for (p, hold) in poses.iter().zip([0, 2, 4]) {
        assert_eq!(p["role"], "hold");
        assert_eq!(p["segment"], hold);
        assert!(
            p["t"].as_f64().unwrap() >= r.v["data"]["segments"][hold]["t_start"].as_f64().unwrap()
        );
    }
    assert_eq!(poses[0]["sprite"], "stairs_01");
    // Every output exists.
    for f in [
        "timing.json",
        "contact.png",
        "motion.png",
        "stairs_01.json",
        "stairs_02.json",
        "stairs_03.json",
    ] {
        assert!(r.out.join(f).is_file(), "missing {f}");
    }
    // timing.json carries the same segments plus per-frame metrics.
    let t = read_json(&r.out.join("timing.json"));
    assert_eq!(t["sampled_fps"], 12.0);
    assert_eq!(t["segments"], r.v["data"]["segments"]);
    let frames = t["frames"].as_array().unwrap();
    assert_eq!(frames.len(), t["frame_count"].as_u64().unwrap() as usize);
    assert!(frames[0]["bbox"].is_array() && frames[0]["area"].as_f64().unwrap() > 0.0);
    // The moving frames have far more energy than the resting ones.
    let energy = |i: usize| frames[i]["energy"].as_f64().unwrap();
    assert!(
        energy(9) > 0.2 && energy(3) < 0.05,
        "{} {}",
        energy(9),
        energy(3)
    );
    assert_eq!(t["poses"].as_array().unwrap().len(), 3);
    // The PNGs are real images.
    for f in ["contact.png", "motion.png"] {
        let img = image::open(r.out.join(f)).unwrap();
        assert!(img.width() >= 400 && img.height() >= 200);
    }
}

#[test]
fn poses_share_one_palette_and_pass_check() {
    if !have_ffmpeg() {
        return;
    }
    let dir = tempfile::tempdir().unwrap();
    let video = staircase(dir.path(), "stairs.mp4");
    let r = reference(dir.path(), &video, &["--height", "30"]);
    assert_eq!(r.code, 0, "{}", r.v);
    let sprites: Vec<Value> = ["stairs_01", "stairs_02", "stairs_03"]
        .iter()
        .map(|id| read_json(&r.out.join(format!("{id}.json"))))
        .collect();
    // The first pose has no yellow patch; it still carries the legend, outline and size scale.
    let colours: Vec<&Value> = sprites[0]["legend"].as_object().unwrap().values().collect();
    assert!(colours.contains(&&json!(7)), "{:?}", sprites[0]["legend"]);
    for s in &sprites[1..] {
        assert_eq!(s["legend"], sprites[0]["legend"]);
        assert_eq!(s["outline"], sprites[0]["outline"]);
    }
    assert_eq!(r.v["data"]["colors"], json!([2, 7]));
    // The tallest (all equal here) pose has the requested height, plus the outline.
    assert_eq!(r.v["data"]["poses"][0]["height"], 32);
    // They are valid sprites of one scene.
    let mut scene = read_json(&dir.path().join("scene.json"));
    scene["sprites"] = Value::Array(sprites);
    let p = dir.path().join("with-sprites.json");
    std::fs::write(&p, scene.to_string()).unwrap();
    let (code, v) = zapframe(&["sprite".as_ref(), "check".as_ref(), p.as_os_str()], &[]);
    assert_eq!(code, 0, "{v}");
    assert_eq!(v["ok"], true);
}

#[test]
fn mov_with_a_keyed_background_and_a_return_move() {
    if !have_ffmpeg() {
        return;
    }
    let dir = tempfile::tempdir().unwrap();
    // Hold at 40, fast move out 0.5-0.9, hold, move back 1.5-1.9, hold: the start pose returns,
    // so the median plate cannot be used; key the background colour instead.
    let video = dir.path().join("there-and-back.mov");
    make_video(&video, 2.8, [0.5, 1.5], true, 99.0);
    let r = reference(dir.path(), &video, &["--bg", "#203040", "--id", "arm"]);
    assert_eq!(r.code, 0, "{}", r.v);
    assert_eq!(
        kinds(&r),
        ["hold", "move", "hold", "move", "hold"],
        "{}",
        r.v["data"]["segments"]
    );
    near(&r.v["data"]["segments"][1]["t_start"], 0.5);
    near(&r.v["data"]["segments"][3]["t_end"], 1.9);
    assert_eq!(r.v["data"]["poses"].as_array().unwrap().len(), 3);
    assert_eq!(r.v["data"]["poses"][0]["sprite"], "arm_01");
    let c = |i: usize| {
        r.v["data"]["segments"][i]["motion"]["to"][0]
            .as_f64()
            .unwrap()
    };
    assert!(c(1) > 200.0 && c(3) < 100.0, "it goes out and comes back");
    assert_eq!(r.v["data"]["background"], "#203040");
    assert!(r.out.join("arm_01.json").is_file());
}

#[test]
fn gif_input_decodes_like_any_other_container() {
    if !have_ffmpeg() {
        return;
    }
    let dir = tempfile::tempdir().unwrap();
    let video = staircase(dir.path(), "stairs.gif");
    let r = reference(dir.path(), &video, &[]);
    assert_eq!(r.code, 0, "{}", r.v);
    assert_eq!(kinds(&r), ["hold", "move", "hold", "move", "hold"]);
    // GIF dithering defeats the border flood, so `auto` falls back to the median plate and says so.
    assert_eq!(r.v["data"]["background"], "median");
    // timing.json records the background that was actually used, not the requested `auto`.
    assert_eq!(
        read_json(&r.out.join("timing.json"))["background"],
        "median"
    );
    let codes: Vec<&str> = r.v["warnings"]
        .as_array()
        .unwrap()
        .iter()
        .filter_map(|w| w["code"].as_str())
        .collect();
    assert!(codes.contains(&"sprite.reference.bg_fallback"), "{}", r.v);
}

#[test]
fn start_end_and_poses_limit_the_work() {
    if !have_ffmpeg() {
        return;
    }
    let dir = tempfile::tempdir().unwrap();
    let video = staircase(dir.path(), "stairs.mp4");
    // Only the first hold and the first move (then the hold at 140), from 0 to 1.4 s.
    let r = reference(dir.path(), &video, &["--end", "1.4"]);
    assert_eq!(r.code, 0, "{}", r.v);
    assert_eq!(kinds(&r), ["hold", "move", "hold"]);
    assert_eq!(r.v["data"]["frames"], 17);
    // Start inside the video: times stay on the video's clock.
    let r = reference(dir.path(), &video, &["--start", "1.4", "--poses", "2"]);
    assert_eq!(r.code, 0, "{}", r.v);
    near(&r.v["data"]["segments"][0]["t_start"], 1.4);
    assert_eq!(kinds(&r), ["hold", "move", "hold"]);
    assert_eq!(r.v["data"]["poses"].as_array().unwrap().len(), 2);
    // Higher sampling rate: finer timing.
    let r = reference(dir.path(), &video, &["--fps", "30"]);
    assert_eq!(r.code, 0, "{}", r.v);
    assert_eq!(r.v["data"]["sampled_fps"], 30.0);
    assert!(
        (r.v["data"]["segments"][1]["t_start"].as_f64().unwrap() - 0.6).abs() <= 1.0 / 30.0 + 1e-6
    );
}

#[test]
fn a_video_with_no_subject_is_an_error() {
    if !have_ffmpeg() {
        return;
    }
    let dir = tempfile::tempdir().unwrap();
    let video = dir.path().join("empty.mp4");
    let o = Command::new("ffmpeg")
        .args(["-v", "error", "-y", "-f", "lavfi", "-i"])
        .arg(format!("color=c={BG}:s=320x240:r=30:d=1.5"))
        .arg(&video)
        .output()
        .unwrap();
    assert!(o.status.success());
    let r = reference(dir.path(), &video, &[]);
    assert_eq!(r.code, 1, "{}", r.v);
    assert_eq!(r.v["ok"], false);
    assert_eq!(r.v["errors"][0]["code"], "sprite.reference.no_subject");
    assert!(!r.v["errors"][0]["hint"].as_str().unwrap().is_empty());
    assert!(!r.out.join("timing.json").exists());
}

#[test]
fn bad_ranges_and_files_report_coded_errors() {
    if !have_ffmpeg() {
        return;
    }
    let dir = tempfile::tempdir().unwrap();
    let video = staircase(dir.path(), "stairs.mp4");
    let code_of = |extra: &[&str]| {
        let r = reference(dir.path(), &video, extra);
        assert_eq!(r.code, 1, "{}", r.v);
        r.v["errors"][0]["code"].as_str().unwrap().to_string()
    };
    assert_eq!(code_of(&["--start", "30"]), "sprite.reference.range");
    assert_eq!(
        code_of(&["--start", "2", "--end", "1"]),
        "sprite.reference.range"
    );
    assert_eq!(
        code_of(&["--start", "3.15", "--fps", "1"]),
        "sprite.reference.range"
    );
    assert_eq!(code_of(&["--fps", "0"]), "sprite.reference.fps");
    assert_eq!(code_of(&["--poses", "0"]), "sprite.reference.poses");
    assert_eq!(code_of(&["--bg", "blue"]), "sprite.reference.bg");
    let missing = reference(dir.path(), &dir.path().join("nope.mp4"), &[]);
    assert_eq!(missing.code, 1);
    assert_eq!(
        missing.v["errors"][0]["code"],
        "sprite.reference.unreadable"
    );
    let junk = dir.path().join("junk.mp4");
    std::fs::write(&junk, b"not a video").unwrap();
    let r = reference(dir.path(), &junk, &[]);
    assert_eq!(r.v["errors"][0]["code"], "sprite.reference.unreadable");
}

#[test]
fn a_missing_ffmpeg_is_reported_with_the_install_hint() {
    let dir = tempfile::tempdir().unwrap();
    let scene = scene(dir.path());
    let out = dir.path().join("out");
    let (code, v) = zapframe(
        &[
            "sprite".as_ref(),
            "reference".as_ref(),
            "whatever.mp4".as_ref(),
            "--scene".as_ref(),
            scene.as_os_str(),
            "--out".as_ref(),
            out.as_os_str(),
        ],
        &[("ZAPFRAME_FFMPEG", "/definitely/not/ffmpeg")],
    );
    assert_eq!(code, 1, "{v}");
    assert_eq!(v["errors"][0]["code"], "export.ffmpeg_missing");
    assert!(
        v["errors"][0]["hint"]
            .as_str()
            .unwrap()
            .contains("ZAPFRAME_FFMPEG")
    );
}

#[test]
fn the_default_background_keeps_a_returning_subject_whole() {
    if !have_ffmpeg() {
        return;
    }
    let dir = tempfile::tempdir().unwrap();
    // The subject returns to where it started, which leaves part of it in a median plate.
    let video = dir.path().join("back.mp4");
    make_video(&video, 2.8, [0.5, 1.5], true, 99.0);
    let r = reference(dir.path(), &video, &["--id", "back"]);
    assert_eq!(r.code, 0, "{}", r.v);
    assert_eq!(r.v["data"]["background"], "auto");
    let width = |n: usize| {
        let s = read_json(&r.out.join(format!("back_0{n}.json")));
        s["grid"][0].as_str().unwrap().chars().count()
    };
    // Every hold pose is the same 40x60 shape: no ghost, no hole.
    assert_eq!(r.v["data"]["poses"].as_array().unwrap().len(), 3);
    assert_eq!(width(1), width(2));
    assert_eq!(width(1), width(3));
}

#[test]
fn a_playlist_disguised_as_a_video_is_refused() {
    if !have_ffmpeg() {
        return;
    }
    let dir = tempfile::tempdir().unwrap();
    let secret = dir.path().join("secret.txt");
    std::fs::write(&secret, "do not read").unwrap();
    let video = dir.path().join("clip.m3u8");
    std::fs::write(
        &video,
        format!(
            "#EXTM3U\n#EXT-X-TARGETDURATION:1\n#EXTINF:1,\n{}\n#EXTINF:1,\nhttp://127.0.0.1:9/x.ts\n#EXT-X-ENDLIST\n",
            secret.display()
        ),
    )
    .unwrap();
    let r = reference(dir.path(), &video, &[]);
    assert_ne!(r.code, 0, "{}", r.v);
    assert_eq!(
        r.v["errors"][0]["code"], "sprite.reference.unreadable",
        "{}",
        r.v
    );
    assert!(!r.out.join("timing.json").exists());
}

fn warning_codes(r: &Run) -> Vec<String> {
    r.v["warnings"]
        .as_array()
        .map(|w| {
            w.iter()
                .filter_map(|w| w["code"].as_str().map(str::to_owned))
                .collect()
        })
        .unwrap_or_default()
}

#[test]
fn a_fixed_camera_reports_no_camera_motion() {
    if !have_ffmpeg() {
        return;
    }
    let dir = tempfile::tempdir().unwrap();
    let video = staircase(dir.path(), "fixed.mp4");
    let r = reference(dir.path(), &video, &[]);
    assert_eq!(r.code, 0, "{}", r.v);
    assert_eq!(r.v["data"]["camera_motion"], 0.0);
    assert_eq!(read_json(&r.out.join("timing.json"))["camera_motion"], 0.0);
    assert!(!warning_codes(&r).contains(&"sprite.reference.camera_motion".to_string()));
}

#[test]
fn a_moving_camera_is_reported() {
    if !have_ffmpeg() {
        return;
    }
    let dir = tempfile::tempdir().unwrap();
    // A handheld pan: the whole textured view slides 150 px a second.
    let video = dir.path().join("pan.mp4");
    let out = Command::new("ffmpeg")
        .args(["-v", "error", "-y", "-f", "lavfi", "-i"])
        .arg("testsrc2=s=640x240:r=30:d=2.0")
        .args(["-vf", "crop=320:240:x='t*150':y=0,format=yuv420p"])
        .arg(&video)
        .output()
        .expect("run ffmpeg");
    assert!(
        out.status.success(),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
    let r = reference(dir.path(), &video, &[]);
    assert_eq!(r.code, 0, "{}", r.v);
    let share = r.v["data"]["camera_motion"].as_f64().unwrap();
    assert!(share > 0.9, "{}", r.v["data"]["camera_motion"]);
    assert_eq!(
        read_json(&r.out.join("timing.json"))["camera_motion"],
        r.v["data"]["camera_motion"]
    );
    let w = r.v["warnings"]
        .as_array()
        .unwrap()
        .iter()
        .find(|w| w["code"] == "sprite.reference.camera_motion")
        .unwrap_or_else(|| panic!("{}", r.v));
    assert_eq!(w["path"], "<video>");
    assert!(
        w["message"].as_str().unwrap().contains("camera moves"),
        "{w}"
    );
}
