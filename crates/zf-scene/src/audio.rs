//! The scene's soundtrack: procedural music, earshot ambience beds and cues, sound effects the
//! scene's own events trigger, and the user's recorded voice clips with an FX preset. Doc comments
//! here end up in the JSON Schema agents read.

use schemars::JsonSchema;
use serde::{Deserialize, Serialize};

/// The soundtrack. Every part is optional; the mix is normalized to -15 LUFS with a true peak at or
/// below -1.5 dBTP, so `gain_db` values only set the balance between parts.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct Audio {
    /// Procedural, seeded music. No music when absent.
    #[serde(default)]
    pub music: Option<Music>,
    /// Ambience beds made by earshot from a description, looped under the clip.
    #[serde(default)]
    pub ambience: Vec<Ambience>,
    /// One-shot sound effects made by earshot from a description, placed at a time.
    #[serde(default)]
    pub cues: Vec<Cue>,
    /// Sound effects the scene's events trigger by themselves: a plop at every water drop impact,
    /// crackles under `sparks` particles, a crackle bed under every `fire` layer and a rain bed
    /// under `rain` particles. Defaults to on.
    #[serde(default)]
    pub auto: AutoSfx,
    /// The user's recorded voice clips (zapframe never records or synthesizes a voice).
    #[serde(default)]
    pub voice: Vec<VoiceClip>,
}

/// Music style.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum MusicStyle {
    /// Slow drones, soft pads and a sparse arpeggio.
    #[default]
    Ambient,
    /// 8-bit console voices: two pulse waves, a triangle bass and a noise drum.
    Chiptune,
}

/// Musical mode of the key.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum Mode {
    Major,
    #[default]
    Minor,
    Dorian,
    Lydian,
}

/// Procedural music: the same scene seed and fields always give the same music. In a looping scene
/// the music is written so its last bar flows into its first.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct Music {
    /// `ambient` (the default) or `chiptune`.
    #[serde(default)]
    pub style: MusicStyle,
    /// Root note of the key: `C`, `C#`, `D`, `Eb`, `E`, `F`, `F#`, `G`, `Ab`, `A`, `Bb` or `B`.
    /// Defaults to `A`.
    #[serde(default = "default_root")]
    pub root: String,
    /// Mode of the key. Defaults to `minor`.
    #[serde(default)]
    pub mode: Mode,
    /// Tempo in beats per minute, 40 to 200. Defaults to 72 (ambient) or 120 (chiptune). In a
    /// looping scene the tempo snaps so a whole number of bars fills the clip.
    #[serde(default)]
    pub tempo_bpm: Option<f64>,
    /// Level in dB relative to the other parts, -40 to 0. Defaults to -10.
    #[serde(default = "default_music_gain")]
    pub gain_db: f64,
}

/// An earshot ambience bed, looped over `start_s..end_s` with short fades.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct Ambience {
    /// Unique id among the sounds of the scene.
    pub id: String,
    /// What it should sound like, in words, e.g. `"night forest with crickets"`.
    pub want: String,
    /// Level in dB relative to the other parts, -40 to 0. Defaults to -14.
    #[serde(default = "default_ambience_gain")]
    pub gain_db: f64,
    /// Start time (seconds). Defaults to 0.
    #[serde(default)]
    pub start_s: f64,
    /// End time (seconds). Defaults to the clip end.
    #[serde(default)]
    pub end_s: Option<f64>,
}

/// A one-shot earshot sound effect.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct Cue {
    /// Unique id among the sounds of the scene.
    pub id: String,
    /// What it should sound like, in words, e.g. `"a heavy wooden door thud"`.
    pub want: String,
    /// When the sound starts (seconds), 0 to `duration_s`.
    pub at_s: f64,
    /// Length asked of earshot in seconds, 0.05 to 10. Defaults to 1.
    #[serde(default = "default_cue_dur")]
    pub dur_s: f64,
    /// Level in dB relative to the other parts, -40 to 0. Defaults to -6.
    #[serde(default = "default_cue_gain")]
    pub gain_db: f64,
}

/// Sound effects triggered by the scene's own events.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct AutoSfx {
    /// Whether events trigger sounds. Defaults to true.
    #[serde(default = "default_true")]
    pub enabled: bool,
    /// Level in dB relative to the other parts, -40 to 0. Defaults to -9.
    #[serde(default = "default_auto_gain")]
    pub gain_db: f64,
}

impl Default for AutoSfx {
    fn default() -> Self {
        AutoSfx {
            enabled: true,
            gain_db: default_auto_gain(),
        }
    }
}

/// A voice FX preset.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum VoicePreset {
    /// The clip as recorded (gate and gentle EQ only).
    #[default]
    None,
    /// Lower pitch and formants: a big, calm voice.
    Deep,
    /// Higher pitch and formants: a small, quick voice.
    High,
    /// Band-limited and saturated: a voice over a radio or a phone.
    Radio,
    /// Much lower pitch, growl and a dark room: a monster.
    Monster,
    /// Flattened pitch with a metallic ring: a robot.
    Robot,
}

impl VoicePreset {
    pub const ALL: [VoicePreset; 6] = [
        VoicePreset::None,
        VoicePreset::Deep,
        VoicePreset::High,
        VoicePreset::Radio,
        VoicePreset::Monster,
        VoicePreset::Robot,
    ];

    pub fn name(self) -> &'static str {
        match self {
            VoicePreset::None => "none",
            VoicePreset::Deep => "deep",
            VoicePreset::High => "high",
            VoicePreset::Radio => "radio",
            VoicePreset::Monster => "monster",
            VoicePreset::Robot => "robot",
        }
    }
}

/// One of the user's recorded voice clips.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct VoiceClip {
    /// Unique id among the sounds of the scene.
    pub id: String,
    /// Audio file (WAV, M4A, MP3, FLAC, OGG), relative to the scene file's folder.
    pub file: String,
    /// When the clip starts (seconds), 0 to `duration_s`. A clip that runs past the end is cut
    /// with a short fade.
    pub at_s: f64,
    /// FX preset. Defaults to `none`.
    #[serde(default)]
    pub preset: VoicePreset,
    /// Level in dB relative to the other parts, -40 to 12. Defaults to 0.
    #[serde(default)]
    pub gain_db: f64,
}

fn default_root() -> String {
    "A".to_string()
}

fn default_music_gain() -> f64 {
    -10.0
}

fn default_ambience_gain() -> f64 {
    -14.0
}

fn default_cue_dur() -> f64 {
    1.0
}

fn default_cue_gain() -> f64 {
    -6.0
}

fn default_auto_gain() -> f64 {
    -9.0
}

fn default_true() -> bool {
    true
}

/// Semitone of a root note name above C (`C` 0 … `B` 11), or `None` if it is not one.
pub fn root_semitone(root: &str) -> Option<u8> {
    let s = match root {
        "C" | "B#" => 0,
        "C#" | "Db" => 1,
        "D" => 2,
        "D#" | "Eb" => 3,
        "E" | "Fb" => 4,
        "F" | "E#" => 5,
        "F#" | "Gb" => 6,
        "G" => 7,
        "G#" | "Ab" => 8,
        "A" => 9,
        "A#" | "Bb" => 10,
        "B" | "Cb" => 11,
        _ => return None,
    };
    Some(s)
}
