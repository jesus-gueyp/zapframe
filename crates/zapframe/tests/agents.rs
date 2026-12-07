//! `zapframe agents` and `zapframe delegate` end to end, with a temp home, data dir and PATH holding
//! fake runtime binaries (shell scripts that log their arguments). Nothing touches the real home.
#![cfg(unix)]

use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};

struct Env {
    _dir: tempfile::TempDir,
    root: PathBuf,
}

impl Env {
    fn new() -> Env {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path().to_path_buf();
        for d in ["home", "data", "bin"] {
            std::fs::create_dir_all(root.join(d)).unwrap();
        }
        Env { _dir: dir, root }
    }

    fn home(&self) -> PathBuf {
        self.root.join("home")
    }

    /// A fake runtime CLI on the temp PATH: appends its args (one per line) to `<name>.log`,
    /// prints `reply: <args>`, and exits with `code`.
    fn fake(&self, name: &str, code: i32) -> PathBuf {
        let p = self.root.join("bin").join(name);
        let log = self.root.join(format!("{name}.log"));
        std::fs::write(
            &p,
            format!(
                "#!/bin/sh\nfor a in \"$@\"; do printf '%s\\n' \"$a\" >> '{}'; done\necho '---' >> '{}'\necho \"reply: $*\"\necho 'boom on stderr' >&2\nexit {code}\n",
                log.display(),
                log.display()
            ),
        )
        .unwrap();
        std::fs::set_permissions(&p, std::fs::Permissions::from_mode(0o755)).unwrap();
        p
    }

    fn log(&self, name: &str) -> String {
        std::fs::read_to_string(self.root.join(format!("{name}.log"))).unwrap_or_default()
    }

    fn cmd(&self, args: &[&str]) -> Command {
        let mut c = Command::new(env!("CARGO_BIN_EXE_zapframe"));
        c.arg("--json")
            .args(args)
            .env("HOME", self.home())
            .env("ZAPFRAME_AGENTS_HOME", self.home())
            .env("ZAPFRAME_HOME", self.root.join("data"))
            .env("PATH", self.root.join("bin"))
            .env_remove("XDG_CONFIG_HOME")
            .env_remove("T3CODE_THREAD_ID");
        for v in ["CLAUDE", "CODEX", "OPENCODE", "PI"] {
            c.env_remove(format!("ZAPFRAME_{v}_BIN"));
        }
        c
    }

    fn run(&self, args: &[&str]) -> (i32, serde_json::Value) {
        let o = self.cmd(args).output().unwrap();
        let v = serde_json::from_slice(&o.stdout)
            .unwrap_or_else(|e| panic!("{e}: {}", String::from_utf8_lossy(&o.stdout)));
        (o.status.code().unwrap(), v)
    }
}

fn codes(v: &serde_json::Value, key: &str) -> Vec<String> {
    v[key]
        .as_array()
        .unwrap()
        .iter()
        .map(|i| i["code"].as_str().unwrap().to_string())
        .collect()
}

fn exists(p: &Path) -> bool {
    p.exists()
}

#[test]
fn no_runtime_detected_is_an_error() {
    let e = Env::new();
    let (code, v) = e.run(&["agents", "install"]);
    assert_eq!(code, 1);
    assert_eq!(codes(&v, "errors"), ["agents.no_runtime"]);
}

#[test]
fn install_status_uninstall_claude_with_fake_cli() {
    let e = Env::new();
    e.fake("claude", 0);
    let (code, v) = e.run(&["agents", "install"]);
    assert_eq!(code, 0, "{v}");
    let rt = &v["data"]["runtimes"][0];
    assert_eq!(rt["runtime"], "claude");
    assert_eq!(rt["tested"], true);
    assert_eq!(rt["files"].as_array().unwrap().len(), 9);
    assert_eq!(rt["config"][0]["kind"], "claude_cli");
    let home = e.home();
    assert!(exists(&home.join(".claude/skills/zapframe/SKILL.md")));
    assert!(exists(
        &home.join(".claude/agents/zapframe-scene-author.md")
    ));
    let log = e.log("claude");
    assert!(
        log.contains("mcp\nadd\n--scope\nuser\nzapframe\n--\n"),
        "{log}"
    );
    assert!(log.trim_end().lines().filter(|l| *l == "mcp").count() >= 2);
    assert!(exists(&e.root.join("data/agents-manifest.json")));

    let (code, v) = e.run(&["agents", "status"]);
    assert_eq!(code, 0);
    assert!(codes(&v, "warnings").is_empty(), "{v}");
    let files = v["data"]["runtimes"][0]["files"].as_array().unwrap();
    assert!(files.iter().all(|f| f["state"] == "ok"));
    assert_eq!(v["data"]["runtimes"][0]["config"][0]["state"], "unchecked");

    std::fs::write(home.join(".claude/agents/zapframe-animator.md"), "edited").unwrap();
    let (_, v) = e.run(&["agents", "status"]);
    assert_eq!(codes(&v, "warnings"), ["agents.drift"]);

    let (code, v) = e.run(&["agents", "uninstall"]);
    assert_eq!(code, 0, "{v}");
    assert_eq!(v["data"]["kept"].as_array().unwrap().len(), 1);
    assert_eq!(v["data"]["removed"].as_array().unwrap().len(), 8);
    assert_eq!(codes(&v, "warnings"), ["agents.kept_modified"]);
    assert!(exists(&home.join(".claude/agents/zapframe-animator.md")));
    assert!(!exists(&home.join(".claude/skills/zapframe")));
    assert!(
        e.log("claude")
            .contains("remove\n--scope\nuser\nzapframe\n---\n")
    );
}

#[test]
fn install_all_without_claude_cli_warns_and_keeps_foreign_config() {
    let e = Env::new();
    let home = e.home();
    std::fs::create_dir_all(home.join(".codex")).unwrap();
    std::fs::write(home.join(".codex/config.toml"), "model = \"gpt-5\"\n").unwrap();
    let (code, v) = e.run(&["agents", "install", "--all"]);
    assert_eq!(code, 0, "{v}");
    let w = codes(&v, "warnings");
    assert!(w.contains(&"agents.mcp_skipped".to_string()));
    assert_eq!(w.iter().filter(|c| *c == "agents.untested").count(), 3);
    let toml = std::fs::read_to_string(home.join(".codex/config.toml")).unwrap();
    assert!(toml.starts_with("model = \"gpt-5\"\n") && toml.contains("[mcp_servers.zapframe]"));
    assert!(exists(&home.join(".codex/config.toml.zapframe-backup")));
    let (code, v) = e.run(&["agents", "install", "--all"]);
    assert_eq!(code, 0, "reinstall is idempotent: {v}");
    let (code, _) = e.run(&["agents", "uninstall"]);
    assert_eq!(code, 0);
    assert_eq!(
        std::fs::read_to_string(home.join(".codex/config.toml")).unwrap(),
        "model = \"gpt-5\"\n"
    );
    assert!(!exists(&e.root.join("data/agents-manifest.json")));
}

#[test]
fn foreign_file_conflict_then_force() {
    let e = Env::new();
    let target = e.home().join(".claude/agents/zapframe-analyst.md");
    std::fs::create_dir_all(target.parent().unwrap()).unwrap();
    std::fs::write(&target, "mine").unwrap();
    let (code, v) = e.run(&["agents", "install", "--runtime", "claude"]);
    assert_eq!(code, 1);
    assert_eq!(codes(&v, "errors"), ["agents.conflict"]);
    let (code, v) = e.run(&["agents", "install", "--runtime", "claude", "--force"]);
    assert_eq!(code, 0, "{v}");
    assert_eq!(v["data"]["backups"].as_array().unwrap().len(), 1);
}

#[test]
fn list_roles() {
    let e = Env::new();
    let (code, v) = e.run(&["agents", "list"]);
    assert_eq!(code, 0);
    let roles = v["data"]["roles"].as_array().unwrap();
    assert_eq!(roles.len(), 8);
    assert!(
        roles
            .iter()
            .any(|r| r["name"] == "sprite-artist" && r["tier"] == "deep")
    );
}

#[test]
fn delegate_runs_fake_claude_with_role_prompt_and_tier_model() {
    let e = Env::new();
    e.fake("claude", 0);
    let (code, v) = e.run(&["delegate", "scene-author", "write the scene"]);
    assert_eq!(code, 0, "{v}");
    let d = &v["data"];
    assert_eq!(d["runtime"], "claude");
    assert_eq!(d["model"], "sonnet");
    assert_eq!(d["exit_status"], 0);
    assert!(
        d["reply"]
            .as_str()
            .unwrap()
            .starts_with("reply: -p --append-system-prompt")
    );
    let argv: Vec<&str> = d["argv"]
        .as_array()
        .unwrap()
        .iter()
        .map(|a| a.as_str().unwrap())
        .collect();
    assert_eq!(
        &argv[1..],
        [
            "-p",
            "--append-system-prompt",
            "<role prompt>",
            "--model",
            "sonnet",
            "--output-format",
            "text",
            "--",
            "<task>"
        ]
    );
    let log = e.log("claude");
    assert!(log.starts_with("-p\n--append-system-prompt\n"), "{log}");
    assert!(
        log.ends_with("--output-format\ntext\n--\nwrite the scene\n---\n"),
        "{log}"
    );
    assert!(!log.contains("{{"));
}

#[test]
fn delegate_reads_task_from_stdin_and_tier_flag_overrides() {
    let e = Env::new();
    e.fake("claude", 0);
    let mut c = e.cmd(&["delegate", "analyst", "--tier", "deep", "-"]);
    let mut child = c
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .spawn()
        .unwrap();
    use std::io::Write;
    child
        .stdin
        .take()
        .unwrap()
        .write_all(b"from stdin")
        .unwrap();
    let o = child.wait_with_output().unwrap();
    let v: serde_json::Value = serde_json::from_slice(&o.stdout).unwrap();
    assert_eq!(v["data"]["model"], "opus", "{v}");
    assert!(e.log("claude").ends_with("--\nfrom stdin\n---\n"));
}

#[test]
fn delegate_failure_reports_stderr_tail() {
    let e = Env::new();
    e.fake("claude", 3);
    let (code, v) = e.run(&["delegate", "analyst", "x"]);
    assert_eq!(code, 1);
    assert_eq!(codes(&v, "errors"), ["delegate.failed"]);
    assert!(
        v["errors"][0]["message"]
            .as_str()
            .unwrap()
            .contains("boom on stderr")
    );
}

#[test]
fn delegate_dry_run_does_not_run() {
    let e = Env::new();
    e.fake("pi", 0);
    let (code, v) = e.run(&["delegate", "animator", "--dry-run", "animate"]);
    assert_eq!(code, 0, "{v}");
    assert_eq!(v["data"]["runtime"], "pi");
    assert_eq!(v["data"]["dry_run"], true);
    assert!(v["data"]["reply"].is_null());
    assert_eq!(v["data"]["argv"][1], "-p");
    assert_eq!(e.log("pi"), "");
}

#[test]
fn delegate_unknown_role() {
    let e = Env::new();
    e.fake("claude", 0);
    let (code, v) = e.run(&["delegate", "ghost", "x"]);
    assert_eq!(code, 1);
    assert_eq!(codes(&v, "errors"), ["delegate.unknown_role"]);
    assert_eq!(e.log("claude"), "");
}

#[test]
fn delegate_task_that_looks_like_a_flag_stays_positional_after_double_dash() {
    let e = Env::new();
    e.fake("claude", 0);
    let (code, v) = e.run(&["delegate", "analyst", "--", "--model evil"]);
    assert_eq!(code, 0, "{v}");
    assert_eq!(v["data"]["model"], "sonnet");
    let log = e.log("claude");
    let args: Vec<&str> = log.lines().take_while(|l| *l != "---").collect();
    assert_eq!(&args[args.len() - 2..], ["--", "--model evil"], "{log}");
    assert_eq!(args.iter().filter(|a| **a == "--model").count(), 1, "{log}");
    assert_eq!(args.iter().position(|a| *a == "--"), Some(args.len() - 2));
}
