//! `install`, `status` and `uninstall` against the manifest.

use crate::config::{self, Plan};
use crate::manifest::{ConfigEntry, FileEntry, Manifest, RuntimeEntry};
use crate::render::{self, Planned};
use crate::tiers::Tiers;
use crate::{Context, Runtime, hash};
use serde::Serialize;
use std::collections::BTreeSet;
use std::path::{Path, PathBuf};
use zf_core::{Issue, Outcome, Reported};

#[derive(Debug, Clone, Default)]
pub struct InstallOptions {
    /// Overwrite files zapframe did not write (or that were edited), backing them up first.
    pub force: bool,
    /// Where `generic` writes `AGENTS.md`; without it the snippet is only returned.
    pub generic_dir: Option<PathBuf>,
}

#[derive(Debug, Clone, Serialize)]
pub struct RuntimeInstall {
    pub runtime: Runtime,
    pub tested: bool,
    pub files: Vec<PathBuf>,
    pub config: Vec<ConfigEntry>,
}

#[derive(Debug, Clone, Serialize)]
pub struct InstallReport {
    pub manifest: PathBuf,
    pub runtimes: Vec<RuntimeInstall>,
    /// Backups made by `--force` (overwritten files) and before the first config edit.
    pub backups: Vec<PathBuf>,
    /// The generic `AGENTS.md` text, when `generic` was selected without a directory.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub generic_snippet: Option<String>,
}

fn io(path: &Path, what: &str, e: &std::io::Error) -> Vec<Issue> {
    vec![Issue::new(
        "agents.io",
        path.display().to_string(),
        format!("cannot {what} {}: {e}", path.display()),
        "Check the permissions of that directory.",
    )]
}

/// The runtimes to act on: `explicit`, else every detectable one with `all`, else the detected
/// ones. `generic` is only included when asked for (or with `all` and a directory).
pub fn select_runtimes(
    ctx: &Context,
    explicit: &[Runtime],
    all: bool,
    generic_dir: Option<&Path>,
) -> Result<Vec<Runtime>, Vec<Issue>> {
    let mut out: Vec<Runtime> = if !explicit.is_empty() {
        explicit.to_vec()
    } else if all {
        let mut v = Runtime::DETECTABLE.to_vec();
        if generic_dir.is_some() {
            v.push(Runtime::Generic);
        }
        v
    } else {
        ctx.detected()
    };
    out.sort();
    out.dedup();
    if out.is_empty() {
        return Err(vec![Issue::new(
            "agents.no_runtime",
            "/runtime",
            "no agent runtime found (claude, codex, opencode or pi on PATH, or its config dir)",
            "Pass --runtime claude|codex|opencode|pi|generic (repeatable) or --all.",
        )]);
    }
    Ok(out)
}

fn file_hash(path: &Path) -> Option<String> {
    std::fs::read(path).ok().map(|b| hash(&b))
}

fn write_file(path: &Path, content: &str) -> Result<(), Vec<Issue>> {
    if let Some(dir) = path.parent() {
        std::fs::create_dir_all(dir).map_err(|e| io(dir, "create", &e))?;
    }
    std::fs::write(path, content).map_err(|e| io(path, "write", &e))
}

fn backup(path: &Path) -> Result<PathBuf, Vec<Issue>> {
    let b = config::backup_path(path);
    std::fs::copy(path, &b).map_err(|e| io(path, "back up", &e))?;
    Ok(b)
}

/// Delete a file zapframe wrote, and its `zapframe` skill folder when that is left empty.
fn delete_file(path: &Path) -> Result<(), Vec<Issue>> {
    match std::fs::remove_file(path) {
        Err(e) if e.kind() != std::io::ErrorKind::NotFound => return Err(io(path, "remove", &e)),
        _ => {}
    }
    if let Some(dir) = path
        .parent()
        .filter(|d| d.file_name().is_some_and(|n| n == "zapframe"))
    {
        let _ = std::fs::remove_dir(dir);
    }
    Ok(())
}

/// Render, check and write every selected runtime, register the MCP server and update the
/// manifest. Nothing is written when any target is a conflict.
pub fn install(
    ctx: &Context,
    runtimes: &[Runtime],
    opts: &InstallOptions,
) -> Outcome<InstallReport> {
    let tiers = Tiers::load(&ctx.tiers_path())?;
    let manifest_path = ctx.manifest_path();
    let mut manifest = Manifest::load(&manifest_path)?;
    let mut warnings = Vec::new();
    let mut generic_snippet = None;

    // 1. Plan files and config edits.
    let mut planned: Vec<(Runtime, Planned)> = Vec::new();
    let mut configs: Vec<Plan> = Vec::new();
    let mut errors = Vec::new();
    for &rt in runtimes {
        let files =
            render::plan(rt, &ctx.home, &tiers, opts.generic_dir.as_deref()).map_err(|e| {
                vec![Issue::new(
                    "agents.render",
                    format!("/{rt}"),
                    format!("cannot render the {rt} files: {e}"),
                    "This is a zapframe defect; please report it.",
                )]
            })?;
        if rt == Runtime::Generic && opts.generic_dir.is_none() {
            generic_snippet = Some(render::generic_agents_md().unwrap_or_default());
            warnings.push(Issue::new(
                "agents.generic_not_written",
                "/dir",
                "the generic AGENTS.md snippet was not written (no --dir)",
                "Paste `generic_snippet` into your runtime's AGENTS.md, or pass --dir <project>.",
            ));
        }
        planned.extend(files.into_iter().map(|p| (rt, p)));
        if rt != Runtime::Generic {
            match config::plan(ctx, rt) {
                Ok(p) => configs.push(p),
                Err(e) => errors.push(e),
            }
        }
    }

    // 2. Conflicts: a file zapframe did not write, or one of its files that was edited.
    let mut to_back_up = BTreeSet::new();
    let mut seen = BTreeSet::new();
    for (_, p) in &planned {
        if !seen.insert(p.path.clone()) {
            continue;
        }
        let Some(current) = file_hash(&p.path) else {
            continue;
        };
        if current == hash(p.content.as_bytes()) {
            continue;
        }
        let conflict = match manifest.owns(&p.path) {
            None => Some(("agents.conflict", "exists and was not written by zapframe")),
            Some(e) if e.hash != current => {
                Some(("agents.modified", "was edited since zapframe wrote it"))
            }
            Some(_) => None,
        };
        if let Some((code, why)) = conflict {
            if opts.force {
                to_back_up.insert(p.path.clone());
            } else {
                errors.push(Issue::new(
                    code,
                    p.path.display().to_string(),
                    format!("{} {why}", p.path.display()),
                    "Move it away, or rerun with --force to back it up as \
                     `<file>.zapframe-backup` and overwrite it.",
                ));
            }
        }
    }
    if !errors.is_empty() {
        return Err(errors);
    }

    // 3. Write files.
    let mut backups = Vec::new();
    for path in &to_back_up {
        backups.push(backup(path)?);
    }
    let mut reports: Vec<RuntimeInstall> = runtimes
        .iter()
        .map(|&rt| RuntimeInstall {
            runtime: rt,
            tested: rt.tested(),
            files: Vec::new(),
            config: Vec::new(),
        })
        .collect();
    for (rt, p) in &planned {
        write_file(&p.path, &p.content)?;
        let h = hash(p.content.as_bytes());
        manifest
            .files
            .retain(|f| !(f.runtime == *rt && f.path == p.path));
        manifest.files.push(FileEntry {
            runtime: *rt,
            path: p.path.clone(),
            hash: h,
        });
        if let Some(r) = reports.iter_mut().find(|r| r.runtime == *rt) {
            r.files.push(p.path.clone());
        }
    }

    // 4. Drop files a previous install wrote that this version no longer ships.
    let current: BTreeSet<(Runtime, PathBuf)> = planned
        .iter()
        .map(|(rt, p)| (*rt, p.path.clone()))
        .collect();
    let stale: Vec<FileEntry> = manifest
        .files
        .iter()
        .filter(|f| {
            runtimes.contains(&f.runtime) && !current.contains(&(f.runtime, f.path.clone()))
        })
        .cloned()
        .collect();
    for f in stale {
        manifest.files.retain(|e| e != &f);
        if manifest.owns(&f.path).is_none()
            && file_hash(&f.path).as_deref() == Some(f.hash.as_str())
        {
            delete_file(&f.path)?;
        }
    }

    // 5. Register the MCP server.
    for plan in configs {
        let entry = match plan {
            Plan::Skip(w) => {
                warnings.push(w);
                continue;
            }
            Plan::ClaudeCli(bin) => match config::claude_add(&bin, &ctx.exe) {
                Ok(e) => e,
                Err(why) => {
                    warnings.push(Issue::new(
                        "agents.mcp_failed",
                        "/claude",
                        format!("`claude mcp add` failed: {why}"),
                        format!(
                            "Run `claude mcp add --scope user zapframe -- {} mcp` yourself.",
                            ctx.exe.display()
                        ),
                    ));
                    continue;
                }
            },
            Plan::Edit(edit) => {
                if edit.existed {
                    let first = format!("{}.zapframe-backup", edit.path.display());
                    if !Path::new(&first).exists() {
                        backups.push(backup(&edit.path)?);
                    }
                }
                write_file(&edit.path, &edit.text)?;
                edit.entry
            }
        };
        if let Some(r) = reports.iter_mut().find(|r| r.runtime == entry.runtime) {
            r.config.push(entry.clone());
        }
        manifest
            .config
            .retain(|c| !(c.runtime == entry.runtime && c.kind == entry.kind));
        manifest.config.push(entry);
    }

    for &rt in runtimes {
        manifest.runtimes.insert(
            rt,
            RuntimeEntry {
                tested: rt.tested(),
            },
        );
        if !rt.tested() {
            warnings.push(Issue::new(
                "agents.untested",
                format!("/{rt}"),
                format!("zapframe has not been tested end to end in {rt}"),
                "The files follow the runtime's documented layout; report what breaks.",
            ));
        }
    }
    // A generic install without a directory writes nothing: do not record it.
    if opts.generic_dir.is_none() {
        manifest.runtimes.remove(&Runtime::Generic);
        reports.retain(|r| r.runtime != Runtime::Generic || !r.files.is_empty());
    }
    manifest.save(&manifest_path)?;
    Ok(Reported {
        data: InstallReport {
            manifest: manifest_path,
            runtimes: reports,
            backups,
            generic_snippet,
        },
        warnings,
    })
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum FileState {
    Ok,
    Modified,
    Missing,
}

#[derive(Debug, Clone, Serialize)]
pub struct FileStatus {
    pub path: PathBuf,
    pub state: FileState,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum ConfigState {
    Present,
    Missing,
    /// Managed by the runtime's own CLI (Claude Code); not inspected.
    Unchecked,
}

#[derive(Debug, Clone, Serialize)]
pub struct ConfigStatus {
    #[serde(flatten)]
    pub entry: ConfigEntry,
    pub state: ConfigState,
}

#[derive(Debug, Clone, Serialize)]
pub struct RuntimeStatus {
    pub runtime: Runtime,
    pub tested: bool,
    pub files: Vec<FileStatus>,
    pub config: Vec<ConfigStatus>,
}

#[derive(Debug, Clone, Serialize)]
pub struct StatusReport {
    pub manifest: PathBuf,
    pub zapframe_version: String,
    pub runtimes: Vec<RuntimeStatus>,
}

/// Every installed file and key, checked against the manifest. Drift becomes warnings.
pub fn status(ctx: &Context) -> Outcome<StatusReport> {
    let manifest_path = ctx.manifest_path();
    let manifest = Manifest::load(&manifest_path)?;
    let mut warnings = Vec::new();
    if manifest.runtimes.is_empty() {
        warnings.push(Issue::new(
            "agents.not_installed",
            manifest_path.display().to_string(),
            "zapframe's skills and subagents are not installed",
            "Run `zapframe agents install`.",
        ));
    }
    let runtimes =
        manifest
            .runtimes
            .iter()
            .map(|(&rt, entry)| {
                let files = manifest
                    .files
                    .iter()
                    .filter(|f| f.runtime == rt)
                    .map(|f| {
                        let state = match file_hash(&f.path) {
                            None => FileState::Missing,
                            Some(h) if h == f.hash => FileState::Ok,
                            Some(_) => FileState::Modified,
                        };
                        if state != FileState::Ok {
                            let what = if state == FileState::Missing {
                                "is missing"
                            } else {
                                "was edited"
                            };
                            warnings.push(Issue::new(
                                "agents.drift",
                                f.path.display().to_string(),
                                format!("{} {what} since zapframe installed it", f.path.display()),
                                "Run `zapframe agents install` (add --force to overwrite edits).",
                            ));
                        }
                        FileStatus {
                            path: f.path.clone(),
                            state,
                        }
                    })
                    .collect();
                let config =
                    manifest
                        .config
                        .iter()
                        .filter(|c| c.runtime == rt)
                        .map(|c| {
                            let state = match config::present(c) {
                                None => ConfigState::Unchecked,
                                Some(true) => ConfigState::Present,
                                Some(false) => ConfigState::Missing,
                            };
                            if state == ConfigState::Missing {
                                warnings.push(Issue::new(
                            "agents.drift",
                            c.file.as_ref().map(|p| p.display().to_string()).unwrap_or_default(),
                            format!("the `{}` key is missing", c.key),
                            "Run `zapframe agents install` to register the MCP server again.",
                        ));
                            }
                            ConfigStatus {
                                entry: c.clone(),
                                state,
                            }
                        })
                        .collect();
                RuntimeStatus {
                    runtime: rt,
                    tested: entry.tested,
                    files,
                    config,
                }
            })
            .collect();
    Ok(Reported {
        data: StatusReport {
            manifest: manifest_path,
            zapframe_version: manifest.zapframe_version,
            runtimes,
        },
        warnings,
    })
}

#[derive(Debug, Clone, Serialize)]
pub struct UninstallReport {
    pub manifest: PathBuf,
    pub runtimes: Vec<Runtime>,
    pub removed: Vec<PathBuf>,
    /// Edited files left in place (rerun with --force to remove them, after a backup).
    pub kept: Vec<PathBuf>,
    pub backups: Vec<PathBuf>,
    pub config_removed: Vec<ConfigEntry>,
}

/// Remove what the manifest lists for `runtimes` (every installed runtime when empty).
pub fn uninstall(ctx: &Context, runtimes: &[Runtime], force: bool) -> Outcome<UninstallReport> {
    let manifest_path = ctx.manifest_path();
    let mut manifest = Manifest::load(&manifest_path)?;
    let mut warnings = Vec::new();
    let targets: Vec<Runtime> = if runtimes.is_empty() {
        manifest.runtimes.keys().copied().collect()
    } else {
        runtimes.to_vec()
    };
    let mut report = UninstallReport {
        manifest: manifest_path.clone(),
        runtimes: targets.clone(),
        removed: Vec::new(),
        kept: Vec::new(),
        backups: Vec::new(),
        config_removed: Vec::new(),
    };
    for rt in &targets {
        if !manifest.runtimes.contains_key(rt) {
            warnings.push(Issue::new(
                "agents.not_installed",
                format!("/{rt}"),
                format!("{rt} is not installed"),
                "See `zapframe agents status`.",
            ));
        }
    }
    let mine: Vec<FileEntry> = manifest
        .files
        .iter()
        .filter(|f| targets.contains(&f.runtime))
        .cloned()
        .collect();
    for f in mine {
        manifest.files.retain(|e| e != &f);
        if manifest.owns(&f.path).is_some() {
            continue; // still used by another runtime (shared skill)
        }
        match file_hash(&f.path) {
            None => {}
            Some(h) if h == f.hash => {
                delete_file(&f.path)?;
                report.removed.push(f.path);
            }
            Some(_) if force => {
                report.backups.push(backup(&f.path)?);
                delete_file(&f.path)?;
                report.removed.push(f.path);
            }
            Some(_) => {
                warnings.push(Issue::new(
                    "agents.kept_modified",
                    f.path.display().to_string(),
                    format!(
                        "{} was edited since zapframe wrote it, so it was kept",
                        f.path.display()
                    ),
                    "Delete it yourself, or rerun with --force (it is backed up first).",
                ));
                report.kept.push(f.path);
            }
        }
    }
    let configs: Vec<ConfigEntry> = manifest
        .config
        .iter()
        .filter(|c| targets.contains(&c.runtime))
        .cloned()
        .collect();
    for c in configs {
        match config::remove(&c, ctx) {
            Ok(_) => {
                manifest.config.retain(|e| e != &c);
                report.config_removed.push(c);
            }
            Err(why) => {
                // Forget it anyway when forced; otherwise keep it so a retry can remove it.
                if force {
                    manifest.config.retain(|e| e != &c);
                }
                warnings.push(Issue::new(
                    "agents.config_remove_failed",
                    c.file
                        .as_ref()
                        .map(|p| p.display().to_string())
                        .unwrap_or_default(),
                    format!("cannot remove `{}` for {}: {why}", c.key, c.runtime),
                    "Remove the `zapframe` MCP server entry yourself, then rerun with --force.",
                ));
            }
        }
    }
    for rt in &targets {
        let left = manifest.files.iter().any(|f| f.runtime == *rt)
            || manifest.config.iter().any(|c| c.runtime == *rt);
        if !left {
            manifest.runtimes.remove(rt);
        }
    }
    // Kept (edited) files are no longer zapframe's: forget them.
    manifest.save(&manifest_path)?;
    Ok(Reported {
        data: report,
        warnings,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn ctx(dir: &Path) -> Context {
        Context {
            home: dir.join("home"),
            data_dir: dir.join("data"),
            config_dir: dir.join("home/.config/zapframe"),
            exe: "/opt/zapframe".into(),
            path: None,
            bins: [(Runtime::Claude, dir.join("no-claude"))].into(),
        }
    }

    fn opts() -> InstallOptions {
        InstallOptions::default()
    }

    #[test]
    fn install_writes_files_config_and_manifest_idempotently() {
        let d = tempfile::tempdir().unwrap();
        let c = ctx(d.path());
        let rts = [
            Runtime::Claude,
            Runtime::Codex,
            Runtime::Opencode,
            Runtime::Pi,
        ];
        let r = install(&c, &rts, &opts()).unwrap();
        assert!(r.warnings.iter().any(|w| w.code == "agents.mcp_skipped"));
        assert!(c.home.join(".claude/agents/zapframe-animator.md").is_file());
        assert!(c.home.join(".agents/skills/zapframe/SKILL.md").is_file());
        assert!(c.home.join(".codex/config.toml").is_file());
        let m = Manifest::load(&c.manifest_path()).unwrap();
        assert!(m.runtimes[&Runtime::Claude].tested);
        assert!(!m.runtimes[&Runtime::Pi].tested);
        assert_eq!(m.config.len(), 3);
        // Reinstall: no conflict, same manifest.
        install(&c, &rts, &opts()).unwrap();
        assert_eq!(Manifest::load(&c.manifest_path()).unwrap(), m);
        let s = status(&c).unwrap();
        assert!(s.warnings.is_empty(), "{:?}", s.warnings);
        assert!(
            s.data
                .runtimes
                .iter()
                .all(|r| r.files.iter().all(|f| f.state == FileState::Ok))
        );
    }

    #[test]
    fn foreign_file_conflicts_and_force_backs_it_up() {
        let d = tempfile::tempdir().unwrap();
        let c = ctx(d.path());
        let target = c.home.join(".claude/agents/zapframe-analyst.md");
        write_file(&target, "mine").unwrap();
        let e = install(&c, &[Runtime::Claude], &opts()).unwrap_err();
        assert_eq!(e[0].code, "agents.conflict");
        assert!(e[0].hint.contains("--force"));
        assert!(
            !c.home.join(".claude/skills/zapframe/SKILL.md").exists(),
            "nothing written"
        );
        let r = install(
            &c,
            &[Runtime::Claude],
            &InstallOptions {
                force: true,
                ..opts()
            },
        )
        .unwrap();
        let b = PathBuf::from(format!("{}.zapframe-backup", target.display()));
        assert_eq!(r.data.backups, std::slice::from_ref(&b));
        assert_eq!(std::fs::read_to_string(b).unwrap(), "mine");
        assert_ne!(std::fs::read_to_string(&target).unwrap(), "mine");
    }

    #[test]
    fn edited_own_file_is_modified_conflict_status_drift_and_kept_on_uninstall() {
        let d = tempfile::tempdir().unwrap();
        let c = ctx(d.path());
        install(&c, &[Runtime::Claude], &opts()).unwrap();
        let edited = c.home.join(".claude/agents/zapframe-animator.md");
        std::fs::write(&edited, "edited").unwrap();
        let gone = c.home.join(".claude/agents/zapframe-analyst.md");
        std::fs::remove_file(&gone).unwrap();
        let s = status(&c).unwrap();
        let states: Vec<_> = s.data.runtimes[0]
            .files
            .iter()
            .map(|f| (f.path.clone(), f.state))
            .collect();
        assert!(states.contains(&(edited.clone(), FileState::Modified)));
        assert!(states.contains(&(gone.clone(), FileState::Missing)));
        assert_eq!(
            s.warnings
                .iter()
                .filter(|w| w.code == "agents.drift")
                .count(),
            2
        );
        assert_eq!(
            install(&c, &[Runtime::Claude], &opts()).unwrap_err()[0].code,
            "agents.modified"
        );

        let u = uninstall(&c, &[], false).unwrap();
        assert_eq!(u.data.kept, std::slice::from_ref(&edited));
        assert!(edited.is_file());
        assert!(!c.home.join(".claude/skills/zapframe").exists());
        assert!(u.warnings.iter().any(|w| w.code == "agents.kept_modified"));
        assert!(!c.manifest_path().exists());
    }

    #[test]
    fn uninstall_removes_only_own_keys_and_keeps_shared_skill_until_last_owner() {
        let d = tempfile::tempdir().unwrap();
        let c = ctx(d.path());
        let codex = c.home.join(".codex/config.toml");
        write_file(
            &codex,
            "model = \"x\"\n[mcp_servers.other]\ncommand = \"o\"\n",
        )
        .unwrap();
        let oc = c.home.join(".config/opencode/opencode.json");
        write_file(
            &oc,
            "{\"theme\": \"dark\", \"mcp\": {\"servers\": {\"o\": {}}}}\n",
        )
        .unwrap();
        let pi = c.home.join(".pi/agent/mcp.json");
        write_file(&pi, "{\"mcpServers\": {\"other\": {\"command\": \"o\"}}}").unwrap();
        let foreign = c.home.join(".codex/agents/mine.toml");
        write_file(&foreign, "name = \"mine\"").unwrap();

        let r = install(
            &c,
            &[Runtime::Codex, Runtime::Opencode, Runtime::Pi],
            &opts(),
        )
        .unwrap();
        assert_eq!(r.data.backups.len(), 3, "each config backed up once");
        let shared = c.home.join(".agents/skills/zapframe/SKILL.md");

        uninstall(&c, &[Runtime::Codex], false).unwrap();
        assert!(shared.is_file(), "pi still owns the shared skill");
        assert_eq!(
            std::fs::read_to_string(&codex).unwrap(),
            "model = \"x\"\n[mcp_servers.other]\ncommand = \"o\"\n"
        );
        uninstall(&c, &[], false).unwrap();
        assert!(!shared.exists());
        assert!(foreign.is_file());
        let v: serde_json::Value =
            serde_json::from_str(&std::fs::read_to_string(&oc).unwrap()).unwrap();
        assert_eq!(
            v,
            serde_json::json!({"theme": "dark", "mcp": {"servers": {"o": {}}}})
        );
        let v: serde_json::Value =
            serde_json::from_str(&std::fs::read_to_string(&pi).unwrap()).unwrap();
        assert_eq!(
            v,
            serde_json::json!({"mcpServers": {"other": {"command": "o"}}})
        );
        assert!(!c.manifest_path().exists());
    }

    #[test]
    fn invalid_config_file_blocks_install_before_writing() {
        let d = tempfile::tempdir().unwrap();
        let c = ctx(d.path());
        write_file(&c.home.join(".pi/agent/mcp.json"), "{oops").unwrap();
        let e = install(&c, &[Runtime::Pi], &opts()).unwrap_err();
        assert_eq!(e[0].code, "agents.config.invalid");
        assert!(!c.home.join(".agents").exists());
    }

    #[test]
    fn invalid_tiers_blocks_install() {
        let d = tempfile::tempdir().unwrap();
        let c = ctx(d.path());
        write_file(&c.tiers_path(), "[claude]\nfast = 1\n").unwrap();
        assert_eq!(
            install(&c, &[Runtime::Claude], &opts()).unwrap_err()[0].code,
            "agents.tiers.invalid"
        );
    }

    #[test]
    fn generic_without_dir_returns_snippet_and_records_nothing() {
        let d = tempfile::tempdir().unwrap();
        let c = ctx(d.path());
        let r = install(&c, &[Runtime::Generic], &opts()).unwrap();
        assert!(
            r.data
                .generic_snippet
                .unwrap()
                .contains("zapframe delegate")
        );
        assert!(r.data.runtimes.is_empty());
        assert!(!c.manifest_path().exists());
        let dir = d.path().join("proj");
        install(
            &c,
            &[Runtime::Generic],
            &InstallOptions {
                generic_dir: Some(dir.clone()),
                ..opts()
            },
        )
        .unwrap();
        assert!(dir.join("AGENTS.md").is_file());
        uninstall(&c, &[Runtime::Generic], false).unwrap();
        assert!(!dir.join("AGENTS.md").exists());
    }

    #[test]
    fn no_runtime_detected_is_an_error() {
        let d = tempfile::tempdir().unwrap();
        let c = ctx(d.path());
        assert_eq!(
            select_runtimes(&c, &[], false, None).unwrap_err()[0].code,
            "agents.no_runtime"
        );
        assert_eq!(select_runtimes(&c, &[], true, None).unwrap().len(), 4);
        assert_eq!(
            select_runtimes(&c, &[Runtime::Pi, Runtime::Pi], false, None).unwrap(),
            [Runtime::Pi]
        );
    }
}
