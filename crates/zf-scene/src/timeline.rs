//! Time windows, opacity and the scene fade: when a layer or light is on, how opaque a layer is,
//! and how much of the frame is covered by the fade colour. Everything here is a pure function of
//! time, shared by the renderer (masks and light levels) and the soundtrack (auto sounds follow
//! their layer's window).

use crate::model::{Canvas, Color, Ease, Layer, Light, Scene};
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
use zf_core::Issue;

pub(crate) fn is_zero(v: &f64) -> bool {
    *v == 0.0
}

/// A layer's opacity: one value for the whole clip or keyframes.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(untagged)]
pub enum Opacity {
    /// Constant opacity, 0 to 1.
    Value(f64),
    /// Keyframes, at least one, sorted by `t` (strictly increasing).
    Keys(Vec<OpacityKey>),
}

/// An opacity keyframe.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct OpacityKey {
    /// Time in seconds, within the clip.
    pub t: f64,
    /// Opacity at `t`, 0 to 1.
    pub v: f64,
    /// Easing from this key to the next. Default `linear`.
    #[serde(default)]
    pub ease: Ease,
}

/// Fade of the whole frame from and to one palette colour, drawn as a world-stable Bayer-8
/// dither: a pixel shows the colour or the picture, so every pixel stays a palette colour.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct SceneFade {
    /// The colour the frame fades from and to (a palette index or a `#rrggbb` in the palette).
    pub color: Color,
    /// Seconds of the fade in from `color` at the clip start. Defaults to 0 (none).
    #[serde(default, skip_serializing_if = "is_zero")]
    pub in_s: f64,
    /// Seconds of the fade out to `color` at the clip end. Defaults to 0 (none).
    #[serde(default, skip_serializing_if = "is_zero")]
    pub out_s: f64,
}

/// A resolved time window: `start_s..end_s` within the clip, and its fade length.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Window {
    pub start_s: f64,
    pub end_s: f64,
    pub fade_s: f64,
}

/// Which pixels of a layer show at one time: those whose Bayer-8 threshold `thr` (in `(0, 1)`)
/// satisfies `lo <= thr < hi`. `hi - lo` is the share of pixels shown.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Mask {
    pub lo: f64,
    pub hi: f64,
}

impl Mask {
    pub const FULL: Mask = Mask { lo: 0.0, hi: 1.0 };
    pub const NONE: Mask = Mask { lo: 0.0, hi: 0.0 };

    /// Share of the pixels shown, 0 to 1.
    pub fn level(&self) -> f64 {
        (self.hi - self.lo).max(0.0)
    }
}

impl Window {
    fn new(start: Option<f64>, end: Option<f64>, fade_s: f64, duration_s: f64) -> Self {
        Self {
            start_s: start.unwrap_or(0.0),
            end_s: end.unwrap_or(duration_s),
            fade_s,
        }
    }

    /// Whether the window is the whole clip with no fade (the default).
    pub fn is_full(&self, duration_s: f64) -> bool {
        self.start_s <= 0.0 && self.end_s >= duration_s
    }

    /// `(level, fading_out)` at `t`: level 0 outside the window, 1 inside, and a linear ramp over
    /// `fade_s` after a start inside the clip and before an end inside it. `t` is read modulo the
    /// duration in a loop.
    pub fn level(&self, t: f64, canvas: &Canvas) -> (f64, bool) {
        let d = canvas.duration_s;
        let t = if canvas.looped { t.rem_euclid(d) } else { t };
        if t < self.start_s || t >= self.end_s {
            return (0.0, false);
        }
        if self.fade_s <= 0.0 {
            return (1.0, false);
        }
        let rise = if self.start_s > 0.0 {
            ((t - self.start_s) / self.fade_s).min(1.0)
        } else {
            1.0
        };
        let fall = if self.end_s < d {
            ((self.end_s - t) / self.fade_s).min(1.0)
        } else {
            1.0
        };
        if fall < rise {
            (fall, true)
        } else {
            (rise, false)
        }
    }
}

impl Window {
    /// Which pixels of a layer with this window and `opacity` show at time `t`. Fading in (or a
    /// constant opacity `o`) shows `thr < o * w`; fading out shows `o * (1 - w) <= thr < o`, the
    /// complement of a layer fading in over the same seconds, so two settings dissolve into each
    /// other pixel for pixel.
    pub fn mask(&self, opacity: Option<&Opacity>, t: f64, canvas: &Canvas) -> Mask {
        let (w, out) = self.level(t, canvas);
        let o = opacity.map_or(1.0, |o| o.at(t, canvas));
        if w <= 0.0 || o <= 0.0 {
            Mask::NONE
        } else if out {
            Mask {
                lo: o * (1.0 - w),
                hi: o,
            }
        } else {
            Mask { lo: 0.0, hi: o * w }
        }
    }
}

fn ease(e: Ease, u: f64) -> f64 {
    match e {
        Ease::Linear => u,
        Ease::EaseInOut => u * u * (3.0 - 2.0 * u),
    }
}

impl Opacity {
    /// Opacity at `t`. Keyframes are held before the first and after the last key; in a loop they
    /// wrap from the last key over the clip's end to the first.
    pub fn at(&self, t: f64, canvas: &Canvas) -> f64 {
        let keys = match self {
            Opacity::Value(v) => return v.clamp(0.0, 1.0),
            Opacity::Keys(k) => k,
        };
        let (Some(first), Some(last)) = (keys.first(), keys.last()) else {
            return 1.0;
        };
        if keys.len() == 1 {
            return first.v.clamp(0.0, 1.0);
        }
        let d = canvas.duration_s;
        let lerp = |a: &OpacityKey, b_v: f64, ta: f64, tb: f64, tt: f64| {
            let u = if tb > ta {
                ((tt - ta) / (tb - ta)).clamp(0.0, 1.0)
            } else {
                1.0
            };
            a.v + (b_v - a.v) * ease(a.ease, u)
        };
        let v = if canvas.looped {
            let tc = t.rem_euclid(d);
            if tc < first.t || tc >= last.t {
                // Between the last key and the first one of the next period.
                let tt = if tc < first.t { tc + d } else { tc };
                lerp(last, first.v, last.t, first.t + d, tt)
            } else {
                let i = keys.iter().rposition(|k| k.t <= tc).unwrap_or(0);
                lerp(&keys[i], keys[i + 1].v, keys[i].t, keys[i + 1].t, tc)
            }
        } else if t <= first.t {
            first.v
        } else if t >= last.t {
            last.v
        } else {
            let i = keys.iter().rposition(|k| k.t <= t).unwrap_or(0);
            lerp(&keys[i], keys[i + 1].v, keys[i].t, keys[i + 1].t, t)
        };
        v.clamp(0.0, 1.0)
    }
}

macro_rules! each_layer {
    ($layer:expr, $l:ident => $e:expr) => {
        match $layer {
            Layer::SkyGradient($l) => $e,
            Layer::Stars($l) => $e,
            Layer::Disc($l) => $e,
            Layer::Silhouette($l) => $e,
            Layer::Water($l) => $e,
            Layer::Rect($l) => $e,
            Layer::SpriteInstance($l) => $e,
            Layer::Particles($l) => $e,
            Layer::Fire($l) => $e,
            Layer::Cloth($l) => $e,
            Layer::Bokeh($l) => $e,
            Layer::Glass($l) => $e,
        }
    };
}

macro_rules! each_light {
    ($light:expr, $l:ident => $e:expr) => {
        match $light {
            Light::Ambient($l) => $e,
            Light::Directional($l) => $e,
            Light::Point($l) => $e,
        }
    };
}

impl Layer {
    /// The layer's time window, resolved against a clip of `duration_s`.
    pub fn window(&self, duration_s: f64) -> Window {
        each_layer!(self, l => Window::new(l.start_s, l.end_s, l.fade_s, duration_s))
    }

    /// The layer's opacity, when it has one.
    pub fn opacity(&self) -> Option<&Opacity> {
        each_layer!(self, l => l.opacity.as_ref())
    }

    /// Whether the layer is always fully drawn (no window, no opacity): it renders exactly as
    /// before windows existed.
    pub fn always_on(&self, duration_s: f64) -> bool {
        self.window(duration_s).is_full(duration_s) && self.opacity().is_none()
    }

    /// Which pixels of the layer show at time `t` (see [`Window::mask`]).
    pub fn mask(&self, t: f64, canvas: &Canvas) -> Mask {
        self.window(canvas.duration_s)
            .mask(self.opacity(), t, canvas)
    }
}

impl Light {
    /// The light's time window, resolved against a clip of `duration_s`.
    pub fn window(&self, duration_s: f64) -> Window {
        each_light!(self, l => Window::new(l.start_s, l.end_s, l.fade_s, duration_s))
    }

    /// Whether the light is on for the whole clip.
    pub fn always_on(&self, duration_s: f64) -> bool {
        self.window(duration_s).is_full(duration_s)
    }

    /// The light's level at `t`, 0 (off) to 1: its strength or intensity is multiplied by it.
    pub fn level(&self, t: f64, canvas: &Canvas) -> f64 {
        self.window(canvas.duration_s).level(t, canvas).0
    }
}

impl SceneFade {
    /// Share of the pixels covered by the fade colour at `t`, 0 to 1 (read modulo the duration in
    /// a loop).
    pub fn level(&self, t: f64, canvas: &Canvas) -> f64 {
        let d = canvas.duration_s;
        let t = if canvas.looped { t.rem_euclid(d) } else { t };
        let mut l: f64 = 0.0;
        if self.in_s > 0.0 && t < self.in_s {
            l = l.max(1.0 - t / self.in_s);
        }
        if self.out_s > 0.0 && t > d - self.out_s {
            l = l.max((t - (d - self.out_s)) / self.out_s);
        }
        l.clamp(0.0, 1.0)
    }
}

/// Check the windows, opacities and the scene fade. Returns `(errors, warnings)`; the fade's
/// colour is checked with the other colours.
pub(crate) fn check(scene: &Scene) -> (Vec<Issue>, Vec<Issue>) {
    let mut errors = Vec::new();
    let d = scene.canvas.duration_s;
    let mut window = |base: String, w: Window, has_start: bool, has_end: bool| {
        let start_ok = w.start_s >= 0.0 && w.start_s < d;
        let end_ok = w.end_s > 0.0 && w.end_s <= d;
        if !start_ok && has_start {
            errors.push(Issue::new(
                "scene.window.start",
                format!("{base}/start_s"),
                format!("start_s {} is outside 0..{d}", w.start_s),
                format!("Set `start_s` from 0 to below {d} (the scene duration), or remove it to start with the clip."),
            ));
        }
        if !end_ok && has_end {
            errors.push(Issue::new(
                "scene.window.end",
                format!("{base}/end_s"),
                format!("end_s {} is outside 0..{d}", w.end_s),
                format!("Set `end_s` above 0 and at most {d} (the scene duration), or remove it to end with the clip."),
            ));
        }
        if start_ok && end_ok && w.start_s >= w.end_s {
            errors.push(Issue::new(
                "scene.window.order",
                format!("{base}/end_s"),
                format!("end_s {} is not after start_s {}", w.end_s, w.start_s),
                "Make `end_s` greater than `start_s`: the window is start_s <= t < end_s.",
            ));
        }
        let span = w.end_s - w.start_s;
        if !(w.fade_s >= 0.0 && (w.fade_s == 0.0 || w.fade_s <= span / 2.0)) {
            errors.push(Issue::new(
                "scene.window.fade",
                format!("{base}/fade_s"),
                format!("fade_s {} is outside 0..{} (half the window)", w.fade_s, span.max(0.0) / 2.0),
                "Set `fade_s` from 0 to half of `end_s - start_s`, so the fade in and the fade out fit the window.",
            ));
        }
    };
    for (i, l) in scene.layers.iter().enumerate() {
        let (has_start, has_end) = each_layer!(l, x => (x.start_s.is_some(), x.end_s.is_some()));
        window(format!("/layers/{i}"), l.window(d), has_start, has_end);
    }
    for (i, l) in scene.lights.iter().enumerate() {
        let (has_start, has_end) = each_light!(l, x => (x.start_s.is_some(), x.end_s.is_some()));
        window(format!("/lights/{i}"), l.window(d), has_start, has_end);
    }
    for (i, l) in scene.layers.iter().enumerate() {
        let base = format!("/layers/{i}/opacity");
        match l.opacity() {
            None => {}
            Some(Opacity::Value(v)) => {
                if !(0.0..=1.0).contains(v) {
                    errors.push(Issue::new(
                        "scene.opacity.range",
                        base,
                        format!("opacity {v} is outside 0..1"),
                        "Set `opacity` between 0 (hidden) and 1 (opaque).",
                    ));
                }
            }
            Some(Opacity::Keys(keys)) => {
                if keys.is_empty() {
                    errors.push(Issue::new(
                        "scene.opacity.keys",
                        base.clone(),
                        "opacity keyframes are empty",
                        "Give at least one key `{\"t\": 0, \"v\": 1}`, or a plain number.",
                    ));
                }
                for (k, key) in keys.iter().enumerate() {
                    if !(0.0..=1.0).contains(&key.v) {
                        errors.push(Issue::new(
                            "scene.opacity.range",
                            format!("{base}/{k}/v"),
                            format!("opacity {} is outside 0..1", key.v),
                            "Set every key's `v` between 0 (hidden) and 1 (opaque).",
                        ));
                    }
                    if !(key.t >= 0.0 && key.t <= d) {
                        errors.push(Issue::new(
                            "scene.opacity.keys",
                            format!("{base}/{k}/t"),
                            format!("key time {} is outside 0..{d}", key.t),
                            format!("Set every key's `t` from 0 to {d} (the scene duration)."),
                        ));
                    }
                    if k > 0 && key.t <= keys[k - 1].t {
                        errors.push(Issue::new(
                            "scene.opacity.keys",
                            format!("{base}/{k}/t"),
                            format!("key time {} does not come after {}", key.t, keys[k - 1].t),
                            "Sort the keys by `t`, strictly increasing.",
                        ));
                    }
                }
            }
        }
    }
    if let Some(f) = &scene.fade {
        for (name, v) in [("in_s", f.in_s), ("out_s", f.out_s)] {
            if !(v >= 0.0 && v <= d) {
                errors.push(Issue::new(
                    "scene.fade.duration",
                    format!("/fade/{name}"),
                    format!("{name} {v} is outside 0..{d}"),
                    format!("Set `{name}` from 0 to {d} (the scene duration)."),
                ));
            }
        }
        if f.in_s + f.out_s > d {
            errors.push(Issue::new(
                "scene.fade.duration",
                "/fade",
                format!(
                    "in_s {} plus out_s {} is longer than the clip ({d} s)",
                    f.in_s, f.out_s
                ),
                "Shorten `in_s` or `out_s` so the fades do not overlap.",
            ));
        }
    }
    (errors, Vec::new())
}
