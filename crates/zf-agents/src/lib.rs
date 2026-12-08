//! zapframe's skills and subagents, written once and rendered per agent runtime, plus the
//! headless `delegate` fallback for runtimes without subagents (ADR 0001: zapframe ships no LLM
//! client; the host agent orchestrates).
//!
//! # Sources
//!
//! Shipped inside the binary from `assets/`:
//! - `assets/skills/zapframe/SKILL.md`: the orchestrator skill. Frontmatter `name`, `description`.
//! - `assets/roles/<role>.md`: one file per role. Frontmatter `name` (the role, without the
//!   `zapframe-` prefix), `description`, `tier` (`fast` | `balanced` | `deep`) and optional `tools`
//!   (a comma-separated Claude Code tool list, used only for Claude subagents).
//!
//! Frontmatter is a block between two `---` lines of `key: value` pairs (values are plain text, no
//! quoting). The body after it is a template.
//!
//! # Template language
//!
//! Bodies may contain `{{name}}` or `{{name:arg}}`; nothing else is special. Variables:
//! - `{{question_ui}}`: how to ask the user a multiple-choice question. Claude Code renders
//!   "the AskUserQuestion tool"; every other runtime "your question tool if any, else numbered
//!   options in chat".
//! - `{{delegate_or_subagent:<role>}}`: how to hand work to a role. Runtimes with subagents
//!   (Claude Code, Codex, OpenCode) render "use the `zapframe-<role>` subagent"; runtimes without
//!   (Pi, generic `AGENTS.md`) render "run `zapframe delegate <role> "<task>"`". The skill at
//!   `~/.agents/skills`, read by both Codex and Pi, renders both: "use the `zapframe-<role>`
//!   subagent if your runtime has one, else run `zapframe delegate <role> "<task>"`".
//! - `{{runtime}}`: the runtime name (`claude`, `codex`, `opencode`, `pi`, `generic`, or `shared`).
//!
//! An unknown variable, an unknown role or an unclosed `{{` is a render error.
//!
//! # Installed layout (user-global)
//!
//! | runtime  | skill                                      | subagents                                   | MCP server                                  |
//! |----------|--------------------------------------------|---------------------------------------------|---------------------------------------------|
//! | claude   | `~/.claude/skills/zapframe/SKILL.md`        | `~/.claude/agents/zapframe-<role>.md`        | `claude mcp add --scope user zapframe`       |
//! | codex    | `~/.agents/skills/zapframe/SKILL.md`        | `~/.codex/agents/zapframe-<role>.toml`       | `[mcp_servers.zapframe]` in `~/.codex/config.toml` |
//! | opencode | `~/.config/opencode/skills/zapframe/SKILL.md` | `~/.config/opencode/agents/zapframe-<role>.md` | `mcp.servers.zapframe` in `~/.config/opencode/opencode.json` |
//! | pi       | `~/.agents/skills/zapframe/SKILL.md` (shared with codex) | none: `zapframe delegate`        | `mcpServers.zapframe` in `~/.pi/agent/mcp.json` |
//! | generic  | `<dir>/AGENTS.md` (only with an explicit dir) | none                                       | none                                        |
//!
//! OpenCode also reads `~/.claude/skills` and `~/.agents/skills`, so with Claude or Codex/Pi also
//! installed it can see more than one `zapframe` skill; zapframe still writes its own copy so the
//! OpenCode text names OpenCode's subagents and question UI.
//!
//! # Environment
//!
//! - `ZAPFRAME_AGENTS_HOME`: the home directory runtimes are installed into (default `$HOME`).
//!   `ZAPFRAME_HOME` is already zapframe's data directory, where the manifest lives.
//! - `XDG_CONFIG_HOME`: `tiers.toml` is read from `$XDG_CONFIG_HOME/zapframe/tiers.toml`, else
//!   `<home>/.config/zapframe/tiers.toml`.
//! - `ZAPFRAME_CLAUDE_BIN`, `ZAPFRAME_CODEX_BIN`, `ZAPFRAME_OPENCODE_BIN`, `ZAPFRAME_PI_BIN`: an
//!   explicit runtime binary (a missing path means "not installed").

mod config;
mod delegate;
mod install;
mod jsonedit;
mod manifest;
mod render;
mod tiers;

pub use delegate::{DelegateReport, DelegateRequest, delegate};
pub use install::{
    ConfigState, ConfigStatus, FileState, FileStatus, InstallOptions, InstallReport,
    RuntimeInstall, RuntimeStatus, StatusReport, UninstallReport, install, select_runtimes, status,
    uninstall,
};
pub use manifest::{ConfigEntry, ConfigKind, FileEntry, Manifest};
pub use render::{Flavor, Subagents, render_template};
pub use tiers::Tiers;

use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use std::ffi::OsString;
use std::path::{Path, PathBuf};
use zf_core::Issue;

/// An agent runtime zapframe can install into.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Runtime {
    Claude,
    Codex,
    Opencode,
    Pi,
    Generic,
}

impl Runtime {
    /// The runtimes with a binary and a user config dir, in delegate preference order.
    pub const DETECTABLE: [Runtime; 4] = [
        Runtime::Claude,
        Runtime::Codex,
        Runtime::Opencode,
        Runtime::Pi,
    ];

    pub fn name(self) -> &'static str {
        match self {
            Runtime::Claude => "claude",
            Runtime::Codex => "codex",
            Runtime::Opencode => "opencode",
            Runtime::Pi => "pi",
            Runtime::Generic => "generic",
        }
    }

    pub fn parse(s: &str) -> Option<Runtime> {
        [
            Runtime::Claude,
            Runtime::Codex,
            Runtime::Opencode,
            Runtime::Pi,
            Runtime::Generic,
        ]
        .into_iter()
        .find(|r| r.name() == s)
    }

    /// Whether a full zapframe run was verified in this runtime. Only Claude Code so far; the
    /// others get rendered files that are documented as untested.
    pub fn tested(self) -> bool {
        self == Runtime::Claude
    }

    /// The user config dir whose presence counts as "installed".
    fn config_dir(self, home: &Path) -> Option<PathBuf> {
        match self {
            Runtime::Claude => Some(home.join(".claude")),
            Runtime::Codex => Some(home.join(".codex")),
            Runtime::Opencode => Some(home.join(".config/opencode")),
            Runtime::Pi => Some(home.join(".pi")),
            Runtime::Generic => None,
        }
    }

    fn bin_env(self) -> Option<&'static str> {
        match self {
            Runtime::Claude => Some("ZAPFRAME_CLAUDE_BIN"),
            Runtime::Codex => Some("ZAPFRAME_CODEX_BIN"),
            Runtime::Opencode => Some("ZAPFRAME_OPENCODE_BIN"),
            Runtime::Pi => Some("ZAPFRAME_PI_BIN"),
            Runtime::Generic => None,
        }
    }
}

impl std::fmt::Display for Runtime {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(self.name())
    }
}

/// Effort tier of a role; mapped to a model per runtime by [`Tiers`].
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Tier {
    Fast,
    Balanced,
    Deep,
}

impl Tier {
    pub const ALL: [Tier; 3] = [Tier::Fast, Tier::Balanced, Tier::Deep];

    pub fn name(self) -> &'static str {
        match self {
            Tier::Fast => "fast",
            Tier::Balanced => "balanced",
            Tier::Deep => "deep",
        }
    }

    pub fn parse(s: &str) -> Option<Tier> {
        Tier::ALL.into_iter().find(|t| t.name() == s)
    }
}

/// One role prompt, parsed from `assets/roles/<name>.md`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct Role {
    pub name: String,
    pub description: String,
    pub tier: Tier,
    /// Claude Code tool list, as written (`Read, Grep, Bash`).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub tools: Option<String>,
    /// The body template (see the crate docs).
    #[serde(skip)]
    pub body: String,
}

impl Role {
    /// The installed subagent name, `zapframe-<role>`.
    pub fn agent_name(&self) -> String {
        format!("zapframe-{}", self.name)
    }
}

/// The orchestrator skill source.
pub const SKILL_SOURCE: &str = include_str!("../assets/skills/zapframe/SKILL.md");

/// Every role source, in workflow order.
pub const ROLE_SOURCES: &[(&str, &str)] = &[
    ("analyst", include_str!("../assets/roles/analyst.md")),
    (
        "visual-researcher",
        include_str!("../assets/roles/visual-researcher.md"),
    ),
    (
        "hook-strategist",
        include_str!("../assets/roles/hook-strategist.md"),
    ),
    (
        "scene-author",
        include_str!("../assets/roles/scene-author.md"),
    ),
    (
        "sprite-artist",
        include_str!("../assets/roles/sprite-artist.md"),
    ),
    ("animator", include_str!("../assets/roles/animator.md")),
    (
        "sound-designer",
        include_str!("../assets/roles/sound-designer.md"),
    ),
    (
        "qa-validator",
        include_str!("../assets/roles/qa-validator.md"),
    ),
];

/// Split `---\nkey: value\n---\nbody` into its keys and body.
pub(crate) fn frontmatter(src: &str) -> Result<(BTreeMap<String, String>, String), String> {
    // A checkout with CRLF line endings (Git on Windows) parses the same as LF.
    let src = &src.replace("\r\n", "\n");
    let rest = src
        .strip_prefix("---\n")
        .ok_or("missing opening `---` line")?;
    let end = rest.find("\n---\n").ok_or("missing closing `---` line")?;
    let mut keys = BTreeMap::new();
    for line in rest[..end].lines().filter(|l| !l.trim().is_empty()) {
        let (k, v) = line
            .split_once(':')
            .ok_or_else(|| format!("frontmatter line without `:`: {line}"))?;
        keys.insert(k.trim().to_string(), v.trim().to_string());
    }
    Ok((keys, rest[end + 5..].trim_start_matches('\n').to_string()))
}

fn parse_role(file: &str, src: &str) -> Result<Role, String> {
    let (mut k, body) = frontmatter(src).map_err(|e| format!("{file}: {e}"))?;
    let mut take = |key: &str| {
        k.remove(key)
            .filter(|v| !v.is_empty())
            .ok_or_else(|| format!("{file}: missing `{key}`"))
    };
    let name = take("name")?;
    let description = take("description")?;
    let tier = take("tier")?;
    let tier = Tier::parse(&tier).ok_or_else(|| format!("{file}: unknown tier `{tier}`"))?;
    if name != file {
        return Err(format!("{file}: `name` is `{name}`"));
    }
    Ok(Role {
        name,
        description,
        tier,
        tools: k.remove("tools").filter(|v| !v.is_empty()),
        body,
    })
}

/// Every shipped role. The sources are compiled in and checked by the tests, so a malformed one
/// is a build defect.
pub fn roles() -> Vec<Role> {
    ROLE_SOURCES
        .iter()
        .map(|(file, src)| parse_role(file, src).expect("shipped role parses"))
        .collect()
}

/// The role called `name`, or an `unknown_role` issue under `code_prefix`.
pub fn role(name: &str, code_prefix: &str) -> Result<Role, Issue> {
    let all = roles();
    let known: Vec<_> = all.iter().map(|r| r.name.clone()).collect();
    all.into_iter()
        .find(|r| r.name == name || r.agent_name() == name)
        .ok_or_else(|| {
            Issue::new(
                format!("{code_prefix}.unknown_role"),
                "/role",
                format!("unknown role `{name}`"),
                format!("Use one of: {}.", known.join(", ")),
            )
        })
}

/// Where zapframe installs and what it runs. Built from the environment by the CLI; tests build it
/// by hand so nothing touches the real home.
#[derive(Debug, Clone)]
pub struct Context {
    /// The home directory runtimes are installed into.
    pub home: PathBuf,
    /// zapframe's data directory (the manifest lives here).
    pub data_dir: PathBuf,
    /// zapframe's config directory (`tiers.toml`).
    pub config_dir: PathBuf,
    /// The zapframe binary registered as the MCP server (`<exe> mcp`).
    pub exe: PathBuf,
    /// The `PATH` searched for runtime binaries.
    pub path: Option<OsString>,
    /// Explicit runtime binaries (`ZAPFRAME_<RUNTIME>_BIN`); a missing file means "not found".
    pub bins: BTreeMap<Runtime, PathBuf>,
}

impl Context {
    /// From the process environment: `ZAPFRAME_AGENTS_HOME` or `$HOME`, `XDG_CONFIG_HOME`, `PATH`
    /// and `ZAPFRAME_<RUNTIME>_BIN`. `None` when no home directory is known.
    pub fn from_env(data_dir: PathBuf, exe: PathBuf) -> Option<Context> {
        let var = |k: &str| std::env::var_os(k).filter(|v| !v.is_empty());
        let home = var("ZAPFRAME_AGENTS_HOME")
            .or_else(|| var("HOME"))
            .or_else(|| var("USERPROFILE"))
            .map(PathBuf::from)?;
        let config_dir = var("XDG_CONFIG_HOME")
            .map(PathBuf::from)
            .unwrap_or_else(|| home.join(".config"))
            .join("zapframe");
        let bins = Runtime::DETECTABLE
            .into_iter()
            .filter_map(|r| Some((r, PathBuf::from(var(r.bin_env()?)?))))
            .collect();
        Some(Context {
            home,
            data_dir,
            config_dir,
            exe,
            path: var("PATH"),
            bins,
        })
    }

    pub fn manifest_path(&self) -> PathBuf {
        self.data_dir.join("agents-manifest.json")
    }

    pub fn tiers_path(&self) -> PathBuf {
        self.config_dir.join("tiers.toml")
    }

    /// The runtime's binary: its `ZAPFRAME_<RUNTIME>_BIN` override, else the first executable of
    /// that name on `PATH`.
    pub fn find_bin(&self, rt: Runtime) -> Option<PathBuf> {
        if let Some(p) = self.bins.get(&rt) {
            return p.is_file().then(|| p.clone());
        }
        if rt == Runtime::Generic {
            return None;
        }
        let name = rt.name();
        std::env::split_paths(self.path.as_ref()?)
            .flat_map(|d| {
                [
                    d.join(name),
                    d.join(format!("{name}.exe")),
                    d.join(format!("{name}.cmd")),
                ]
            })
            .find(|p| is_executable(p))
    }

    /// Runtimes whose binary is found or whose config dir exists, in preference order.
    pub fn detected(&self) -> Vec<Runtime> {
        Runtime::DETECTABLE
            .into_iter()
            .filter(|&r| {
                self.find_bin(r).is_some() || r.config_dir(&self.home).is_some_and(|d| d.is_dir())
            })
            .collect()
    }
}

fn is_executable(p: &Path) -> bool {
    let Ok(m) = std::fs::metadata(p) else {
        return false;
    };
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        m.is_file() && m.permissions().mode() & 0o111 != 0
    }
    #[cfg(not(unix))]
    {
        m.is_file()
    }
}

/// Hex blake3 of `bytes`, as stored in the manifest.
pub fn hash(bytes: &[u8]) -> String {
    blake3::hash(bytes).to_hex().to_string()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_shipped_role_parses_with_its_file_name() {
        let r = roles();
        assert_eq!(r.len(), 8);
        let names: Vec<_> = r.iter().map(|r| r.name.as_str()).collect();
        assert_eq!(
            names,
            [
                "analyst",
                "visual-researcher",
                "hook-strategist",
                "scene-author",
                "sprite-artist",
                "animator",
                "sound-designer",
                "qa-validator"
            ]
        );
        assert!(r.iter().all(|r| !r.description.is_empty()));
    }

    #[test]
    fn skill_source_has_name_and_description() {
        let (k, body) = frontmatter(SKILL_SOURCE).unwrap();
        assert_eq!(k["name"], "zapframe");
        assert!(!k["description"].is_empty());
        assert!(!body.is_empty());
    }

    #[test]
    fn role_lookup_accepts_prefixed_name_and_rejects_unknown() {
        assert_eq!(role("zapframe-animator", "x").unwrap().name, "animator");
        let e = role("nope", "delegate").unwrap_err();
        assert_eq!(e.code, "delegate.unknown_role");
        assert!(e.hint.contains("scene-author"));
    }

    #[test]
    fn malformed_role_is_rejected() {
        assert!(parse_role("a", "no frontmatter").is_err());
        assert!(parse_role("a", "---\nname: a\ndescription: d\ntier: huge\n---\nb").is_err());
        assert!(parse_role("a", "---\nname: b\ndescription: d\ntier: fast\n---\nb").is_err());
    }

    #[test]
    fn detection_uses_bins_and_config_dirs() {
        let home = tempfile::tempdir().unwrap();
        std::fs::create_dir_all(home.path().join(".codex")).unwrap();
        let fake = home.path().join("pi-bin");
        std::fs::write(&fake, "").unwrap();
        let ctx = Context {
            home: home.path().into(),
            data_dir: home.path().join("data"),
            config_dir: home.path().join("cfg"),
            exe: "/zf".into(),
            path: None,
            bins: [
                (Runtime::Pi, fake),
                (Runtime::Claude, home.path().join("missing")),
            ]
            .into(),
        };
        assert_eq!(ctx.detected(), [Runtime::Codex, Runtime::Pi]);
    }

    #[test]
    fn frontmatter_accepts_crlf_line_endings() {
        let (k, body) = frontmatter("---\r\nname: a\r\n---\r\nbody\r\n").unwrap();
        assert_eq!(k.get("name").map(String::as_str), Some("a"));
        assert_eq!(body.trim_end(), "body");
    }
}
