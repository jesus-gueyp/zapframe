//! `zapframe agents install|status|uninstall|list` and `zapframe delegate <role>`: the skills and
//! subagents installed into each agent runtime, and the headless fallback for runtimes without
//! subagents.
//!
//! The runtimes are installed into `$ZAPFRAME_AGENTS_HOME` (default `$HOME`); the manifest lives in
//! zapframe's data dir (`$ZAPFRAME_HOME`). See the `zf-agents` crate docs for the layout.

use clap::{Args, Subcommand};
use serde::Serialize;
use std::io::Read;
use std::path::PathBuf;
use std::process::ExitCode;
use zf_agents::{
    Context, DelegateReport, DelegateRequest, InstallOptions, InstallReport, Role, Runtime,
    StatusReport, Tier, UninstallReport,
};
use zf_core::{Envelope, Issue, Outcome, Reported};

fn parse_runtime(s: &str) -> Result<Runtime, String> {
    Runtime::parse(s)
        .ok_or_else(|| format!("unknown runtime `{s}` (claude, codex, opencode, pi, generic)"))
}

fn parse_tier(s: &str) -> Result<Tier, String> {
    Tier::parse(s).ok_or_else(|| format!("unknown tier `{s}` (fast, balanced, deep)"))
}

#[derive(Subcommand)]
pub enum AgentsCommand {
    /// Install the zapframe skill, subagents and MCP server into agent runtimes (user-global).
    Install {
        /// Runtime to install into (repeatable): claude, codex, opencode, pi, generic.
        /// Default: every detected runtime.
        #[arg(long, value_parser = parse_runtime)]
        runtime: Vec<Runtime>,
        /// Every runtime (claude, codex, opencode, pi; plus generic with --dir).
        #[arg(long, conflicts_with = "runtime")]
        all: bool,
        /// Overwrite files zapframe did not write, backing each up as `<file>.zapframe-backup`.
        #[arg(long)]
        force: bool,
        /// Project directory for the generic runtime's `AGENTS.md`.
        #[arg(long)]
        dir: Option<PathBuf>,
    },
    /// Check every installed file and config key against the manifest.
    Status,
    /// Remove what zapframe installed (edited files are kept unless --force).
    Uninstall {
        /// Runtime to remove (repeatable). Default: every installed runtime.
        #[arg(long, value_parser = parse_runtime)]
        runtime: Vec<Runtime>,
        /// Also remove edited files (backed up first) and forget config keys that cannot be removed.
        #[arg(long)]
        force: bool,
    },
    /// List the roles with their tier and description.
    List,
}

#[derive(Args)]
pub struct DelegateArgs {
    /// Role to run (see `zapframe agents list`).
    pub role: String,
    /// The task for the role; `-` reads it from stdin.
    pub task: String,
    /// Runtime to launch (default: the first one found, preferring claude).
    #[arg(long, value_parser = parse_runtime)]
    pub runtime: Option<Runtime>,
    /// Effort tier, overriding the role's (fast, balanced, deep).
    #[arg(long, value_parser = parse_tier)]
    pub tier: Option<Tier>,
    /// Print the command without running it.
    #[arg(long)]
    pub dry_run: bool,
}

/// The runtime context from the environment.
pub fn context() -> Result<Context, Vec<Issue>> {
    let exe = std::env::current_exe()
        .and_then(|p| p.canonicalize())
        .unwrap_or_else(|_| PathBuf::from("zapframe"));
    Context::from_env(zf_doctor::data_dir(), exe).ok_or_else(|| {
        vec![Issue::new(
            "agents.no_home",
            "",
            "no home directory (HOME is unset)",
            "Set HOME, or ZAPFRAME_AGENTS_HOME to the directory runtimes are installed into.",
        )]
    })
}

pub fn install(
    runtimes: &[Runtime],
    all: bool,
    force: bool,
    dir: Option<PathBuf>,
) -> Outcome<InstallReport> {
    let ctx = context()?;
    let selected = zf_agents::select_runtimes(&ctx, runtimes, all, dir.as_deref())?;
    zf_agents::install(
        &ctx,
        &selected,
        &InstallOptions {
            force,
            generic_dir: dir,
        },
    )
}

pub fn status() -> Outcome<StatusReport> {
    zf_agents::status(&context()?)
}

pub fn uninstall(runtimes: &[Runtime], force: bool) -> Outcome<UninstallReport> {
    zf_agents::uninstall(&context()?, runtimes, force)
}

#[derive(Serialize)]
pub struct RoleList {
    pub roles: Vec<Role>,
}

pub fn list() -> Outcome<RoleList> {
    Ok(Reported::clean(RoleList {
        roles: zf_agents::roles(),
    }))
}

fn human_install(r: &InstallReport) -> String {
    let mut lines: Vec<String> = r
        .runtimes
        .iter()
        .map(|rt| {
            format!(
                "{}: {} files, {} config keys{}",
                rt.runtime,
                rt.files.len(),
                rt.config.len(),
                if rt.tested { "" } else { " (untested)" }
            )
        })
        .collect();
    if let Some(s) = &r.generic_snippet {
        lines.push(format!("AGENTS.md snippet:\n{s}"));
    }
    lines.push(format!("manifest: {}", r.manifest.display()));
    lines.join("\n")
}

fn human_status(r: &StatusReport) -> String {
    r.runtimes
        .iter()
        .map(|rt| {
            let ok = rt
                .files
                .iter()
                .filter(|f| f.state == zf_agents::FileState::Ok)
                .count();
            format!(
                "{}: {ok}/{} files ok, {} config keys{}",
                rt.runtime,
                rt.files.len(),
                rt.config.len(),
                if rt.tested { "" } else { " (untested)" }
            )
        })
        .collect::<Vec<_>>()
        .join("\n")
}

pub fn run(json: bool, cmd: AgentsCommand) -> ExitCode {
    match cmd {
        AgentsCommand::Install {
            runtime,
            all,
            force,
            dir,
        } => crate::emit(
            json,
            &Envelope::from_outcome(install(&runtime, all, force, dir)),
            human_install,
        ),
        AgentsCommand::Status => crate::emit(json, &Envelope::from_outcome(status()), human_status),
        AgentsCommand::Uninstall { runtime, force } => crate::emit(
            json,
            &Envelope::from_outcome(uninstall(&runtime, force)),
            |r| {
                format!(
                    "removed {} files, {} config keys; kept {}",
                    r.removed.len(),
                    r.config_removed.len(),
                    r.kept.len()
                )
            },
        ),
        AgentsCommand::List => crate::emit(json, &Envelope::from_outcome(list()), |l| {
            l.roles
                .iter()
                .map(|r| format!("{:<18} {:<9} {}", r.name, r.tier.name(), r.description))
                .collect::<Vec<_>>()
                .join("\n")
        }),
    }
}

/// `zapframe delegate`, as an operation (task `-` reads stdin).
pub fn delegate_op(args: &DelegateArgs) -> Outcome<DelegateReport> {
    let task = if args.task == "-" {
        let mut s = String::new();
        std::io::stdin().read_to_string(&mut s).map_err(|e| {
            vec![Issue::new(
                "delegate.stdin",
                "/task",
                format!("cannot read the task from stdin: {e}"),
                "Pipe the task text in, or pass it as an argument.",
            )]
        })?;
        s
    } else {
        args.task.clone()
    };
    let ctx = context()?;
    zf_agents::delegate(
        &ctx,
        &DelegateRequest {
            role: args.role.clone(),
            runtime: args.runtime,
            tier: args.tier,
            task,
            dry_run: args.dry_run,
        },
    )
}

pub fn delegate(json: bool, args: DelegateArgs) -> ExitCode {
    crate::emit(
        json,
        &Envelope::from_outcome(delegate_op(&args)),
        |r| match &r.reply {
            Some(reply) => reply.clone(),
            None => r.argv.join(" "),
        },
    )
}
