//! Tier → model mapping per runtime, with the user override `tiers.toml`.
//!
//! Defaults: Claude fast=`haiku`, balanced=`sonnet`, deep=`opus`; Codex sets no model and maps the
//! tier to `model_reasoning_effort` low/medium/high; OpenCode and Pi inherit the session model.
//! `tiers.toml` sets a model per runtime and tier, for example:
//!
//! ```toml
//! [claude]
//! deep = "claude-opus-4-1"
//! [codex]
//! fast = "gpt-5-mini"
//! [opencode]
//! balanced = "anthropic/claude-sonnet-4-5"
//! ```

use crate::{Runtime, Tier};
use serde::Deserialize;
use std::collections::BTreeMap;
use std::path::Path;
use zf_core::Issue;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Tiers {
    models: BTreeMap<(Runtime, Tier), String>,
}

impl Default for Tiers {
    fn default() -> Self {
        let models = [
            (Tier::Fast, "haiku"),
            (Tier::Balanced, "sonnet"),
            (Tier::Deep, "opus"),
        ]
        .into_iter()
        .map(|(t, m)| ((Runtime::Claude, t), m.to_string()))
        .collect();
        Tiers { models }
    }
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Row {
    fast: Option<String>,
    balanced: Option<String>,
    deep: Option<String>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct File {
    claude: Option<Row>,
    codex: Option<Row>,
    opencode: Option<Row>,
    pi: Option<Row>,
}

impl Tiers {
    /// The model for `tier` in `rt`, or `None` to keep the runtime's own model.
    pub fn model(&self, rt: Runtime, tier: Tier) -> Option<&str> {
        self.models.get(&(rt, tier)).map(String::as_str)
    }

    /// Codex `model_reasoning_effort` for a tier.
    pub fn codex_effort(tier: Tier) -> &'static str {
        match tier {
            Tier::Fast => "low",
            Tier::Balanced => "medium",
            Tier::Deep => "high",
        }
    }

    /// Defaults with `text` (a `tiers.toml`) applied.
    pub fn parse(text: &str, path: &Path) -> Result<Tiers, Vec<Issue>> {
        let invalid = |msg: String| {
            vec![Issue::new(
                "agents.tiers.invalid",
                path.display().to_string(),
                msg,
                "Fix or delete the file. It takes tables [claude], [codex], [opencode], [pi] \
                 with string keys fast, balanced, deep, e.g. `[claude]\\ndeep = \"opus\"`.",
            )]
        };
        let file: File = toml::from_str(text)
            .map_err(|e| invalid(format!("cannot read {}: {e}", path.display())))?;
        let mut tiers = Tiers::default();
        for (rt, row) in [
            (Runtime::Claude, file.claude),
            (Runtime::Codex, file.codex),
            (Runtime::Opencode, file.opencode),
            (Runtime::Pi, file.pi),
        ] {
            let Some(row) = row else { continue };
            for (tier, model) in [
                (Tier::Fast, row.fast),
                (Tier::Balanced, row.balanced),
                (Tier::Deep, row.deep),
            ] {
                let Some(model) = model else { continue };
                if model.trim().is_empty() {
                    return Err(invalid(format!("[{rt}] {} is empty", tier.name())));
                }
                tiers.models.insert((rt, tier), model);
            }
        }
        Ok(tiers)
    }

    /// Defaults, overridden by the file at `path` when it exists.
    pub fn load(path: &Path) -> Result<Tiers, Vec<Issue>> {
        match std::fs::read_to_string(path) {
            Ok(text) => Tiers::parse(&text, path),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(Tiers::default()),
            Err(e) => Err(vec![Issue::new(
                "agents.tiers.invalid",
                path.display().to_string(),
                format!("cannot read {}: {e}", path.display()),
                "Check the file's permissions, or delete it to use the defaults.",
            )]),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn defaults() {
        let t = Tiers::default();
        assert_eq!(t.model(Runtime::Claude, Tier::Fast), Some("haiku"));
        assert_eq!(t.model(Runtime::Claude, Tier::Balanced), Some("sonnet"));
        assert_eq!(t.model(Runtime::Claude, Tier::Deep), Some("opus"));
        for rt in [Runtime::Codex, Runtime::Opencode, Runtime::Pi] {
            for tier in Tier::ALL {
                assert_eq!(t.model(rt, tier), None);
            }
        }
        assert_eq!(Tiers::codex_effort(Tier::Deep), "high");
    }

    #[test]
    fn override_file_applies_on_top_of_defaults() {
        let dir = tempfile::tempdir().unwrap();
        let p = dir.path().join("tiers.toml");
        std::fs::write(
            &p,
            "[claude]\ndeep = \"claude-opus-x\"\n[pi]\nfast = \"a/b\"\n",
        )
        .unwrap();
        let t = Tiers::load(&p).unwrap();
        assert_eq!(t.model(Runtime::Claude, Tier::Deep), Some("claude-opus-x"));
        assert_eq!(t.model(Runtime::Claude, Tier::Fast), Some("haiku"));
        assert_eq!(t.model(Runtime::Pi, Tier::Fast), Some("a/b"));
        assert_eq!(
            Tiers::load(&dir.path().join("none.toml")).unwrap(),
            Tiers::default()
        );
    }

    #[test]
    fn invalid_file_names_path_and_hint() {
        let p = Path::new("/x/tiers.toml");
        for bad in [
            "[claude\n",
            "[gemini]\nfast='x'\n",
            "[claude]\nhuge='x'\n",
            "[claude]\nfast=''\n",
            "[claude]\nfast=3\n",
        ] {
            let e = Tiers::parse(bad, p).unwrap_err();
            assert_eq!(e[0].code, "agents.tiers.invalid", "{bad}");
            assert_eq!(e[0].path, "/x/tiers.toml");
            assert!(e[0].hint.contains("[claude]"));
        }
    }
}
