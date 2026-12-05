//! GPU render tests. They skip (with a message) when the machine has no adapter at all.

use sha2::{Digest, Sha256};
use std::collections::HashSet;
use std::time::Instant;
use zf_render::{FRAME_BYTES, OUT_H, OUT_W, Renderer};
use zf_scene::parse_str;

const PALETTE: &str = r##"["#000000", "#05060f", "#111733", "#33447a", "#6a7fb5", "#e8ecf5",
    "#1c1410", "#3a2618", "#5e3c22", "#c27a34", "#ffd27a", "#2f5d6e", "#183340"]"##;

/// A scene with every layer type; `duration_s` and `fps` set the length.
fn full_scene(duration_s: f64, fps: u32) -> String {
    format!(
        r##"{{
  "version": 0, "name": "t", "seed": 99,
  "canvas": {{ "internal_w": 270, "internal_h": 480, "scale": 4, "fps": {fps}, "duration_s": {duration_s} }},
  "palette": {PALETTE},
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

/// Cheap 64-bit fingerprint of a frame (FNV-1a over 8-byte words).
fn fingerprint(bytes: &[u8]) -> u64 {
    bytes
        .as_chunks::<8>()
        .0
        .iter()
        .fold(0xcbf2_9ce4_8422_2325, |h, c| {
            (h ^ u64::from_le_bytes(*c)).wrapping_mul(0x0100_0000_01b3)
        })
}

/// SHA-256 of a frame.
fn sha(bytes: &[u8]) -> String {
    format!("{:x}", Sha256::digest(bytes))
}

/// Per-frame digest: every frame gets a fingerprint and every 10th (plus the last) also a SHA-256.
/// Debug builds hash at ~25 MB/s, so SHA-256 on all 60 frames of two renders would take half a minute.
fn frame_hashes(r: &mut Renderer) -> Vec<String> {
    let mut hashes = Vec::new();
    let last = r.frame_count() - 1;
    r.render_all(&mut |n, bytes| {
        assert_eq!(n as usize, hashes.len(), "frames arrive in order");
        assert_eq!(bytes.len(), FRAME_BYTES);
        let strong = if n % 10 == 0 || n == last {
            sha(bytes)
        } else {
            String::new()
        };
        hashes.push(format!("{:016x}{strong}", fingerprint(bytes)));
        Ok(())
    })
    .expect("render_all");
    hashes
}

fn frame(r: &mut Renderer, n: u32) -> Vec<u8> {
    let mut buf = vec![0u8; FRAME_BYTES];
    r.render_frame(n, &mut buf).expect("render_frame");
    buf
}

fn pixel(f: &[u8], x: usize, y: usize) -> [u8; 3] {
    let i = (y * OUT_W as usize + x) * 4;
    assert_eq!(f[i + 3], 255, "opaque");
    [f[i], f[i + 1], f[i + 2]]
}

fn hex(s: &str) -> [u8; 3] {
    let v = u32::from_str_radix(s.trim_start_matches('#'), 16).unwrap();
    [(v >> 16) as u8, (v >> 8) as u8, v as u8]
}

fn palette() -> HashSet<[u8; 3]> {
    let list: Vec<String> = serde_json_list(PALETTE);
    list.iter().map(|s| hex(s)).collect()
}

fn serde_json_list(s: &str) -> Vec<String> {
    s.split('"')
        .filter(|t| t.starts_with('#'))
        .map(String::from)
        .collect()
}

#[test]
fn one_second_scene_is_deterministic_per_frame() {
    let json = full_scene(1.0, 60);
    let Some(mut a) = renderer(&json) else { return };
    let mut b = renderer(&json).unwrap();
    assert_eq!(a.frame_count(), 60);
    let ha = frame_hashes(&mut a);
    let hb = frame_hashes(&mut b);
    assert_eq!(ha.len(), 60);
    assert_eq!(ha, hb, "two renders of the same scene differ");
    // The same renderer, rendered again, and single frames, agree with the batch.
    assert_eq!(ha, frame_hashes(&mut a));
    for n in [0u32, 30, 59] {
        let f = frame(&mut a, n);
        assert!(ha[n as usize].starts_with(&format!("{:016x}", fingerprint(&f))));
        if n % 10 == 0 || n == 59 {
            assert!(ha[n as usize].ends_with(&sha(&f)));
        }
    }
    // Stars twinkle and the sprite breathes: the clip is not a still.
    assert_ne!(ha[0], ha[30]);
}

#[test]
fn every_pixel_is_a_palette_colour() {
    let Some(mut r) = renderer(&full_scene(1.0, 60)) else {
        return;
    };
    let pal = palette();
    for n in [0u32, 17, 45, 59] {
        let f = frame(&mut r, n);
        for y in 0..OUT_H as usize {
            for x in 0..OUT_W as usize {
                let p = pixel(&f, x, y);
                assert!(
                    pal.contains(&p),
                    "frame {n} pixel ({x},{y}) = {p:?} is off palette"
                );
            }
        }
    }
}

#[test]
fn star_pixels_are_not_dithered() {
    // Same sky with and without dithering, stars on top. Wherever a star changes a pixel, the
    // dithered render must equal the undithered one (nearest palette colour): only the sky dithers.
    let scene = |dither: &str, stars: bool| {
        let star = r##"{ "type": "stars", "id": "stars", "count": 400, "x_range": [0, 270], "y_range": [0, 230],
            "twinkle_hz_range": [0.15, 0.6], "min_level": 0.35, "color": "#33447a" },"##;
        format!(
            r##"{{ "version": 0, "name": "s", "seed": 5,
  "canvas": {{ "internal_w": 270, "internal_h": 480, "scale": 4, "fps": 60, "duration_s": 1.0 }},
  "palette": {PALETTE},
  "layers": [
    {{ "type": "sky_gradient", "id": "sky", "y0": 0, "y1": 262, "dither": "{dither}",
       "gradient": [{{"y": 0, "color": "#05060f"}}, {{"y": 262, "color": "#111733"}}] }}{}
  ] }}"##,
            if stars {
                format!(",{}", star.trim_end_matches(','))
            } else {
                String::new()
            }
        )
    };
    let (Some(mut dithered), Some(mut flat), Some(mut sky_only)) = (
        renderer(&scene("bayer4", true)),
        renderer(&scene("none", true)),
        renderer(&scene("none", false)),
    ) else {
        return;
    };
    let (d, f, s) = (
        frame(&mut dithered, 0),
        frame(&mut flat, 0),
        frame(&mut sky_only, 0),
    );
    let mut stars = 0;
    for y in 0..OUT_H as usize {
        for x in 0..OUT_W as usize {
            if pixel(&f, x, y) != pixel(&s, x, y) {
                stars += 1;
                assert_eq!(
                    pixel(&d, x, y),
                    pixel(&f, x, y),
                    "star pixel ({x},{y}) dithered"
                );
            }
        }
    }
    assert!(stars > 0, "no star pixel found");
}

#[test]
fn output_is_an_exact_nearest_upscale() {
    let Some(mut r) = renderer(&full_scene(1.0, 60)) else {
        return;
    };
    let scale = 4;
    for n in [0u32, 33] {
        let f = frame(&mut r, n);
        for y in 0..OUT_H as usize {
            for x in 0..OUT_W as usize {
                let (bx, by) = (x / scale * scale, y / scale * scale);
                assert_eq!(pixel(&f, x, y), pixel(&f, bx, by), "frame {n} ({x},{y})");
            }
        }
    }
}

#[test]
fn breath_shifts_the_sprite_rows() {
    // Six rows in distinct colours; rows 2..=3 breathe by up to 2 px over a 1 s period.
    let json = format!(
        r##"{{
  "version": 0, "name": "breath", "seed": 1,
  "canvas": {{ "internal_w": 270, "internal_h": 480, "scale": 4, "fps": 60, "duration_s": 5 }},
  "palette": {PALETTE},
  "layers": [ {{ "type": "sprite_instance", "id": "s", "sprite": "s", "x": 10, "y": 100,
                 "breath": {{ "rows": [2, 3], "amplitude_px": 2, "period_s": 1.0 }} }} ],
  "sprites": [ {{ "id": "s", "legend": {{ "a": 2, "b": 3, "c": 4, "d": 5, "e": 7, "f": 9 }},
                  "grid": ["aaa", "bbb", "ccc", "ddd", "eee", "fff"] }} ]
}}"##
    );
    let Some(mut r) = renderer(&json) else { return };
    let pal: Vec<[u8; 3]> = serde_json_list(PALETTE).iter().map(|s| hex(s)).collect();
    // Grid row colours by palette index; the grid's top row is at internal y = 94.
    let rows = [2usize, 3, 4, 5, 7, 9];
    let at = |f: &[u8], grid_row: i32| pixel(f, 11 * 4, ((94 + grid_row) * 4) as usize);
    // (frame, shift k, expected source row for display rows 0..6), after the SEMANTICS.md rule:
    // the block moves up k, and the rows it vacated repeat its last row.
    let cases: [(u32, [usize; 6]); 3] = [
        (0, [0, 1, 2, 3, 4, 5]),  // k = 0
        (15, [0, 2, 3, 3, 4, 5]), // k = 1 at t = 0.25 s
        (30, [2, 3, 3, 3, 4, 5]), // k = 2 at t = 0.5 s
    ];
    for (n, expect) in cases {
        let f = frame(&mut r, n);
        for (disp, src) in expect.iter().enumerate() {
            assert_eq!(
                at(&f, disp as i32),
                pal[rows[*src]],
                "frame {n}, display row {disp}"
            );
        }
    }
}

#[test]
fn dithered_sky_is_static_between_frames() {
    let json = format!(
        r##"{{
  "version": 0, "name": "sky", "seed": 5,
  "canvas": {{ "internal_w": 270, "internal_h": 480, "scale": 4, "fps": 60, "duration_s": 5 }},
  "palette": {PALETTE},
  "layers": [ {{ "type": "sky_gradient", "id": "sky", "y0": 0, "y1": 480, "dither": "bayer4",
      "gradient": [{{"y": 0, "color": "#05060f"}}, {{"y": 480, "color": "#33447a"}}] }} ]
}}"##
    );
    let Some(mut r) = renderer(&json) else { return };
    let f0 = frame(&mut r, 0);
    let f1 = frame(&mut r, 1);
    assert!(f0 == f1, "static sky changed between frames 0 and 1");
    // Dithering really mixes two colours inside some row (where the gradient falls between entries).
    let mixed = (0..OUT_H as usize).step_by(4).any(|y| {
        let row: HashSet<[u8; 3]> = (0..OUT_W as usize).map(|x| pixel(&f0, x, y)).collect();
        row.len() >= 2
    });
    assert!(mixed, "expected at least one dithered row");
}

#[test]
fn render_frame_validates_its_arguments() {
    let Some(mut r) = renderer(&full_scene(5.0, 30)) else {
        return;
    };
    let mut small = vec![0u8; 16];
    assert_eq!(
        r.render_frame(0, &mut small).unwrap_err().code,
        "render.frame_size"
    );
    let mut buf = vec![0u8; FRAME_BYTES];
    assert_eq!(
        r.render_frame(150, &mut buf).unwrap_err().code,
        "render.frame_range"
    );
    let a = r.adapter();
    assert!(!a.name.is_empty() && !a.backend.is_empty());
}

#[test]
fn sink_error_stops_rendering_and_renderer_stays_usable() {
    let Some(mut r) = renderer(&full_scene(1.0, 60)) else {
        return;
    };
    let err = r
        .render_all(&mut |n, _| {
            if n == 3 {
                Err(zf_core::Issue::new("test.stop", "", "stop", "none"))
            } else {
                Ok(())
            }
        })
        .unwrap_err();
    assert_eq!(err[0].code, "test.stop");
    assert_eq!(frame_hashes(&mut r).len(), 60);
}

/// 10 s at 60 fps into a no-op sink. Run with
/// `cargo test -p zf-render --release --test render -- --ignored --nocapture`.
#[test]
#[ignore = "benchmark"]
fn bench_600_frames() {
    let Some(mut r) = renderer(&full_scene(10.0, 60)) else {
        return;
    };
    let adapter = r.adapter();
    let start = Instant::now();
    let mut count = 0u32;
    r.render_all(&mut |_, _| {
        count += 1;
        Ok(())
    })
    .expect("render_all");
    let secs = start.elapsed().as_secs_f64();
    eprintln!("BENCH {count} frames in {secs:.3} s on {adapter:?}");
    assert_eq!(count, 600);
    if let Some(max) = std::env::var("ZF_RENDER_BENCH_MAX_S")
        .ok()
        .and_then(|v| v.parse::<f64>().ok())
    {
        assert!(secs < max, "600 frames took {secs:.3} s, limit {max} s");
    }
}
