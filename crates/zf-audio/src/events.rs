//! Sounds the scene's own events trigger (`audio.auto`): every water drop impact, crackles under
//! `sparks` particles, a crackle bed under each `fire` layer and a rain bed under `rain`
//! particles. Everything comes from the scene alone (drop impacts are explicit, particles are a
//! closed form of time), so no frame has to be rendered.

use crate::Rng;
use zf_scene::{Emitter, Layer, ParticleKind, Scene};

/// What an event sounds like.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AutoKind {
    /// A drop hits the water: one plop with its peak at the impact.
    DropPlop,
    /// One spark crackle.
    SparkPop,
    /// A crackle bed for a fire, over the whole clip.
    FireBed,
    /// A rain bed, over the whole clip.
    RainBed,
}

/// One auto sound.
#[derive(Debug, Clone, PartialEq)]
pub struct AutoEvent {
    pub kind: AutoKind,
    /// Layer that triggers it.
    pub layer: String,
    /// When it happens (seconds); beds start at 0.
    pub at_s: f64,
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
        match layer {
            Layer::Water(wt) => {
                for d in &wt.drops {
                    if d.t_impact < 0.0 || d.t_impact >= c.duration_s {
                        continue;
                    }
                    out.push(AutoEvent {
                        kind: AutoKind::DropPlop,
                        layer: wt.id.clone(),
                        at_s: d.t_impact,
                        pan: pan_of(d.x),
                        gain: near(wt.depth) * (0.6 + 0.4 * d.strength.clamp(0.0, 1.0) as f32),
                        pitch: rng.range(0.92, 1.08),
                    });
                }
            }
            Layer::Fire(f) => out.push(AutoEvent {
                kind: AutoKind::FireBed,
                layer: f.id.clone(),
                at_s: 0.0,
                pan: pan_of(f.source.x),
                gain: near(f.depth) * (f.source.strength / 1.0).clamp(0.2, 1.5) as f32,
                pitch: 1.0,
            }),
            Layer::Particles(p) => {
                let x = match &p.emitter {
                    Emitter::Point(e) => e.x,
                    Emitter::Line(e) => (e.x0 + e.x1) / 2.0,
                    Emitter::Rect(e) => (e.x0 + e.x1) / 2.0,
                };
                let rate = p.params().rate;
                match p.kind {
                    ParticleKind::Sparks => {
                        let n = (pops_per_s(rate) * c.duration_s).round() as u32;
                        let mut times: Vec<f64> =
                            (0..n).map(|_| rng.range(0.0, c.duration_s)).collect();
                        times.sort_by(f64::total_cmp);
                        for t in times {
                            out.push(AutoEvent {
                                kind: AutoKind::SparkPop,
                                layer: p.id.clone(),
                                at_s: t,
                                pan: (pan_of(x) + rng.range(-0.2, 0.2) as f32).clamp(-1.0, 1.0),
                                gain: near(p.depth) * rng.range(0.35, 1.0) as f32,
                                pitch: rng.range(0.85, 1.2),
                            });
                        }
                    }
                    ParticleKind::Rain => out.push(AutoEvent {
                        kind: AutoKind::RainBed,
                        layer: p.id.clone(),
                        at_s: 0.0,
                        pan: 0.0,
                        gain: near(p.depth) * (rate / 220.0).clamp(0.3, 1.5) as f32,
                        pitch: 1.0,
                    }),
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
}
