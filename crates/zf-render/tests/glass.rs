//! Bokeh and glass: soft dithered discs, refracting beads, sliding drops and their trails, and the
//! rain-window north-star scene. GPU tests skip (with a message) when the machine has no adapter.

use std::path::PathBuf;
use zf_render::{FRAME_BYTES, GlassShape, OUT_W, Renderer, glass_shapes, loop_seam};
use zf_scene::{Scene, load_and_validate, parse_str};

/// Greys `i * 8` for `i` in 0..=31 at palette index `i` (31 is white), then 32 warm, 33 cyan.
fn palette() -> String {
    let mut p: Vec<String> = (0..32)
        .map(|i| {
            let v = if i == 31 { 255 } else { i * 8 };
            format!("\"#{v:02x}{v:02x}{v:02x}\"")
        })
        .collect();
    p.extend(["#ee7a1a", "#30e0e0"].map(|c| format!("\"{c}\"")));
    format!("[{}]", p.join(", "))
}

/// Flat vertical stripes of growing grey (6 px wide) over the whole canvas: any lens sample can be
/// told from its neighbours, and nothing is dithered.
fn stripes() -> String {
    (0..45)
        .map(|i| {
            format!(
                r#"{{ "type": "rect", "id": "s{i}", "x0": {}, "y0": 0, "x1": {}, "y1": 480, "color": {} }}"#,
                i * 6,
                i * 6 + 6,
                4 + (i * 7) % 24
            )
        })
        .collect::<Vec<_>>()
        .join(", ")
}

fn scene_json(duration_s: f64, looped: bool, layers: &str) -> String {
    format!(
        r#"{{
  "version": 0, "name": "glass", "seed": 5,
  "canvas": {{ "internal_w": 270, "internal_h": 480, "scale": 4, "fps": 60, "duration_s": {duration_s}, "loop": {looped} }},
  "palette": {},
  "layers": [ {layers} ]
}}"#,
        palette()
    )
}

fn parse(json: &str) -> Scene {
    parse_str(json).expect("scene parses").data
}

fn renderer_of(scene: &Scene) -> Option<Renderer> {
    match Renderer::new(scene) {
        Ok(r) => Some(r),
        Err(issues) if issues.iter().any(|i| i.code == "render.no_adapter") => {
            eprintln!("skipping: no GPU adapter ({})", issues[0].hint);
            None
        }
        Err(issues) => panic!("renderer failed: {issues:?}"),
    }
}

fn renderer(json: &str) -> Option<Renderer> {
    renderer_of(&parse(json))
}

fn frame(r: &mut Renderer, n: u32) -> Vec<u8> {
    let mut buf = vec![0u8; FRAME_BYTES];
    r.render_frame(n, &mut buf).expect("render_frame");
    buf
}

/// RGB of internal pixel `(x, y)`.
fn px(f: &[u8], x: usize, y: usize) -> [u8; 3] {
    let i = ((y * 4 + 2) * OUT_W as usize + x * 4 + 2) * 4;
    [f[i], f[i + 1], f[i + 2]]
}

fn sum(c: [u8; 3]) -> u32 {
    c.iter().map(|v| u32::from(*v)).sum()
}

// ---------------------------------------------------------------- bokeh

const BACK: &str =
    r#"{ "type": "rect", "id": "back", "x0": 0, "y0": 0, "x1": 270, "y1": 480, "color": 3 }"#;

/// A scene with `discs` identical bokeh layers (same seed, so the same disc) of the given extras.
fn bokeh_scene(discs: usize, extra: &str) -> String {
    let layers: Vec<String> = (0..discs)
        .map(|i| {
            format!(
                r#"{{ "type": "bokeh", "id": "b{i}", "seed": 1, "count": 1, "x_range": [135, 135], "y_range": [240, 240],
                   "radius_px": [20, 20], "warm": [31], "brightness": [0.3, 0.3], "softness": 0.5 {extra} }}"#
            )
        })
        .collect();
    scene_json(1.0, false, &format!("{BACK}, {}", layers.join(", ")))
}

#[test]
fn bokeh_discs_are_solid_in_the_centre_and_dithered_toward_the_edge() {
    let Some(mut r) = renderer(&bokeh_scene(1, "")) else {
        return;
    };
    let f = frame(&mut r, 0);
    let back = px(&f, 5, 5);
    let core = px(&f, 135, 240);
    assert_ne!(core, back, "the disc is lit");
    for (dx, dy) in [(0, 0), (4, 3), (-5, 2), (0, -6), (6, 0)] {
        assert_eq!(
            px(&f, (135 + dx) as usize, (240 + dy) as usize),
            core,
            "centre is solid"
        );
    }
    // Ring between 70 and 98 % of the radius: both states, interleaved.
    let (mut on, mut off, mut changes) = (0, 0, 0);
    for y in 215..266usize {
        for x in 110..161usize {
            let d = ((x as f64 + 0.5 - 135.0).powi(2) + (y as f64 + 0.5 - 240.0).powi(2)).sqrt();
            if !(14.0..19.6).contains(&d) {
                continue;
            }
            let lit = px(&f, x, y) != back;
            if lit {
                on += 1;
            } else {
                off += 1;
            }
            if (px(&f, x + 1, y) != back) != lit {
                changes += 1;
            }
        }
    }
    assert!(
        on > 20 && off > 20,
        "ring has both states: {on} on, {off} off"
    );
    assert!(changes > 40, "the states interleave: {changes} changes");
    assert_eq!(px(&f, 135 + 21, 240), back, "nothing beyond the radius");
}

#[test]
fn overlapping_bokeh_discs_add_up() {
    let (Some(mut one), Some(mut two)) =
        (renderer(&bokeh_scene(1, "")), renderer(&bokeh_scene(2, "")))
    else {
        return;
    };
    let (a, b) = (frame(&mut one, 0), frame(&mut two, 0));
    assert!(
        sum(px(&b, 135, 240)) > sum(px(&a, 135, 240)),
        "two discs are brighter than one"
    );
    assert!(
        sum(px(&a, 135, 240)) > sum(px(&a, 5, 5)),
        "one disc is brighter than the back"
    );
}

#[test]
fn bokeh_is_stable_between_frames_without_twinkle_and_moves_with_it() {
    let Some(mut r) = renderer(&bokeh_scene(1, "")) else {
        return;
    };
    assert!(
        frame(&mut r, 0) == frame(&mut r, 37),
        "a still bokeh never flickers"
    );
    let twinkle = r#", "twinkle": { "amp": 0.8, "hz_range": [1, 1] }"#;
    let Some(mut t) = renderer(&bokeh_scene(1, twinkle)) else {
        return;
    };
    assert!(
        frame(&mut t, 0) != frame(&mut t, 15),
        "a twinkling bokeh changes"
    );
}

// ---------------------------------------------------------------- glass

fn glass_layer(beads: &str, drops: &str, extra: &str) -> String {
    format!(
        r#"{{ "type": "glass", "id": "pane", "x0": 20, "y0": 40, "x1": 250, "y1": 440, "seed": 9,
            "beads": {beads}, "drops": {drops}, "gain": 1, "rim": 1, "refract": 2.5 {extra} }}"#
    )
}

fn beads_only(extra: &str) -> String {
    let beads = r#"{ "density": 1, "radius_px": [3, 4], "grow_s": 1 }"#;
    scene_json(
        10.0,
        false,
        &format!("{}, {}", stripes(), glass_layer(beads, "null", extra)),
    )
}

fn bare() -> String {
    scene_json(10.0, false, &stripes())
}

fn bare_20() -> String {
    scene_json(20.0, false, &stripes())
}

fn in_pane(x: i64, y: i64) -> bool {
    (20..250).contains(&x) && (40..440).contains(&y)
}

/// The pixels a shape covers, as the renderer rasterises them (pixel centres inside the ellipse).
fn covered(s: &GlassShape) -> Vec<(i64, i64)> {
    let mut v = Vec::new();
    for y in (s.y - s.ry).floor() as i64..=(s.y + s.ry).ceil() as i64 {
        for x in (s.x - s.rx).floor() as i64..=(s.x + s.rx).ceil() as i64 {
            let (dx, dy) = ((x as f64 + 0.5 - s.x) / s.rx, (y as f64 + 0.5 - s.y) / s.ry);
            if in_pane(x, y) && dx * dx + dy * dy <= 1.0 {
                v.push((x, y));
            }
        }
    }
    v
}

#[test]
fn beads_refract_the_scene_behind_the_glass() {
    let (Some(mut with), Some(mut without)) = (renderer(&beads_only("")), renderer(&bare())) else {
        return;
    };
    let t = 6.0;
    let n = (t * 60.0) as u32;
    let (a, b) = (frame(&mut with, n), frame(&mut without, n));
    let scene = parse(&beads_only(""));
    let shapes = glass_shapes(&scene, "pane", t).expect("glass layer");
    assert!(shapes.len() > 200, "{} beads", shapes.len());
    let (mut checked, mut changed) = (0, 0);
    for s in shapes.iter().filter(|s| s.rx >= 3.0) {
        for (x, y) in covered(s) {
            let (qx, qy) = (x as f64 + 0.5, y as f64 + 0.5);
            let sx = ((s.x + (s.x - qx) * 2.5).floor() as i64).clamp(0, 269);
            let sy = ((s.y + (s.y - qy) * 2.5).floor() as i64).clamp(0, 479);
            assert_eq!(
                px(&a, x as usize, y as usize),
                px(&b, sx as usize, sy as usize),
                "bead pixel ({x}, {y}) shows the background at ({sx}, {sy})"
            );
            checked += 1;
            changed +=
                usize::from(px(&a, x as usize, y as usize) != px(&b, x as usize, y as usize));
        }
    }
    assert!(checked > 500, "{checked} pixels checked");
    assert!(
        changed > checked / 4,
        "{changed} of {checked} differ from the unrefracted scene"
    );
    // Off the beads the pane is the clear scene.
    assert_eq!(px(&a, 5, 5), px(&b, 5, 5));
}

#[test]
fn beads_have_a_dark_lower_rim_and_a_highlight_toward_the_light() {
    let extra = r#", "highlight": 33"#;
    let json = beads_only(extra).replace(r#""rim": 1"#, r#""rim": 0.2"#);
    let (Some(mut with), Some(mut without)) = (renderer(&json), renderer(&bare())) else {
        return;
    };
    let n = 360;
    let (a, b) = (frame(&mut with, n), frame(&mut without, n));
    let shapes = glass_shapes(&parse(&json), "pane", 6.0).unwrap();
    let (mut highlights, mut dark_low, mut dark_high) = (0, 0, 0);
    let mut big = 0;
    for s in shapes.iter().filter(|s| s.rx >= 3.0) {
        big += 1;
        for (x, y) in covered(s) {
            let c = px(&a, x as usize, y as usize);
            if c == [0x30, 0xe0, 0xe0] {
                highlights += 1;
                assert!(
                    (y as f64) < s.y,
                    "the highlight is on the side of the light (above)"
                );
                continue;
            }
            let (qx, qy) = (x as f64 + 0.5, y as f64 + 0.5);
            let sx = ((s.x + (s.x - qx) * 2.5).floor() as i64).clamp(0, 269);
            let sy = ((s.y + (s.y - qy) * 2.5).floor() as i64).clamp(0, 479);
            let src = px(&b, sx as usize, sy as usize);
            if sum(src) > 150 && sum(c) + 60 < sum(src) {
                if qy > s.y {
                    dark_low += 1
                } else {
                    dark_high += 1
                }
            }
        }
    }
    assert!(
        highlights >= big / 2,
        "{highlights} highlight pixels for {big} beads"
    );
    assert!(
        dark_low > 20,
        "{dark_low} darkened rim pixels below the centre"
    );
    assert_eq!(dark_high, 0, "no rim on the side facing the light");
}

fn one_drop(extra: &str) -> String {
    let beads = r#"{ "density": 1, "radius_px": [2, 2.5], "grow_s": 1 }"#;
    let drops = r#"{ "count": 1, "radius_px": [5, 5], "speed_px_s": [100, 100], "stutter": 0.4, "wobble_px": 0, "hang_s": 0.5 }"#;
    let g = glass_layer(beads, drops, extra)
        .replace(r#""gain": 1"#, r#""gain": 1, "refill_s": 3, "cycle_s": 20"#);
    scene_json(20.0, false, &format!("{}, {g}", stripes()))
}

fn drop_of(scene: &Scene, t: f64) -> Option<GlassShape> {
    glass_shapes(scene, "pane", t)?.into_iter().find(|s| s.drop)
}

#[test]
fn sliding_drops_move_down_and_stop_and_go() {
    let scene = parse(&one_drop(""));
    let mut ys = Vec::new();
    let mut t = 0.0;
    while t < 20.0 {
        if let Some(d) = drop_of(&scene, t) {
            ys.push((t, d.y));
        }
        t += 0.1;
    }
    assert!(ys.len() > 20, "the drop is on the pane for a while");
    assert!(
        ys.windows(2).all(|w| w[1].1 >= w[0].1 - 1e-9),
        "never moves up"
    );
    let first = ys.first().unwrap().1;
    let last = ys.last().unwrap().1;
    assert!(last > first + 150.0, "slid {first} -> {last}");
    let rests = ys
        .windows(2)
        .filter(|w| (w[1].1 - w[0].1).abs() < 0.05)
        .count();
    let runs = ys.windows(2).filter(|w| w[1].1 - w[0].1 > 3.0).count();
    assert!(
        rests >= 3 && runs >= 3,
        "stop-and-go: {rests} rests, {runs} runs"
    );
    // Rendered: the drop's pixels differ from the bare scene and the drop is lower later.
    let (Some(mut with), Some(mut without)) = (renderer(&one_drop("")), renderer(&bare_20()))
    else {
        return;
    };
    let (t1, t2) = (ys[ys.len() / 4].0, ys[ys.len() / 2].0);
    for t in [t1, t2] {
        let n = (t * 60.0).round() as u32;
        let (a, b) = (frame(&mut with, n), frame(&mut without, n));
        let d = drop_of(&scene, f64::from(n) / 60.0).unwrap();
        let diff = covered(&d)
            .iter()
            .filter(|(x, y)| px(&a, *x as usize, *y as usize) != px(&b, *x as usize, *y as usize))
            .count();
        assert!(diff > 10, "{diff} drop pixels differ at t={t}");
    }
    assert!(drop_of(&scene, t2).unwrap().y > drop_of(&scene, t1).unwrap().y);
}

/// Beads in the columns `x0..x1` and rows `y0..y1`.
fn beads_in(scene: &Scene, t: f64, (x0, x1, y0, y1): (f64, f64, f64, f64)) -> usize {
    glass_shapes(scene, "pane", t)
        .unwrap()
        .iter()
        .filter(|s| !s.drop && s.x >= x0 && s.x < x1 && s.y >= y0 && s.y < y1)
        .count()
}

#[test]
fn a_drop_clears_a_trail_of_beads_that_regrow_later() {
    let scene = parse(&one_drop(""));
    let mut t1 = 0.0;
    while drop_of(&scene, t1).is_none_or(|d| d.y < 300.0) {
        t1 += 0.05;
        assert!(t1 < 20.0, "the drop reaches y = 300");
    }
    let d = drop_of(&scene, t1).unwrap();
    let (y0, y1) = (d.y - 100.0, d.y - 30.0);
    let trail = (d.x - 3.0, d.x + 3.0, y0, y1);
    let left = (d.x - 15.0, d.x - 9.0, y0, y1);
    let right = (d.x + 9.0, d.x + 15.0, y0, y1);
    let (c, l, r) = (
        beads_in(&scene, t1, trail),
        beads_in(&scene, t1, left),
        beads_in(&scene, t1, right),
    );
    let around = (l + r) as f64 / 2.0;
    assert!(around > 8.0, "{around} beads beside the trail");
    assert!(
        (c as f64) < 0.35 * around,
        "trail has {c} beads, its sides {l} and {r}"
    );
    // Later the drop is gone and the trail has refilled.
    let t2 = t1 + 8.0;
    assert!(drop_of(&scene, t2).is_none(), "the drop left the pane");
    let (c, l, r) = (
        beads_in(&scene, t2, trail),
        beads_in(&scene, t2, left),
        beads_in(&scene, t2, right),
    );
    assert!(
        (c as f64) > 0.5 * (l + r) as f64 / 2.0,
        "trail refilled to {c} beads, its sides {l} and {r}"
    );
}

#[test]
fn glass_is_deterministic_and_independent_of_call_order() {
    let json = one_drop(r#", "tint": 33, "tint_amount": 0.2"#);
    let (Some(mut a), Some(mut b)) = (renderer(&json), renderer(&json)) else {
        return;
    };
    let order_a = [30u32, 400, 30, 900];
    let fa: Vec<_> = order_a.iter().map(|n| frame(&mut a, *n)).collect();
    let fb: Vec<_> = order_a.iter().rev().map(|n| frame(&mut b, *n)).collect();
    assert!(fa[0] == fa[2], "same frame twice");
    assert!(
        fa[3] == fb[0] && fa[1] == fb[2] && fa[0] == fb[3],
        "reverse order"
    );
}

// ---------------------------------------------------------------- the north-star scene

fn rain_window() -> PathBuf {
    PathBuf::from(concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/../../examples/scenes/north-star/rain-window.json"
    ))
}

#[test]
fn the_rain_window_validates_with_no_warnings_and_matches_the_brief() {
    let r = load_and_validate(&rain_window()).expect("scene is valid");
    assert!(r.warnings.is_empty(), "{:#?}", r.warnings);
    assert_eq!(
        (r.data.internal, r.data.scale, r.data.fps, r.data.frames),
        ([270, 480], 4, 60, 600)
    );
    let s = parse(&std::fs::read_to_string(rain_window()).unwrap());
    assert!(s.canvas.looped, "the clip must loop");
    assert!(s.overlays.is_empty(), "north-star clips carry no text");
    assert!(
        (24..=48).contains(&s.palette.len()),
        "{} colours",
        s.palette.len()
    );
    let kinds: Vec<&str> = s
        .layers
        .iter()
        .map(|l| match l {
            zf_scene::Layer::Bokeh(_) => "bokeh",
            zf_scene::Layer::Glass(_) => "glass",
            zf_scene::Layer::Particles(_) => "rain",
            _ => "",
        })
        .collect();
    for k in ["bokeh", "glass", "rain"] {
        assert!(kinds.contains(&k), "no {k} layer");
    }
    let shapes = glass_shapes(&s, "pane", 3.0).unwrap();
    assert!(
        shapes.iter().filter(|d| d.drop && d.rx > 3.0).count() >= 3,
        "several drops slide at once"
    );
}

#[test]
fn the_rain_window_renders_deterministically_and_loops_without_a_seam() {
    let text = std::fs::read_to_string(rain_window()).unwrap();
    let (Some(mut a), Some(mut b)) = (renderer(&text), renderer(&text)) else {
        return;
    };
    for n in [0, 200, 450, 599] {
        assert!(frame(&mut a, n) == frame(&mut b, n), "frame {n} differs");
    }
    let (first, last, prev) = (frame(&mut a, 0), frame(&mut a, 599), frame(&mut a, 598));
    let ratio = loop_seam(&first, &last, &prev);
    assert!(ratio <= 1.5, "loop seam ratio {ratio}");
}

#[test]
fn the_renderer_still_needs_no_more_storage_buffers_than_the_default() {
    let Some(r) = renderer(&bokeh_scene(1, "")) else {
        return;
    };
    assert!(r.storage_buffers_required() <= 8);
}
