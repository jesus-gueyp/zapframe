//! Water reflections, broken light columns and splash. GPU tests skip (with a message) when the
//! machine has no adapter at all.

use zf_render::{FRAME_BYTES, OUT_W, Renderer};
use zf_scene::parse_str;

const PALETTE: &str = r##"[
    "#05060f", "#0a0d1f", "#111733", "#1a2347", "#253260", "#33447a", "#4a5f99", "#6a7fb5",
    "#9fb0d8", "#e8ecf5", "#fffbe9", "#04080c", "#0a1418", "#10222a", "#183340", "#224656",
    "#2f5d6e", "#46798a", "#74a3b0", "#b8d4dc", "#1c1410", "#3a2618", "#5e3c22", "#8a5a2e",
    "#c27a34", "#f0a849", "#ffd27a", "#fff1c4", "#2a1f2e", "#4b3550", "#7a5560", "#d9a07a",
    "#ff4fa0"
]"##;
/// Splash colour: used by nothing else in the scene.
const SPLASH: [u8; 3] = [0xff, 0x4f, 0xa0];

/// A lit lake under a moon at (135, 100) (mirrored at y 424) with a lantern light at (40, 292.5).
fn scene(duration_s: f64, looped: bool, columns: &str, drops: &str, splash: &str) -> String {
    format!(
        r##"{{
  "version": 0, "name": "water", "seed": 1337,
  "canvas": {{ "internal_w": 270, "internal_h": 480, "scale": 4, "fps": 60, "duration_s": {duration_s}, "loop": {looped} }},
  "palette": {PALETTE},
  "layers": [
    {{ "type": "sky_gradient", "id": "sky", "y0": 0, "y1": 262, "dither": "bayer4",
       "gradient": [{{"y": 0, "color": "#05060f"}}, {{"y": 150, "color": "#111733"}}, {{"y": 262, "color": "#33447a"}}] }},
    {{ "type": "disc", "id": "moon", "x": 135, "y": 100, "r": 10, "color": "#e8ecf5" }},
    {{ "type": "water", "id": "lake", "y0": 262, "y1": 480, "color_far": "#183340", "color_near": "#10222a",
       "sim": {{ "grid_scale": 2, "wave_speed_px_s": 40.0, "damping_per_s": 0.6, "squash_far": 0.25, "squash_near": 0.6, "normal_strength": 3.0 }},
       "reflection": {{ "fresnel_far": 0.8, "fresnel_near": 0.6, "columns": [{columns}] }},
       "drops": [{drops}], "drop_color": "#b8d4dc"{splash} }}
  ],
  "lights": [
    {{ "type": "ambient", "id": "ambient", "color": "#1a2347", "strength": 0.25 }},
    {{ "type": "directional", "id": "moonlight", "dir": [-0.45, 0.35, 0.82], "color": "#6a7fb5", "strength": 0.35 }},
    {{ "type": "point", "id": "lantern", "x": 40, "y": 292.5, "color": "#ffd27a", "radius": 70, "intensity": 1.0,
       "flicker": [ {{ "amp": 0.1, "hz": 7.0, "phase": 0.0 }} ] }}
  ]
}}"##
    )
}

fn drop(x: f64, y: f64, t: f64) -> String {
    format!(
        r#"{{ "x": {x}, "y": {y}, "t_impact": {t}, "fall_from_y": 190, "fall_time_s": 0.4, "radius_px": 2.5, "strength": 1.0 }}"#
    )
}

fn splash(life: f64) -> String {
    format!(
        r##", "splash": {{ "particles": 8, "speed_px_s": [40, 90], "gravity_px_s2": 200, "life_s": {life}, "color": "#ff4fa0" }}"##
    )
}

fn renderer(json: &str) -> Option<Renderer> {
    let scene = parse_str(json).expect("scene parses").data;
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

/// RGB of internal pixel `(x, y)`.
fn px(f: &[u8], x: usize, y: usize) -> [u8; 3] {
    let i = ((y * 4 + 2) * OUT_W as usize + x * 4 + 2) * 4;
    [f[i], f[i + 1], f[i + 2]]
}

fn luma(p: [u8; 3]) -> u32 {
    p.iter().map(|&c| u32::from(c)).sum::<u32>() / 3
}

/// Bright (moon-like) pixels of the box `x0..x1`, `y0..y1`, as a row-major mask.
fn bright_mask(f: &[u8], x0: usize, x1: usize, y0: usize, y1: usize) -> Vec<bool> {
    (y0..y1)
        .flat_map(|y| (x0..x1).map(move |x| (x, y)))
        .map(|(x, y)| luma(px(f, x, y)) > 150)
        .collect()
}

fn count(f: &[u8], x0: usize, x1: usize, y0: usize, y1: usize, color: [u8; 3]) -> usize {
    (y0..y1)
        .flat_map(|y| (x0..x1).map(move |x| (x, y)))
        .filter(|&(x, y)| px(f, x, y) == color)
        .count()
}

#[test]
fn the_moon_reflects_in_the_water_and_the_reflection_moves_with_ripples() {
    let json = scene(2.0, false, "", &drop(135.0, 424.0, 0.5), "");
    let Some(mut r) = renderer(&json) else { return };
    let calm = frame(&mut r, 0);
    let before_impact = frame(&mut r, 20);
    let rippled = frame(&mut r, 50);
    // The moon (r 10) mirrors around y 424; the sky itself is dark there, so any bright pixel is
    // the reflection.
    let (x0, x1, y0, y1) = (115, 155, 405, 445);
    let mask = bright_mask(&calm, x0, x1, y0, y1);
    assert!(
        mask.iter().filter(|&&b| b).count() > 20,
        "no moon reflection below the moon"
    );
    // The water around the reflection stays dark: it is not a general brightening.
    assert!(
        luma(px(&calm, 20, 424)) < 100,
        "water far from the moon is bright"
    );
    assert_eq!(
        bright_mask(&before_impact, x0, x1, y0, y1),
        mask,
        "flat water keeps the reflection still"
    );
    let moved = bright_mask(&rippled, x0, x1, y0, y1)
        .iter()
        .zip(&mask)
        .filter(|(a, b)| a != b)
        .count();
    assert!(
        moved >= 10,
        "ripples did not move the reflection ({moved} pixels)"
    );
}

#[test]
fn a_reflection_column_is_broken_not_a_pole() {
    let columns = r#"{ "source": "moon", "halfwidth_px": 4, "distort_px": 6 }"#;
    let json = scene(2.0, false, columns, &drop(135.0, 400.0, 1.5), "");
    let Some(mut r) = renderer(&json) else { return };
    let f = frame(&mut r, 0);
    // Rows below the horizon, above the mirrored moon so only the column can light them.
    let rows: Vec<bool> = (280..390)
        .map(|y| {
            let background = luma(px(&f, 160, y));
            (127..144).any(|x| luma(px(&f, x, y)) > background + 12)
        })
        .collect();
    let lit = rows.iter().filter(|&&b| b).count();
    let longest = rows.split(|&b| !b).map(<[bool]>::len).max().unwrap_or(0);
    assert!(lit > 15, "the column is missing ({lit} lit rows)");
    assert!(
        lit < rows.len() * 9 / 10,
        "the column is solid ({lit} of {} rows)",
        rows.len()
    );
    assert!(
        longest <= 12,
        "a solid run of {longest} lit rows reads as a pole"
    );
}

#[test]
fn splash_particles_appear_at_the_impact_and_are_gone_after_their_life() {
    let json = scene(3.0, false, "", &drop(170.0, 380.0, 1.0), &splash(0.4));
    let Some(mut r) = renderer(&json) else { return };
    let around = |f: &[u8]| count(f, 100, 240, 300, 381, SPLASH);
    assert_eq!(around(&frame(&mut r, 50)), 0, "splash before the impact");
    let after = around(&frame(&mut r, 66)); // 0.1 s after the impact
    assert!(
        after >= 3,
        "only {after} splash pixels 0.1 s after the impact"
    );
    assert_eq!(around(&frame(&mut r, 90)), 0, "splash after its life"); // 0.5 s after
}

#[test]
fn splash_repeats_across_the_loop_seam() {
    // Impact at 4.9 s of a 5 s loop: 0.1 s into the next period the particles are still flying.
    let drops = drop(170.0, 380.0, 4.9);
    let looped = scene(5.0, true, "", &drops, &splash(0.4));
    let flat = scene(5.0, false, "", &drops, &splash(0.4));
    let (Some(mut a), Some(mut b)) = (renderer(&looped), renderer(&flat)) else {
        return;
    };
    let seen = |r: &mut Renderer| count(&frame(r, 0), 100, 240, 300, 381, SPLASH);
    assert!(
        seen(&mut a) >= 3,
        "the loop does not carry the splash over its seam"
    );
    assert_eq!(seen(&mut b), 0, "a plain clip has no splash at frame 0");
}

#[test]
fn splash_is_deterministic() {
    let json = scene(3.0, false, "", &drop(170.0, 380.0, 1.0), &splash(0.4));
    let (Some(mut a), Some(mut b)) = (renderer(&json), renderer(&json)) else {
        return;
    };
    assert!(frame(&mut a, 66) == frame(&mut b, 66));
}
