//! Particles, fire and smoke (stable fluids), fire-driven light and Verlet cloth. GPU tests skip
//! (with a message) when the machine has no adapter at all.

use std::path::PathBuf;
use zf_render::{FRAME_BYTES, OUT_W, Renderer, STORAGE_BUFFERS, frame_change, loop_seam};
use zf_scene::{Scene, parse_str};

/// Greys `i * 8` for `i` in 0..=31 at palette index `i` (index 31 is white), then flat colours the
/// tests look for: 32 flame low, 33 flame mid, 34 flame hot, 35 smoke, 36 cloth, 37 particles.
fn palette() -> String {
    let mut p: Vec<String> = (0..32)
        .map(|i| {
            let v = if i == 31 { 255 } else { i * 8 };
            format!("\"#{v:02x}{v:02x}{v:02x}\"")
        })
        .collect();
    p.extend(
        [
            "#8f2a0c", "#ee7a1a", "#ffe070", "#5a5862", "#e03030", "#30e0e0",
        ]
        .map(|c| format!("\"{c}\"")),
    );
    format!("[{}]", p.join(", "))
}

const FLAME: [[u8; 3]; 3] = [[0x8f, 0x2a, 0x0c], [0xee, 0x7a, 0x1a], [0xff, 0xe0, 0x70]];
const CLOTH: [u8; 3] = [0xe0, 0x30, 0x30];
const PARTICLE: [u8; 3] = [0x30, 0xe0, 0xe0];

/// A 270x480 60 fps scene on a dark backdrop with the given extra layers and lights.
fn scene_json(duration_s: f64, looped: bool, layers: &str, lights: &str) -> String {
    let more = if layers.is_empty() {
        String::new()
    } else {
        format!(", {layers}")
    };
    format!(
        r##"{{
  "version": 0, "name": "fx", "seed": 99,
  "canvas": {{ "internal_w": 270, "internal_h": 480, "scale": 4, "fps": 60, "duration_s": {duration_s}, "loop": {looped} }},
  "palette": {},
  "layers": [
    {{ "type": "sky_gradient", "id": "sky", "y0": 0, "y1": 480, "gradient": [{{"y": 0, "color": 1}}, {{"y": 480, "color": 2}}] }}
    {more}
  ],
  "lights": [{lights}]
}}"##,
        palette()
    )
}

const FIRE: &str = r##"{ "type": "fire", "id": "fire", "x0": 100, "y0": 200, "x1": 170, "y1": 330,
      "source": { "x": 135, "half_width_px": 8, "strength": STRENGTH },
      "ramp": [32, 33, 34], "smoke": SMOKE EXTRA }"##;

fn fire_layer(strength: f64, smoke: bool) -> String {
    fire_layer_with(strength, smoke, "")
}

/// A fire layer with extra fields, e.g. `, "flame_min": 0.5`.
fn fire_layer_with(strength: f64, smoke: bool, extra: &str) -> String {
    let smoke = if smoke {
        r#"{ "colors": [35], "opacity": 0.9 }"#
    } else {
        "null"
    };
    FIRE.replace("STRENGTH", &strength.to_string())
        .replace("SMOKE", smoke)
        .replace("EXTRA", extra)
}

fn parse(json: &str) -> Scene {
    parse_str(json).expect("scene parses").data
}

fn renderer(json: &str) -> Option<Renderer> {
    match Renderer::new(&parse(json)) {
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

fn all_frames(r: &mut Renderer) -> Vec<Vec<u8>> {
    let mut frames = Vec::new();
    r.render_all(&mut |_, bytes| {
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

/// Internal pixels in `x0..x1`, `y0..y1` whose colour is in `colors`.
fn find(
    f: &[u8],
    colors: &[[u8; 3]],
    (x0, y0, x1, y1): (usize, usize, usize, usize),
) -> Vec<(usize, usize)> {
    let mut out = Vec::new();
    for y in y0..y1 {
        for x in x0..x1 {
            if colors.contains(&px(f, x, y)) {
                out.push((x, y));
            }
        }
    }
    out
}

const WHOLE: (usize, usize, usize, usize) = (0, 0, 270, 480);

/// Sum of the red channel over a block of internal pixels (a light meter).
fn light_sum(f: &[u8], (x0, y0, x1, y1): (usize, usize, usize, usize)) -> f64 {
    let mut sum = 0u64;
    for y in y0..y1 {
        for x in x0..x1 {
            sum += u64::from(px(f, x, y)[0]);
        }
    }
    sum as f64
}

// ---------------------------------------------------------------- particles

/// One spark at rest at (135, 100) that falls under gravity 1200 and wind 600 for 0.5 s every
/// second: slots 1, cycle 1 s. Every spawn looks the same, so the picture repeats every 60 frames.
fn spark_json(extra: &str) -> String {
    scene_json(
        4.0,
        false,
        &format!(
            r#"{{ "type": "particles", "id": "p", "kind": "sparks", "ramp": [37],
          "emitter": {{ "shape": "point", "x": 135, "y": 100 }},
          "rate_per_s": 1, "life_s": [0.5, 0.5], "vx_px_s": [0, 0], "vy_px_s": [0, 0],
          "gravity_px_s2": 1200, "drag_per_s": 0, "wind": {{ "accel_px_s2": 600 }}{extra} }}"#
        ),
        "",
    )
}

/// The first run of consecutive frames in which the particle shows, that starts after a gap
/// (frames 0..150 hold at least one whole 30-frame life), as `(frame, pixels)`.
fn track(r: &mut Renderer) -> Vec<(u32, Vec<(usize, usize)>)> {
    let shown: Vec<_> = (0..150)
        .map(|n| (n, find(&frame(r, n), &[PARTICLE], WHOLE)))
        .collect();
    let start = (1..shown.len())
        .find(|&i| shown[i - 1].1.is_empty() && !shown[i].1.is_empty())
        .expect("a life begins");
    shown[start..]
        .iter()
        .take_while(|(_, p)| !p.is_empty())
        .cloned()
        .collect()
}

#[test]
fn a_particle_is_born_falls_with_gravity_and_wind_and_dies_at_its_lifetime() {
    let Some(mut r) = renderer(&spark_json("")) else {
        return;
    };
    let seen = track(&mut r);
    // Alive for life_s = 0.5 s of every 1 s cycle: 30 frames.
    assert!(
        (29..=31).contains(&seen.len()),
        "{} frames alive",
        seen.len()
    );
    assert!(seen.iter().all(|(_, p)| p.len() == 1), "one 1 px particle");
    let (first, last) = (seen[0].1[0], seen[seen.len() - 1].1[0]);
    assert!(
        first.1 <= 101 && (133..=137).contains(&first.0),
        "born at the emitter: {first:?}"
    );
    // Displacement over m visible frames (ages a0..a0 + (m - 1)/60 with a0 < 1/60), +-1 px of rounding.
    let m = seen.len() as f64;
    let span = |g: f64| {
        (
            0.5 * g * ((m - 1.0) / 60.0).powi(2) - 1.5,
            0.5 * g * (m / 60.0).powi(2) + 1.5,
        )
    };
    let (dy, dx) = ((last.1 - first.1) as f64, (last.0 - first.0) as f64);
    let (lo, hi) = span(1200.0);
    assert!((lo..=hi).contains(&dy), "fell {dy} px, expected {lo}..{hi}");
    let (lo, hi) = span(600.0);
    assert!((lo..=hi).contains(&dx), "blew {dx} px, expected {lo}..{hi}");
    // Gravity accelerates it: each half of its life covers a different distance.
    let mid = seen[seen.len() / 2].1[0].1;
    assert!(mid - first.1 < last.1 - mid, "falls faster later");
    // The same spawn a second later is the same picture, and nothing shows between lifetimes.
    for (n, p) in &seen {
        assert_eq!(
            &find(&frame(&mut r, n + 60), &[PARTICLE], WHOLE),
            p,
            "frame {n} + 60"
        );
    }
}

#[test]
fn particles_die_when_they_reach_the_ground() {
    let Some(mut r) = renderer(&spark_json(r#", "ground_y": 150"#)) else {
        return;
    };
    let seen = track(&mut r);
    // y = 100 + 600 a^2 reaches 150 at a = 0.289 s: about 17 frames, none below the ground.
    assert!(
        (15..=19).contains(&seen.len()),
        "{} frames alive",
        seen.len()
    );
    assert!(seen.iter().all(|(_, p)| p[0].1 < 150));
}

#[test]
fn kinds_fill_their_presets_and_are_deterministic() {
    let json = scene_json(
        4.0,
        false,
        r#"{ "type": "particles", "id": "rain", "kind": "rain", "ramp": [37], "emissive": true,
          "emitter": { "shape": "line", "x0": 0, "y0": -4, "x1": 270, "y1": -4 }, "ground_y": 400 },
         { "type": "particles", "id": "snow", "kind": "snow", "ramp": [31],
          "emitter": { "shape": "rect", "x0": 0, "y0": -4, "x1": 270, "y1": 0 } }"#,
        "",
    );
    let Some(mut a) = renderer(&json) else { return };
    let mut b = renderer(&json).unwrap();
    let (fa, fb) = (frame(&mut a, 150), frame(&mut b, 150));
    assert!(fa == fb, "deterministic");
    // Steady state from frame 0: streaks (5 px trails) are already falling, and snow is white.
    let rain = find(&frame(&mut a, 0), &[PARTICLE], WHOLE);
    assert!(rain.len() > 400, "{} rain pixels at frame 0", rain.len());
    assert!(
        rain.iter().all(|&(_, y)| y < 400),
        "rain dies at the ground"
    );
    let snow = find(&fa, &[[255, 255, 255]], WHOLE);
    assert!(snow.len() > 100, "{} snow pixels", snow.len());
    // A snowflake is 2 px: the pixels come in 2x2 blocks.
    assert!(
        snow.iter()
            .any(|&(x, y)| snow.contains(&(x + 1, y)) && snow.contains(&(x, y + 1)))
    );
}

#[test]
fn a_looping_emitter_has_no_seam() {
    let json = scene_json(
        4.0,
        true,
        r#"{ "type": "particles", "id": "e", "kind": "embers", "ramp": [37, 36], "rate_per_s": 80,
          "emitter": { "shape": "rect", "x0": 100, "y0": 300, "x1": 170, "y1": 310 },
          "wind": { "accel_px_s2": 12, "gust": 1.0, "gust_hz": 0.5 } }"#,
        "",
    );
    let Some(mut r) = renderer(&json) else { return };
    let f = all_frames(&mut r);
    let n = f.len();
    assert_eq!(n, 240);
    // The closed form repeats over the period, so the crossfade blends identical frames: the wrap
    // is as smooth as any other step.
    let ratio = loop_seam(&f[0], &f[n - 1], &f[n - 2]);
    assert!(ratio <= 1.5, "loop seam ratio {ratio}");
    assert!(frame_change(&f[0], &f[1]) > 0.0, "the embers move");
}

// ---------------------------------------------------------------- fire

#[test]
fn fire_glows_above_the_fuel_and_rises_then_flickers() {
    let json = scene_json(6.0, false, &fire_layer(1.0, false), "");
    let Some(mut r) = renderer(&json) else { return };
    let top = |f: &[u8]| {
        find(f, &FLAME, (100, 0, 170, 330))
            .iter()
            .map(|p| p.1)
            .min()
    };
    let late = frame(&mut r, 150);
    // The flame burns from frame 0 (the fire runs 6 s before it) and stands on the fuel strip.
    let flame_at_start = find(&frame(&mut r, 0), &FLAME, (100, 0, 170, 330));
    assert!(
        flame_at_start.len() > 200,
        "{} flame pixels at frame 0",
        flame_at_start.len()
    );
    assert!(
        top(&late).expect("flame") < 300,
        "the flame stands well above the fuel"
    );
    // It rises: fluctuations of the flame near the base show up higher a moment later, not before.
    let series: Vec<(f64, f64)> = (0..300)
        .map(|n| {
            let f = frame(&mut r, n);
            let hot = |y0, y1| find(&f, &FLAME, (100, y0, 170, y1)).len() as f64;
            (hot(312, 326), hot(284, 298))
        })
        .collect();
    let mean =
        |v: &dyn Fn(&(f64, f64)) -> f64| series.iter().map(v).sum::<f64>() / series.len() as f64;
    let (ml, mh) = (mean(&|p| p.0), mean(&|p| p.1));
    let lagged = |lag: i64| -> f64 {
        (0..series.len() as i64)
            .filter(|&t| (0..series.len() as i64).contains(&(t + lag)))
            .map(|t| (series[t as usize].0 - ml) * (series[(t + lag) as usize].1 - mh))
            .sum()
    };
    // The two bands are (anti)correlated with the high band lagging the low one: the dependence at
    // +lag is far stronger than at -lag.
    for lag in [12, 16] {
        let (after, before) = (lagged(lag).abs(), lagged(-lag).abs());
        assert!(
            after > 2.0 * before,
            "lag {lag}: low leads high {after} vs {before}"
        );
    }
    // Right above the fuel strip the flame is emissive ramp colours, whatever the lights.
    let col: Vec<_> = (296..326).map(|y| px(&late, 135, y)).collect();
    let lit = col.iter().filter(|c| FLAME.contains(c)).count();
    assert!(lit >= 24, "{lit} of 30 pixels above the fuel are flame");
    // It never stops moving.
    let mut distinct = 0;
    for n in 150..180 {
        if frame(&mut r, n + 1) != frame(&mut r, n) {
            distinct += 1;
        }
    }
    assert!(distinct >= 28, "{distinct} of 30 steps changed the picture");
}

#[test]
fn smoke_forms_above_the_flame_and_a_dead_fire_shows_nothing() {
    let with = scene_json(6.0, false, &fire_layer(1.0, true), "");
    let without = scene_json(6.0, false, &fire_layer(1.0, false), "");
    let dead = scene_json(6.0, false, &fire_layer(0.0, true), "");
    let Some(mut a) = renderer(&with) else { return };
    let mut b = renderer(&without).unwrap();
    let mut c = renderer(&dead).unwrap();
    let (fa, fb, fc) = (frame(&mut a, 300), frame(&mut b, 300), frame(&mut c, 300));
    let top = |f: &[u8]| {
        find(f, &FLAME, (100, 0, 170, 330))
            .iter()
            .map(|p| p.1)
            .min()
            .unwrap()
    };
    let above = top(&fa).min(top(&fb)).saturating_sub(4);
    let changed = (0..above)
        .flat_map(|y| (100..170).map(move |x| (x, y)))
        .filter(|&(x, y)| px(&fa, x, y) != px(&fb, x, y))
        .count();
    assert!(
        changed >= 40,
        "{changed} pixels above the flame carry smoke"
    );
    // Strength 0: no fuel, so no flame and no smoke anywhere; the frame is the bare backdrop.
    assert!(find(&fc, &FLAME, WHOLE).is_empty());
    assert!(fc == frame(&mut renderer(&scene_json(6.0, false, "", "")).unwrap(), 300));
}

#[test]
fn smoke_start_keeps_the_base_of_the_fire_clear() {
    // The fire's region ends at y 330. With `start_px` 30 no smoke shows in its lowest 30 rows
    // (the frame there equals the smokeless one: the flame never depends on the smoke), while
    // without it the smoke hangs around the flame's foot.
    let smoky = |start: &str| {
        let layer = FIRE
            .replace("STRENGTH", "1")
            .replace(
                "SMOKE",
                &format!(r#"{{ "colors": [35], "opacity": 0.9 {start} }}"#),
            )
            .replace("EXTRA", "");
        scene_json(6.0, false, &layer, "")
    };
    let bare = scene_json(6.0, false, &fire_layer(1.0, false), "");
    let Some(mut free) = renderer(&smoky("")) else {
        return;
    };
    let mut gated = renderer(&smoky(r#", "start_px": 30"#)).unwrap();
    let mut none = renderer(&bare).unwrap();
    let (ff, fg, fn_) = (
        frame(&mut free, 300),
        frame(&mut gated, 300),
        frame(&mut none, 300),
    );
    let foot = |a: &[u8], b: &[u8]| {
        (300..330)
            .flat_map(|y| (100..170).map(move |x| (x, y)))
            .filter(|&(x, y)| px(a, x, y) != px(b, x, y))
            .count()
    };
    assert!(
        foot(&ff, &fn_) > 20,
        "smoke hangs around the foot of the fire without `start_px`"
    );
    assert_eq!(foot(&fg, &fn_), 0, "no smoke in the lowest 30 rows");
    let above = (0..290)
        .flat_map(|y| (100..170).map(move |x| (x, y)))
        .filter(|&(x, y)| px(&fg, x, y) != px(&fn_, x, y))
        .count();
    assert!(above > 20, "the plume still shows above ({above} pixels)");
}

/// A flat white point light next to the fire, the same ambient light, and no other light.
const AMBIENT: &str = r#"{ "type": "ambient", "id": "a", "color": 31, "strength": 0.4 }"#;
const POINT: &str = r#"{ "type": "point", "id": "p", "x": 135, "y": 290, "color": 31, "radius": 150, "intensity": 3 }"#;

#[test]
fn a_point_light_paints_no_disc_on_the_sky_or_the_smoke() {
    // The sky is emissive and the smoke takes ambient and directional light only (like water), so
    // the fire's own light must not change one pixel of a frame that has smoke over a sky.
    let lit = scene_json(
        6.0,
        false,
        &fire_layer(1.0, true),
        &format!("{AMBIENT}, {POINT}"),
    );
    let bare = scene_json(6.0, false, &fire_layer(1.0, true), AMBIENT);
    let Some(mut a) = renderer(&lit) else { return };
    let mut b = renderer(&bare).unwrap();
    for n in [200, 300] {
        let (fa, fb) = (frame(&mut a, n), frame(&mut b, n));
        let changed = (0..480)
            .flat_map(|y| (0..270).map(move |x| (x, y)))
            .filter(|&(x, y)| px(&fa, x, y) != px(&fb, x, y))
            .count();
        assert_eq!(
            changed, 0,
            "frame {n}: {changed} pixels differ with the point light"
        );
    }
}

#[test]
fn flame_min_cuts_the_cool_fringe_and_lick_tears_the_silhouette() {
    let count = |extra: &str| {
        let json = scene_json(6.0, false, &fire_layer_with(1.0, false, extra), "");
        let mut r = renderer(&json)?;
        let f = frame(&mut r, 300);
        Some(find(&f, &FLAME, WHOLE).len())
    };
    let (Some(base), Some(cut), Some(licked)) = (
        count(""),
        count(r#", "flame_min": 0.4"#),
        count(r#", "lick": 1.0"#),
    ) else {
        return;
    };
    assert!(
        cut < base * 3 / 4,
        "flame_min 0.4 keeps {cut} of {base} pixels"
    );
    assert_ne!(licked, base, "lick must change the silhouette");
    // Licks make the outline ragged: more separate runs of flame per row than the smooth fire.
    let runs = |extra: &str| {
        let json = scene_json(6.0, false, &fire_layer_with(1.0, false, extra), "");
        let mut r = renderer(&json).unwrap();
        let mut total = 0;
        for n in [200, 230, 260, 290] {
            let f = frame(&mut r, n);
            for y in 0..330 {
                let mut prev = false;
                for x in 100..170 {
                    let on = FLAME.contains(&px(&f, x, y));
                    if on && !prev {
                        total += 1;
                    }
                    prev = on;
                }
            }
        }
        total
    };
    let (smooth, ragged) = (runs(""), runs(r#", "lick": 1.0"#));
    assert!(
        ragged > smooth + smooth / 5,
        "runs: smooth {smooth}, licked {ragged}"
    );
}

/// A white lit floor under the fire with one white point light, optionally driven by the fire.
fn lamp_json(strength: f64, driven: Option<&str>, intensity: f64) -> String {
    let driven = driven.map_or(String::new(), |d| format!(r#", "driven_by": "{d}""#));
    scene_json(
        6.0,
        false,
        &format!(
            r#"{}, {{ "type": "rect", "id": "floor", "x0": 0, "y0": 330, "x1": 270, "y1": 480, "color": 31, "lit": true }}"#,
            fire_layer(strength, false)
        ),
        &format!(
            r#"{{ "type": "point", "id": "lamp", "x": 135, "y": 318, "color": 31, "radius": 200,
              "intensity": {intensity}{driven} }}"#
        ),
    )
}

const METER: (usize, usize, usize, usize) = (105, 332, 165, 352);

#[test]
fn a_driven_light_flickers_with_the_fire_and_is_dark_when_the_fire_is_dead() {
    let Some(mut driven) = renderer(&lamp_json(1.0, Some("fire"), 2.0)) else {
        return;
    };
    let mut free = renderer(&lamp_json(1.0, None, 2.0)).unwrap();
    let mut dead = renderer(&lamp_json(0.0, Some("fire"), 2.0)).unwrap();
    let mut off = renderer(&lamp_json(1.0, None, 0.0)).unwrap();
    let frames: Vec<u32> = (60..300).step_by(4).collect();
    let sums = |r: &mut Renderer| -> Vec<f64> {
        frames
            .iter()
            .map(|&n| light_sum(&frame(r, n), METER))
            .collect()
    };
    let (d, f, z, o) = (
        sums(&mut driven),
        sums(&mut free),
        sums(&mut dead),
        sums(&mut off),
    );
    let spread = |v: &[f64]| {
        let mean = v.iter().sum::<f64>() / v.len() as f64;
        (v.iter().cloned().fold(f64::MIN, f64::max) - v.iter().cloned().fold(f64::MAX, f64::min))
            / mean
    };
    assert!(spread(&f) == 0.0, "an undriven light is steady");
    assert!(
        spread(&d) > 0.03,
        "the driven light varies: spread {}",
        spread(&d)
    );
    // The fire lights the floor, so heat is above the ambient (no light at all) level.
    assert!(
        d.iter().all(|&x| x > o[0] * 1.05),
        "driven {d:?} vs dark {}",
        o[0]
    );
    // Zero heat means no light: exactly the unlit floor, every frame.
    assert!(z.iter().all(|&x| x == o[0]), "dead fire {z:?} vs {}", o[0]);
    // The light tracks the flame: its brightness follows the flame's size frame by frame.
    // (the flame's heat as drawn: low, mid and hot ramp pixels weigh 1, 2 and 3)
    let size: Vec<f64> = frames
        .iter()
        .map(|&n| {
            let f = frame(&mut driven, n);
            (0..3)
                .map(|k| {
                    (k + 1) as f64 * find(&f, &FLAME[k..=k], (100, 270, 170, 330)).len() as f64
                })
                .sum()
        })
        .collect();
    let (ms, md) = (
        size.iter().sum::<f64>() / size.len() as f64,
        d.iter().sum::<f64>() / d.len() as f64,
    );
    let cov: f64 = size.iter().zip(&d).map(|(s, l)| (s - ms) * (l - md)).sum();
    let (vs, vd): (f64, f64) = (
        size.iter().map(|s| (s - ms).powi(2)).sum(),
        d.iter().map(|l| (l - md).powi(2)).sum(),
    );
    let r = cov / (vs * vd).sqrt();
    assert!(r > 0.5, "light vs flame size correlation {r}");
}

// ---------------------------------------------------------------- cloth

fn flag_json(gravity: f64, wind: &str) -> String {
    scene_json(
        6.0,
        false,
        &format!(
            r#"{{ "type": "cloth", "id": "flag", "x": 40, "y": 100, "cols": 8, "rows": 8, "spacing_px": 4,
              "pin": "left_column", "colors": [36], "gravity_px_s2": {gravity}{wind} }}"#
        ),
        "",
    )
}

/// Bounding box `(x0, y0, x1, y1)` of the cloth pixels.
fn bbox(f: &[u8]) -> (usize, usize, usize, usize) {
    let p = find(f, &[CLOTH], WHOLE);
    assert!(!p.is_empty(), "cloth is visible");
    let xs = p.iter().map(|q| q.0);
    let ys = p.iter().map(|q| q.1);
    (
        xs.clone().min().unwrap(),
        ys.clone().min().unwrap(),
        xs.max().unwrap(),
        ys.max().unwrap(),
    )
}

#[test]
fn cloth_hangs_from_its_pins_under_gravity_and_streams_in_the_wind() {
    let Some(mut rest) = renderer(&flag_json(0.0, "")) else {
        return;
    };
    let mut hang = renderer(&flag_json(500.0, "")).unwrap();
    let mut blow = renderer(&flag_json(500.0, r#", "wind": { "accel_px_s2": 900 }"#)).unwrap();
    let (r, h, b) = (
        bbox(&frame(&mut rest, 240)),
        bbox(&frame(&mut hang, 240)),
        bbox(&frame(&mut blow, 240)),
    );
    // Without gravity or wind it stays laid out where it was pinned: 28 x 28 px at (40, 100).
    assert!(
        r.0 <= 41 && (66..=68).contains(&r.2) && r.1 <= 101 && (126..=128).contains(&r.3),
        "{r:?}"
    );
    // The pinned column does not move; the free edge falls toward the pole and below the rest pose.
    assert!(h.0 <= 41, "pinned column stays: {h:?}");
    assert!(
        h.2 + 8 < r.2,
        "hangs: right edge at x {} instead of {}",
        h.2,
        r.2
    );
    assert!(
        h.3 > r.3 + 6,
        "hangs: bottom at y {} instead of {}",
        h.3,
        r.3
    );
    // Wind blows it out to the right again (but not past its length).
    assert!(
        b.2 > h.2 + 8 && b.2 <= 68,
        "wind: right edge x {} vs hanging {}",
        b.2,
        h.2
    );
}

#[test]
fn gusting_wind_keeps_the_cloth_moving() {
    let json = flag_json(
        300.0,
        r#", "wind": { "accel_px_s2": 500, "gust": 0.8, "gust_hz": 0.5 }"#,
    );
    let Some(mut r) = renderer(&json) else { return };
    let frames: Vec<_> = (120..240).step_by(10).map(|n| frame(&mut r, n)).collect();
    let moved = frames.windows(2).filter(|w| w[0] != w[1]).count();
    assert!(moved >= 10, "{moved} of 11 steps moved the flag");
}

// ---------------------------------------------------------------- scene and determinism

fn example() -> String {
    let path = PathBuf::from(concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/../../examples/scenes/test/fire-embers-flag.json"
    ));
    std::fs::read_to_string(path).expect("example scene exists")
}

/// The example scene, `seconds` long.
fn example_for(seconds: f64) -> String {
    example().replace(
        "\"duration_s\": 10.0",
        &format!("\"duration_s\": {seconds}"),
    )
}

#[test]
fn fire_cloth_and_embers_are_deterministic_and_independent_of_call_order() {
    let json = example_for(2.0);
    let Some(mut all) = renderer(&json) else {
        return;
    };
    let frames = all_frames(&mut all);
    assert_eq!(frames.len(), 120);
    let mut hop = renderer(&json).unwrap();
    // Jumping forward, back, to the crossfaded tail and to the start replays the same simulation.
    for n in [100u32, 30, 119, 0, 60, 60] {
        assert!(frame(&mut hop, n) == frames[n as usize], "frame {n}");
    }
    let again = all_frames(&mut hop);
    assert!(again == frames, "render_all twice");
    let mut other = renderer(&json).unwrap();
    assert!(all_frames(&mut other) == frames, "two renderers");
}

#[test]
fn the_example_loop_has_no_visible_seam() {
    let Some(mut r) = renderer(&example_for(6.0)) else {
        return;
    };
    let f = all_frames(&mut r);
    let n = f.len();
    let ratio = loop_seam(&f[0], &f[n - 1], &f[n - 2]);
    assert!(ratio <= 1.5, "loop seam ratio {ratio}");
    assert!(frame_change(&f[100], &f[101]) > 0.0);
}

#[test]
fn the_renderer_needs_no_more_storage_buffers_than_the_webgpu_default() {
    const { assert!(STORAGE_BUFFERS <= 8) };
    let Some(r) = renderer(&example_for(2.0)) else {
        return;
    };
    assert!(r.storage_buffers_required() <= 8);
    // Every kind of simulation at once still fits the same device.
    assert_eq!(r.storage_buffers_required(), STORAGE_BUFFERS);
}

/// 10 s at 60 fps (looped, so with a one-period prewarm), 64x96 fire, 300 embers, 12x12 flag. Run
/// with `cargo test -p zf-render --release --test fx -- --ignored --nocapture`.
#[test]
#[ignore = "benchmark"]
fn bench_fire_embers_flag_600_frames() {
    let Some(mut r) = renderer(&example()) else {
        return;
    };
    let start = std::time::Instant::now();
    let mut count = 0u32;
    r.render_all(&mut |_, _| {
        count += 1;
        Ok(())
    })
    .expect("render_all");
    let secs = start.elapsed().as_secs_f64();
    eprintln!(
        "BENCH fire+embers+flag: {count} frames in {secs:.3} s = {:.0} fps on {:?}",
        f64::from(count) / secs,
        r.adapter()
    );
    assert_eq!(count, 600);
}
