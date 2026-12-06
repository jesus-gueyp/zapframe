//! The campfire-knight north-star scene (a rebuild of the approved pixel-art campfire video, now
//! with real light, cast shadows, a simulated fire with smoke and a Verlet flag): it validates
//! cleanly, renders deterministically, loops without a seam and the lighting does what the picture
//! claims. GPU tests skip (with a message) when the machine has no adapter at all.

use std::path::PathBuf;
use zf_render::{FRAME_BYTES, OUT_W, Renderer, loop_seam};
use zf_scene::{Layer, Light, Scene, load_and_validate, parse_str};

fn path() -> PathBuf {
    PathBuf::from(concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/../../examples/scenes/north-star/campfire-knight.json"
    ))
}

fn scene() -> Scene {
    let json = std::fs::read_to_string(path()).expect("north-star scene exists");
    parse_str(&json).expect("scene parses").data
}

fn renderer_for(scene: &Scene) -> Option<Renderer> {
    match Renderer::new(scene) {
        Ok(r) => Some(r),
        Err(issues) if issues.iter().any(|i| i.code == "render.no_adapter") => {
            eprintln!("skipping: no GPU adapter ({})", issues[0].hint);
            None
        }
        Err(issues) => panic!("renderer failed: {issues:?}"),
    }
}

fn renderer() -> Option<Renderer> {
    renderer_for(&scene())
}

/// The scene after `edit`, as a renderer.
fn variant(edit: impl FnOnce(&mut Scene)) -> Option<Renderer> {
    let mut s = scene();
    edit(&mut s);
    renderer_for(&s)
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

fn hex(c: &str) -> [u8; 3] {
    let v = |i: usize| u8::from_str_radix(&c[i..i + 2], 16).unwrap();
    [v(1), v(3), v(5)]
}

/// The palette colours of the flame ramp (white-yellow core, orange, red tips).
fn flame_colors(s: &Scene) -> Vec<[u8; 3]> {
    let Some(Layer::Fire(f)) = s.layers.iter().find(|l| matches!(l, Layer::Fire(_))) else {
        panic!("no fire layer");
    };
    f.ramp
        .iter()
        .map(|c| match c {
            zf_scene::Color::Index(i) => hex(&s.palette[*i as usize]),
            zf_scene::Color::Hex(h) => hex(h),
        })
        .collect()
}

/// Where the flame stands (internal pixels): wide enough for its licks, and above the embers' start.
const FLAME_BOX: (usize, usize, usize, usize) = (80, 240, 118, 304);

fn count(f: &[u8], colors: &[[u8; 3]], (x0, y0, x1, y1): (usize, usize, usize, usize)) -> usize {
    (y0..y1)
        .flat_map(|y| (x0..x1).map(move |x| (x, y)))
        .filter(|&(x, y)| colors.contains(&px(f, x, y)))
        .count()
}

#[test]
fn the_scene_validates_with_no_warnings_and_matches_the_brief() {
    let r = load_and_validate(&path()).expect("scene is valid");
    assert!(r.warnings.is_empty(), "{:#?}", r.warnings);
    assert_eq!(
        (r.data.internal, r.data.scale, r.data.fps, r.data.frames),
        ([270, 480], 4, 60, 600)
    );
    let s = scene();
    assert!(s.canvas.looped, "the clip must loop");
    assert!(s.overlays.is_empty(), "north-star clips carry no text");
    assert!(
        (24..=48).contains(&s.palette.len()),
        "{} colours",
        s.palette.len()
    );
    let has = |f: fn(&Layer) -> bool| s.layers.iter().any(f);
    assert!(has(
        |l| matches!(l, Layer::Fire(f) if f.smoke.is_some() && f.lick > 0.0)
    ));
    assert!(
        has(|l| matches!(l, Layer::Cloth(_))),
        "the flag on the tower"
    );
    assert!(has(|l| matches!(l, Layer::Particles(_))), "embers");
    assert!(has(|l| matches!(l, Layer::Stars(_))));
    for id in ["knight", "rock", "shield", "sword"] {
        assert!(
            s.layers.iter().any(|l| l.id() == id),
            "the {id} is missing from the scene"
        );
        let sprite = s.sprites.iter().find(|p| p.id == id).expect("sprite");
        assert!(sprite.occludes_light, "the {id} casts a shadow");
    }
    let driven = s
        .lights
        .iter()
        .any(|l| matches!(l, Light::Point(p) if p.driven_by.is_some() && p.casts_shadows));
    assert!(
        driven,
        "a point light driven by the fire that casts shadows"
    );
    assert!(
        s.lights.iter().any(|l| matches!(l, Light::Directional(_))),
        "moonlight"
    );
    assert!(s.lights.iter().any(|l| matches!(l, Light::Ambient(_))));
}

#[test]
fn the_scene_renders_deterministically() {
    let (Some(mut a), Some(mut b)) = (renderer(), renderer()) else {
        return;
    };
    for n in [0, 200, 450, 599] {
        assert!(frame(&mut a, n) == frame(&mut b, n), "frame {n} differs");
    }
}

#[test]
fn the_loop_seam_is_no_larger_than_a_normal_step() {
    let Some(mut r) = renderer() else { return };
    let (first, last, prev) = (frame(&mut r, 0), frame(&mut r, 599), frame(&mut r, 598));
    let ratio = loop_seam(&first, &last, &prev);
    assert!(ratio <= 1.5, "loop seam ratio {ratio}");
}

#[test]
fn the_flame_licks_and_smoke_rises_above_it() {
    let Some(mut r) = renderer() else { return };
    let colors = flame_colors(&scene());
    // Emissive flame pixels stand in the box on every sampled frame and the silhouette changes
    // from frame to frame (tongues come and go).
    let frames: Vec<Vec<u8>> = (0..10).map(|k| frame(&mut r, 100 + 7 * k)).collect();
    let sizes: Vec<usize> = frames
        .iter()
        .map(|f| count(f, &colors, FLAME_BOX))
        .collect();
    assert!(
        sizes.iter().all(|&n| n > 150),
        "flame pixels per frame: {sizes:?}"
    );
    // Width of the flame in the band above its base, per row, varies across frames.
    let widths: Vec<f64> = frames
        .iter()
        .map(|f| {
            (262..290)
                .map(|y| {
                    let xs: Vec<usize> = (80..118)
                        .filter(|&x| colors.contains(&px(f, x, y)))
                        .collect();
                    match (xs.first(), xs.last()) {
                        (Some(a), Some(b)) => (b - a + 1) as f64,
                        _ => 0.0,
                    }
                })
                .sum::<f64>()
                / 28.0
        })
        .collect();
    let (lo, hi) = widths
        .iter()
        .fold((f64::MAX, 0.0f64), |(l, h), &w| (l.min(w), h.max(w)));
    assert!(
        hi - lo >= 2.0,
        "the silhouette width must vary across frames (tongues): {widths:?}"
    );
    // The flame is not a column: its upper part is narrower than its base on average.
    let base = |f: &[u8]| count(f, &colors, (80, 296, 118, 306)) as f64 / 10.0;
    let top = |f: &[u8]| count(f, &colors, (80, 262, 118, 272)) as f64 / 10.0;
    let (b, t) = frames
        .iter()
        .fold((0.0, 0.0), |(b, t), f| (b + base(f), t + top(f)));
    assert!(
        t < b,
        "flame is wider at the base ({b}) than near the top ({t})"
    );

    // Smoke: the scene without its smoke differs above the flame.
    let Some(mut bare) = variant(|s| {
        for l in &mut s.layers {
            if let Layer::Fire(f) = l {
                f.smoke = None;
            }
        }
    }) else {
        return;
    };
    let with = frame(&mut r, 300);
    let without = frame(&mut bare, 300);
    let above = (130..250)
        .flat_map(|y| (40..160).map(move |x| (x, y)))
        .filter(|&(x, y)| px(&with, x, y) != px(&without, x, y))
        .count();
    assert!(above >= 150, "{above} pixels above the flame carry smoke");
}

/// A frame and the pixels of one layer in it.
type Masked = (Vec<u8>, Vec<(usize, usize)>);

/// Pixels the knight covers at frame `n`: those that change when his layer is taken out.
fn knight_mask(r: &mut Renderer, n: u32) -> Option<Masked> {
    let with = frame(r, n);
    let mut bare = variant(|s| s.layers.retain(|l| l.id() != "knight"))?;
    let without = frame(&mut bare, n);
    let mask = (200..335)
        .flat_map(|y| (130..205).map(move |x| (x, y)))
        .filter(|&(x, y)| px(&with, x, y) != px(&without, x, y))
        .collect();
    Some((with, mask))
}

#[test]
fn the_knights_fire_side_is_brighter_than_his_back() {
    let Some(mut r) = renderer() else { return };
    let (f, mask) = knight_mask(&mut r, 240).unwrap();
    assert!(mask.len() > 1500, "the knight covers {} pixels", mask.len());
    let (x0, x1) = (
        mask.iter().map(|p| p.0).min().unwrap(),
        mask.iter().map(|p| p.0).max().unwrap(),
    );
    let third = (x1 - x0) / 3;
    let mean = |lo: usize, hi: usize| {
        let sel: Vec<f64> = mask
            .iter()
            .filter(|p| (lo..=hi).contains(&p.0))
            .map(|&(x, y)| luma(px(&f, x, y)))
            .collect();
        sel.iter().sum::<f64>() / sel.len() as f64
    };
    let (front, back) = (mean(x0, x0 + third), mean(x1 - third, x1));
    assert!(
        front > back * 1.1,
        "the fire-facing third of the knight ({front:.1}) must be brighter than his back ({back:.1})"
    );
}

#[test]
fn the_knight_breathes() {
    let Some(mut r) = renderer() else { return };
    // The breath period is 5 s: frame 0 is the rest pose, frame 150 the top of the breath.
    let (a, b) = (frame(&mut r, 0), frame(&mut r, 150));
    let head = (226..300)
        .flat_map(|y| (130..205).map(move |x| (x, y)))
        .filter(|&(x, y)| px(&a, x, y) != px(&b, x, y))
        .count();
    assert!(
        head > 40,
        "{head} pixels of the knight move with the breath"
    );
}

#[test]
fn a_shadow_falls_on_the_ground_away_from_the_fire() {
    let Some(mut lit) = renderer() else { return };
    let Some(mut soft) = variant(|s| {
        for l in &mut s.lights {
            if let Light::Point(p) = l {
                p.casts_shadows = false;
            }
        }
    }) else {
        return;
    };
    // Behind the knight, away from the fire at the left: the ground in front of the rock, where its
    // shadow falls.
    let region = (160, 330, 205, 344);
    let (fl, fs) = (frame(&mut lit, 240), frame(&mut soft, 240));
    let total = |f: &[u8]| -> f64 {
        (region.1..region.3)
            .flat_map(|y| (region.0..region.2).map(move |x| (x, y)))
            .map(|(x, y)| luma(px(f, x, y)))
            .sum()
    };
    let (shadowed, open) = (total(&fl), total(&fs));
    assert!(
        shadowed < open * 0.9,
        "the ground behind the knight is darker with shadows ({shadowed:.0} vs {open:.0})"
    );
    // On the fire's own side nothing blocks the light: the ground there is the same.
    let near_fire = |f: &[u8]| -> f64 {
        (320..340)
            .flat_map(|y| (60..96).map(move |x| (x, y)))
            .map(|(x, y)| luma(px(f, x, y)))
            .sum()
    };
    assert!(
        (near_fire(&fl) - near_fire(&fs)).abs() < 1.0,
        "no shadow on the fire's side"
    );
}

#[test]
fn the_fires_light_paints_no_disc_on_the_sky() {
    let Some(mut lit) = renderer() else { return };
    let s = scene();
    let (lx, ly, radius) = s
        .lights
        .iter()
        .find_map(|l| match l {
            Light::Point(p) => Some((p.x, p.y, p.radius)),
            _ => None,
        })
        .unwrap();
    let Some(mut dark) = variant(|s| s.lights.retain(|l| !matches!(l, Light::Point(_)))) else {
        return;
    };
    let sky: Vec<[u8; 3]> = s.palette[..6].iter().map(|c| hex(c)).collect();
    let (fl, fd) = (frame(&mut lit, 120), frame(&mut dark, 120));
    let (mut seen, mut changed) = (0, 0);
    for y in 100..224usize {
        for x in 118..270usize {
            let d = ((x as f64 + 0.5 - lx).powi(2) + (y as f64 + 0.5 - ly).powi(2)).sqrt();
            // Sky pixels inside the light's radius (the unlit frame shows a sky colour there).
            if d < radius && sky.contains(&px(&fd, x, y)) {
                seen += 1;
                if px(&fl, x, y) != px(&fd, x, y) {
                    changed += 1;
                }
            }
        }
    }
    assert!(
        seen > 1000,
        "only {seen} sky pixels inside the light's radius"
    );
    assert_eq!(
        changed, 0,
        "{changed} of {seen} sky pixels changed with the point light"
    );
}

#[test]
fn the_flag_streams_and_the_castle_stays_put() {
    let Some(mut r) = renderer() else { return };
    let (a, b) = (frame(&mut r, 100), frame(&mut r, 160));
    let flag = |f: &[u8]| count(f, &[hex("#8a2c34")], (148, 150, 168, 170));
    assert!(flag(&a) > 6 && flag(&b) > 6, "the flag shows on the tower");
    let moved = (150..170)
        .flat_map(|y| (148..170).map(move |x| (x, y)))
        .filter(|&(x, y)| px(&a, x, y) != px(&b, x, y))
        .count();
    assert!(moved > 3, "{moved} flag pixels change as it waves");
    // The castle body below the flag is baked and unlit: identical frame to frame. The plume can
    // drift over it, so this is checked on the scene without its smoke.
    let Some(mut bare) = variant(|s| {
        for l in &mut s.layers {
            if let Layer::Fire(f) = l {
                f.smoke = None;
            }
        }
    }) else {
        return;
    };
    let (a, b) = (frame(&mut bare, 100), frame(&mut bare, 160));
    let body = |f: &[u8]| -> Vec<[u8; 3]> {
        (185..212)
            .flat_map(|y| (132..170).map(move |x| (x, y)))
            .map(|(x, y)| px(f, x, y))
            .collect()
    };
    assert!(body(&a) == body(&b), "the castle changes between frames");
}
