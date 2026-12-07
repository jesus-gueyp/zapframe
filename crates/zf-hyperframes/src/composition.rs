//! The HyperFrames project: one self-contained `index.html` plus its font and GSAP copy.

use zf_scene::{Overlay, Scene, TextOverlay};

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
        }
    }
}

/// GSAP tweens for one text overlay inside the window, or `None` when it is not visible there.
/// A fade is kept only at an edge the overlay itself has; an edge cut by the window is hard.
fn tweens(i: usize, t: &TextOverlay, l: &Layout<'_>) -> Option<String> {
    let (s, e) = (t.start_s.max(l.start_s), t.end_s.min(l.end_s));
    if e <= s {
        return None;
    }
    let (start, end) = (s - l.start_s, e - l.start_s);
    // Short overlays fade over at most half their length.
    let fade = FADE_S.min((t.end_s - t.start_s) / 2.0);
    let op = num(t.opacity);
    let mut out = if t.start_s >= l.start_s {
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
    if t.end_s <= l.end_s {
        out.push_str(&format!(
            "      tl.to('#ov{i}', {{ opacity: 0, duration: {fade}, ease: 'none' }}, {out});\n",
            fade = num(fade),
            out = num(end - fade),
        ));
    } else {
        out.push_str(&format!(
            "      tl.set('#ov{i}', {{ opacity: 0 }}, {});\n",
            num(end)
        ));
    }
    Some(out)
}

/// The `index.html` of a project for `scene` laid out as `layout`.
pub(crate) fn html(scene: &Scene, layout: &Layout<'_>) -> String {
    let (fps, dur) = (layout.fps, num(layout.end_s - layout.start_s));
    let id = layout.id;
    let mut divs = String::new();
    let mut tl = String::new();
    for (i, o) in scene.overlays.iter().enumerate() {
        let Overlay::Text(t) = o;
        if let Some(tw) = tweens(i, t, layout) {
            divs.push_str(&text_div(i, t));
            tl.push_str(&tw);
        }
    }
    let (page_bg, video) = match layout.video {
        Some(src) => (
            "#000",
            format!(
                "      <video id=\"px\" class=\"clip\" src=\"{src}\" data-start=\"0\" data-duration=\"{dur}\" data-track-index=\"0\" muted playsinline></video>\n",
                src = escape(src)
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
    <script src="gsap.min.js"></script>
    <style>
      @font-face {{ font-family: 'Pixelify Sans'; src: url('fonts/{FONT_FILE}') format('truetype'); font-weight: 400 700; }}
      * {{ margin: 0; padding: 0; box-sizing: border-box; }}
      html, body {{ width: {W}px; height: {H}px; overflow: hidden; background: {page_bg}; }}
      #root {{ position: relative; width: {W}px; height: {H}px; background: {page_bg}; }}
      #px {{ position: absolute; left: 0; top: 0; width: {W}px; height: {H}px; image-rendering: pixelated; }}
      .ov {{ position: absolute; left: {MARGIN_PX}px; width: {width}px; transform: translateY(-50%); text-align: center; font-family: 'Pixelify Sans', monospace; font-weight: 400; line-height: 1.25; white-space: normal; overflow-wrap: break-word; opacity: 0; }}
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
    )
}
