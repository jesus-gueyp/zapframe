//! Sounds the scene's own events trigger (`audio.auto`): every water drop impact, crackles under
//! `sparks` particles, a crackle bed under each `fire` layer and a rain bed under `rain`
//! particles. Everything comes from the scene alone (drop impacts are explicit, particles are a
//! closed form of time), so no frame has to be rendered. Every auto sound follows its layer's time
//! window (`start_s`, `end_s`, `fade_s`): beds play only inside it, with short fades at its edges,
//! and pops and plops happen only inside it.

use crate::Rng;
use zf_scene::{Emitter, Layer, ParticleKind, Scene};

/// What an event sounds like.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AutoKind {
    /// A drop hits the water: one plop with its peak at the impact.
    DropPlop,
    /// One spark crackle.
    SparkPop,
    /// A crackle bed for a fire, over its layer's window.
    FireBed,
    /// A rain bed, over its layer's window.
    RainBed,
}

/// One auto sound.
#[derive(Debug, Clone, PartialEq)]
pub struct AutoEvent {
    pub kind: AutoKind,
    /// Layer that triggers it.
    pub layer: String,
    /// When it happens (seconds); a bed starts at its layer's window start.
    pub at_s: f64,
    /// When a bed ends (its layer's window end, exclusive); `at_s` for a one-shot.
    pub end_s: f64,
    /// The layer's `fade_s`: a bed ramps in and out over it at a window bound inside the clip.
    pub fade_s: f64,
    /// -1 (left) .. 1 (right), from the source's x on the canvas.
    pub pan: f32,
    /// Linear level relative to the `auto` gain.
    pub gain: f32,
    /// Pitch ratio for variation (1 = as made).
    pub pitch: f64,
}

/// Spark crackles per second of a `sparks` layer of this birth rate.
fn pops_per_s(rate: f64) -> f64 {
    (rate * 0.4).clamp(1.0, 14.0)
}

/// The auto events of a scene, in a stable order (by layer, then time).
pub fn events(scene: &Scene) -> Vec<AutoEvent> {
    let c = &scene.canvas;
    let w = f64::from(c.internal_w.max(1));
    let pan_of = |x: f64| ((x / w) * 2.0 - 1.0).clamp(-1.0, 1.0) as f32 * 0.7;
    let near = |depth: f64| (1.0 - 0.6 * depth.clamp(0.0, 1.0)) as f32;
    let mut out = Vec::new();
    for (li, layer) in scene.layers.iter().enumerate() {
        let mut rng = Rng::new(scene.seed, 0xA070 + li as u32);
        let win = layer.window(c.duration_s);
        let (start, end) = (win.start_s, win.end_s);
        let bed = |kind, id: &str, pan, gain| AutoEvent {
            kind,
            layer: id.to_string(),
            at_s: start,
            end_s: end,
            fade_s: win.fade_s,
            pan,
            gain,
            pitch: 1.0,
        };
        match layer {
            Layer::Water(wt) => {
                for d in &wt.drops {
                    if d.t_impact < 0.0 || d.t_impact >= c.duration_s {
                        continue;
                    }
                    // A drop on a hidden lake makes no sound.
                    if win.level(d.t_impact, c).0 <= 0.0 {
                        continue;
                    }
                    out.push(AutoEvent {
                        kind: AutoKind::DropPlop,
                        layer: wt.id.clone(),
                        at_s: d.t_impact,
                        end_s: d.t_impact,
                        fade_s: 0.0,
                        pan: pan_of(d.x),
                        gain: near(wt.depth) * (0.6 + 0.4 * d.strength.clamp(0.0, 1.0) as f32),
                        pitch: rng.range(0.92, 1.08),
                    });
                }
            }
            Layer::Fire(f) => out.push(bed(
                AutoKind::FireBed,
                &f.id,
                pan_of(f.source.x),
                near(f.depth) * (f.source.strength / 1.0).clamp(0.2, 1.5) as f32,
            )),
            Layer::Particles(p) => {
                let x = match &p.emitter {
                    Emitter::Point(e) => e.x,
                    Emitter::Line(e) => (e.x0 + e.x1) / 2.0,
                    Emitter::Rect(e) => (e.x0 + e.x1) / 2.0,
                };
                let rate = p.params().rate;
                match p.kind {
                    ParticleKind::Sparks => {
                        let n = (pops_per_s(rate) * (end - start)).round() as u32;
                        let mut times: Vec<f64> = (0..n).map(|_| rng.range(start, end)).collect();
                        times.sort_by(f64::total_cmp);
                        for t in times {
                            out.push(AutoEvent {
                                kind: AutoKind::SparkPop,
                                layer: p.id.clone(),
                                at_s: t,
                                end_s: t,
                                fade_s: 0.0,
                                pan: (pan_of(x) + rng.range(-0.2, 0.2) as f32).clamp(-1.0, 1.0),
                                gain: near(p.depth) * rng.range(0.35, 1.0) as f32,
                                pitch: rng.range(0.85, 1.2),
                            });
                        }
                    }
                    ParticleKind::Rain => out.push(bed(
                        AutoKind::RainBed,
                        &p.id,
                        0.0,
                        near(p.depth) * (rate / 220.0).clamp(0.3, 1.5) as f32,
                    )),
                    ParticleKind::Embers | ParticleKind::Snow => {}
                }
            }
            _ => {}
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn scene(layers: serde_json::Value) -> Scene {
        let mut v: serde_json::Value = serde_json::from_str(
            &std::fs::read_to_string(
                std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
                    .join("../../examples/scenes/lake-drop.json"),
            )
            .unwrap(),
        )
        .unwrap();
        if !layers.is_null() {
            v["layers"] = layers;
        }
        zf_scene::parse_str(&v.to_string()).unwrap().data
    }

    #[test]
    fn every_drop_impact_gives_one_plop_at_its_time() {
        let s = scene(serde_json::Value::Null);
        let drops: Vec<f64> = s
            .layers
            .iter()
            .filter_map(|l| match l {
                Layer::Water(w) => Some(w.drops.iter().map(|d| d.t_impact)),
                _ => None,
            })
            .flatten()
            .collect();
        assert!(!drops.is_empty());
        let plops: Vec<f64> = events(&s)
            .iter()
            .filter(|e| e.kind == AutoKind::DropPlop)
            .map(|e| e.at_s)
            .collect();
        assert_eq!(plops, drops);
        assert_eq!(events(&s), events(&s));
    }

    #[test]
    fn sparks_crackle_and_rain_and_fire_get_beds() {
        let s = scene(serde_json::json!([
            { "type": "particles", "id": "sp", "kind": "sparks", "ramp": ["#ffffff"],
              "emitter": { "shape": "point", "x": 135, "y": 300 } },
            { "type": "particles", "id": "rn", "kind": "rain", "ramp": ["#ffffff"],
              "emitter": { "shape": "line", "x0": 0, "y0": 0, "x1": 270, "y1": 0 } },
            { "type": "particles", "id": "em", "kind": "embers", "ramp": ["#ffffff"],
              "emitter": { "shape": "point", "x": 10, "y": 300 } }
        ]));
        let e = events(&s);
        let pops = e.iter().filter(|e| e.kind == AutoKind::SparkPop).count();
        // Preset rate 25/s -> 10 pops/s over the 6 s fixture.
        assert_eq!(pops, 60);
        assert!(
            e.windows(2)
                .all(|w| w[0].layer != w[1].layer || w[0].at_s <= w[1].at_s)
        );
        assert!(e.iter().all(|e| e.at_s >= 0.0 && e.at_s < 6.0));
        assert_eq!(e.iter().filter(|e| e.kind == AutoKind::RainBed).count(), 1);
        assert!(e.iter().all(|e| e.layer != "em"), "embers make no sound");
    }

    #[test]
    fn auto_sounds_follow_their_layer_window() {
        let s = scene(serde_json::json!([
            { "type": "particles", "id": "sp", "kind": "sparks", "ramp": ["#ffffff"],
              "emitter": { "shape": "point", "x": 135, "y": 300 }, "start_s": 1.0, "end_s": 3.0 },
            { "type": "particles", "id": "rn", "kind": "rain", "ramp": ["#ffffff"],
              "emitter": { "shape": "line", "x0": 0, "y0": 0, "x1": 270, "y1": 0 },
              "start_s": 2.0, "fade_s": 0.5 },
            { "type": "fire", "id": "fire", "x0": 100, "y0": 200, "x1": 170, "y1": 320,
              "grid": [32, 48], "source": { "x": 135, "half_width_px": 8, "strength": 1.0 },
              "ramp": ["#ffffff"], "end_s": 4.0 },
            { "type": "water", "id": "lake", "y0": 300, "y1": 480, "color_far": "#ffffff",
              "color_near": "#ffffff",
              "sim": { "grid_scale": 2, "wave_speed_px_s": 40, "damping_per_s": 0.6,
                       "squash_far": 0.25, "squash_near": 0.6, "normal_strength": 3 },
              "reflection": { "fresnel_far": 0.5, "fresnel_near": 0.1 },
              "drops": [
                { "x": 100, "y": 400, "t_impact": 0.5, "fall_from_y": 100, "fall_time_s": 0.4, "radius_px": 6, "strength": 1 },
                { "x": 100, "y": 400, "t_impact": 4.5, "fall_from_y": 100, "fall_time_s": 0.4, "radius_px": 6, "strength": 1 }
              ],
              "drop_color": "#ffffff", "start_s": 1.0 }
        ]));
        let e = events(&s);
        let pops: Vec<&AutoEvent> = e.iter().filter(|e| e.kind == AutoKind::SparkPop).collect();
        // 10 pops/s over the 2 s window.
        assert_eq!(pops.len(), 20);
        assert!(pops.iter().all(|p| p.at_s >= 1.0 && p.at_s < 3.0));
        let rain = e.iter().find(|e| e.kind == AutoKind::RainBed).unwrap();
        assert_eq!((rain.at_s, rain.end_s, rain.fade_s), (2.0, 6.0, 0.5));
        let fire = e.iter().find(|e| e.kind == AutoKind::FireBed).unwrap();
        assert_eq!((fire.at_s, fire.end_s, fire.fade_s), (0.0, 4.0, 0.0));
        let plops: Vec<f64> = e
            .iter()
            .filter(|e| e.kind == AutoKind::DropPlop)
            .map(|e| e.at_s)
            .collect();
        assert_eq!(
            plops,
            vec![4.5],
            "the plop before the lake appears is dropped"
        );
    }
}
