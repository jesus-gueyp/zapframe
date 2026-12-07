//! Timing rules shared by the validator and the renderer: simulation sub-stepping and the snapping
//! of periodic signals onto a perfect loop.

use crate::{Layer, Light, Scene};

/// Largest simulation time step in seconds (240 Hz).
pub const SIM_MAX_DT: f64 = 1.0 / 240.0;

/// Simulation sub-steps per frame so that `dt = 1 / (fps * substeps)` stays at or below
/// [`SIM_MAX_DT`]. Always even, so a frame boundary always lands on the same ping-pong buffer.
pub fn sim_substeps(fps: u32) -> u32 {
    let n = (1.0 / (SIM_MAX_DT * f64::from(fps.max(1)))).ceil() as u32;
    n.max(1).next_multiple_of(2)
}

/// Snap a frequency to the nearest `k / period_s` with `k >= 1`. Zero stays zero (a constant).
pub fn snap_hz(hz: f64, period_s: f64) -> f64 {
    if hz <= 0.0 || period_s <= 0.0 {
        return hz;
    }
    (hz * period_s).round().max(1.0) / period_s
}

/// Snap a period in seconds so that a whole number of cycles fits `period_s`.
pub fn snap_period(period: f64, loop_s: f64) -> f64 {
    if period <= 0.0 || loop_s <= 0.0 {
        return period;
    }
    loop_s / (loop_s / period).round().max(1.0)
}

/// One value the loop moves onto the `1 / duration_s` grid.
#[derive(Debug, Clone, PartialEq)]
pub struct Snap {
    /// JSON pointer of the value.
    pub path: String,
    /// What the value is, for messages.
    pub what: &'static str,
    /// Unit of the value (`Hz` or `s`).
    pub unit: &'static str,
    pub old: f64,
    pub new: f64,
}

/// Every value of a looping scene that `snap_hz` / `snap_period` would change. Empty unless
/// `canvas.loop` is on. The renderer applies the same functions, so this list is exactly what
/// moves.
pub fn loop_snaps(scene: &Scene) -> Vec<Snap> {
    let t = scene.canvas.duration_s;
    let mut out = Vec::new();
    if !scene.canvas.looped {
        return out;
    }
    let mut push = |path: String, what: &'static str, unit: &'static str, old: f64, new: f64| {
        if (old - new).abs() > 1e-9 * old.abs().max(1.0) {
            out.push(Snap {
                path,
                what,
                unit,
                old,
                new,
            });
        }
    };
    for (i, l) in scene.layers.iter().enumerate() {
        match l {
            Layer::Stars(s) => {
                for (j, hz) in s.twinkle_hz_range.iter().enumerate() {
                    push(
                        format!("/layers/{i}/twinkle_hz_range/{j}"),
                        "twinkle frequency bound",
                        "Hz",
                        *hz,
                        snap_hz(*hz, t),
                    );
                }
            }
            Layer::Particles(p) => {
                if let Some(w) = &p.wind {
                    push(
                        format!("/layers/{i}/wind/gust_hz"),
                        "wind gust frequency",
                        "Hz",
                        w.gust_hz,
                        snap_hz(w.gust_hz, t),
                    );
                }
            }
            Layer::Cloth(c) => {
                if let Some(w) = &c.wind {
                    push(
                        format!("/layers/{i}/wind/gust_hz"),
                        "wind gust frequency",
                        "Hz",
                        w.gust_hz,
                        snap_hz(w.gust_hz, t),
                    );
                }
            }
            Layer::Bokeh(b) => {
                if let Some(tw) = &b.twinkle {
                    for (j, hz) in tw.hz_range.iter().enumerate() {
                        push(
                            format!("/layers/{i}/twinkle/hz_range/{j}"),
                            "bokeh twinkle frequency bound",
                            "Hz",
                            *hz,
                            snap_hz(*hz, t),
                        );
                    }
                }
                if let Some(d) = &b.drift {
                    push(
                        format!("/layers/{i}/drift/period_s"),
                        "bokeh drift period",
                        "s",
                        d.period_s,
                        snap_period(d.period_s, t),
                    );
                }
            }
            Layer::Glass(g) => {
                if let Some(c) = g.cycle_s {
                    push(
                        format!("/layers/{i}/cycle_s"),
                        "glass cycle",
                        "s",
                        c,
                        snap_period(c, t),
                    );
                }
            }
            Layer::SpriteInstance(s) => {
                if let Some(b) = &s.breath {
                    push(
                        format!("/layers/{i}/breath/period_s"),
                        "breath period",
                        "s",
                        b.period_s,
                        snap_period(b.period_s, t),
                    );
                }
                for (j, m) in s.motions.iter().enumerate() {
                    if let Some((field, p)) = m.period() {
                        push(
                            format!("/layers/{i}/motions/{j}/{field}"),
                            if field == "every_s" {
                                "twitch interval"
                            } else {
                                "motion period"
                            },
                            "s",
                            p,
                            snap_period(p, t),
                        );
                    }
                }
            }
            _ => {}
        }
    }
    for (i, l) in scene.lights.iter().enumerate() {
        if let Light::Point(p) = l {
            for (j, f) in p.flicker.iter().enumerate() {
                push(
                    format!("/lights/{i}/flicker/{j}/hz"),
                    "flicker frequency",
                    "Hz",
                    f.hz,
                    snap_hz(f.hz, t),
                );
            }
        }
    }
    out
}

/// The motions of a sprite instance with their periods snapped onto the loop (`canvas.loop`), the
/// form the rig evaluates. Unchanged when the clip does not loop.
pub fn snapped_motions(
    motions: &[crate::Motion],
    looped: bool,
    duration_s: f64,
) -> Vec<crate::Motion> {
    motions
        .iter()
        .map(|m| {
            if looped {
                m.map_period(|p| snap_period(p, duration_s))
            } else {
                m.clone()
            }
        })
        .collect()
}
