//! Look fixes on the two north-star scenes: the lake reflects its lit objects, shows no hard bands
//! and breaks the moon's reflection into its light column; the campfire's light pool is a dithered
//! gradient and the knight's fire-facing side reads warm. Each test renders the shipped scene and,
//! where it helps, the same scene with the fix switched off. GPU tests skip (with a message) when
//! the machine has no adapter at all.

use std::path::PathBuf;
use zf_render::{FRAME_BYTES, OUT_W, Renderer};
use zf_scene::{Layer, Light, Normals, Scene, parse_str};

fn load(name: &str) -> Scene {
    let path = PathBuf::from(format!(
        "{}/../../examples/scenes/north-star/{name}.json",
        env!("CARGO_MANIFEST_DIR")
    ));
    let json = std::fs::read_to_string(path).expect("north-star scene exists");
    parse_str(&json).expect("scene parses").data
}

/// The scene after `edit`, as a renderer.
fn variant(name: &str, edit: impl FnOnce(&mut Scene)) -> Option<Renderer> {
    let mut s = load(name);
    edit(&mut s);
    match Renderer::new(&s) {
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

fn luma(c: [u8; 3]) -> f64 {
    0.2126 * f64::from(c[0]) + 0.7152 * f64::from(c[1]) + 0.0722 * f64::from(c[2])
}

/// The lake with flat water: no drops, so nothing ripples.
fn still_lake(s: &mut Scene) {
    for l in &mut s.layers {
        if let Layer::Water(w) = l {
            w.drops.clear();
            w.splash = None;
        }
    }
}

/// Largest change of the mean luma between two adjacent blocks of 4 rows of `y0..y1`, each row
/// averaged over `x0..x1`.
fn max_block_step(f: &[u8], (x0, x1): (usize, usize), (y0, y1): (usize, usize)) -> f64 {
    let row = |y: usize| (x0..x1).map(|x| luma(px(f, x, y))).sum::<f64>() / (x1 - x0) as f64;
    let block = |y: usize| (y..y + 4).map(row).sum::<f64>() / 4.0;
    (y0..y1 - 8)
        .map(|y| (block(y + 4) - block(y)).abs())
        .fold(0.0, f64::max)
}

// ---------------------------------------------------------------- lake

#[test]
fn the_dock_and_the_character_reflect_in_the_water() {
    // The dock stands in the lake with its posts ending at y 336, so everything under that line,
    // 337..384, is water showing the mirrored dock, lantern and character.
    let (Some(mut with), Some(mut without)) = (
        variant("lake-drop", still_lake),
        variant("lake-drop", |s| {
            still_lake(s);
            s.layers.retain(|l| match l {
                Layer::Rect(r) => r.reflect_base_y.is_none(),
                Layer::SpriteInstance(i) => i.reflect_base_y.is_none(),
                _ => true,
            });
        }),
    ) else {
        return;
    };
    let (a, b) = (frame(&mut with, 60), frame(&mut without, 60));
    let region = |x0, x1, y0, y1| {
        (y0..y1)
            .flat_map(|y| (x0..x1).map(move |x| (x, y)))
            .filter(|&(x, y)| px(&a, x, y) != px(&b, x, y))
            .count()
    };
    // Planks and posts (x 0..120), and the character (x 56..66, mirrored to y 367..382).
    assert!(
        region(0, 120, 337, 384) > 400,
        "the dock is not mirrored in the water"
    );
    assert!(
        region(52, 70, 366, 384) > 15,
        "the character is not mirrored in the water"
    );
    // Away from the dock the water is the same.
    assert_eq!(
        region(150, 270, 337, 384),
        0,
        "the reflection leaks sideways"
    );
}

#[test]
fn still_water_has_no_hard_horizontal_bands() {
    // A hard band is a whole run of rows switching palette colour: the mean luma of the 4 rows
    // under it is a full palette step apart from the 4 rows above. A dithered mix moves it by a
    // fraction of a step. Treeline reflection (rows under 290) and the moon column (x under 202)
    // are out of the measured box.
    let (Some(mut on), Some(mut off)) = (
        variant("lake-drop", still_lake),
        variant("lake-drop", |s| {
            still_lake(s);
            for l in &mut s.layers {
                if let Layer::Water(w) = l {
                    w.lit_dither = false;
                }
            }
        }),
    ) else {
        return;
    };
    let (xs, ys) = ((202, 266), (292, 470));
    let dithered = max_block_step(&frame(&mut on, 60), xs, ys);
    let banded = max_block_step(&frame(&mut off, 60), xs, ys);
    assert!(
        banded > 8.0,
        "control: the plain water has bands ({banded})"
    );
    assert!(
        dithered < 4.0,
        "still water steps by {dithered} luma between row blocks (plain water {banded})"
    );
}

/// Longest run of bright (above 140 luma) pixels of each row of `y0..y1`, over `x0..x1`.
fn bright_runs(f: &[u8], (x0, x1): (usize, usize), (y0, y1): (usize, usize)) -> Vec<usize> {
    (y0..y1)
        .map(|y| {
            let (mut best, mut run) = (0, 0);
            for x in x0..x1 {
                run = if luma(px(f, x, y)) > 140.0 {
                    run + 1
                } else {
                    0
                };
                best = best.max(run);
            }
            best
        })
        .collect()
}

fn bright_count(f: &[u8], (x0, x1): (usize, usize), (y0, y1): (usize, usize)) -> usize {
    (y0..y1)
        .flat_map(|y| (x0..x1).map(move |x| (x, y)))
        .filter(|&(x, y)| luma(px(f, x, y)) > 140.0)
        .count()
}

#[test]
fn the_moon_reflection_is_glitter_in_the_column_not_a_disc() {
    // The moon (x 190, y 104, r 11) mirrors about y 262 to y 420: rows 409..431.
    let (Some(mut glitter), Some(mut disc)) = (
        variant("lake-drop", still_lake),
        variant("lake-drop", |s| {
            still_lake(s);
            for l in &mut s.layers {
                if let Layer::Water(w) = l {
                    w.reflection.columns.retain(|c| c.source != "moon");
                }
            }
        }),
    ) else {
        return;
    };
    let (g, d) = (frame(&mut glitter, 60), frame(&mut disc, 60));
    let (xs, ys) = ((172, 210), (409, 432));
    // Rows where the mirrored moon is a solid run: a disc 22 px wide has most rows at 17 or more.
    let wide = |f: &[u8]| bright_runs(f, xs, ys).iter().filter(|&&r| r >= 17).count();
    assert!(
        wide(&d) >= 12,
        "control: without the column the moon mirrors as a disc ({} wide rows)",
        wide(&d)
    );
    assert!(
        wide(&g) <= 2,
        "the mirrored moon is still a solid disc ({} wide rows)",
        wide(&g)
    );
    let (disc_px, glitter_px) = (bright_count(&d, xs, ys), bright_count(&g, xs, ys));
    assert!(
        glitter_px * 10 < disc_px * 6 && glitter_px >= 40,
        "the glitter lights {glitter_px} pixels where the disc lit {disc_px}"
    );
    assert!(
        bright_count(&g, (172, 210), (292, 400)) >= 40,
        "the light column has no bright pixels"
    );
}

// ---------------------------------------------------------------- campfire

const FIRE: (f64, f64) = (98.0, 306.0);

/// The campfire with a steady fire light (no flicker, not driven by the fire), so only the flame
/// and the embers change from frame to frame.
fn steady_light(s: &mut Scene) {
    for l in &mut s.lights {
        if let Light::Point(p) = l {
            p.flicker.clear();
            p.driven_by = None;
        }
    }
}

fn set_ground_dither(s: &mut Scene, on: bool) {
    for l in &mut s.layers {
        if let Layer::SpriteInstance(i) = l
            && i.id == "ground"
        {
            i.lit_dither = on;
        }
    }
}

/// Mean luma of the ground in rings of 2 px around the fire, over a sector facing away from the
/// knight and the trees (down and left), for radii 30..120.
fn ring_means(f: &[u8]) -> Vec<f64> {
    (15..60)
        .map(|k| {
            let r = f64::from(k) * 2.0;
            let (mut sum, mut n) = (0.0, 0.0);
            for a in 0..80 {
                let ang = (95.0 + f64::from(a)).to_radians();
                // Several radii per ring so every ring averages dozens of pixels.
                for dr in [0.0, 0.5, 1.0, 1.5] {
                    let x = FIRE.0 + (r + dr) * ang.cos();
                    let y = FIRE.1 + 4.0 + (r + dr) * ang.sin();
                    if (0.0..270.0).contains(&x) && y < 480.0 {
                        sum += luma(px(f, x as usize, y as usize));
                        n += 1.0;
                    }
                }
            }
            sum / n
        })
        .collect()
}

#[test]
fn the_fire_light_pool_is_a_dithered_gradient_not_rings() {
    let (Some(mut on), Some(mut off)) = (
        variant("campfire-knight", steady_light),
        variant("campfire-knight", |s| {
            steady_light(s);
            set_ground_dither(s, false);
        }),
    ) else {
        return;
    };
    let (a, b) = (frame(&mut on, 100), frame(&mut off, 100));
    let (ra, rb) = (ring_means(&a), ring_means(&b));
    let step = |v: &[f64]| {
        v.windows(2)
            .map(|w| (w[1] - w[0]).abs())
            .fold(0.0, f64::max)
    };
    eprintln!(
        "ring step: dithered {:.2}, plain {:.2}",
        step(&ra),
        step(&rb)
    );
    assert!(
        step(&rb) > 2.0 * step(&ra),
        "dithered pool steps by {:.2} luma between rings, plain {:.2}",
        step(&ra),
        step(&rb)
    );
}

#[test]
fn dithering_is_world_stable_in_still_light() {
    // Far from the flame and the embers, with a steady light, the dithered ground does not change
    // between frames: the pattern is fixed in the world, nothing crawls.
    let Some(mut r) = variant("campfire-knight", steady_light) else {
        return;
    };
    let (a, b) = (frame(&mut r, 200), frame(&mut r, 201));
    let changed = (330..480)
        .flat_map(|y| (0..130).map(move |x| (x, y)))
        .filter(|&(x, y)| px(&a, x, y) != px(&b, x, y))
        .count();
    assert_eq!(changed, 0, "{changed} ground pixels changed between frames");
}

#[test]
fn the_fires_flicker_moves_few_dithered_ground_pixels() {
    // With the shipped, fire-driven light the pool's dither boundaries shift as the light flickers
    // (the pool breathes): about 13 % of its pixels per frame, against 8 % for the old plain bands.
    // Far from the pool the ground stays fixed.
    let Some(mut r) = variant("campfire-knight", |_| {}) else {
        return;
    };
    let (a, b) = (frame(&mut r, 200), frame(&mut r, 201));
    let changed = |x0, x1, y0, y1| {
        (y0..y1)
            .flat_map(|y| (x0..x1).map(move |x| (x, y)))
            .filter(|&(x, y)| px(&a, x, y) != px(&b, x, y))
            .count()
    };
    let pool = changed(20, 130, 330, 420);
    eprintln!("changed in the pool {pool} of {}", 110 * 90);
    assert!(pool * 5 < 110 * 90, "{pool} pool pixels moved in one frame");
    assert_eq!(changed(0, 270, 462, 480), 0, "the far ground moved");
}

/// Mean luma and warmth (red minus blue) of the knight's left and right thirds (the fire is to its
/// left), found as the pixels that vanish when the knight is removed, and the warmth of the part of
/// the left third that lies 4 px or more inside the silhouette (past a bevel's reach).
fn knight_thirds(edit: impl FnOnce(&mut Scene)) -> Option<([(f64, f64); 2], f64)> {
    let mut with = variant("campfire-knight", edit)?;
    let mut without = variant("campfire-knight", |s| {
        s.layers.retain(|l| l.id() != "knight");
    })?;
    let (a, b) = (frame(&mut with, 300), frame(&mut without, 300));
    let knight: Vec<(usize, usize)> = (200..340)
        .flat_map(|y| (120..215).map(move |x| (x, y)))
        .filter(|&(x, y)| px(&a, x, y) != px(&b, x, y))
        .collect();
    let x0 = knight.iter().map(|p| p.0).min().expect("knight pixels");
    let x1 = knight.iter().map(|p| p.0).max().expect("knight pixels");
    let third = (x1 - x0 + 1) / 3;
    let stats = |v: Vec<[u8; 3]>| {
        let n = v.len() as f64;
        let ch = |i: usize| v.iter().map(|c| f64::from(c[i])).sum::<f64>() / n;
        (v.iter().map(|&c| luma(c)).sum::<f64>() / n, ch(0) - ch(2))
    };
    let pixels = |lo: usize, hi: usize, inset: usize| {
        let left_of_row = |y: usize| knight.iter().filter(|p| p.1 == y).map(|p| p.0).min();
        stats(
            knight
                .iter()
                .filter(|&&(x, y)| {
                    (lo..hi).contains(&x) && left_of_row(y).is_some_and(|l| x >= l + inset)
                })
                .map(|&(x, y)| px(&a, x, y))
                .collect(),
        )
    };
    Some((
        [pixels(x0, x0 + third, 0), pixels(x1 + 1 - third, x1 + 1, 0)],
        pixels(x0, x0 + third, 4).1,
    ))
}

/// The scene's lights without the fire's point light: moon and ambient only.
fn without_fire_light(s: &mut Scene) {
    s.lights.retain(|l| !matches!(l, Light::Point(_)));
}

#[test]
fn the_fire_facing_side_of_the_knight_is_warm_and_brighter_than_its_back() {
    // What the fire adds is measured against the same knight lit by moon and ambient alone, so
    // whatever else changes the knight's pixels (smoke drifting over him, the moon's blue, the
    // flicker's phase) cancels out: the gain of the fire-facing third has to beat the back's by a
    // wide margin, in warmth (red minus blue) and in luma.
    let bevel = |s: &mut Scene| {
        for l in &mut s.layers {
            if let Layer::SpriteInstance(i) = l
                && i.id == "knight"
            {
                i.normals = Normals::Bevel;
            }
        }
    };
    let (Some((on, inner_on)), Some((off, inner_off)), Some((_, bevel_on)), Some((_, bevel_off))) = (
        knight_thirds(|_| {}),
        knight_thirds(without_fire_light),
        knight_thirds(bevel),
        knight_thirds(|s| {
            bevel(s);
            without_fire_light(s);
        }),
    ) else {
        return;
    };
    let gain = |i: usize, k: usize| {
        let (a, b) = (on[i], off[i]);
        if k == 0 { a.0 - b.0 } else { a.1 - b.1 }
    };
    let (front_luma, back_luma) = (gain(0, 0), gain(1, 0));
    let (front_warm, back_warm) = (gain(0, 1), gain(1, 1));
    let (dome_inner, bevel_inner) = (inner_on - inner_off, bevel_on - bevel_off);
    eprintln!(
        "fire adds luma {front_luma:.1} front / {back_luma:.1} back, warmth {front_warm:.1} / {back_warm:.1}; inner warmth {dome_inner:.1}, bevel {bevel_inner:.1}"
    );
    assert!(
        front_luma > back_luma + 15.0,
        "the fire adds {front_luma:.1} luma to the front, {back_luma:.1} to the back"
    );
    assert!(
        front_warm > back_warm + 15.0,
        "the fire adds {front_warm:.1} warmth (red minus blue) to the front, {back_warm:.1} to the back"
    );
    assert!(
        dome_inner > bevel_inner + 2.0,
        "inside the silhouette dome normals gain {dome_inner:.1} warmth from the fire, bevel {bevel_inner:.1}"
    );
}

// ---------------------------------------------------------------- shadows

#[test]
fn a_sprite_never_shadows_itself_but_still_shadows_what_is_behind_it() {
    let scene = |casts: bool| {
        format!(
            r##"{{
  "version": 0, "name": "self-shadow", "seed": 1,
  "canvas": {{ "internal_w": 270, "internal_h": 480, "scale": 4, "fps": 60, "duration_s": 1.0 }},
  "palette": ["#000000", "#303030", "#808080", "#ffffff"],
  "layers": [
    {{ "type": "rect", "id": "wall", "x0": 0, "y0": 200, "x1": 270, "y1": 260, "color": 2, "lit": true }},
    {{ "type": "sprite_instance", "id": "block", "sprite": "block", "x": 60, "y": 205, "anchor": "top_left", "lit": true }}
  ],
  "lights": [
    {{ "type": "point", "id": "lamp", "x": 10, "y": 230, "color": "#ffffff", "radius": 250, "intensity": 1.5,
       "height_px": 40, "casts_shadows": {casts}, "shadow_strength": 0.0 }}
  ],
  "sprites": [
    {{ "id": "block", "legend": {{ "b": 2 }}, "occludes_light": true,
       "grid": ["bbbbbbbbbbbb", "bbbbbbbbbbbb", "bbbbbbbbbbbb", "bbbbbbbbbbbb", "bbbbbbbbbbbb", "bbbbbbbbbbbb", "bbbbbbbbbbbb", "bbbbbbbbbbbb"] }}
  ]
}}"##
        )
    };
    let render = |casts: bool| {
        let s = parse_str(&scene(casts)).expect("scene parses").data;
        match Renderer::new(&s) {
            Ok(mut r) => Some(frame(&mut r, 0)),
            Err(issues) if issues.iter().any(|i| i.code == "render.no_adapter") => None,
            Err(issues) => panic!("renderer failed: {issues:?}"),
        }
    };
    let (Some(shadowed), Some(open)) = (render(true), render(false)) else {
        return;
    };
    let region = |x0, x1, y0, y1| {
        (y0..y1)
            .flat_map(|y| (x0..x1).map(move |x| (x, y)))
            .filter(|&(x, y)| px(&shadowed, x, y) != px(&open, x, y))
            .count()
    };
    assert_eq!(region(60, 72, 205, 213), 0, "the block shadows itself");
    assert!(
        region(75, 120, 205, 213) > 50,
        "the block casts no shadow on the wall behind it"
    );
}
