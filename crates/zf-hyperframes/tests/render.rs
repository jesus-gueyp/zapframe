//! Integration test: renders a real overlay with the pinned HyperFrames binary (skipped when absent).

use std::path::PathBuf;
use std::time::Instant;
use zf_hyperframes::{render_overlay, snapshot_overlay};
use zf_scene::Scene;

fn binary() -> Option<PathBuf> {
    if let Some(p) = std::env::var_os("ZAPFRAME_HYPERFRAMES") {
        return Some(PathBuf::from(p));
    }
    let home = PathBuf::from(std::env::var_os("HOME")?);
    let p = home.join("Library/Application Support/zapframe/node/node_modules/.bin/hyperframes");
    p.is_file().then_some(p)
}

fn scene(duration: f64, fps: u32) -> Scene {
    serde_json::from_value(serde_json::json!({
        "version": 0, "name": "t", "seed": 1,
        "canvas": {"internal_w": 270, "internal_h": 480, "scale": 4, "fps": fps, "duration_s": duration},
        "palette": ["#000000", "#ffffff"],
        "layers": [{"type": "rect", "id": "bg", "x0": 0, "y0": 0, "x1": 270, "y1": 480, "color": 0}],
        "overlays": [{"type": "text", "id": "cap", "text": "Recuerda tomar un descanso. ¿Sí? ¡Ñandú!", "y_px": 1450,
                       "size_px": 72, "color": "#fff1dc", "opacity": 1.0, "shadow": true,
                       "start_s": 0.0, "end_s": duration}],
    }))
    .expect("scene")
}

fn decode(path: &std::path::Path) -> (u32, Vec<u8>) {
    let mut r = png::Decoder::new(std::io::BufReader::new(std::fs::File::open(path).unwrap()))
        .read_info()
        .unwrap();
    let mut buf = vec![0; r.output_buffer_size().unwrap()];
    let i = r.next_frame(&mut buf).unwrap();
    assert_eq!(i.color_type, png::ColorType::Rgba);
    (i.width, buf)
}

#[test]
fn renders_deterministic_transparent_frames() {
    let Some(bin) = binary() else {
        eprintln!("skipping: hyperframes binary not found (set ZAPFRAME_HYPERFRAMES)");
        return;
    };
    let s = scene(1.0, 60);
    let (a, b) = (tempfile::tempdir().unwrap(), tempfile::tempdir().unwrap());
    let t = Instant::now();
    let one = render_overlay(&s, a.path(), &bin)
        .expect("render")
        .data
        .expect("some");
    eprintln!("1 s @60 fps overlay render: {:.2?}", t.elapsed());
    let two = render_overlay(&s, b.path(), &bin)
        .expect("render")
        .data
        .expect("some");
    assert_eq!(one.sha256, two.sha256, "same input, same bytes");
    assert_eq!(one.seq.pattern, "frame_%06d.png");
    assert_eq!(one.seq.start_number, 1);
    assert_eq!(std::fs::read_dir(&one.seq.dir).unwrap().count(), 60);

    let (w, px) = decode(&one.seq.dir.join("frame_000030.png"));
    let h = px.len() as u32 / 4 / w;
    assert_eq!((w, h), (1080, 1920));
    let alpha = |x: u32, y: u32| px[((y * w + x) * 4 + 3) as usize];
    for (x, y) in [(0, 0), (w - 1, 0), (0, h - 1), (w - 1, h - 1)] {
        assert_eq!(alpha(x, y), 0, "corner ({x},{y}) is transparent");
    }
    let visible = (1380..1520).any(|y| (120..960).any(|x| alpha(x, y) > 0));
    assert!(visible, "text is drawn around its centre");
    let first = decode(&one.seq.dir.join("frame_000001.png")).1;
    assert!(
        first.chunks(4).all(|p| p[3] == 0),
        "fully faded out at start_s"
    );
}

#[test]
fn a_snapshot_is_the_overlay_at_one_time() {
    let Some(bin) = binary() else {
        eprintln!("skipping: hyperframes binary not found (set ZAPFRAME_HYPERFRAMES)");
        return;
    };
    let s = scene(1.0, 60);
    let tmp = tempfile::tempdir().unwrap();
    let px = snapshot_overlay(&s, tmp.path(), &bin, 0.5)
        .expect("snapshot")
        .data
        .expect("some");
    assert_eq!(px.len(), 1080 * 1920 * 4);
    let alpha = |x: usize, y: usize| px[(y * 1080 + x) * 4 + 3];
    assert_eq!(alpha(0, 0), 0, "transparent outside the text");
    assert!((1380..1520).any(|y| (120..960).any(|x| alpha(x, y) > 0)));
    // At start_s the text has not faded in yet.
    let first = snapshot_overlay(&s, tmp.path(), &bin, 0.0)
        .unwrap()
        .data
        .unwrap();
    assert!(first.chunks(4).all(|p| p[3] == 0));
    // A scene without overlays needs no HyperFrames at all.
    let mut none = s.clone();
    none.overlays.clear();
    let missing = tmp.path().join("no-hyperframes");
    assert!(
        snapshot_overlay(&none, tmp.path(), &missing, 0.5)
            .unwrap()
            .data
            .is_none()
    );
    let e = snapshot_overlay(&s, tmp.path(), &missing, 0.5).unwrap_err();
    assert_eq!(e[0].code, "overlay.hyperframes_missing");
}

#[test]
#[ignore = "timing probe: cargo test -p zf-hyperframes -- --ignored --nocapture"]
fn time_ten_seconds_at_60_fps() {
    let Some(bin) = binary() else { return };
    let tmp = tempfile::tempdir().unwrap();
    // ZAPFRAME_OVERLAY_WORK keeps the frames for a visual check.
    let dir =
        std::env::var_os("ZAPFRAME_OVERLAY_WORK").map_or(tmp.path().to_path_buf(), PathBuf::from);
    let t = Instant::now();
    render_overlay(&scene(10.0, 60), &dir, &bin).expect("render");
    eprintln!("10 s @60 fps overlay render: {:.2?}", t.elapsed());
}
