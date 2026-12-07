//! Registering zapframe's MCP server (`<exe> mcp`) in each runtime's config, changing only
//! zapframe's own key.

use crate::jsonedit;
use crate::manifest::{ConfigEntry, ConfigKind};
use crate::{Context, Runtime};
use std::path::{Path, PathBuf};
use std::process::Command;
use zf_core::Issue;

pub const SERVER: &str = "zapframe";

/// A config file edit computed before anything is written.
#[derive(Debug, Clone)]
pub struct FileEdit {
    pub entry: ConfigEntry,
    pub path: PathBuf,
    /// The new full text.
    pub text: String,
    pub existed: bool,
}

/// What registering one runtime's MCP server takes.
#[derive(Debug, Clone)]
pub enum Plan {
    Edit(FileEdit),
    /// Run `claude mcp add` with this binary.
    ClaudeCli(PathBuf),
    /// Not registered; the warning says why.
    Skip(Issue),
}

fn json_location(kind: ConfigKind) -> (&'static [&'static str], &'static str) {
    match kind {
        ConfigKind::OpencodeJson => (&["mcp", "servers"], "mcp.servers.zapframe"),
        ConfigKind::PiJson => (&["mcpServers"], "mcpServers.zapframe"),
        _ => unreachable!("not a JSON config"),
    }
}

fn config_file(rt: Runtime, home: &Path) -> Option<(ConfigKind, PathBuf)> {
    match rt {
        Runtime::Codex => Some((ConfigKind::CodexToml, home.join(".codex/config.toml"))),
        Runtime::Opencode => Some((
            ConfigKind::OpencodeJson,
            home.join(".config/opencode/opencode.json"),
        )),
        Runtime::Pi => Some((ConfigKind::PiJson, home.join(".pi/agent/mcp.json"))),
        _ => None,
    }
}

fn invalid(path: &Path, why: &str) -> Issue {
    Issue::new(
        "agents.config.invalid",
        path.display().to_string(),
        format!("cannot edit {}: {why}", path.display()),
        "Fix the file's syntax (zapframe only adds its own `zapframe` server entry), then rerun \
         `zapframe agents install`.",
    )
}

/// `text` with `[mcp_servers.zapframe]` set to `<exe> mcp`.
pub fn codex_set(text: &str, exe: &Path) -> Result<String, String> {
    use toml_edit::{Array, DocumentMut, Item, Table, value};
    let mut doc: DocumentMut = text
        .parse()
        .map_err(|e: toml_edit::TomlError| e.to_string())?;
    if !doc.contains_key("mcp_servers") {
        let mut t = Table::new();
        t.set_implicit(true);
        doc.insert("mcp_servers", Item::Table(t));
    }
    let servers = doc["mcp_servers"]
        .as_table_like_mut()
        .ok_or("`mcp_servers` is not a table")?;
    let mut t = Table::new();
    t["command"] = value(exe.display().to_string());
    t["args"] = value(Array::from_iter(["mcp"]));
    servers.insert(SERVER, Item::Table(t));
    Ok(doc.to_string())
}

/// `text` without `[mcp_servers.zapframe]`, or `None` when it is not there.
pub fn codex_remove(text: &str) -> Result<Option<String>, String> {
    let mut doc: toml_edit::DocumentMut = text
        .parse()
        .map_err(|e: toml_edit::TomlError| e.to_string())?;
    let removed = doc
        .get_mut("mcp_servers")
        .and_then(|s| s.as_table_like_mut())
        .and_then(|s| s.remove(SERVER));
    Ok(removed.map(|_| doc.to_string()))
}

fn json_value(kind: ConfigKind, exe: &Path) -> serde_json::Value {
    let exe = exe.display().to_string();
    match kind {
        ConfigKind::OpencodeJson => {
            serde_json::json!({"type": "local", "command": [exe, "mcp"], "enabled": true})
        }
        _ => serde_json::json!({"command": exe, "args": ["mcp"]}),
    }
}

/// How to register `rt`'s MCP server. Errors when an existing config file cannot be parsed.
pub fn plan(ctx: &Context, rt: Runtime) -> Result<Plan, Issue> {
    if rt == Runtime::Claude {
        return Ok(match ctx.find_bin(Runtime::Claude) {
            Some(bin) => Plan::ClaudeCli(bin),
            None => Plan::Skip(Issue::new(
                "agents.mcp_skipped",
                "/claude",
                "the `claude` CLI was not found, so the zapframe MCP server was not registered",
                format!(
                    "Install Claude Code, or run `claude mcp add --scope user zapframe -- {} mcp` \
                     yourself. The skills also work through the CLI.",
                    ctx.exe.display()
                ),
            )),
        });
    }
    let Some((kind, path)) = config_file(rt, &ctx.home) else {
        return Ok(Plan::Skip(Issue::new(
            "agents.mcp_skipped",
            format!("/{rt}"),
            format!("{rt} has no MCP config zapframe can edit"),
            "Point the runtime at `zapframe mcp` (stdio) yourself, or use the CLI.",
        )));
    };
    if kind == ConfigKind::OpencodeJson && !path.exists() && path.with_extension("jsonc").exists() {
        return Ok(Plan::Skip(Issue::new(
            "agents.mcp_skipped",
            path.with_extension("jsonc").display().to_string(),
            "OpenCode is configured with opencode.jsonc (comments), which zapframe does not edit",
            format!(
                "Run `opencode mcp add zapframe -- {} mcp`, or add it under mcp.servers yourself.",
                ctx.exe.display()
            ),
        )));
    }
    let (existed, old) = match std::fs::read_to_string(&path) {
        Ok(t) => (true, t),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => (false, String::new()),
        Err(e) => return Err(invalid(&path, &e.to_string())),
    };
    let (text, key) = match kind {
        ConfigKind::CodexToml => (codex_set(&old, &ctx.exe), "mcp_servers.zapframe"),
        _ => {
            let (at, key) = json_location(kind);
            (
                jsonedit::set(&old, at, SERVER, &json_value(kind, &ctx.exe)),
                key,
            )
        }
    };
    let text = text.map_err(|e| invalid(&path, &e))?;
    Ok(Plan::Edit(FileEdit {
        entry: ConfigEntry {
            runtime: rt,
            kind,
            file: Some(path.clone()),
            key: key.into(),
        },
        path,
        text,
        existed,
    }))
}

/// `<file>.zapframe-backup`, or the first free `<file>.zapframe-backup.N`.
pub fn backup_path(path: &Path) -> PathBuf {
    let base = format!("{}.zapframe-backup", path.display());
    let mut p = PathBuf::from(&base);
    let mut n = 1;
    while p.exists() {
        p = PathBuf::from(format!("{base}.{n}"));
        n += 1;
    }
    p
}

/// Run a runtime CLI; `Err` carries the stderr tail.
pub fn run(bin: &Path, args: &[&str]) -> Result<String, String> {
    let out = Command::new(bin)
        .args(args)
        .stdin(std::process::Stdio::null())
        .output()
        .map_err(|e| format!("cannot run {}: {e}", bin.display()))?;
    if out.status.success() {
        Ok(String::from_utf8_lossy(&out.stdout).into_owned())
    } else {
        Err(tail(&String::from_utf8_lossy(&out.stderr)))
    }
}

/// The last lines (at most ~2000 chars) of `s`.
pub fn tail(s: &str) -> String {
    let lines: Vec<&str> = s.trim_end().lines().collect();
    let t = lines[lines.len().saturating_sub(20)..].join("\n");
    match t.char_indices().rev().nth(2000) {
        Some((i, _)) => t[i..].to_string(),
        None => t,
    }
}

/// `claude mcp add --scope user zapframe -- <exe> mcp` (after removing a stale entry).
pub fn claude_add(bin: &Path, exe: &Path) -> Result<ConfigEntry, String> {
    let _ = run(bin, &["mcp", "remove", "--scope", "user", SERVER]);
    let exe = exe.display().to_string();
    run(
        bin,
        &["mcp", "add", "--scope", "user", SERVER, "--", &exe, "mcp"],
    )?;
    Ok(ConfigEntry {
        runtime: Runtime::Claude,
        kind: ConfigKind::ClaudeCli,
        file: None,
        key: SERVER.into(),
    })
}

/// Remove zapframe's key described by `entry`. `Ok(false)` when it was already gone.
pub fn remove(entry: &ConfigEntry, ctx: &Context) -> Result<bool, String> {
    match entry.kind {
        ConfigKind::ClaudeCli => {
            let bin = ctx
                .find_bin(Runtime::Claude)
                .ok_or("the `claude` CLI was not found")?;
            run(&bin, &["mcp", "remove", "--scope", "user", SERVER]).map(|_| true)
        }
        kind => {
            let path = entry.file.as_ref().ok_or("no file recorded")?;
            let old = match std::fs::read_to_string(path) {
                Ok(t) => t,
                Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(false),
                Err(e) => return Err(e.to_string()),
            };
            let new = match kind {
                ConfigKind::CodexToml => codex_remove(&old)?,
                _ => {
                    let (at, _) = json_location(kind);
                    jsonedit::remove(&old, at, SERVER)?
                }
            };
            match new {
                Some(text) => std::fs::write(path, text)
                    .map(|_| true)
                    .map_err(|e| e.to_string()),
                None => Ok(false),
            }
        }
    }
}

/// Whether zapframe's key is present (`None`: cannot tell, e.g. Claude's CLI-managed config).
pub fn present(entry: &ConfigEntry) -> Option<bool> {
    let path = entry.file.as_ref()?;
    let text = std::fs::read_to_string(path).ok()?;
    match entry.kind {
        ConfigKind::ClaudeCli => None,
        ConfigKind::CodexToml => {
            let doc: toml_edit::DocumentMut = text.parse().ok()?;
            Some(
                doc.get("mcp_servers")
                    .and_then(|s| s.as_table_like())
                    .is_some_and(|s| s.contains_key(SERVER)),
            )
        }
        kind => {
            let (at, _) = json_location(kind);
            jsonedit::get(&text, at, SERVER).ok().map(|v| v.is_some())
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const CODEX: &str = "# my codex config\nmodel = \"gpt-5\"   # keep me\n\n[profiles.fast]\nmodel = \"gpt-5-mini\"\n\n[mcp_servers.other]\ncommand = \"other\"\nargs = [\"--x\"]\n";

    #[test]
    fn codex_edit_preserves_foreign_content_and_round_trips() {
        let out = codex_set(CODEX, Path::new("/bin/zapframe")).unwrap();
        assert!(out.starts_with(CODEX.trim_end()), "{out}");
        let v: toml::Table = out.parse().unwrap();
        assert_eq!(
            v["mcp_servers"]["zapframe"]["command"].as_str(),
            Some("/bin/zapframe")
        );
        assert_eq!(
            v["mcp_servers"]["zapframe"]["args"][0].as_str(),
            Some("mcp")
        );
        assert_eq!(v["mcp_servers"]["other"]["command"].as_str(), Some("other"));
        assert_eq!(codex_set(&out, Path::new("/bin/zapframe")).unwrap(), out);
        assert_eq!(codex_remove(&out).unwrap().unwrap(), CODEX);
        assert_eq!(codex_remove(CODEX).unwrap(), None);
    }

    #[test]
    fn codex_edit_of_empty_file_uses_dotted_header() {
        let out = codex_set("", Path::new("/zf")).unwrap();
        assert_eq!(
            out,
            "[mcp_servers.zapframe]\ncommand = \"/zf\"\nargs = [\"mcp\"]\n"
        );
        assert!(codex_set("mcp_servers = 3\n", Path::new("/zf")).is_err());
        assert!(codex_set("[broken\n", Path::new("/zf")).is_err());
    }

    #[test]
    fn tail_keeps_last_lines() {
        let s: String = (0..50).map(|i| format!("l{i}\n")).collect();
        let t = tail(&s);
        assert!(t.starts_with("l30") && t.ends_with("l49"));
    }
}
