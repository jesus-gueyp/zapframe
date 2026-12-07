//! GPU render tests of the bone rig: a static or zero-amplitude rig renders exactly like the same
//! sprite without bones (lit, with breath, outline and rim), and motion changes the picture on a
//! loop that repeats.

use zf_render::{FRAME_BYTES, Renderer};
use zf_scene::parse_str;

/// A lit scene with a two-part sprite (outline, breath, dome or bevel normals, rim). `bones` and
/// `motions` are spliced in as JSON fragments.
fn scene(normals: &str, bones: &str, motions: &str) -> String {
    format!(
        r##"{{
  "version": 0, "name": "rig", "seed": 4,
  "canvas": {{ "internal_w": 270, "internal_h": 480, "scale": 4, "fps": 30, "duration_s": 4, "loop": true }},
  "palette": ["#05060f", "#1c2340", "#3a4a7a", "#6a7fb5", "#e8ecf5", "#c27a34", "#ffd27a", "#201010"],
  "layers": [
    {{ "type": "sky_gradient", "id": "sky", "y0": 0, "y1": 480, "dither": "none",
       "gradient": [{{"y": 0, "color": 1}}, {{"y": 480, "color": 2}}] }},
    {{ "type": "sprite_instance", "id": "p", "sprite": "p", "x": 100, "y": 300, "lit": true,
       "normals": "{normals}", "rim": {{ "color": 6, "strength": 0.4 }},
       "breath": {{ "rows": [0, 9], "amplitude_px": 1, "period_s": 2 }}{motions} }}
  ],
  "lights": [
    {{ "type": "ambient", "id": "a", "color": 4, "strength": 0.4 }},
    {{ "type": "point", "id": "k", "x": 70, "y": 250, "color": 6, "radius": 200, "intensity": 3, "height_px": 20 }}
  ],
  "sprites": [{{
    "id": "p", "legend": {{ ".": null, "a": 3, "b": 4, "c": 5 }},
    "outline": {{ "color": 7 }}, "occludes_light": true,
    "parts": [
      {{ "id": "body", "at": [0, 4], "grid": ["..aaaaaa", ".aaaaaaa", "aaaabbaa", "aaaaaaaa", "aaaaaaaa", ".aaaaaa."] }},
      {{ "id": "tail", "at": [8, 8], "grid": ["cccccc", "cccccc"] }},
      {{ "id": "head", "at": [2, 0], "grid": ["bbbb", "bbbb", ".bb."] }}
    ]{bones}
  }}]
}}"##
    )
}

const BONES: &str = r#", "bones": [
      { "part": "body", "pivot": [4, 10] },
      { "part": "head", "pivot": [4, 4], "parent": "body" },
      { "part": "tail", "pivot": [8, 9], "parent": "body" }
    ]"#;

fn frames(json: &str, n: u32) -> Option<Vec<Vec<u8>>> {
    let sc = parse_str(json).expect("scene parses").data;
    let mut r = match Renderer::new(&sc) {
        Ok(r) => r,
        Err(i) if i.iter().any(|i| i.code == "render.no_adapter") => {
            eprintln!("skipping: no GPU adapter");
            return None;
        }
        Err(i) => panic!("{i:?}"),
    };
    Some(
        (0..n)
            .map(|f| {
                let mut out = vec![0u8; FRAME_BYTES];
                r.render_frame(f, &mut out).expect("renders");
                out
            })
            .collect(),
    )
}

#[test]
fn a_rig_with_no_motion_or_zero_amplitude_renders_like_no_rig() {
    let zero = r#", "motions": [
      { "type": "sway", "bone": "tail", "amplitude_deg": 0, "period_s": 2 },
      { "type": "bob", "bone": "head", "amplitude_px": 0, "period_s": 2 },
      { "type": "twitch", "bone": "head", "amplitude_deg": 0, "every_s": 1, "duration_s": 0.2, "seed": 1 },
      { "type": "weight_shift", "body": "body", "head": "head", "amplitude_px": 0, "period_s": 2, "counter_deg": 0 }
    ]"#;
    for normals in ["flat", "bevel", "dome"] {
        let Some(plain) = frames(&scene(normals, "", ""), 12) else {
            return;
        };
        let bones_only = frames(&scene(normals, BONES, ""), 12).unwrap();
        let zeroed = frames(&scene(normals, BONES, zero), 12).unwrap();
        for f in 0..12 {
            assert!(
                plain[f] == bones_only[f],
                "bones without motion differ ({normals}, frame {f})"
            );
            assert!(
                plain[f] == zeroed[f],
                "zero-amplitude rig differs ({normals}, frame {f})"
            );
        }
    }
}

#[test]
fn a_moving_rig_changes_the_picture_deterministically_and_loops() {
    let moving = r#", "motions": [
      { "type": "sway", "bone": "tail", "amplitude_deg": 20, "period_s": 2 },
      { "type": "sway", "bone": "head", "amplitude_deg": 10, "period_s": 4 }
    ]"#;
    let Some(a) = frames(&scene("bevel", BONES, moving), 64) else {
        return;
    };
    let b = frames(&scene("bevel", BONES, moving), 64).unwrap();
    let still = frames(&scene("bevel", BONES, ""), 64).unwrap();
    assert!(a == b, "two renders of the same scene differ");
    assert!(a[20] != still[20], "the sway moved nothing");
    assert!(a[7] != a[22], "the pose does not change over time");
    // 4 s at 30 fps: the sway periods (2 s and 4 s) divide the clip, so frame 60 repeats frame 0 and
    // the clip's last frame flows into its first.
    assert!(a[0] == a[60], "frame 0 differs from one period later");
}

/// The test sprite with a `closed` head variant (the middle row turns from `b` to `c`) and an
/// instance variant track blinking from 1 s to 2 s.
fn blink(track: &str) -> String {
    scene("flat", BONES, "")
        .replace(
            r#"{ "id": "head", "at": [2, 0], "grid": ["bbbb", "bbbb", ".bb."] }"#,
            r#"{ "id": "head", "at": [2, 0], "grid": ["bbbb", "bbbb", ".bb."],
               "variants": [{ "id": "closed", "grid": ["bbbb", "cccc", ".bb."] }] }"#,
        )
        .replace(
            r#""breath": "#,
            &format!(r#""variant_tracks": [{track}], "breath": "#),
        )
}

const BLINK_TRACK: &str = r#"{ "part": "head", "keys": [
    { "t": 1.0, "variant": "closed" }, { "t": 2.0, "variant": null }
]}"#;

#[test]
fn a_variant_track_switches_the_drawn_part_at_its_frames() {
    // 30 fps: the blink is frames 30..60 of a 120-frame loop (the breath moves every frame, so
    // each frame is compared with the same frame of the scene without a track).
    let Some(a) = frames(&blink(BLINK_TRACK), 120) else {
        return;
    };
    let plain = frames(&blink(""), 120).unwrap();
    for f in 0..120 {
        let blinking = (30..60).contains(&f);
        assert_eq!(a[f] != plain[f], blinking, "frame {f}");
    }
}

#[test]
fn a_variant_track_without_a_bone_still_switches_and_unused_variants_change_nothing() {
    // Without `bones` the head has no bone: it still blinks.
    let no_bones = blink(BLINK_TRACK).replace(BONES, "");
    let no_bones_plain = blink("").replace(BONES, "");
    let Some(a) = frames(&no_bones, 120) else {
        return;
    };
    let plain = frames(&no_bones_plain, 120).unwrap();
    for f in [0, 29, 30, 45, 59, 60, 119] {
        assert_eq!(a[f] != plain[f], (30..60).contains(&f), "frame {f}");
    }
    // A sprite whose variants nobody switches renders exactly like the same one without them.
    let without = scene("flat", BONES, "");
    let x = frames(&without, 8).unwrap();
    let y = frames(&blink(""), 8).unwrap();
    assert!(x == y);
}
