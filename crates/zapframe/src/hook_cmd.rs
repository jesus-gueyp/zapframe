//! `zapframe hook-report`: the measured hook signals of an exported video.

use std::path::Path;
use zf_core::Outcome;
use zf_social::hook::HookSignals;

pub fn hook_report(video: &Path, scene: Option<&Path>) -> Outcome<HookSignals> {
    let scene = scene
        .map(|p| crate::render_cmd::load_scene(p).map(|(s, _)| s))
        .transpose()?;
    zf_social::hook::measure(video, scene.as_ref())
}

pub fn human(h: &HookSignals) -> String {
    let mut s = format!("measured hook score {:.1}/10\n", h.measured_score);
    match h.first_change_s {
        Some(t) => s += &format!("first visible change: {t:.2} s\n"),
        None => s += "first visible change: none in 1.5 s\n",
    }
    s += &format!("motion: {:.3}\ncontrast: {:.2}\n", h.motion, h.contrast);
    match &h.text {
        Some(t) if t.covered_by.is_empty() => {
            s += &format!(
                "text: \"{}\" at {:.2} s, safe on every network\n",
                t.text, t.start_s
            )
        }
        Some(t) => {
            s += &format!(
                "text: \"{}\" at {:.2} s, may be covered on {}\n",
                t.text,
                t.start_s,
                t.covered_by.join(", ")
            )
        }
        None => s += "text: not scored (no scene)\n",
    }
    match h.sound_dbfs {
        Some(db) => s += &format!("sound (first second): {db:.1} dBFS\n"),
        None => s += "sound (first second): none\n",
    }
    for n in &h.notes {
        s += &format!("- {n}\n");
    }
    s.trim_end().to_string()
}
