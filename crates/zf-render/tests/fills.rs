//! GPU render tests of painterly fills: a sprite painted with fills renders byte for byte like the
//! same cells written as a grid, lit (dome normals, rim, lit dither) and rigged, so lights, normals
//! and the rig treat painted cells exactly like hand-placed ones.

use zf_render::{FRAME_BYTES, Renderer};
use zf_scene::parse_str;

const PALETTE: &str = r##"["#05060f", "#1c2340", "#3a4a7a", "#6a7fb5", "#e8ecf5", "#c27a34", "#ffd27a", "#201010", "#2a5a2a", "#4a8a3a"]"##;

fn scene(sprite: &str) -> String {
    format!(
        r##"{{
  "version": 0, "name": "fills", "seed": 4,
  "canvas": {{ "internal_w": 270, "internal_h": 480, "scale": 4, "fps": 30, "duration_s": 6, "loop": true }},
  "palette": {PALETTE},
  "layers": [
    {{ "type": "sky_gradient", "id": "sky", "y0": 0, "y1": 480, "dither": "none",
       "gradient": [{{"y": 0, "color": 1}}, {{"y": 480, "color": 2}}] }},
    {{ "type": "sprite_instance", "id": "p", "sprite": "p", "x": 100, "y": 300, "lit": true,
       "normals": "dome", "rim": {{ "color": 6, "strength": 0.4 }}, "lit_dither": true,
       "motions": [{{ "type": "sway", "bone": "head", "amplitude_deg": 6, "period_s": 2 }}] }}
  ],
  "lights": [
    {{ "type": "ambient", "id": "a", "color": 4, "strength": 0.4 }},
    {{ "type": "directional", "id": "d", "dir": [-0.6, -0.6, 0.5], "color": 4, "strength": 0.5 }},
    {{ "type": "point", "id": "k", "x": 70, "y": 250, "color": 6, "radius": 200, "intensity": 3, "height_px": 20 }}
  ],
  "sprites": [{sprite}]
}}"##
    )
}

const PAINTED: &str = r#"{
    "id": "p", "legend": { ".": null, "e": 7 },
    "materials": { "skin": { "ramp": [1, 2, 3, 4] }, "leaf": { "ramp": [8, 9] } },
    "outline": { "color": 7 },
    "parts": [
      { "id": "body", "at": [0, 10], "size": [20, 16], "fills": [
          { "type": "rect", "material": "leaf", "at": [1, 0], "size": [18, 16], "radius": 3,
            "texture": { "pattern": "fabric", "scale": 2, "seed": 3, "amount": 0.6 } } ] },
      { "id": "head", "at": [4, 0], "z": 1, "size": [12, 12], "grid": [], "fills": [
          { "type": "ellipse", "material": "skin", "center": [6, 6], "radius": [5.5, 5.5] } ] }
    ],
    "bones": [ { "part": "body", "pivot": [10, 26] }, { "part": "head", "pivot": [10, 11], "parent": "body" } ]
}"#;

/// The same sprite with every part written out as a grid of palette indices.
fn as_grids() -> String {
    let sc = parse_str(&scene(PAINTED))
        .expect("painted scene parses")
        .data;
    let e = zf_sprite::expand(&sc.sprites[0], &sc.palette).expect("expands");
    let key = |c: Option<u32>| c.map_or('.', |i| char::from(b'a' + i as u8));
    let mut parts = Vec::new();
    for (p, at, z) in [("body", [0, 10], 0), ("head", [4, 0], 1)] {
        let ep = e.parts.iter().find(|x| x.id == p).unwrap();
        let rows: Vec<String> = (0..ep.height)
            .map(|y| {
                let r: String = (0..ep.width)
                    .map(|x| key(ep.cells[y * ep.width + x]))
                    .collect();
                format!("\"{r}\"")
            })
            .collect();
        parts.push(format!(
            r#"{{ "id": "{p}", "at": [{}, {}], "z": {z}, "grid": [{}] }}"#,
            at[0],
            at[1],
            rows.join(", ")
        ));
    }
    let legend: Vec<String> = std::iter::once("\".\": null".to_string())
        .chain((0..10).map(|i| format!("\"{}\": {i}", char::from(b'a' + i as u8))))
        .collect();
    format!(
        r#"{{ "id": "p", "legend": {{ {} }}, "outline": {{ "color": 7 }}, "parts": [{}],
            "bones": [ {{ "part": "body", "pivot": [10, 26] }}, {{ "part": "head", "pivot": [10, 11], "parent": "body" }} ] }}"#,
        legend.join(", "),
        parts.join(", ")
    )
}

fn frames(json: &str, n: &[u32]) -> Option<Vec<Vec<u8>>> {
    let sc = parse_str(json).expect("scene parses").data;
    zf_scene::validate(&sc).expect("valid scene");
    let mut r = match Renderer::new(&sc) {
        Ok(r) => r,
        Err(i) if i.iter().any(|i| i.code == "render.no_adapter") => {
            eprintln!("skipping: no GPU adapter");
            return None;
        }
        Err(i) => panic!("{i:?}"),
    };
    Some(
        n.iter()
            .map(|&f| {
                let mut out = vec![0u8; FRAME_BYTES];
                r.render_frame(f, &mut out).expect("renders");
                out
            })
            .collect(),
    )
}

#[test]
fn painted_sprite_renders_like_the_same_cells_as_a_grid_lit_and_rigged() {
    let at = [0, 15, 30, 45];
    let Some(painted) = frames(&scene(PAINTED), &at) else {
        return;
    };
    let grid = frames(&scene(&as_grids()), &at).expect("adapter");
    for (i, (a, b)) in painted.iter().zip(&grid).enumerate() {
        assert!(a == b, "frame {} differs", at[i]);
    }
    assert!(painted[0] != painted[1], "the head sways");
}
