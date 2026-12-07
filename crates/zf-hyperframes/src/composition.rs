//! The HyperFrames project: one self-contained `index.html` plus its font and GSAP copy.

use zf_scene::safe_zones::{COMMON_SAFE, SAFE_ZONES};
use zf_scene::{Entrance, HookOverlay, Overlay, Scene, TextOverlay};

/// Fade in and out, in seconds.
pub(crate) const FADE_S: f64 = 0.15;
/// Output size; the composition is always portrait 1080x1920.
const W: u32 = 1080;
const H: u32 = 1920;
/// Text column: 120 px side margins.
const MARGIN_PX: u32 = 120;

pub(crate) const FONT_FILE: &str = "PixelifySans.ttf";
pub(crate) const FONT: &[u8] = include_bytes!("../../../assets/fonts/PixelifySans.ttf");
pub(crate) const FONT_LICENSE: &[u8] = include_bytes!("../../../assets/fonts/OFL.txt");
pub(crate) const GSAP: &str = include_str!("../assets/gsap.min.js");

fn escape(s: &str) -> String {
    s.replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
        .replace('"', "&quot;")
}

fn num(x: f64) -> String {
    // Shortest round-trip form; stable across runs.
    format!("{x}")
}

fn text_div(i: usize, t: &TextOverlay) -> String {
    let shadow = if t.shadow {
        let s = f64::from(t.size_px);
        format!(
            " text-shadow: 0 {}px {}px rgba(0,0,0,0.6);",
            num((s * 0.06).round()),
            num((s * 0.25).round())
        )
    } else {
        String::new()
    };
    // Centre the block on y_px: top = y_px, then pull up by half of its own height.
    format!(
        "      <div id=\"ov{i}\" class=\"ov\" data-overlay-id=\"{id}\" style=\"top: {y}px; font-size: {size}px; color: {color};{shadow}\">{text}</div>\n",
        id = escape(&t.id),
        y = num(t.y_px),
        size = t.size_px,
        color = escape(&t.color),
        text = escape(&t.text),
    )
}

/// What a composition holds besides the scene's text overlays.
pub(crate) struct Layout<'a> {
    /// `data-composition-id` and the `window.__timelines` key.
    pub id: &'a str,
    /// The pixel layer as a video clip under the text (draft preview); `None` renders the text on
    /// a transparent page (overlay render).
    pub video: Option<&'a str>,
    /// Scene-time window shown; overlay times are shifted by `start_s` and clipped to it.
    pub start_s: f64,
    pub end_s: f64,
    /// Composition frame rate.
    pub fps: u32,
    /// Overrides every hook's entrance (draft variants that compare hooks).
    pub entrance: Option<Entrance>,
    /// Show the app UI zones of each network as guides (draft preview only).
    pub zones: bool,
    /// Path from the composition file to the project root ("" or "../"), for its assets.
    pub root: &'a str,
}

impl Layout<'_> {
    /// The transparent overlay composition over the whole clip.
    pub(crate) fn overlay(scene: &Scene) -> Layout<'static> {
        Layout {
            id: "overlay",
            video: None,
            start_s: 0.0,
            end_s: scene.canvas.duration_s,
            fps: scene.canvas.fps,
            entrance: None,
            zones: false,
            root: "",
        }
    }
}

/// An overlay's place on the composition timeline.
struct Span {
    /// Composition time it becomes visible (0 when the window cuts its start).
    start: f64,
    /// Composition time it is gone.
    end: f64,
    /// Whether its own start / end lie inside the window (else the edge is hard).
    own_start: bool,
    own_end: bool,
    /// Fade length: `FADE_S`, at most half the overlay.
    fade: f64,
}

/// Where scene time `start_s..end_s` lands in the window, or `None` when it is not visible there.
fn span(start_s: f64, end_s: f64, l: &Layout<'_>) -> Option<Span> {
    let (s, e) = (start_s.max(l.start_s), end_s.min(l.end_s));
    (e > s).then(|| Span {
        start: s - l.start_s,
        end: e - l.start_s,
        own_start: start_s >= l.start_s,
        own_end: end_s <= l.end_s,
        // Short overlays fade over at most half their length.
        fade: FADE_S.min((end_s - start_s) / 2.0),
    })
}

/// Fade-out (or hard hide when the window cuts it) of `#ov{i}`.
fn exit(i: usize, sp: &Span) -> String {
    if sp.own_end {
        format!(
            "      tl.to('#ov{i}', {{ opacity: 0, duration: {}, ease: 'none' }}, {});\n",
            num(sp.fade),
            num(sp.end - sp.fade)
        )
    } else {
        format!(
            "      tl.set('#ov{i}', {{ opacity: 0 }}, {});\n",
            num(sp.end)
        )
    }
}

/// GSAP tweens for one text overlay inside the window, or `None` when it is not visible there.
/// A fade is kept only at an edge the overlay itself has; an edge cut by the window is hard.
fn tweens(i: usize, t: &TextOverlay, l: &Layout<'_>) -> Option<String> {
    let sp = span(t.start_s, t.end_s, l)?;
    let (start, fade) = (sp.start, sp.fade);
    let op = num(t.opacity);
    let mut out = if sp.own_start {
        format!(
            "      tl.fromTo('#ov{i}', {{ opacity: 0 }}, {{ opacity: {op}, duration: {fade}, ease: 'none' }}, {start});\n",
            fade = num(fade),
            start = num(start),
        )
    } else {
        format!(
            "      tl.set('#ov{i}', {{ opacity: {op} }}, {});\n",
            num(start)
        )
    };
    out.push_str(&exit(i, &sp));
    Some(out)
}

/// `rgba()` of a `#rrggbb` colour.
fn rgba(hex: &str, alpha: f64) -> String {
    let h = hex.trim_start_matches('#');
    let c = |k: usize| u8::from_str_radix(h.get(k..k + 2).unwrap_or("00"), 16).unwrap_or(0);
    format!("rgba({}, {}, {}, {})", c(0), c(2), c(4), num(alpha))
}

/// Hard pixel outline as 16 unblurred text shadows around the glyphs.
fn outline(size_px: u32, color: &str) -> String {
    let w = (f64::from(size_px) * 0.06).round().max(2.0);
    let h = (w / 2.0).round();
    let mut parts = Vec::new();
    for (dx, dy) in [
        (w, 0.0),
        (-w, 0.0),
        (0.0, w),
        (0.0, -w),
        (w, w),
        (w, -w),
        (-w, w),
        (-w, -w),
        (w, h),
        (w, -h),
        (-w, h),
        (-w, -h),
        (h, w),
        (h, -w),
        (-h, w),
        (-h, -w),
    ] {
        parts.push(format!("{}px {}px 0 {}", num(dx), num(dy), escape(color)));
    }
    parts.join(", ")
}

/// Letters of a typewriter hook, one span each (`.ch`), hidden until typed.
fn letters(text: &str) -> String {
    text.chars()
        .map(|c| format!("<span class=\"ch\">{}</span>", escape(&c.to_string())))
        .collect()
}

fn hook_div(i: usize, h: &HookOverlay, entrance: Entrance) -> String {
    let backing = h
        .backing
        .as_deref()
        .map_or("transparent".to_string(), |b| rgba(b, h.backing_opacity));
    let text = if entrance == Entrance::Typewriter {
        letters(&h.text)
    } else {
        escape(&h.text)
    };
    format!(
        "      <div id=\"ov{i}\" class=\"ov hk\" data-overlay-id=\"{id}\" data-entrance=\"{ent}\" style=\"top: {y}px; font-size: {size}px; color: {color};\"><span class=\"hk-box\" style=\"background: {backing}; text-shadow: {outline};\">{text}</span></div>\n",
        id = escape(&h.id),
        ent = entrance.name(),
        y = num(h.y_px),
        size = h.size_px,
        color = escape(&h.color),
        outline = outline(h.size_px, &h.outline),
    )
}

/// Seconds each entrance takes (the typewriter's depends on the text, see `type_step`).
const POP_S: f64 = 0.35;
const SLAM_S: f64 = 0.18;
const SLIDE_S: f64 = 0.4;
/// Slam's landing shake: x offsets in px, one per `SHAKE_STEP_S`.
const SHAKE_PX: [f64; 4] = [14.0, -10.0, 6.0, 0.0];
const SHAKE_STEP_S: f64 = 0.05;

/// Seconds between typed letters: 1/16 s, faster for long text so typing ends within 1.2 s.
fn type_step(letters: usize) -> f64 {
    (1.2 / letters.max(1) as f64).min(1.0 / 16.0)
}

/// GSAP tweens for one hook inside the window, or `None` when it is not visible there.
fn hook_tweens(i: usize, h: &HookOverlay, entrance: Entrance, l: &Layout<'_>) -> Option<String> {
    let sp = span(h.start_s, h.end_s, l)?;
    let box_ = format!("#ov{i} .hk-box");
    let t0 = sp.start;
    let mut out = format!("      tl.set('#ov{i}', {{ opacity: 1 }}, {});\n", num(t0));
    if !sp.own_start {
        // Cut by the window: already entered.
        if entrance == Entrance::Typewriter {
            out.push_str(&format!(
                "      tl.set('#ov{i} .ch', {{ opacity: 1 }}, {});\n",
                num(t0)
            ));
        }
    } else {
        match entrance {
            Entrance::Pop => out.push_str(&format!(
                "      tl.fromTo('{box_}', {{ scale: 0 }}, {{ scale: 1, duration: {POP_S}, ease: 'back.out(2.2)' }}, {});\n",
                num(t0)
            )),
            Entrance::Slam => {
                out.push_str(&format!(
                    "      tl.fromTo('{box_}', {{ scale: 2.2 }}, {{ scale: 1, duration: {SLAM_S}, ease: 'power4.in' }}, {});\n",
                    num(t0)
                ));
                for (k, x) in SHAKE_PX.iter().enumerate() {
                    out.push_str(&format!(
                        "      tl.to('{box_}', {{ x: {}, duration: {SHAKE_STEP_S}, ease: 'none' }}, {});\n",
                        num(*x),
                        num(t0 + SLAM_S + k as f64 * SHAKE_STEP_S)
                    ));
                }
            }
            Entrance::Typewriter => {
                let n = h.text.chars().count();
                let step = type_step(n);
                for k in 0..n {
                    out.push_str(&format!(
                        "      tl.set('#ov{i} .ch:nth-child({})', {{ opacity: 1 }}, {});\n",
                        k + 1,
                        num(t0 + k as f64 * step)
                    ));
                }
            }
            Entrance::Slide => out.push_str(&format!(
                "      tl.fromTo('{box_}', {{ x: -{W} }}, {{ x: 0, duration: {SLIDE_S}, ease: 'power3.out' }}, {});\n",
                num(t0)
            )),
        }
    }
    out.push_str(&exit(i, &sp));
    Some(out)
}

/// Guide colour of each network, by `SafeZone::id`.
fn zone_color(id: &str) -> &'static str {
    match id {
        "tiktok" => "#25f4ee",
        "instagram_reels" => "#e1306c",
        "youtube_shorts" => "#ff3d3d",
        _ => "#1877f2",
    }
}

/// One clip per network (and one for the area free on all four), each a track the Studio can hide:
/// the covered regions tinted and dashed in the network's colour, with its name in the corner.
fn zone_divs(dur: &str) -> String {
    let mut out = String::new();
    let label_h = 34;
    for (k, z) in SAFE_ZONES.iter().enumerate() {
        let col = zone_color(z.id);
        let mut rects = String::new();
        for c in z.covered {
            let r = c.rect;
            rects.push_str(&format!(
                "<i style=\"left: {}px; top: {}px; width: {}px; height: {}px; border-color: {col}; background: {};\" title=\"{}\"></i>",
                num(r.x0),
                num(r.y0),
                num(r.x1 - r.x0),
                num(r.y1 - r.y0),
                rgba(col, 0.1),
                escape(c.what),
            ));
        }
        out.push_str(&format!(
            "      <div id=\"zone-{id}\" class=\"clip zone\" data-start=\"0\" data-duration=\"{dur}\" data-track-index=\"{track}\">{rects}<b style=\"top: {top}px; color: {col};\">{name} UI (checked {checked})</b></div>\n",
            id = z.id,
            track = 10 + k,
            top = 8 + k * label_h,
            name = escape(z.name),
            checked = z.checked,
        ));
    }
    let r = COMMON_SAFE;
    out.push_str(&format!(
        "      <div id=\"zone-common\" class=\"clip zone\" data-start=\"0\" data-duration=\"{dur}\" data-track-index=\"{track}\"><i class=\"safe\" style=\"left: {}px; top: {}px; width: {}px; height: {}px;\"></i></div>\n",
        num(r.x0),
        num(r.y0),
        num(r.x1 - r.x0),
        num(r.y1 - r.y0),
        track = 10 + SAFE_ZONES.len(),
    ));
    out
}

/// The `index.html` of a project for `scene` laid out as `layout`.
pub(crate) fn html(scene: &Scene, layout: &Layout<'_>) -> String {
    let (fps, dur) = (layout.fps, num(layout.end_s - layout.start_s));
    let id = layout.id;
    let mut divs = String::new();
    let mut tl = String::new();
    for (i, o) in scene.overlays.iter().enumerate() {
        let (div, tw) = match o {
            Overlay::Text(t) => (text_div(i, t), tweens(i, t, layout)),
            Overlay::Hook(h) => {
                let e = layout.entrance.unwrap_or(h.entrance);
                (hook_div(i, h, e), hook_tweens(i, h, e, layout))
            }
        };
        if let Some(tw) = tw {
            divs.push_str(&div);
            tl.push_str(&tw);
        }
    }
    if layout.zones {
        divs.push_str(&zone_divs(&dur));
    }
    let (page_bg, video) = match layout.video {
        Some(src) => (
            "#000",
            format!(
                "      <video id=\"px\" class=\"clip\" src=\"{src}\" data-start=\"0\" data-duration=\"{dur}\" data-track-index=\"0\" {sound} playsinline></video>\n",
                src = escape(&format!("{}{src}", layout.root)),
                // The draft video carries the soundtrack when the scene has one.
                sound = if scene.audio.is_some() {
                    "data-has-audio=\"true\""
                } else {
                    "muted"
                }
            ),
        ),
        None => ("transparent", String::new()),
    };
    format!(
        r#"<!doctype html>
<html lang="en" data-resolution="portrait">
  <head>
    <meta charset="UTF-8" />
    <meta name="viewport" content="width={W}, height={H}" />
    <script src="{root}gsap.min.js"></script>
    <style>
      @font-face {{ font-family: 'Pixelify Sans'; src: url('{root}fonts/{FONT_FILE}') format('truetype'); font-weight: 400 700; }}
      * {{ margin: 0; padding: 0; box-sizing: border-box; }}
      html, body {{ width: {W}px; height: {H}px; overflow: hidden; background: {page_bg}; }}
      #root {{ position: relative; width: {W}px; height: {H}px; background: {page_bg}; }}
      #px {{ position: absolute; left: 0; top: 0; width: {W}px; height: {H}px; image-rendering: pixelated; }}
      .ov {{ position: absolute; left: {MARGIN_PX}px; width: {width}px; transform: translateY(-50%); text-align: center; font-family: 'Pixelify Sans', monospace; font-weight: 400; line-height: 1.25; white-space: normal; overflow-wrap: break-word; opacity: 0; }}
      .hk {{ font-weight: 700; line-height: 1.15; }}
      .hk-box {{ display: inline-block; padding: 0.2em 0.4em; transform-origin: 50% 50%; }}
      .hk .ch {{ opacity: 0; }}
      .zone {{ position: absolute; left: 0; top: 0; width: {W}px; height: {H}px; pointer-events: none; }}
      .zone i {{ position: absolute; border: 3px dashed; }}
      .zone i.safe {{ border: 3px dashed #7CFC00; }}
      .zone b {{ position: absolute; left: 12px; font: 700 26px monospace; text-shadow: #000 0 0 4px; }}
    </style>
  </head>
  <body>
    <div id="root" data-composition-id="{id}" data-start="0" data-duration="{dur}" data-width="{W}" data-height="{H}" data-fps="{fps}">
{video}{divs}    </div>
    <script>
      const tl = gsap.timeline({{ paused: true }});
      tl.set({{}}, {{}}, {dur});
{tl}      window.__timelines = window.__timelines || {{}};
      window.__timelines['{id}'] = tl;
    </script>
  </body>
</html>
"#,
        width = W - 2 * MARGIN_PX,
        root = layout.root,
    )
}
