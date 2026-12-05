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

/// The `index.html` of the overlay project for `scene`.
pub(crate) fn html(scene: &Scene) -> String {
    let c = &scene.canvas;
    let (fps, dur) = (c.fps, num(c.duration_s));
    let mut divs = String::new();
    let mut tweens = String::new();
    for (i, o) in scene.overlays.iter().enumerate() {
        let Overlay::Text(t) = o;
        divs.push_str(&text_div(i, t));
        // Short overlays fade over at most half their length.
        let fade = FADE_S.min((t.end_s - t.start_s) / 2.0);
        tweens.push_str(&format!(
            "      tl.fromTo('#ov{i}', {{ opacity: 0 }}, {{ opacity: {op}, duration: {fade}, ease: 'none' }}, {start});\n      tl.to('#ov{i}', {{ opacity: 0, duration: {fade}, ease: 'none' }}, {out});\n",
            op = num(t.opacity),
            fade = num(fade),
            start = num(t.start_s),
            out = num(t.end_s - fade),
        ));
    }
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
      html, body {{ width: {W}px; height: {H}px; overflow: hidden; background: transparent; }}
      #root {{ position: relative; width: {W}px; height: {H}px; background: transparent; }}
      .ov {{ position: absolute; left: {MARGIN_PX}px; width: {width}px; transform: translateY(-50%); text-align: center; font-family: 'Pixelify Sans', monospace; font-weight: 400; line-height: 1.25; white-space: normal; overflow-wrap: break-word; opacity: 0; }}
    </style>
  </head>
  <body>
    <div id="root" data-composition-id="overlay" data-start="0" data-duration="{dur}" data-width="{W}" data-height="{H}" data-fps="{fps}">
{divs}    </div>
    <script>
      const tl = gsap.timeline({{ paused: true }});
      tl.set({{}}, {{}}, {dur});
{tweens}      window.__timelines = window.__timelines || {{}};
      window.__timelines['overlay'] = tl;
    </script>
  </body>
</html>
"#,
        width = W - 2 * MARGIN_PX,
    )
}
