//! Stateful frames, the water wave simulation and perfect loops. GPU tests skip (with a message)
//! when the machine has no adapter at all.

use sha2::{Digest, Sha256};
use zf_render::{FRAME_BYTES, OUT_W, Renderer, frame_change, loop_seam};
use zf_scene::parse_str;

const PALETTE: &str = r##"[
    "#05060f", "#0a0d1f", "#111733", "#1a2347", "#253260", "#33447a", "#4a5f99", "#6a7fb5",
    "#9fb0d8", "#e8ecf5", "#fffbe9", "#04080c", "#0a1418", "#10222a", "#183340", "#224656",
    "#2f5d6e", "#46798a", "#74a3b0", "#b8d4dc", "#1c1410", "#3a2618", "#5e3c22", "#8a5a2e",
    "#c27a34", "#f0a849", "#ffd27a", "#fff1c4", "#2a1f2e", "#4b3550", "#7a5560", "#d9a07a"
]"##;

const LAKE_Y0: usize = 262;

/// Knobs of the test scene.
#[derive(Clone)]
struct Spec {
    duration_s: f64,
    looped: bool,
    grid_scale: u32,
    /// `(x, y, t_impact)` of each drop.
    drops: Vec<(f64, f64, f64)>,
}

impl Spec {
    fn new(duration_s: f64) -> Self {
        Self {
            duration_s,
            looped: false,
            grid_scale: 2,
            drops: vec![(170.0, 380.0, 1.0)],
        }
    }

    fn json(&self) -> String {
        let drops: Vec<String> = self
            .drops
            .iter()
            .map(|(x, y, t)| {
                format!(
                    r#"{{ "x": {x}, "y": {y}, "t_impact": {t}, "fall_from_y": 190, "fall_time_s": 0.4, "radius_px": 2.5, "strength": 1.0 }}"#
                )
            })
            .collect();
        format!(
            r##"{{
  "version": 0, "name": "sim", "seed": 1337,
  "canvas": {{ "internal_w": 270, "internal_h": 480, "scale": 4, "fps": 60, "duration_s": {}, "loop": {} }},
  "palette": {PALETTE},
  "layers": [
    {{ "type": "sky_gradient", "id": "sky", "y0": 0, "y1": 262, "dither": "bayer4",
       "gradient": [{{"y": 0, "color": "#05060f"}}, {{"y": 150, "color": "#111733"}}, {{"y": 262, "color": "#33447a"}}] }},
    {{ "type": "stars", "id": "stars", "count": 60, "x_range": [0, 270], "y_range": [0, 230],
       "twinkle_hz_range": [0.2, 0.6], "min_level": 0.35, "color": "#e8ecf5" }},
    {{ "type": "water", "id": "lake", "y0": {LAKE_Y0}, "y1": 480, "color_far": "#183340", "color_near": "#224656",
       "sim": {{ "grid_scale": {}, "wave_speed_px_s": 40.0, "damping_per_s": 0.6, "squash_far": 0.25, "squash_near": 0.6, "normal_strength": 3.0 }},
       "reflection": {{ "fresnel_far": 0.5, "fresnel_near": 0.1 }},
       "drops": [{}], "drop_color": "#b8d4dc" }},
    {{ "type": "rect", "id": "planks", "x0": 0, "y0": 305, "x1": 110, "y1": 312, "color": "#3a2618", "lit": true }},
    {{ "type": "sprite_instance", "id": "hero", "sprite": "hero", "x": 56, "y": 305,
       "breath": {{ "rows": [0, 1], "amplitude_px": 1, "period_s": 2.5 }} }}
  ],
  "lights": [
    {{ "type": "ambient", "id": "ambient", "color": "#1a2347", "strength": 0.25 }},
    {{ "type": "directional", "id": "moonlight", "dir": [-0.45, 0.35, 0.82], "color": "#6a7fb5", "strength": 0.35 }},
    {{ "type": "point", "id": "lantern", "x": 40, "y": 292.5, "color": "#ffd27a", "radius": 70, "intensity": 1.0,
       "flicker": [ {{ "amp": 0.12, "hz": 7.0, "phase": 0.0 }} ] }}
  ],
  "sprites": [ {{ "id": "hero", "legend": {{ ".": null, "a": 23, "b": 26 }}, "grid": [".aa.", "abba", ".aa."] }} ]
}}"##,
            self.duration_s,
            self.looped,
            self.grid_scale,
            drops.join(", ")
        )
    }
}

fn renderer(spec: &Spec) -> Option<Renderer> {
    let scene = parse_str(&spec.json()).expect("scene parses").data;
    match Renderer::new(&scene) {
        Ok(r) => Some(r),
        Err(issues) if issues.iter().any(|i| i.code == "render.no_adapter") => {
            eprintln!("skipping: no GPU adapter ({})", issues[0].hint);
            None
        }
        Err(issues) => panic!("renderer failed: {issues:?}"),
    }
}

fn frame(r: &mut Renderer, n: u32) -> Vec<u8> {
    let mut buf = vec![0u8; FRAME_BYTES];
    r.render_frame(n, &mut buf).expect("render_frame");
    buf
}

fn sha(f: &[u8]) -> String {
    format!("{:x}", Sha256::digest(f))
}

/// Every frame of a `render_all`.
fn all_frames(r: &mut Renderer) -> Vec<Vec<u8>> {
    let mut frames = Vec::new();
    r.render_all(&mut |n, bytes| {
        assert_eq!(n as usize, frames.len());
        frames.push(bytes.to_vec());
        Ok(())
    })
    .expect("render_all");
    frames
}

/// RGB of internal pixel `(x, y)`.
fn px(f: &[u8], x: usize, y: usize) -> [u8; 3] {
    let i = ((y * 4 + 2) * OUT_W as usize + x * 4 + 2) * 4;
    [f[i], f[i + 1], f[i + 2]]
}

/// Sum of absolute channel differences over the water pixels within `radius` of `(cx, cy)`.
fn disc_diff(a: &[u8], b: &[u8], cx: f64, cy: f64, radius: f64) -> u64 {
    let mut sum = 0u64;
    for y in LAKE_Y0..480 {
        for x in 0..270 {
            let (dx, dy) = (x as f64 - cx, y as f64 - cy);
            if dx * dx + dy * dy <= radius * radius {
                let (p, q) = (px(a, x, y), px(b, x, y));
                sum += (0..3).map(|c| u64::from(p[c].abs_diff(q[c]))).sum::<u64>();
            }
        }
    }
    sum
}

fn no_drops(spec: &Spec) -> Spec {
    Spec {
        drops: Vec::new(),
        ..spec.clone()
    }
}

#[test]
fn frames_do_not_depend_on_call_order() {
    let spec = Spec::new(6.0);
    let Some(mut direct) = renderer(&spec) else {
        return;
    };
    let want = sha(&frame(&mut direct, 300));

    // Sequentially 0..=300 through render_frame.
    let mut seq = renderer(&spec).unwrap();
    let mut last = Vec::new();
    for n in 0..=300 {
        last = frame(&mut seq, n);
    }
    assert_eq!(sha(&last), want, "sequential render_frame");

    // render_all, whose frame 300 is the one that matters.
    let mut all = renderer(&spec).unwrap();
    let frames = all_frames(&mut all);
    assert_eq!(frames.len(), 360);
    assert_eq!(sha(&frames[300]), want, "render_all");

    // Going backwards replays from the start; jumping forward steps ahead.
    let mut hop = renderer(&spec).unwrap();
    let f100 = frame(&mut hop, 100);
    assert_eq!(sha(&f100), sha(&frames[100]));
    assert_eq!(sha(&frame(&mut hop, 300)), want, "forward jump");
    assert_eq!(
        sha(&frame(&mut hop, 100)),
        sha(&frames[100]),
        "backward jump"
    );
    assert_eq!(
        sha(&frame(&mut hop, 100)),
        sha(&frames[100]),
        "same frame twice"
    );
    // render_all after random access starts over.
    let again = all_frames(&mut hop);
    assert_eq!(sha(&again[300]), want, "render_all after render_frame");
}

#[test]
fn looped_frames_do_not_depend_on_call_order() {
    let spec = Spec {
        looped: true,
        drops: vec![(170.0, 380.0, 1.0), (120.0, 340.0, 2.4)],
        ..Spec::new(3.0)
    };
    let Some(mut all) = renderer(&spec) else {
        return;
    };
    let frames = all_frames(&mut all);
    assert_eq!(frames.len(), 180);
    let mut hop = renderer(&spec).unwrap();
    // The last frames are crossfaded: random access has to reproduce the blend too.
    for n in [179u32, 5, 160, 0, 150] {
        assert_eq!(
            sha(&frame(&mut hop, n)),
            sha(&frames[n as usize]),
            "frame {n}"
        );
    }
}

#[test]
fn sim_renders_are_deterministic() {
    let spec = Spec {
        drops: vec![(170.0, 380.0, 0.5), (120.0, 340.0, 1.1)],
        ..Spec::new(2.0)
    };
    let Some(mut a) = renderer(&spec) else { return };
    let mut b = renderer(&spec).unwrap();
    let fa = all_frames(&mut a);
    let fb = all_frames(&mut b);
    assert_eq!(fa.len(), 120);
    for (n, (x, y)) in fa.iter().zip(&fb).enumerate() {
        assert!(x == y, "frame {n} differs between two renders");
    }
}

#[test]
fn ripples_spread_around_the_impact_and_decay() {
    let spec = Spec::new(6.0);
    let Some(mut with) = renderer(&spec) else {
        return;
    };
    let mut without = renderer(&no_drops(&spec)).unwrap();
    let (x, y) = (170.0, 380.0);
    // Impact at t = 1 s is frame 60; the falling drop is a 1x2 px speck, well outside this ring.
    let ring = |a: &[u8], b: &[u8]| disc_diff(a, b, x, y, 60.0) - disc_diff(a, b, x, y, 4.0);
    let before = ring(&frame(&mut with, 50), &frame(&mut without, 50));
    assert_eq!(before, 0, "water is at rest before the impact");
    let early = ring(&frame(&mut with, 90), &frame(&mut without, 90));
    assert!(
        early > 600,
        "ripples are clearly visible half a second later: {early}"
    );
    let growing = ring(&frame(&mut with, 120), &frame(&mut without, 120));
    assert!(growing > 600, "the ring keeps travelling: {growing}");
    let late = ring(&frame(&mut with, 359), &frame(&mut without, 359));
    assert!(
        late < early / 2,
        "ripples decay: early {early}, late {late}"
    );
}

#[test]
fn a_falling_drop_is_drawn_before_the_impact() {
    let spec = Spec::new(5.0);
    let Some(mut with) = renderer(&spec) else {
        return;
    };
    let mut without = renderer(&no_drops(&spec)).unwrap();
    // t = 0.8 s: halfway through the 0.4 s fall, so q = 0.5 and y = 190 + (380 - 190) * 0.25.
    let (a, b) = (frame(&mut with, 48), frame(&mut without, 48));
    let y = (190.0f64 + 190.0 * 0.25).floor() as usize;
    let drop = [0xb8, 0xd4, 0xdc];
    assert_eq!(px(&a, 170, y), drop);
    assert_eq!(px(&a, 170, y + 1), drop, "the drop is 2 px tall");
    assert_ne!(px(&b, 170, y), drop);
    assert_ne!(px(&a, 170, y + 2), drop);
    // Gone after the impact.
    let after = frame(&mut with, 61);
    assert_ne!(px(&after, 170, y), drop);
}

#[test]
fn grid_scale_changes_the_ripples_and_both_are_stable() {
    let fine = Spec::new(5.0);
    let coarse = Spec {
        grid_scale: 1,
        ..fine.clone()
    };
    let Some(mut rf) = renderer(&fine) else {
        return;
    };
    let mut rc = renderer(&coarse).unwrap();
    let (ff, fc) = (frame(&mut rf, 100), frame(&mut rc, 100));
    assert!(ff != fc, "a finer sim grid changes the ripple shape");
    assert!(ff == frame(&mut rf, 100) && fc == frame(&mut rc, 100));
    for r in [&mut rf, &mut rc] {
        // Stable: the late frame is quiet, not blown up (almost every water pixel back at rest).
        let last = frame(r, 299);
        let rest = frame(&mut renderer(&no_drops(&fine)).unwrap(), 299);
        let diff = disc_diff(&last, &rest, 135.0, 370.0, 400.0);
        assert!(diff < 12_000, "sim is stable after 4 s: {diff}");
    }
}

#[test]
fn water_is_lit_by_the_scene_lights() {
    // Lights change the water: a lit lake differs from the same scene without lights.
    let spec = Spec::new(5.0);
    let Some(mut lit) = renderer(&spec) else {
        return;
    };
    let json = spec.json();
    let start = json.find(r#""lights": ["#).unwrap();
    let end = json.find(r#""sprites""#).unwrap();
    let flat_json = format!("{}\"lights\": [],\n  {}", &json[..start], &json[end..]);
    let flat = parse_str(&flat_json).unwrap().data;
    let mut flat = Renderer::new(&flat).unwrap();
    let (a, b) = (frame(&mut lit, 0), frame(&mut flat, 0));
    assert!(disc_diff(&a, &b, 135.0, 370.0, 300.0) > 1000);
    // Away from every light the unlit lake is the plain gradient, line for line.
    assert_eq!(px(&b, 200, 300), px(&b, 100, 300));
}

#[test]
fn drop_events_repeat_every_period_so_frame_zero_carries_ripples() {
    // A drop 0.4 s before the end of the loop: with `loop` its ripples are already travelling at
    // frame 0 (prewarm); without it the lake starts at rest.
    let looping = Spec {
        looped: true,
        drops: vec![(170.0, 380.0, 2.6)],
        ..Spec::new(3.0)
    };
    let plain = Spec {
        looped: false,
        ..looping.clone()
    };
    let Some(mut l) = renderer(&looping) else {
        return;
    };
    let mut p = renderer(&plain).unwrap();
    let mut quiet = renderer(&no_drops(&plain)).unwrap();
    let (fl, fp, fq) = (frame(&mut l, 0), frame(&mut p, 0), frame(&mut quiet, 0));
    let ring = |a: &[u8], b: &[u8]| disc_diff(a, b, 170.0, 380.0, 70.0);
    assert_eq!(ring(&fp, &fq), 0, "no prewarm without loop");
    assert!(
        ring(&fl, &fq) > 300,
        "prewarm leaves ripples at frame 0: {}",
        ring(&fl, &fq)
    );
}

#[test]
fn loop_seam_is_no_larger_than_a_normal_step() {
    let looping = Spec {
        looped: true,
        drops: vec![
            (170.0, 380.0, 0.5),
            (120.0, 340.0, 1.5),
            (215.0, 420.0, 2.4),
        ],
        ..Spec::new(3.0)
    };
    let Some(mut r) = renderer(&looping) else {
        return;
    };
    let frames = all_frames(&mut r);
    let n = frames.len();
    let mut steps: Vec<f32> = frames
        .windows(2)
        .map(|w| frame_change(&w[0], &w[1]))
        .collect();
    steps.sort_by(f32::total_cmp);
    let median = steps[steps.len() / 2];
    let seam = frame_change(&frames[n - 1], &frames[0]);
    assert!(median > 0.0, "the clip moves");
    assert!(
        seam <= 1.5 * median,
        "seam {seam} vs median step {median} (ratio {})",
        seam / median
    );
    let ratio = loop_seam(&frames[0], &frames[n - 1], &frames[n - 2]);
    assert!(ratio <= 1.5, "loop_seam ratio {ratio}");

    // Without the loop the same clip jumps at the wrap: the framework is what closes the seam.
    let plain = Spec {
        looped: false,
        ..looping
    };
    let mut r = renderer(&plain).unwrap();
    let f = all_frames(&mut r);
    let open = frame_change(&f[n - 1], &f[0]);
    assert!(
        open > seam,
        "open seam {open} should exceed the looped seam {seam}"
    );
}

#[test]
fn frame_change_and_loop_seam_measure_differences() {
    let a = vec![10u8; FRAME_BYTES];
    let mut b = a.clone();
    assert_eq!(frame_change(&a, &b), 0.0);
    for p in b.as_chunks_mut::<4>().0 {
        p[0] = 110;
    }
    let d = frame_change(&a, &b);
    assert!((d - 100.0 / 3.0 / 255.0).abs() < 1e-4, "{d}");
    // Seam as large as the last step => ratio 1; twice as large => 2.
    assert!((loop_seam(&b, &a, &b) - 1.0).abs() < 1e-4);
    let c = vec![210u8; FRAME_BYTES];
    assert!(loop_seam(&c, &a, &b) > 1.9);
    assert_eq!(loop_seam(&a, &a, &a), 0.0);
}

/// 10 s at 60 fps with a looping lit lake and three drops, into a no-op sink. Run with
/// `cargo test -p zf-render --release --test sim -- --ignored --nocapture`.
#[test]
#[ignore = "benchmark"]
fn bench_sim_600_frames() {
    for grid_scale in [2, 4] {
        let spec = Spec {
            looped: true,
            grid_scale,
            drops: vec![
                (170.0, 380.0, 1.0),
                (120.0, 340.0, 4.6),
                (215.0, 420.0, 7.1),
            ],
            ..Spec::new(10.0)
        };
        let Some(mut r) = renderer(&spec) else { return };
        let start = std::time::Instant::now();
        let mut count = 0u32;
        r.render_all(&mut |_, _| {
            count += 1;
            Ok(())
        })
        .expect("render_all");
        let secs = start.elapsed().as_secs_f64();
        eprintln!(
            "BENCH sim grid_scale {grid_scale}: {count} frames in {secs:.3} s = {:.0} fps on {:?}",
            f64::from(count) / secs,
            r.adapter()
        );
        assert_eq!(count, 600);
    }
}
