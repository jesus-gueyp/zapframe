//! Pins the expansion of every sprite in `examples/scenes`: the renderer, the rig and the sprite
//! tools all draw from [`zf_sprite::expand`], so an unchanged expansion means the existing scenes
//! render exactly as before. Regenerate the table only for an intended change of the output:
//! `ZF_PIN_PRINT=1 cargo test -p zf-sprite --test examples_pin -- --nocapture`.

use std::fmt::Write as _;
use std::path::{Path, PathBuf};
use zf_sprite::{Expanded, Sprite, expand};

/// `<scene file>#<sprite id> <digest>`, sorted.
const PINNED: &str = include_str!("examples_pin.txt");

fn scenes(dir: &Path, out: &mut Vec<PathBuf>) {
    let mut entries: Vec<PathBuf> = std::fs::read_dir(dir)
        .expect("examples dir")
        .map(|e| e.expect("entry").path())
        .collect();
    entries.sort();
    for p in entries {
        if p.is_dir() {
            scenes(&p, out);
        } else if p.extension().is_some_and(|e| e == "json") {
            out.push(p);
        }
    }
}

/// FNV-1a over the canonical text of the fields the renderer and the rig read.
fn digest(e: &Expanded) -> String {
    let mut s = format!(
        "{}x{} pad {} outline {:?}\n{:?}\n{:?}\n{:?}\n{:?}\n{:?}\n",
        e.width, e.height, e.pad, e.outline, e.cells, e.group_of, e.groups, e.anchors, e.is_detail
    );
    for p in &e.parts {
        let _ = writeln!(
            s,
            "part {} {} {} {} {}x{} {:?} {:?}",
            p.id, p.x, p.y, p.z, p.width, p.height, p.cells, p.group_of
        );
        for v in &p.variants {
            let _ = writeln!(
                s,
                " variant {} {} {} {}x{} {:?} {:?}",
                v.id, v.x, v.y, v.width, v.height, v.cells, v.group_of
            );
        }
    }
    let h = s.bytes().fold(0xcbf2_9ce4_8422_2325u64, |h, b| {
        (h ^ u64::from(b)).wrapping_mul(0x0100_0000_01b3)
    });
    format!("{h:016x}")
}

#[test]
fn example_sprites_expand_exactly_as_pinned() {
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../examples");
    let mut files = Vec::new();
    scenes(&root, &mut files);
    let mut lines = Vec::new();
    for f in files {
        let text = std::fs::read_to_string(&f).expect("read scene");
        let Ok(v) = serde_json::from_str::<serde_json::Value>(&text) else {
            continue;
        };
        let (Some(sprites), Some(palette)) = (v.get("sprites"), v.get("palette")) else {
            continue;
        };
        let palette: Vec<String> = serde_json::from_value(palette.clone()).expect("palette");
        let name = f
            .strip_prefix(&root)
            .expect("under examples")
            .to_string_lossy()
            .replace('\\', "/");
        for sp in sprites.as_array().expect("sprites array") {
            let sp: Sprite = serde_json::from_value(sp.clone()).expect("sprite parses");
            let e = expand(&sp, &palette).expect("example sprite expands");
            lines.push(format!("{name}#{} {}", sp.id, digest(&e)));
        }
    }
    lines.sort();
    let got = lines.join("\n");
    if std::env::var_os("ZF_PIN_PRINT").is_some() {
        println!("{got}");
    }
    let pinned: Vec<&str> = PINNED.lines().filter(|l| !l.is_empty()).collect();
    let mut want: Vec<&str> = pinned.clone();
    want.sort_unstable();
    // New example scenes may add sprites; every pinned one must still expand identically.
    for line in want {
        assert!(
            lines.iter().any(|l| l == line),
            "expansion changed or sprite missing: {line}\nnow:\n{got}"
        );
    }
}
