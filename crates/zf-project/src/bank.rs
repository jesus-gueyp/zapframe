//! The grilling question bank shipped inside the binary (`questions.json`).
//!
//! Every question is multiple choice: the first option is the recommended one and `other` (with a
//! free text) is always accepted. A `dynamic` question has no fixed options: the agent supplies them
//! at runtime (for example the hook strategist's 3 openings) and records the chosen one as text.

use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
use std::sync::OnceLock;

/// The implicit choice every question accepts; it requires a text.
pub const OTHER: &str = "other";

/// Grilling block a question belongs to, in the order they are asked.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum Block {
    Message,
    Character,
    Palette,
    Hook,
    Sound,
    Ending,
}

impl Block {
    pub const ALL: [Block; 6] = [
        Block::Message,
        Block::Character,
        Block::Palette,
        Block::Hook,
        Block::Sound,
        Block::Ending,
    ];

    pub fn name(self) -> &'static str {
        match self {
            Block::Message => "message",
            Block::Character => "character",
            Block::Palette => "palette",
            Block::Hook => "hook",
            Block::Sound => "sound",
            Block::Ending => "ending",
        }
    }

    pub fn parse(s: &str) -> Option<Block> {
        Block::ALL.into_iter().find(|b| b.name() == s)
    }
}

/// A text in Spanish and English.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct I18n {
    pub en: String,
    pub es: String,
}

/// One fixed option of a question.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct Choice {
    /// Stable id passed to `zapframe project answer`.
    pub id: String,
    /// True only on the first option: the recommended one.
    #[serde(default)]
    pub recommended: bool,
    pub label: I18n,
    pub description: I18n,
}

/// Ask a question only when another one was answered with one of `any_of`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct When {
    pub question: String,
    pub any_of: Vec<String>,
}

/// One grilling question.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct Question {
    pub id: String,
    pub block: Block,
    /// Must be answered (when it applies) before the build.
    #[serde(default)]
    pub required: bool,
    /// Options are supplied by the agent at runtime; the answer's `text` holds the chosen one.
    #[serde(default)]
    pub dynamic: bool,
    /// Only asked when this condition holds.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub when: Option<When>,
    /// Scene field the answer maps to, when there is one.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub maps_to: Option<String>,
    pub prompt: I18n,
    /// Fixed options, recommended first. `other` is always accepted on top of these.
    pub options: Vec<Choice>,
}

/// The whole bank, as `zapframe questions` prints it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct Bank {
    pub version: u32,
    pub questions: Vec<Question>,
}

impl Bank {
    pub fn get(&self, id: &str) -> Option<&Question> {
        self.questions.iter().find(|q| q.id == id)
    }

    /// The questions of one block, or all of them.
    pub fn filtered(&self, block: Option<Block>) -> Bank {
        Bank {
            version: self.version,
            questions: self
                .questions
                .iter()
                .filter(|q| block.is_none_or(|b| q.block == b))
                .cloned()
                .collect(),
        }
    }
}

/// The shipped bank.
pub fn bank() -> &'static Bank {
    static BANK: OnceLock<Bank> = OnceLock::new();
    BANK.get_or_init(|| {
        serde_json::from_str(include_str!("questions.json")).expect("questions.json is valid")
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::HashSet;

    #[test]
    fn bank_parses_and_has_12_to_16_questions() {
        let n = bank().questions.len();
        assert!((12..=16).contains(&n), "{n} questions");
    }

    #[test]
    fn ids_are_unique_and_other_is_never_listed() {
        let mut seen = HashSet::new();
        for q in &bank().questions {
            assert!(seen.insert(q.id.as_str()), "duplicate question {}", q.id);
            let mut opts = HashSet::new();
            for o in &q.options {
                assert!(
                    opts.insert(o.id.as_str()),
                    "duplicate option {}/{}",
                    q.id,
                    o.id
                );
                assert_ne!(o.id, OTHER, "{}: `other` is implicit", q.id);
            }
        }
    }

    #[test]
    fn first_option_and_only_it_is_recommended() {
        for q in &bank().questions {
            if q.dynamic {
                assert!(
                    q.options.is_empty(),
                    "{}: dynamic has no fixed options",
                    q.id
                );
                continue;
            }
            assert!(q.options.len() >= 2, "{}", q.id);
            assert!(q.options[0].recommended, "{}", q.id);
            assert!(q.options[1..].iter().all(|o| !o.recommended), "{}", q.id);
        }
    }

    #[test]
    fn texts_are_bilingual() {
        for q in &bank().questions {
            assert!(
                !q.prompt.en.is_empty() && !q.prompt.es.is_empty(),
                "{}",
                q.id
            );
            for o in &q.options {
                for t in [&o.label, &o.description] {
                    assert!(!t.en.is_empty() && !t.es.is_empty(), "{}/{}", q.id, o.id);
                }
            }
        }
    }

    #[test]
    fn when_refers_to_an_earlier_question_and_its_options() {
        let b = bank();
        for (i, q) in b.questions.iter().enumerate() {
            let Some(w) = &q.when else { continue };
            let pos = b.questions.iter().position(|d| d.id == w.question);
            let pos = pos.unwrap_or_else(|| panic!("{}: unknown {}", q.id, w.question));
            assert!(pos < i, "{}: dependency must come first", q.id);
            let dep = &b.questions[pos];
            for c in &w.any_of {
                assert!(dep.options.iter().any(|o| &o.id == c), "{}: {c}", q.id);
            }
        }
    }

    #[test]
    fn every_block_is_covered_and_in_order() {
        let blocks: Vec<Block> = bank().questions.iter().map(|q| q.block).collect();
        for b in Block::ALL {
            assert!(blocks.contains(&b), "{}", b.name());
        }
        let order = |b: Block| Block::ALL.iter().position(|x| *x == b).unwrap();
        assert!(blocks.windows(2).all(|w| order(w[0]) <= order(w[1])));
    }

    #[test]
    fn voice_fx_matches_scene_presets() {
        let q = bank().get("voice_fx").unwrap();
        let ids: Vec<&str> = q.options.iter().map(|o| o.id.as_str()).collect();
        let presets: Vec<&str> = zf_scene::VoicePreset::ALL
            .iter()
            .map(|p| p.name())
            .collect();
        assert_eq!(ids, presets);
        assert_eq!(q.maps_to.as_deref(), Some("audio.voice[].preset"));
    }

    #[test]
    fn music_matches_scene_styles() {
        let q = bank().get("music").unwrap();
        for o in &q.options {
            if o.id != "none" {
                let v = serde_json::Value::String(o.id.clone());
                assert!(
                    serde_json::from_value::<zf_scene::MusicStyle>(v).is_ok(),
                    "{}",
                    o.id
                );
            }
        }
        assert_eq!(q.maps_to.as_deref(), Some("audio.music.style"));
    }

    #[test]
    fn hook_and_message_are_dynamic() {
        assert!(bank().get("hook").unwrap().dynamic);
        assert!(bank().get("message").unwrap().dynamic);
    }
}
