//! `zapframe delegate <role>`: run one role headlessly in an agent runtime, for runtimes without
//! subagents. zapframe still calls no LLM itself; it launches the runtime's own CLI.

use crate::config::tail;
use crate::render::{effective_tier, role_prompt};
use crate::tiers::Tiers;
use crate::{Context, Runtime, Tier, role};
use serde::Serialize;
use std::process::{Command, Stdio};
use zf_core::{Issue, Outcome, Reported};

#[derive(Debug, Clone)]
pub struct DelegateRequest {
    pub role: String,
    pub runtime: Option<Runtime>,
    pub tier: Option<Tier>,
    pub task: String,
    pub dry_run: bool,
}

#[derive(Debug, Clone, Serialize)]
pub struct DelegateReport {
    pub role: String,
    pub runtime: Runtime,
    pub tier: Tier,
    /// `None`: the runtime's own default model.
    pub model: Option<String>,
    /// The command run, with the role prompt and task shown as `<role prompt>` / `<task>` /
    /// `<prompt>` placeholders.
    pub argv: Vec<String>,
    pub dry_run: bool,
    /// The runtime's stdout (trimmed); `None` on a dry run.
    pub reply: Option<String>,
    pub exit_status: Option<i32>,
}

fn issue(code: &str, path: &str, msg: String, hint: impl Into<String>) -> Vec<Issue> {
    vec![Issue::new(code, path, msg, hint)]
}

/// Each argument and how it is shown in the report.
struct Arg(String, Option<&'static str>);

/// Flags first, then a literal `--`, then the task or combined prompt as the only positional, so
/// text starting with `-` is never parsed as a flag.
fn args(rt: Runtime, model: Option<&str>, tier: Tier, prompt: &str, task: &str) -> Vec<Arg> {
    let lit = |s: &str| Arg(s.to_string(), None);
    let mut v = Vec::new();
    let last = match rt {
        Runtime::Claude => {
            v.extend([
                lit("-p"),
                lit("--append-system-prompt"),
                Arg(prompt.into(), Some("<role prompt>")),
            ]);
            if let Some(m) = model {
                v.extend([lit("--model"), lit(m)]);
            }
            v.extend([lit("--output-format"), lit("text")]);
            Arg(task.into(), Some("<task>"))
        }
        rt => {
            match rt {
                Runtime::Codex => {
                    v.push(lit("exec"));
                    if let Some(m) = model {
                        v.extend([lit("-m"), lit(m)]);
                    }
                    v.extend([
                        lit("-c"),
                        lit(&format!(
                            "model_reasoning_effort={}",
                            Tiers::codex_effort(tier)
                        )),
                    ]);
                }
                Runtime::Opencode => {
                    v.push(lit("run"));
                    if let Some(m) = model {
                        v.extend([lit("-m"), lit(m)]);
                    }
                }
                _ => {
                    v.push(lit("-p"));
                    if let Some(m) = model {
                        v.extend([lit("--model"), lit(m)]);
                    }
                }
            }
            Arg(format!("{prompt}\n\n## Task\n\n{task}"), Some("<prompt>"))
        }
    };
    v.push(lit("--"));
    v.push(last);
    v
}

pub fn delegate(ctx: &Context, req: &DelegateRequest) -> Outcome<DelegateReport> {
    let role = role(&req.role, "delegate").map_err(|e| vec![e])?;
    if req.task.trim().is_empty() {
        return Err(issue(
            "delegate.empty_task",
            "/task",
            "the task is empty".into(),
            "Pass the task as the last argument, or `-` to read it from stdin.",
        ));
    }
    let tiers = Tiers::load(&ctx.tiers_path())?;
    let runtime = match req.runtime {
        Some(Runtime::Generic) => {
            return Err(issue(
                "delegate.runtime",
                "/runtime",
                "`generic` has no headless CLI".into(),
                "Use --runtime claude|codex|opencode|pi.",
            ));
        }
        Some(rt) => rt,
        None => *ctx
            .detected()
            .iter()
            .find(|r| ctx.find_bin(**r).is_some())
            .ok_or_else(|| {
                issue(
                    "delegate.no_runtime",
                    "/runtime",
                    "no agent runtime binary found (claude, codex, opencode or pi)".into(),
                    "Install one, put it on PATH, or set ZAPFRAME_<RUNTIME>_BIN.",
                )
            })?,
    };
    let tier = effective_tier(&role, req.tier);
    let model = tiers.model(runtime, tier).map(str::to_string);
    let prompt = role_prompt(&role, runtime).map_err(|e| {
        issue(
            "agents.render",
            "/role",
            e,
            "This is a zapframe defect; please report it.",
        )
    })?;
    let a = args(runtime, model.as_deref(), tier, &prompt, &req.task);
    let bin = ctx.find_bin(runtime);
    let shown_bin = bin
        .as_ref()
        .map_or_else(|| runtime.name().to_string(), |b| b.display().to_string());
    let argv: Vec<String> = std::iter::once(shown_bin)
        .chain(
            a.iter()
                .map(|Arg(v, shown)| shown.map_or_else(|| v.clone(), str::to_string)),
        )
        .collect();
    let mut report = DelegateReport {
        role: role.name.clone(),
        runtime,
        tier,
        model,
        argv,
        dry_run: req.dry_run,
        reply: None,
        exit_status: None,
    };
    if req.dry_run {
        return Ok(Reported::clean(report));
    }
    let bin = bin.ok_or_else(|| {
        issue(
            "delegate.runtime_missing",
            "/runtime",
            format!("the `{runtime}` CLI was not found"),
            format!(
                "Install it, put it on PATH, or set ZAPFRAME_{}_BIN.",
                runtime.name().to_uppercase()
            ),
        )
    })?;
    let out = Command::new(&bin)
        .args(a.iter().map(|Arg(v, _)| v))
        .stdin(Stdio::null())
        .output()
        .map_err(|e| {
            issue(
                "delegate.failed",
                "/runtime",
                format!("cannot run {}: {e}", bin.display()),
                "Check that the runtime binary is executable.",
            )
        })?;
    report.exit_status = out.status.code();
    if !out.status.success() {
        let stderr = tail(&String::from_utf8_lossy(&out.stderr));
        return Err(issue(
            "delegate.failed",
            "/runtime",
            format!(
                "{runtime} exited with {}: {stderr}",
                out.status
                    .code()
                    .map_or_else(|| "a signal".into(), |c| format!("status {c}"))
            ),
            format!(
                "Run `{}` yourself to see the full error (often login or model access).",
                report.argv.join(" ")
            ),
        ));
    }
    report.reply = Some(String::from_utf8_lossy(&out.stdout).trim().to_string());
    Ok(Reported::clean(report))
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::Path;

    fn ctx(dir: &Path, bins: &[(Runtime, &Path)]) -> Context {
        Context {
            home: dir.join("home"),
            data_dir: dir.join("data"),
            config_dir: dir.join("cfg"),
            exe: "/zf".into(),
            path: None,
            bins: bins.iter().map(|(r, p)| (*r, p.to_path_buf())).collect(),
        }
    }

    fn req(role: &str, rt: Option<Runtime>) -> DelegateRequest {
        DelegateRequest {
            role: role.into(),
            runtime: rt,
            tier: None,
            task: "do it".into(),
            dry_run: true,
        }
    }

    #[test]
    fn dry_run_argv_per_runtime_hides_bodies() {
        let d = tempfile::tempdir().unwrap();
        let c = ctx(d.path(), &[]);
        let r = delegate(&c, &req("sprite-artist", Some(Runtime::Claude)))
            .unwrap()
            .data;
        assert_eq!(
            r.argv,
            [
                "claude",
                "-p",
                "--append-system-prompt",
                "<role prompt>",
                "--model",
                "opus",
                "--output-format",
                "text",
                "--",
                "<task>"
            ]
        );
        assert_eq!(r.tier, Tier::Deep);
        let r = delegate(&c, &req("qa-validator", Some(Runtime::Codex)))
            .unwrap()
            .data;
        assert_eq!(
            r.argv,
            [
                "codex",
                "exec",
                "-c",
                "model_reasoning_effort=low",
                "--",
                "<prompt>"
            ]
        );
        assert_eq!(r.model, None);
        let r = delegate(&c, &req("animator", Some(Runtime::Opencode)))
            .unwrap()
            .data;
        assert_eq!(r.argv, ["opencode", "run", "--", "<prompt>"]);
        let mut q = req("animator", Some(Runtime::Pi));
        q.tier = Some(Tier::Fast);
        std::fs::create_dir_all(&c.config_dir).unwrap();
        std::fs::write(c.tiers_path(), "[pi]\nfast = \"anthropic/claude-haiku\"\n").unwrap();
        let r = delegate(&c, &q).unwrap().data;
        assert_eq!(
            r.argv,
            [
                "pi",
                "-p",
                "--model",
                "anthropic/claude-haiku",
                "--",
                "<prompt>"
            ]
        );
    }

    #[test]
    fn errors() {
        let d = tempfile::tempdir().unwrap();
        let c = ctx(d.path(), &[(Runtime::Claude, &d.path().join("none"))]);
        assert_eq!(
            delegate(&c, &req("ghost", None)).unwrap_err()[0].code,
            "delegate.unknown_role"
        );
        assert_eq!(
            delegate(&c, &req("animator", None)).unwrap_err()[0].code,
            "delegate.no_runtime"
        );
        assert_eq!(
            delegate(&c, &req("animator", Some(Runtime::Generic))).unwrap_err()[0].code,
            "delegate.runtime"
        );
        let mut q = req("animator", Some(Runtime::Claude));
        q.dry_run = false;
        assert_eq!(
            delegate(&c, &q).unwrap_err()[0].code,
            "delegate.runtime_missing"
        );
        q.task = "  ".into();
        assert_eq!(delegate(&c, &q).unwrap_err()[0].code, "delegate.empty_task");
    }
}
