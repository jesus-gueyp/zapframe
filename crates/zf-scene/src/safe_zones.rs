//! Where the TikTok, Instagram Reels, YouTube Shorts and Facebook Reels apps draw their UI over a
//! 1080x1920 vertical video, and an estimate of the box an overlay's text takes, so `validate` can
//! warn when text may be covered and the draft preview can show the zones as guides.
//!
//! Every network publishes these numbers for ads only; the organic UI has the same bars and rails
//! (ads add a call-to-action button), so the ad numbers are the conservative choice. Checked on
//! 2026-12-06; see "Safe zones" in docs/scene-semantics.md for the sources and the choices made
//! where they disagree.

use crate::model::Overlay;

/// A rectangle in 1080x1920 output pixels, `x0,y0` inclusive to `x1,y1` exclusive.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Rect {
    pub x0: f64,
    pub y0: f64,
    pub x1: f64,
    pub y1: f64,
}

impl Rect {
    const fn new(x0: f64, y0: f64, x1: f64, y1: f64) -> Rect {
        Rect { x0, y0, x1, y1 }
    }

    /// Whether the two rectangles share any area (touching edges do not count).
    pub fn overlaps(&self, o: &Rect) -> bool {
        self.x0 < o.x1 && o.x0 < self.x1 && self.y0 < o.y1 && o.y0 < self.y1
    }
}

/// One region an app's UI may draw over.
#[derive(Debug, Clone, Copy)]
pub struct Covered {
    pub rect: Rect,
    /// What sits there, e.g. "bottom bar".
    pub what: &'static str,
}

/// The UI zones of one network.
#[derive(Debug, Clone, Copy)]
pub struct SafeZone {
    /// Stable id: `tiktok`, `instagram_reels`, `youtube_shorts`, `facebook_reels`.
    pub id: &'static str,
    pub name: &'static str,
    pub covered: &'static [Covered],
    /// The primary source of the numbers.
    pub source: &'static str,
    /// When the numbers were checked against the source.
    pub checked: &'static str,
}

const fn c(x0: f64, y0: f64, x1: f64, y1: f64, what: &'static str) -> Covered {
    Covered {
        rect: Rect::new(x0, y0, x1, y1),
        what,
    }
}

/// Meta publishes one Reels spec for Instagram and Facebook: top 14 %, bottom 35 %, sides 6 %; the
/// right side is widened to 120 px because the real button column is wider than 6 %.
const META: [Covered; 4] = [
    c(0.0, 0.0, 1080.0, 269.0, "top bar"),
    c(0.0, 1248.0, 1080.0, 1920.0, "caption and buttons"),
    c(0.0, 0.0, 65.0, 1920.0, "left margin"),
    c(960.0, 0.0, 1080.0, 1920.0, "right buttons"),
];

pub const SAFE_ZONES: [SafeZone; 4] = [
    SafeZone {
        id: "tiktok",
        name: "TikTok",
        covered: &[
            c(0.0, 0.0, 1080.0, 240.0, "top tabs"),
            c(0.0, 1260.0, 1080.0, 1920.0, "caption and music"),
            c(780.0, 840.0, 1080.0, 1260.0, "right buttons"),
            c(0.0, 0.0, 120.0, 1920.0, "left margin"),
            c(960.0, 0.0, 1080.0, 1920.0, "right margin"),
        ],
        source: "https://ads.tiktok.com/help/article/tiktok-auction-in-feed-ads",
        checked: "2026-12-06",
    },
    SafeZone {
        id: "instagram_reels",
        name: "Instagram Reels",
        covered: &META,
        source: "https://www.facebook.com/business/ads-guide/update/image/instagram-reels",
        checked: "2026-12-06",
    },
    SafeZone {
        id: "youtube_shorts",
        name: "YouTube Shorts",
        covered: &[
            c(0.0, 0.0, 1080.0, 288.0, "top bar"),
            c(0.0, 1248.0, 1080.0, 1920.0, "title and channel"),
            c(888.0, 0.0, 1080.0, 1920.0, "right buttons"),
            c(0.0, 0.0, 48.0, 1920.0, "left margin"),
        ],
        source: "https://services.google.com/fh/files/misc/universalsafezones-youtube.pdf",
        checked: "2026-12-06",
    },
    SafeZone {
        id: "facebook_reels",
        name: "Facebook Reels",
        covered: &META,
        source: "https://developers.facebook.com/documentation/ads-commerce/marketing-api/creative/reels-ads",
        checked: "2026-12-06",
    },
];

/// The area free on all four networks (the simplest rectangle inside every safe area).
pub const COMMON_SAFE: Rect = Rect::new(120.0, 288.0, 780.0, 1248.0);

/// Average glyph advance of the bundled pixel font, as a fraction of the font size (measured on
/// Pixelify Sans; bold is a little wider).
const ADVANCE_EM: f64 = 0.52;
const ADVANCE_BOLD_EM: f64 = 0.56;
/// Text column width (120 px margins).
const COLUMN_PX: f64 = 840.0;

/// Greedy word wrap with an estimated advance; returns (widest line, line count) in px and lines.
fn wrap(text: &str, size: f64, advance_em: f64, max_w: f64) -> (f64, u32) {
    let adv = size * advance_em;
    let (mut widest, mut lines, mut line) = (0.0_f64, 1, 0.0_f64);
    for word in text.split_whitespace() {
        let w = word.chars().count() as f64 * adv;
        let with = if line == 0.0 { w } else { line + adv + w };
        if with > max_w && line > 0.0 {
            widest = widest.max(line);
            lines += 1;
            line = w.min(max_w);
            // A word longer than the column breaks over several lines.
            lines += (w / max_w).ceil() as u32 - 1;
        } else {
            line = with.min(max_w);
            lines += if with > max_w {
                (with / max_w).ceil() as u32 - 1
            } else {
                0
            };
        }
    }
    (widest.max(line), lines)
}

/// Estimated box of an overlay's visible text (hook: with its backing box), centred on x 540.
pub fn overlay_box(o: &Overlay) -> Rect {
    let (text, size, y, advance, line_h, pad_x, pad_y) = match o {
        Overlay::Text(t) => (
            &t.text,
            f64::from(t.size_px),
            t.y_px,
            ADVANCE_EM,
            1.25,
            0.0,
            0.0,
        ),
        Overlay::Hook(h) => {
            let s = f64::from(h.size_px);
            (&h.text, s, h.y_px, ADVANCE_BOLD_EM, 1.15, 0.4 * s, 0.2 * s)
        }
    };
    let (w, lines) = wrap(text, size, advance, COLUMN_PX - 2.0 * pad_x);
    let w = w + 2.0 * pad_x;
    let h = f64::from(lines) * size * line_h + 2.0 * pad_y;
    Rect::new(540.0 - w / 2.0, y - h / 2.0, 540.0 + w / 2.0, y + h / 2.0)
}

/// The zones of every network the overlay's text may fall in.
pub fn covered_by(o: &Overlay) -> Vec<(&'static SafeZone, &'static Covered)> {
    let b = overlay_box(o);
    let mut hits = Vec::new();
    for z in &SAFE_ZONES {
        if let Some(c) = z.covered.iter().find(|c| c.rect.overlaps(&b)) {
            hits.push((z, c));
        }
    }
    hits
}

#[cfg(test)]
mod tests {
    use super::*;

    fn text(t: &str, y: f64, size: u32) -> Overlay {
        serde_json::from_value(serde_json::json!({
            "type": "text", "id": "a", "text": t, "y_px": y, "size_px": size,
            "color": "#ffffff", "start_s": 0, "end_s": 1
        }))
        .unwrap()
    }

    #[test]
    fn short_text_in_the_middle_is_clear_everywhere() {
        assert!(covered_by(&text("Hola", 700.0, 48)).is_empty());
    }

    #[test]
    fn text_low_on_screen_hits_every_network() {
        let ids: Vec<_> = covered_by(&text("Hola", 1450.0, 48))
            .iter()
            .map(|(z, _)| z.id)
            .collect();
        assert_eq!(
            ids,
            [
                "tiktok",
                "instagram_reels",
                "youtube_shorts",
                "facebook_reels"
            ]
        );
    }

    #[test]
    fn wide_text_beside_the_tiktok_rail_hits_tiktok_only() {
        // Two lines about 674 px wide at y 1000: past x 780 (TikTok rail), short of x 888 (YouTube).
        let o = text(
            "una frase bastante larga que llena la columna entera",
            1000.0,
            72,
        );
        let b = overlay_box(&o);
        assert!(b.x1 > 780.0 && b.x1 < 888.0, "{b:?}");
        let ids: Vec<_> = covered_by(&o).iter().map(|(z, _)| z.id).collect();
        assert_eq!(ids, ["tiktok"]);
        assert_eq!(covered_by(&o)[0].1.what, "right buttons");
    }

    #[test]
    fn wrap_counts_lines() {
        assert_eq!(wrap("aa bb", 10.0, 0.5, 100.0), (25.0, 1));
        assert_eq!(wrap("aaaa bbbb", 10.0, 0.5, 30.0), (20.0, 2));
    }

    #[test]
    fn common_safe_area_is_inside_every_safe_area() {
        for z in &SAFE_ZONES {
            assert!(
                z.covered.iter().all(|c| !c.rect.overlaps(&COMMON_SAFE)),
                "{}",
                z.id
            );
        }
    }
}
