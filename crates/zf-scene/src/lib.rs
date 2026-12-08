//! Scene specification v0: typed model, JSON Schema and validation.
//!
//! `parse_str` turns JSON text into a [`Scene`], reporting syntax, type and unknown-field errors with
//! JSON-pointer paths. `validate` then checks the rules JSON Schema cannot express and collects every
//! error with an actionable hint.

mod audio;
mod fx;
mod model;
mod parse;
pub mod safe_zones;
mod timeline;
mod timing;
mod validate;

pub use audio::*;
pub use fx::{
    CLOTH_MAX_SIDE, FIRE_GRID, FIRE_STEPS_PER_FRAME, GLASS_DROP_ASPECT, GLASS_DROP_GROWTH,
    GLASS_FADE_S, MAX_BOKEH, MAX_GLASS_CELLS, MAX_GLASS_DROPS, MAX_PARTICLES, ParticleParams,
    glass_cycle,
};
pub use model::*;
pub use parse::parse_str;
pub use timeline::{Mask, Opacity, OpacityKey, SceneFade, Window};
pub use timing::{
    SIM_MAX_DT, Snap, loop_snaps, sim_substeps, snap_hz, snap_period, snapped_motions,
};
pub use validate::validate;

use schemars::JsonSchema;
use serde::Serialize;
use std::path::Path;
use zf_core::{Issue, Outcome, Reported};

/// Facts about a valid scene, returned by `zapframe validate`.
#[derive(Debug, Clone, PartialEq, Serialize, JsonSchema)]
pub struct SceneSummary {
    /// Scene name.
    pub name: String,
    /// Clip length in seconds.
    pub duration_s: f64,
    /// Frames per second.
    pub fps: u32,
    /// Total frames: `round(duration_s * fps)`.
    pub frames: u32,
    /// Internal resolution `[width, height]`.
    pub internal: [u32; 2],
    /// Upscale factor to the 1080x1920 output.
    pub scale: u32,
    /// Number of palette entries.
    pub palette_len: usize,
    /// Number of layers.
    pub layers: usize,
}

/// JSON Schema of the scene format.
pub fn schema() -> serde_json::Value {
    serde_json::to_value(schemars::schema_for!(Scene)).expect("scene schema serializes")
}

/// Load a scene file, parse it and validate it.
pub fn load_and_validate(path: &Path) -> Outcome<SceneSummary> {
    let text = std::fs::read_to_string(path).map_err(|e| {
        vec![Issue::new(
            "scene.io",
            path.display().to_string(),
            format!("cannot read {}: {e}", path.display()),
            "Pass the path of an existing, readable UTF-8 JSON scene file.",
        )]
    })?;
    let text = text.strip_prefix('\u{feff}').unwrap_or(&text);
    let Reported { data: scene, .. } = parse_str(text)?;
    validate(&scene)
}
