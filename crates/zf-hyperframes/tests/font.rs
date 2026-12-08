//! The bundled overlay font (Pixelify Sans) has a glyph for every character Spanish and English
//! hooks and captions use, so the browser never falls back to another font for one of them.

use std::path::PathBuf;

fn font() -> Vec<u8> {
    let p = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../assets/fonts/PixelifySans.ttf");
    std::fs::read(p).unwrap()
}

fn u16_at(d: &[u8], o: usize) -> u16 {
    u16::from_be_bytes([d[o], d[o + 1]])
}

fn u32_at(d: &[u8], o: usize) -> u32 {
    u32::from_be_bytes([d[o], d[o + 1], d[o + 2], d[o + 3]])
}

/// Glyph id of `c` from the font's Unicode BMP cmap subtable (format 4), 0 when it has none.
fn glyph(d: &[u8], c: char) -> u16 {
    let c = u32::from(c);
    assert!(c <= 0xFFFF, "outside the BMP");
    let tables = u16_at(d, 4) as usize;
    let cmap = (0..tables)
        .map(|i| 12 + 16 * i)
        .find(|&r| &d[r..r + 4] == b"cmap")
        .map(|r| u32_at(d, r + 8) as usize)
        .expect("font has a cmap");
    let subtables = u16_at(d, cmap + 2) as usize;
    let sub = (0..subtables)
        .map(|i| cmap + 4 + 8 * i)
        .find(|&r| {
            let (platform, encoding) = (u16_at(d, r), u16_at(d, r + 2));
            platform == 3 && encoding == 1
        })
        .map(|r| cmap + u32_at(d, r + 4) as usize)
        .expect("font has a Windows Unicode BMP cmap");
    assert_eq!(u16_at(d, sub), 4, "format 4 subtable");
    let segs = u16_at(d, sub + 6) as usize / 2;
    let ends = sub + 14;
    let starts = ends + 2 * segs + 2;
    let deltas = starts + 2 * segs;
    let ranges = deltas + 2 * segs;
    for i in 0..segs {
        if c > u32::from(u16_at(d, ends + 2 * i)) {
            continue;
        }
        let start = u32::from(u16_at(d, starts + 2 * i));
        if c < start {
            return 0;
        }
        let delta = u16_at(d, deltas + 2 * i);
        let range = u16_at(d, ranges + 2 * i) as usize;
        if range == 0 {
            return (c as u16).wrapping_add(delta);
        }
        let at = ranges + 2 * i + range + 2 * (c - start) as usize;
        let g = u16_at(d, at);
        return if g == 0 { 0 } else { g.wrapping_add(delta) };
    }
    0
}

#[test]
fn every_character_of_spanish_and_english_copy_has_a_glyph() {
    let d = font();
    let sample = "¿Cuánto llevas sin parpadear? ¡Mírame… «ahora» — “ya” ‘sí’! \
                  Él, ñandú, pingüino: ÁÉÍÓÚÑÜ áéíóúñü. It’s “done” – isn’t it? (1/2) 100% #ok";
    let missing: Vec<String> = sample
        .chars()
        .filter(|c| *c != ' ' && glyph(&d, *c) == 0)
        .map(|c| format!("{c} U+{:04X}", u32::from(c)))
        .collect();
    assert!(missing.is_empty(), "no glyph for {missing:?}");
    // The ellipsis is its own glyph, not three periods.
    assert_ne!(glyph(&d, '…'), glyph(&d, '.'));
    // The parser does report missing glyphs.
    assert_eq!(glyph(&d, '☃'), 0);
}
