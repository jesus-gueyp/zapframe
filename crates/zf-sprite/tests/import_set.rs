//! `import_set`: several images imported as one set sharing legend, materials and outline.

use zf_sprite::{Background, Image, ImportOptions, OutlineChoice, import, import_set};

const PALETTE: [&str; 6] = [
    "#101018", "#c03030", "#f08080", "#1c3c9c", "#f0f0f0", "#e0c030",
];

fn hex(p: &str) -> [u8; 4] {
    let v = u32::from_str_radix(&p[1..], 16).unwrap();
    [(v >> 16) as u8, (v >> 8) as u8, v as u8, 255]
}

/// A `w x h` block of `fill` with an optional `dot` colour in the middle, transparent around.
fn block(w: usize, h: usize, fill: &str, dot: Option<&str>) -> Image {
    let (cw, ch) = (w + 4, h + 4);
    let mut rgba = vec![[0, 0, 0, 0]; cw * ch];
    for y in 2..2 + h {
        for x in 2..2 + w {
            rgba[y * cw + x] = hex(fill);
        }
    }
    if let Some(d) = dot {
        for y in h / 2..h / 2 + 3 {
            for x in w / 2..w / 2 + 3 {
                rgba[(y + 2) * cw + x + 2] = hex(d);
            }
        }
    }
    Image {
        width: cw,
        height: ch,
        rgba,
    }
}

fn opts(materials: bool) -> ImportOptions {
    ImportOptions {
        id: "x".into(),
        height: 10,
        background: Background::Auto,
        outline: OutlineChoice::Auto,
        materials,
        colors: None,
        flip: false,
    }
}

fn pal() -> Vec<String> {
    PALETTE.iter().map(|s| (*s).to_string()).collect()
}

#[test]
fn poses_share_one_legend_materials_and_outline() {
    let a = block(10, 10, "#c03030", None);
    let b = block(10, 10, "#c03030", Some("#e0c030"));
    let c = block(10, 10, "#1c3c9c", None);
    for materials in [false, true] {
        let set = import_set(
            &[
                ("a".into(), &a, 10),
                ("b".into(), &b, 10),
                ("c".into(), &c, 10),
            ],
            &pal(),
            &opts(materials),
        )
        .unwrap();
        assert_eq!(set.len(), 3);
        let ids: Vec<&str> = set.iter().map(|r| r.sprite.id.as_str()).collect();
        assert_eq!(ids, ["a", "b", "c"]);
        for r in &set[1..] {
            assert_eq!(r.sprite.legend, set[0].sprite.legend);
            assert_eq!(r.sprite.materials, set[0].sprite.materials);
            assert_eq!(r.sprite.outline, set[0].sprite.outline);
        }
        // The legend lists every colour of the set (red, yellow, blue), though `a` uses one.
        let colours = set[0]
            .sprite
            .legend
            .values()
            .filter(|v| v.is_some())
            .count();
        assert_eq!(colours, 3, "{:?}", set[0].sprite.legend);
        assert!(set[0].sprite.outline.is_some());
        // What a pose draws is unchanged: `a` is solid.
        assert!(set[0].colors.len() == 1 && set[1].colors.len() == 2);
    }
}

#[test]
fn a_single_image_set_matches_plain_import() {
    let a = block(10, 10, "#c03030", Some("#e0c030"));
    for materials in [false, true] {
        let one = import(&a, &pal(), &opts(materials)).unwrap();
        let set = import_set(&[("x".into(), &a, 10)], &pal(), &opts(materials)).unwrap();
        assert_eq!(set[0].sprite, one.sprite);
        assert_eq!(set[0].expanded, one.expanded);
    }
}
