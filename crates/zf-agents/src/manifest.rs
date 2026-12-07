//! `agents-manifest.json`: every file and config key zapframe installed, for status, drift and
//! uninstall.

use crate::Runtime;
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use zf_core::Issue;

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Manifest {
    /// Manifest format version (1).
    pub version: u32,
    /// The zapframe version that last wrote it.
    pub zapframe_version: String,
    pub runtimes: BTreeMap<Runtime, RuntimeEntry>,
    pub files: Vec<FileEntry>,
    pub config: Vec<ConfigEntry>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct RuntimeEntry {
    /// Whether a full zapframe run was verified in this runtime.
    pub tested: bool,
}

/// One file zapframe wrote. A file shared by two runtimes (`~/.agents/skills`) has one entry per
/// runtime and is removed with the last of them.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct FileEntry {
    pub runtime: Runtime,
    pub path: PathBuf,
    /// Hex blake3 of the content written.
    pub hash: String,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ConfigKind {
    /// `claude mcp add --scope user` (stored by Claude Code in `~/.claude.json`).
    ClaudeCli,
    /// A TOML table in `~/.codex/config.toml`.
    CodexToml,
    /// A key in `~/.config/opencode/opencode.json`.
    OpencodeJson,
    /// A key in `~/.pi/agent/mcp.json`.
    PiJson,
}

/// One config key zapframe added.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ConfigEntry {
    pub runtime: Runtime,
    pub kind: ConfigKind,
    /// The edited file (none for `claude_cli`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub file: Option<PathBuf>,
    /// Dotted key, e.g. `mcp_servers.zapframe`.
    pub key: String,
}

impl Default for Manifest {
    fn default() -> Self {
        Manifest {
            version: 1,
            zapframe_version: env!("CARGO_PKG_VERSION").to_string(),
            runtimes: BTreeMap::new(),
            files: Vec::new(),
            config: Vec::new(),
        }
    }
}

impl Manifest {
    /// The manifest at `path`, or an empty one when there is none.
    pub fn load(path: &Path) -> Result<Manifest, Vec<Issue>> {
        let text = match std::fs::read_to_string(path) {
            Ok(t) => t,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(Manifest::default()),
            Err(e) => return Err(vec![invalid(path, &e.to_string())]),
        };
        serde_json::from_str(&text).map_err(|e| vec![invalid(path, &e.to_string())])
    }

    /// Write it (pretty JSON), or delete the file when nothing is installed.
    pub fn save(&self, path: &Path) -> Result<(), Vec<Issue>> {
        let io = |e: std::io::Error| {
            vec![Issue::new(
                "agents.io",
                path.display().to_string(),
                format!("cannot write {}: {e}", path.display()),
                "Check the permissions of zapframe's data directory (ZAPFRAME_HOME).",
            )]
        };
        if self.runtimes.is_empty() && self.files.is_empty() && self.config.is_empty() {
            return match std::fs::remove_file(path) {
                Err(e) if e.kind() != std::io::ErrorKind::NotFound => Err(io(e)),
                _ => Ok(()),
            };
        }
        if let Some(dir) = path.parent() {
            std::fs::create_dir_all(dir).map_err(io)?;
        }
        let mut m = self.clone();
        m.zapframe_version = env!("CARGO_PKG_VERSION").to_string();
        std::fs::write(
            path,
            serde_json::to_string_pretty(&m).expect("manifest serializes") + "\n",
        )
        .map_err(io)
    }

    /// Whether any runtime's entry owns `path`.
    pub fn owns(&self, path: &Path) -> Option<&FileEntry> {
        self.files.iter().find(|f| f.path == path)
    }
}

fn invalid(path: &Path, why: &str) -> Issue {
    Issue::new(
        "agents.manifest.invalid",
        path.display().to_string(),
        format!("cannot read the agents manifest {}: {why}", path.display()),
        "Restore it from a backup, or delete it and reinstall with `zapframe agents install --force`.",
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn round_trip_and_empty_deletes() {
        let dir = tempfile::tempdir().unwrap();
        let p = dir.path().join("sub/agents-manifest.json");
        assert_eq!(Manifest::load(&p).unwrap(), Manifest::default());
        let mut m = Manifest::default();
        m.runtimes
            .insert(Runtime::Claude, RuntimeEntry { tested: true });
        m.files.push(FileEntry {
            runtime: Runtime::Claude,
            path: "/h/.claude/agents/zapframe-animator.md".into(),
            hash: "abc".into(),
        });
        m.config.push(ConfigEntry {
            runtime: Runtime::Codex,
            kind: ConfigKind::CodexToml,
            file: Some("/h/.codex/config.toml".into()),
            key: "mcp_servers.zapframe".into(),
        });
        m.save(&p).unwrap();
        let text = std::fs::read_to_string(&p).unwrap();
        assert!(text.contains("\"codex_toml\"") && text.contains("\"tested\": true"));
        assert_eq!(Manifest::load(&p).unwrap(), m);
        Manifest::default().save(&p).unwrap();
        assert!(!p.exists());
    }

    #[test]
    fn invalid_manifest_is_an_error() {
        let dir = tempfile::tempdir().unwrap();
        let p = dir.path().join("m.json");
        std::fs::write(&p, "{").unwrap();
        assert_eq!(
            Manifest::load(&p).unwrap_err()[0].code,
            "agents.manifest.invalid"
        );
    }
}
