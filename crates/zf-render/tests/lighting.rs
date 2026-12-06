//! Lighting tests: lit surfaces, point-light falloff and flicker, cast shadows, bevel normals, rim
//! light and atmospheric perspective. They skip (with a message) when the machine has no adapter.

use sha2::{Digest, Sha256};
use std::collections::HashSet;
use zf_render::{FRAME_BYTES, OUT_W, Renderer};
use zf_scene::parse_str;

/// Every colour with channels in {0, 85, 170, 255}: 64 colours, all valid palette entries.
fn palette() -> Vec<[u8; 3]> {
    let lv = [0u8, 85, 170, 255];
    let mut p = Vec::new();
    for r in lv {
        for g in lv {
            for b in lv {
                p.push([r, g, b]);
            }
        }
    }
    p
}

fn palette_json() -> String {
    let list: Vec<String> = palette()
        .iter()
        .map(|c| format!("\"#{:02x}{:02x}{:02x}\"", c[0], c[1], c[2]))
        .collect();
    format!("[{}]", list.join(","))
}

/// A 270x480 scene over the cube palette. `top` is extra top-level JSON (ends with a comma).
fn scene(layers: &str, lights: &str, sprites: &str, top: &str) -> String {
    format!(
        r##"{{ "version": 0, "name": "light-test", "seed": 3,
  "canvas": {{ "internal_w": 270, "internal_h": 480, "scale": 4, "fps": 60, "duration_s": 5 }},
  "palette": {pal}, {top}
  "layers": [{layers}], "lights": [{lights}], "sprites": [{sprites}] }}"##,
        pal = palette_json()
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

/// Colour of internal pixel `(x, y)`.
fn px(f: &[u8], x: usize, y: usize) -> [u8; 3] {
    let i = ((y * 4 + 2) * OUT_W as usize + x * 4 + 2) * 4;
    [f[i], f[i + 1], f[i + 2]]
}

fn sum(p: [u8; 3]) -> u32 {
    p.iter().map(|c| u32::from(*c)).sum()
}

const FLOOR: &str = r##"{ "type": "rect", "id": "floor", "x0": 0, "y0": 100, "x1": 270, "y1": 300,
    "color": "#aaaaaa", "lit": true }"##;

fn point(
    id: &str,
    x: f64,
    y: f64,
    color: &str,
    radius: f64,
    intensity: f64,
    extra: &str,
) -> String {
    format!(
        r##"{{ "type": "point", "id": "{id}", "x": {x}, "y": {y}, "color": "{color}",
    "radius": {radius}, "intensity": {intensity} {extra} }}"##
    )
}

const AMBIENT: &str =
    r##"{ "type": "ambient", "id": "amb", "color": "#ffffff", "strength": 0.15 }"##;

#[test]
fn point_light_brightens_near_pixels_and_is_zero_at_the_radius() {
    let lit = scene(
        &format!(
            r##"{FLOOR}, {{ "type": "rect", "id": "emissive", "x0": 0, "y0": 310, "x1": 270, "y1": 320, "color": "#aaaaaa" }}"##
        ),
        &format!(
            "{AMBIENT}, {}",
            point("p", 135.0, 200.0, "#ffffff", 60.0, 6.0, "")
        ),
        "",
        "",
    );
    let ambient_only = scene(FLOOR, AMBIENT, "", "");
    let (Some(mut a), Some(mut b)) = (renderer(&lit), renderer(&ambient_only)) else {
        return;
    };
    let (fa, fb) = (frame(&mut a, 0), frame(&mut b, 0));
    let base = sum(px(&fb, 135, 200));
    let near = sum(px(&fa, 140, 200));
    let mid = sum(px(&fa, 165, 200));
    assert!(near > base, "near {near} should exceed ambient {base}");
    assert!(
        near >= mid && mid > base,
        "falloff: near {near} mid {mid} ambient {base}"
    );
    // Falls to zero at the radius: just inside it and beyond it match the ambient-only render.
    for x in [194usize, 200, 260] {
        assert_eq!(px(&fa, x, 200), px(&fb, x, 200), "x = {x}");
    }
    // Unlit rects are emissive: the light does not touch them.
    assert_eq!(px(&fa, 135, 315), [170, 170, 170]);
}

#[test]
fn a_taller_light_reaches_flat_surfaces_further_away() {
    // A flat surface is lit by n.L = h / sqrt(d^2 + h^2): at 90 px the default height of 12 gives
    // 0.13, a light 60 px up gives 0.55. Near the light both are close to 1.
    let lights = |extra: &str| {
        format!(
            "{AMBIENT}, {}",
            point("p", 100.0, 200.0, "#ffffff", 150.0, 5.0, extra)
        )
    };
    let (Some(mut low), Some(mut high)) = (
        renderer(&scene(FLOOR, &lights(""), "", "")),
        renderer(&scene(FLOOR, &lights(r#", "height_px": 60"#), "", "")),
    ) else {
        return;
    };
    let (fl, fh) = (frame(&mut low, 0), frame(&mut high, 0));
    let far = (sum(px(&fl, 190, 200)), sum(px(&fh, 190, 200)));
    assert!(
        far.1 > far.0,
        "90 px away: height 60 gives {} vs {}",
        far.1,
        far.0
    );
    // The default is 12: leaving the field out and writing it are the same picture.
    let (Some(mut twelve),) = (renderer(&scene(
        FLOOR,
        &lights(r#", "height_px": 12"#),
        "",
        "",
    )),) else {
        return;
    };
    assert!(frame(&mut twelve, 0) == fl, "height_px 12 is the default");
}

#[test]
fn two_coloured_lights_sum() {
    let lights = format!(
        "{}, {}",
        point("warm", 100.0, 200.0, "#ff0000", 120.0, 8.0, ""),
        point("cool", 170.0, 200.0, "#0000ff", 120.0, 8.0, "")
    );
    let Some(mut r) = renderer(&scene(FLOOR, &lights, "", "")) else {
        return;
    };
    let f = frame(&mut r, 0);
    let (left, mid, right) = (px(&f, 100, 200), px(&f, 135, 200), px(&f, 170, 200));
    assert!(left[0] > left[2], "under the warm light: {left:?}");
    assert!(right[2] > right[0], "under the cool light: {right:?}");
    assert!(
        mid[0] > mid[1] && mid[2] > mid[1],
        "both lights add at the midpoint: {mid:?}"
    );
}

#[test]
fn flicker_varies_intensity_deterministically() {
    let flicker = r##", "flicker": [{ "amp": 0.6, "hz": 1.0, "phase": 0.0 }]"##;
    let json = scene(
        FLOOR,
        &point("p", 135.0, 200.0, "#ffffff", 80.0, 1.2, flicker),
        "",
        "",
    );
    let (Some(mut a), Some(mut b)) = (renderer(&json), renderer(&json)) else {
        return;
    };
    let at = |f: &[u8]| sum(px(f, 150, 200));
    // I(t) = 1.2 * (1 + 0.6 sin(2 pi t)): frame 15 is the peak, frame 45 the trough.
    let (f0, f15, f45) = (frame(&mut a, 0), frame(&mut a, 15), frame(&mut a, 45));
    assert!(
        at(&f15) > at(&f0) && at(&f0) > at(&f45),
        "{} {} {}",
        at(&f0),
        at(&f15),
        at(&f45)
    );
    assert!(frame(&mut b, 15) == f15, "same frame, fresh renderer");
    assert!(frame(&mut a, 15) == f15, "same frame, same renderer");
}

#[test]
fn cast_shadows_fall_away_from_the_light() {
    let occluder = r##"{ "type": "rect", "id": "post", "x0": 150, "y0": 190, "x1": 154, "y1": 210,
        "color": "#000000", "occludes_light": true }"##;
    let layers = format!("{FLOOR}, {occluder}");
    let with = |casts: bool| {
        scene(
            &layers,
            &point(
                "p",
                135.0,
                200.0,
                "#ffffff",
                80.0,
                4.0,
                &format!(r#", "casts_shadows": {casts}"#),
            ),
            "",
            "",
        )
    };
    let (Some(mut shadowed), Some(mut open)) = (renderer(&with(true)), renderer(&with(false)))
    else {
        return;
    };
    let (s, o) = (frame(&mut shadowed, 0), frame(&mut open, 0));
    // (160, 200) is behind the post as seen from the light; (110, 200) is its mirror image.
    assert!(
        sum(px(&s, 160, 200)) < sum(px(&s, 110, 200)),
        "{:?} vs {:?}",
        px(&s, 160, 200),
        px(&s, 110, 200)
    );
    // Without `casts_shadows` the same pixel is lit like its mirror, and the shadow is darker.
    assert_eq!(px(&o, 160, 200), px(&o, 110, 200));
    assert!(sum(px(&s, 160, 200)) < sum(px(&o, 160, 200)));
    // The light side of the post is not shadowed.
    assert_eq!(px(&s, 145, 200), px(&s, 125, 200));
}

const BLOCK: &str = r##"{ "id": "block", "legend": { "a": 42 }, "occludes_light": false,
    "grid": ["aaaaaaaaa", "aaaaaaaaa", "aaaaaaaaa", "aaaaaaaaa", "aaaaaaaaa", "aaaaaaaaa",
             "aaaaaaaaa", "aaaaaaaaa", "aaaaaaaaa"] }"##;

fn block_instance(extra: &str) -> String {
    format!(
        r##"{{ "type": "sprite_instance", "id": "b", "sprite": "block", "x": 100, "y": 200,
    "anchor": "top_left" {extra} }}"##
    )
}

#[test]
fn bevel_normals_differ_from_flat_at_the_edges() {
    // Light from the left, grazing: a flat sprite is uniform, a bevelled one is brighter on its
    // left edge, darker on its right edge and flat in the middle.
    let lights = r##"{ "type": "directional", "id": "sun", "dir": [-1.0, 0.0, 0.4], "color": "#ffffff", "strength": 1.0 }"##;
    let render = |normals: &str| {
        let json = scene(
            &block_instance(&format!(r#", "normals": "{normals}""#)),
            lights,
            BLOCK,
            "",
        );
        renderer(&json).map(|mut r| frame(&mut r, 0))
    };
    let (Some(flat), Some(bevel)) = (render("flat"), render("bevel")) else {
        return;
    };
    let (left, right, centre) = ((100, 204), (108, 204), (104, 204));
    assert!(sum(px(&bevel, left.0, left.1)) > sum(px(&flat, left.0, left.1)));
    assert!(sum(px(&bevel, right.0, right.1)) < sum(px(&flat, right.0, right.1)));
    assert_eq!(
        px(&bevel, centre.0, centre.1),
        px(&flat, centre.0, centre.1)
    );
    // The flat sprite is uniform.
    assert_eq!(px(&flat, left.0, left.1), px(&flat, right.0, right.1));
}

#[test]
fn sprite_instances_are_lit_by_default_when_the_scene_has_lights() {
    let lights = r##"{ "type": "ambient", "id": "dark", "color": "#ffffff", "strength": 0.0 }"##;
    let render = |extra: &str| {
        renderer(&scene(&block_instance(extra), lights, BLOCK, ""))
            .map(|mut r| px(&frame(&mut r, 0), 104, 204))
    };
    let (Some(default), Some(optout)) = (render(""), render(r#", "lit": false"#)) else {
        return;
    };
    assert_eq!(default, [0, 0, 0], "no light reaches a lit sprite");
    assert_eq!(optout, [170, 170, 170], "`lit: false` keeps the albedo");
}

#[test]
fn rim_light_brightens_only_the_light_facing_edge() {
    let lights = format!(
        "{{ \"type\": \"ambient\", \"id\": \"dim\", \"color\": \"#ffffff\", \"strength\": 0.1 }}, {}",
        point("p", 60.0, 204.0, "#ffffff", 120.0, 0.5, "")
    );
    let render = |rim: &str| {
        renderer(&scene(&block_instance(rim), &lights, BLOCK, "")).map(|mut r| frame(&mut r, 0))
    };
    let rim = r##", "rim": { "color": "#ffffff", "strength": 1.0 }"##;
    let (Some(plain), Some(rimmed)) = (render(""), render(rim)) else {
        return;
    };
    // Left edge faces the light; the right edge faces away; the middle is not an edge.
    assert!(sum(px(&rimmed, 100, 204)) > sum(px(&plain, 100, 204)));
    assert_eq!(px(&rimmed, 108, 204), px(&plain, 108, 204));
    assert_eq!(px(&rimmed, 104, 204), px(&plain, 104, 204));
}

#[test]
fn atmosphere_pulls_deep_layers_toward_its_colour() {
    let rect = |id: &str, x0: u32, depth: f64| {
        format!(
            r##"{{ "type": "rect", "id": "{id}", "x0": {x0}, "y0": 100, "x1": {}, "y1": 200,
        "color": "#550000", "depth": {depth} }}"##,
            x0 + 40
        )
    };
    let layers = format!(
        "{}, {}, {}",
        rect("near", 10, 0.0),
        rect("half", 70, 0.5),
        rect("far", 130, 1.0)
    );
    let top = r##""atmosphere": { "color": "#aaaaaa", "strength": 1.0 },"##;
    let Some(mut r) = renderer(&scene(&layers, "", "", top)) else {
        return;
    };
    let f = frame(&mut r, 0);
    assert_eq!(px(&f, 20, 150), [85, 0, 0], "depth 0 is untouched");
    assert_eq!(
        px(&f, 140, 150),
        [170, 170, 170],
        "depth 1 becomes the atmosphere"
    );
    let half = px(&f, 80, 150);
    assert!(
        half != [85, 0, 0] && half != [170, 170, 170],
        "depth 0.5: {half:?}"
    );
}

#[test]
fn lit_scene_is_deterministic_and_palette_exact() {
    let layers = format!("{FLOOR}, {}", block_instance(r#", "normals": "bevel""#));
    let lights = format!(
        "{AMBIENT}, {}",
        point(
            "p",
            120.0,
            190.0,
            "#ffaa55",
            90.0,
            2.0,
            r##", "casts_shadows": true, "flicker": [{ "amp": 0.3, "hz": 3.0, "phase": 0.5 }]"##
        )
    );
    let top = r##""atmosphere": { "color": "#555555", "strength": 0.5 },"##;
    let json = scene(&layers, &lights, BLOCK, top);
    let (Some(mut a), Some(mut b)) = (renderer(&json), renderer(&json)) else {
        return;
    };
    let pal: HashSet<[u8; 3]> = palette().into_iter().collect();
    for n in [0u32, 37] {
        let (fa, fb) = (frame(&mut a, n), frame(&mut b, n));
        assert!(fa == fb, "frame {n} differs between two renders");
        assert!(
            fa.as_chunks::<4>()
                .0
                .iter()
                .all(|p| pal.contains(&[p[0], p[1], p[2]]) && p[3] == 255),
            "frame {n} has an off-palette pixel"
        );
    }
}

fn sha(f: &[u8]) -> String {
    format!("{:x}", Sha256::digest(f))
}

/// Hard invariant: a scene without lights and without atmosphere renders exactly as before the
/// lighting work. The hashes were recorded from the M1 renderer.
#[test]
fn scenes_without_lights_or_atmosphere_render_byte_identical() {
    let path = concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/../../examples/scenes/m1-skeleton.json"
    );
    let json = std::fs::read_to_string(path).unwrap();
    let Some(mut r) = renderer(&json) else { return };
    for (n, want) in [
        (
            0,
            "570b349eaff9d55b58fa1d2e681f3d1da6a3005c195ee6d1e2b87516d30a23aa",
        ),
        (
            300,
            "f07cab31aca5a465c79000c6eeba06dcb73b23dffc5749d30d07881656d577fa",
        ),
        (
            599,
            "0bed6b67ca05304b53e56a3d24aee8b7792e4191c4cfe0c68a4129aac5b96a85",
        ),
    ] {
        assert_eq!(sha(&frame(&mut r, n)), want, "m1-skeleton frame {n}");
    }
}

const FULL_PALETTE: &str = r##"["#000000", "#05060f", "#111733", "#33447a", "#6a7fb5", "#e8ecf5",
    "#1c1410", "#3a2618", "#5e3c22", "#c27a34", "#ffd27a", "#2f5d6e", "#183340"]"##;

/// The M1 scene with every layer type, water included (the same one `render.rs` uses).
fn full_scene() -> String {
    format!(
        r##"{{
  "version": 0, "name": "t", "seed": 99,
  "canvas": {{ "internal_w": 270, "internal_h": 480, "scale": 4, "fps": 60, "duration_s": 1 }},
  "palette": {FULL_PALETTE},
  "layers": [
    {{ "type": "sky_gradient", "id": "sky", "y0": 0, "y1": 262, "dither": "bayer4",
       "gradient": [{{"y": 0, "color": "#05060f"}}, {{"y": 150, "color": "#111733"}}, {{"y": 262, "color": "#33447a"}}] }},
    {{ "type": "stars", "id": "stars", "count": 60, "x_range": [0, 270], "y_range": [0, 230],
       "twinkle_hz_range": [0.15, 0.6], "min_level": 0.35, "color": "#e8ecf5" }},
    {{ "type": "disc", "id": "moon", "x": 205, "y": 70, "r": 10, "color": "#e8ecf5",
       "halo": {{ "r": 26, "color": 4, "strength": 0.35 }} }},
    {{ "type": "silhouette", "id": "trees", "color": "#000000", "base_y": 262, "seed": 7, "min_h": 6, "max_h": 22, "segment_w": 3 }},
    {{ "type": "water", "id": "lake", "y0": 262, "y1": 480, "color_far": "#183340", "color_near": "#2f5d6e",
       "sim": {{ "grid_scale": 2, "wave_speed_px_s": 40.0, "damping_per_s": 0.6, "squash_far": 0.25, "squash_near": 0.6, "normal_strength": 3.0 }},
       "reflection": {{ "fresnel_far": 0.5, "fresnel_near": 0.1 }}, "drop_color": "#e8ecf5" }},
    {{ "type": "rect", "id": "planks", "x0": 0, "y0": 305, "x1": 110, "y1": 312, "color": "#3a2618",
       "edge_color": "#5e3c22", "gaps": {{ "every_px": 9, "color": "#1c1410" }} }},
    {{ "type": "sprite_instance", "id": "hero", "sprite": "hero", "x": 56, "y": 305,
       "breath": {{ "rows": [0, 1], "amplitude_px": 1, "period_s": 3.0 }} }}
  ],
  "sprites": [ {{ "id": "hero", "legend": {{ ".": null, "a": 9, "b": 10 }}, "grid": [".aa.", "abba", ".aa."] }} ]
}}"##
    )
}

#[test]
fn full_scene_with_water_renders_byte_identical() {
    let Some(mut r) = renderer(&full_scene()) else {
        return;
    };
    for (n, want) in [
        (
            0,
            "be68977eaf31e794a111b3ec5411b419cb4d88edfc89d69e7a3620ee198a6fca",
        ),
        (
            30,
            "c2b2ebff2bff9638d92c4fac03663323d8cbd9a77b4536ece93b7dfbd282eb2d",
        ),
        (
            59,
            "2b1f6f194985176c8f111d285e31fd99361b0be3fc09e0f3b03bab72a8792a42",
        ),
    ] {
        assert_eq!(sha(&frame(&mut r, n)), want, "full scene frame {n}");
    }
}
