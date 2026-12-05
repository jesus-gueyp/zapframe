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

// ---------------------------------------------------------------- mist, trails and sliding

/// One drop on a misted pane over a dark back (grey 8), no beads: the mist lifts the pane toward
/// grey 96; `drops_extra` and `extra` add drop and layer fields.
fn misted(drops_extra: &str, extra: &str) -> String {
    let back =
        r#"{ "type": "rect", "id": "back", "x0": 0, "y0": 0, "x1": 270, "y1": 480, "color": 1 }"#;
    let beads = r#"{ "density": 0, "radius_px": [2, 2.5], "grow_s": 1 }"#;
    let drops = format!(
        r#"{{ "count": 1, "radius_px": [5, 5], "speed_px_s": [100, 100], "stutter": 0.4, "wobble_px": 0, "hang_s": 0.5 {drops_extra} }}"#
    );
    let g = glass_layer(
        beads,
        &drops,
        &format!(r#", "mist": {{ "color": 12, "amount": 0.3 }} {extra}"#),
    )
    .replace(r#""gain": 1"#, r#""gain": 1, "refill_s": 3, "cycle_s": 20"#);
    scene_json(20.0, false, &format!("{back}, {g}"))
}

/// The drop sampled every 1/60 s over the cycle: (t, shape).
fn track(scene: &Scene) -> Vec<(f64, GlassShape)> {
    (0..1200)
        .filter_map(|n| {
            let t = f64::from(n) / 60.0;
            drop_of(scene, t).map(|d| (t, d))
        })
        .collect()
}

/// Where the drop's centre first crossed row `y`: its x and the time.
fn crossed(tr: &[(f64, GlassShape)], y: f64) -> Option<(f64, f64)> {
    tr.iter().find(|(_, d)| d.y >= y).map(|(t, d)| (d.x, *t))
}

/// Mean brightness (sum of rgb) of the trail centre and of the pane 10 to 14 px beside it, over
/// rows `y0..y1` of frame `f`.
fn trail_contrast(f: &[u8], tr: &[(f64, GlassShape)], y0: i64, y1: i64) -> (f64, f64) {
    let (mut c, mut s, mut nc, mut ns) = (0.0, 0.0, 0.0, 0.0);
    for y in y0..y1 {
        let (x, _) = crossed(tr, y as f64 + 0.5).expect("the drop crossed the row");
        let xc = x.floor() as i64;
        for dx in -1..=1 {
            c += f64::from(sum(px(f, (xc + dx) as usize, y as usize)));
            nc += 1.0;
        }
        for dx in (10..=14).chain(-14..=-10) {
            s += f64::from(sum(px(f, (xc + dx) as usize, y as usize)));
            ns += 1.0;
        }
    }
    (c / nc, s / ns)
}

/// The first frame time at which the drop's centre is at or below `y`.
fn when_at(tr: &[(f64, GlassShape)], y: f64) -> f64 {
    crossed(tr, y).expect("the drop gets there").1
}

#[test]
fn a_drop_cuts_a_clear_trail_through_the_mist_that_re_mists() {
    let json = misted("", "");
    let scene = parse(&json);
    let tr = track(&scene);
    let t1 = when_at(&tr, 320.0);
    let (y0, y1) = (240, 300);
    let Some(mut r) = renderer(&json) else {
        return;
    };
    let fresh = frame(&mut r, (t1 * 60.0).round() as u32);
    let (strip, pane) = trail_contrast(&fresh, &tr, y0, y1);
    assert!(
        pane - strip > 60.0,
        "a fresh trail reads over the dark back: strip {strip}, misted pane {pane}"
    );
    // Half way through `refill_s` the strip is misting again; after it the contrast is gone.
    // The pane repeats every 20 s cycle, as long as the clip.
    let half = frame(&mut r, ((t1 + 1.5) * 60.0).round() as u32 % 1200);
    let (hs, hp) = trail_contrast(&half, &tr, y0, y1);
    let late = frame(&mut r, ((t1 + 3.6) * 60.0).round() as u32 % 1200);
    let (ls, lp) = trail_contrast(&late, &tr, y0, y1);
    assert!(
        hp - hs < pane - strip - 10.0 && hp - hs > 5.0,
        "re-misting: fresh {} -> half {}",
        pane - strip,
        hp - hs
    );
    assert!((lp - ls).abs() < 5.0, "re-misted: strip {ls}, pane {lp}");
}

#[test]
fn a_fresh_trail_has_a_wet_streak_and_leaves_residual_droplets() {
    let json = misted(r#", "streak": 1, "residue": 15"#, r#", "highlight": 33"#);
    let scene = parse(&json);
    let tr = track(&scene);
    let t1 = when_at(&tr, 320.0);
    let n = (t1 * 60.0).round() as u32;
    let t = f64::from(n) / 60.0;
    let Some(mut r) = renderer(&json) else {
        return;
    };
    let f = frame(&mut r, n);
    const CYAN: [u8; 3] = [0x30, 0xe0, 0xe0];
    // The rows the drop's centre crossed in the last 0.6 s, above its head.
    let head = drop_of(&scene, t).unwrap();
    let rows: Vec<i64> = (40..(head.y - 15.0) as i64)
        .filter(|y| crossed(&tr, *y as f64 + 0.5).is_some_and(|(_, tc)| tc >= t - 0.6))
        .collect();
    assert!(rows.len() >= 10, "{} fresh rows", rows.len());
    let lit = rows
        .iter()
        .filter(|y| {
            let (x, _) = crossed(&tr, **y as f64 + 0.5).unwrap();
            (-2..=2).any(|dx| px(&f, (x.floor() as i64 + dx) as usize, **y as usize) == CYAN)
        })
        .count();
    assert!(
        lit * 2 > rows.len(),
        "{lit} of {} fresh rows carry the streak",
        rows.len()
    );
    let residues: Vec<GlassShape> = glass_shapes(&scene, "pane", t)
        .unwrap()
        .into_iter()
        .filter(|s| s.residue)
        .collect();
    assert!(residues.len() >= 3, "{} residual droplets", residues.len());
    for s in &residues {
        assert!((0.5..=1.5).contains(&s.rx) && !s.drop, "{s:?}");
        let (x, _) = crossed(&tr, s.y).expect("left on the trail");
        assert!((s.x - x).abs() < 5.0, "{s:?} beside the path at {x}");
    }
    // A droplet shows its highlight pixel, and they all stay after the trail re-mists.
    let shown = residues
        .iter()
        .filter(|s| {
            let (x, y) = (s.x.floor() as i64, s.y.floor() as i64);
            (-1..=1)
                .any(|dy| (-1..=1).any(|dx| px(&f, (x + dx) as usize, (y + dy) as usize) == CYAN))
        })
        .count();
    assert!(
        shown * 2 >= residues.len(),
        "{shown} of {} shown",
        residues.len()
    );
    let later = glass_shapes(&scene, "pane", t + 5.0)
        .unwrap()
        .into_iter()
        .filter(|s| s.residue)
        .count();
    assert!(later >= residues.len(), "{later} droplets later");
    let none = parse(&misted(r#", "streak": 1"#, r#", "highlight": 33"#));
    assert!(
        glass_shapes(&none, "pane", t)
            .unwrap()
            .iter()
            .all(|s| !s.residue),
        "no residue unless asked"
    );
}

/// Speed (px/s, downward) at sample `k` of a track sampled every 1/60 s.
fn speed(tr: &[(f64, GlassShape)], k: usize) -> f64 {
    (tr[k + 1].1.y - tr[k].1.y) * 60.0
}

#[test]
fn a_running_drop_stretches_into_a_teardrop_and_is_round_while_hanging() {
    let scene = parse(&one_drop(""));
    let tr = track(&scene);
    let hang: Vec<_> = tr.iter().take_while(|(_, d)| d.y == tr[0].1.y).collect();
    assert!(hang.len() >= 20, "hangs for {} frames", hang.len());
    for (t, d) in &hang {
        assert!(
            (d.ry / d.rx - 1.0).abs() < 0.02 && d.neck < 0.02,
            "round at {t}: {d:?}"
        );
    }
    let k = (hang.len()..tr.len() - 1)
        .max_by(|a, b| speed(&tr, *a).total_cmp(&speed(&tr, *b)))
        .unwrap();
    let d = tr[k].1;
    assert!(
        d.ry / d.rx > 1.2 && d.neck > 0.5,
        "stretched at full speed: {d:?}"
    );
    // Roughly the same area as it stretches.
    let r = (d.rx * d.ry).sqrt();
    assert!((4.0..=7.6).contains(&r), "radius {r}");
}

#[test]
fn a_drop_grows_and_bursts_ahead_when_it_absorbs_a_bead() {
    let scene = parse(&one_drop(""));
    let dt = 1.0 / 240.0;
    let tr: Vec<(f64, GlassShape)> = (0..20 * 240)
        .filter_map(|n| {
            let t = f64::from(n) * dt;
            drop_of(&scene, t).map(|d| (t, d))
        })
        .collect();
    let r = |k: usize| (tr[k].1.rx * tr[k].1.ry).sqrt();
    let v = |k: usize| (tr[k + 1].1.y - tr[k].1.y) / dt;
    let start = tr.iter().position(|(_, d)| d.y > tr[0].1.y).unwrap() + 2;
    let (mut events, mut faster) = (0, 0);
    for k in start..tr.len() - 4 {
        if r(k + 1) > r(k) + 0.02 && v(k - 2) > 1.0 {
            events += 1;
            faster += usize::from(v(k + 2) > v(k - 2));
        }
    }
    assert!(events >= 3, "{events} absorptions");
    assert!(
        faster * 10 >= events * 7,
        "{faster} of {events} speed up after"
    );
    assert!(
        (start..tr.len()).map(r).fold(0.0, f64::max) > 5.2,
        "the head grows beyond its start radius of 5"
    );
}

#[test]
fn a_drop_accelerates_stalls_and_jogs_the_other_way_after_a_stall() {
    let json = misted("", "").replace(r#""wobble_px": 0"#, r#""wobble_px": 4"#);
    let scene = parse(&json);
    let tr = track(&scene);
    let start = tr.iter().position(|(_, d)| d.y > tr[0].1.y).unwrap();
    let vs: Vec<f64> = (start..tr.len() - 1).map(|k| speed(&tr, k)).collect();
    // Rests: runs of at least 6 frames without motion.
    let mut stalls = Vec::new();
    let mut k = 0;
    while k < vs.len() {
        let e = (k..vs.len()).find(|&j| vs[j] >= 0.5).unwrap_or(vs.len());
        if e - k >= 6 {
            stalls.push((start + k, start + e));
        }
        k = e + 1;
    }
    assert!(stalls.len() >= 2, "{} stalls", stalls.len());
    let moving: Vec<f64> = vs.iter().copied().filter(|v| *v > 0.5).collect();
    let (lo, hi) = (
        moving.iter().copied().fold(f64::INFINITY, f64::min),
        moving.iter().copied().fold(0.0, f64::max),
    );
    assert!(hi > 3.0 * lo, "speed is not constant: {lo}..{hi}");
    let accelerates = stalls
        .iter()
        .filter(|(_, e)| {
            *e + 5 < tr.len() && (*e..*e + 4).all(|j| speed(&tr, j + 1) > speed(&tr, j))
        })
        .count();
    assert!(accelerates >= 1, "speeds up after a stall");
    // Net sideways motion of each run between stalls: the jog flips at a stall.
    let mut bounds = vec![start];
    for (s, e) in &stalls {
        bounds.extend([*s, *e]);
    }
    bounds.push(tr.len() - 1);
    let dxs: Vec<f64> = bounds
        .chunks(2)
        .map(|c| tr[c[1]].1.x - tr[c[0]].1.x)
        .filter(|dx| dx.abs() > 0.3)
        .collect();
    assert!(
        dxs.windows(2).any(|w| w[0] * w[1] < 0.0),
        "jogs change direction: {dxs:?}"
    );
    let steady = tr[start..]
        .windows(2)
        .all(|w| (w[1].1.x - w[0].1.x).abs() <= 0.5 * (w[1].1.y - w[0].1.y) + 1e-9);
    assert!(steady, "mostly straight down: small sideways jogs only");
}

#[test]
fn mist_streaks_and_residue_are_deterministic_and_order_independent() {
    let json = misted(r#", "streak": 0.8, "residue": 10"#, r#", "highlight": 33"#);
    let (Some(mut a), Some(mut b)) = (renderer(&json), renderer(&json)) else {
        return;
    };
    let order = [40u32, 250, 40, 700, 1100];
    let fa: Vec<_> = order.iter().map(|n| frame(&mut a, *n)).collect();
    let fb: Vec<_> = order.iter().rev().map(|n| frame(&mut b, *n)).collect();
    assert!(fa[0] == fa[2], "same frame twice");
    for (i, j) in [(0, 4), (1, 3), (3, 1), (4, 0)] {
        assert!(fa[i] == fb[j], "frame {} in reverse order", order[i]);
    }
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
