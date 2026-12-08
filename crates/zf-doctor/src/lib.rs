//! Environment checks for zapframe: Node, HyperFrames, ffmpeg/ffprobe, Python/uv, earshot (and
//! its optional listening extra) and GPU; and the install of that extra.
//!
//! [`run`] probes the real machine; [`run_with`] takes an injectable [`Runner`] and [`Env`] so
//! version parsing and status logic are unit-tested without real tools. Every probe has a
//! 5 second timeout.

use schemars::JsonSchema;
use serde::Serialize;
use std::fmt::Write as _;
use std::io::Read;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::mpsc;
use std::time::{Duration, Instant};
use zf_core::{Issue, Outcome, Reported};

/// HyperFrames version zapframe is pinned to.
pub const HYPERFRAMES_VERSION: &str = "0.9.104";

/// Timeout applied to every probe (spawned command or GPU enumeration).
pub const PROBE_TIMEOUT: Duration = Duration::from_secs(5);

/// Outcome of one check.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum Status {
    /// Present and usable.
    Ok,
    /// Usable but not ideal (version differs from the pin, software GPU, unparsable version).
    Warn,
    /// Present but older than the minimum version.
    Outdated,
    /// Not found.
    Missing,
    /// Found but broken (probe failed, timed out, or a required capability is absent).
    Error,
}

impl Status {
    fn as_str(self) -> &'static str {
        match self {
            Status::Ok => "ok",
            Status::Warn => "warn",
            Status::Outdated => "outdated",
            Status::Missing => "missing",
            Status::Error => "error",
        }
    }
}

/// Result of checking one dependency.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, JsonSchema)]
pub struct Check {
    /// Stable check id: `node`, `hyperframes`, `ffmpeg`, `ffprobe`, `python3`, `uv`, `earshot`,
    /// `earshot_listen`, `gpu`.
    pub id: String,
    /// Whether a failure of this check makes the doctor report not ok.
    pub required: bool,
    pub status: Status,
    /// Version (or adapter name and backend for `gpu`) that was found.
    pub found_version: Option<String>,
    /// Version requirement, e.g. `>= 22` or `0.9.104`.
    pub required_version: Option<String>,
    /// Resolved location of the tool.
    pub path: Option<String>,
    /// What to do to fix a non-ok status.
    pub hint: Option<String>,
}

/// Every check plus the derived overall verdict.
#[derive(Debug, Clone, Serialize, JsonSchema)]
pub struct DoctorReport {
    pub checks: Vec<Check>,
    /// What `zapframe doctor --install-listen` installed, when it ran.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub install: Option<ListenInstall>,
}

/// The pip requirement of earshot's listening extra (torch, transformers, librosa), pinned to the
/// same earshot release `doctor` installs.
pub const LISTEN_SPEC: &str = "earshot[listen] @ git+https://github.com/Leonxlnx/earshot@v1.0.0";

/// Python run in earshot's venv to see whether listening works: `listen ok`, or `missing: <names>`.
pub const LISTEN_PROBE: &str = "import importlib.util as u; m = [n for n in ('torch', 'transformers', 'librosa') if u.find_spec(n) is None]; print('missing: ' + ', '.join(m) if m else 'listen ok')";

/// What `zapframe doctor --install-listen` did.
#[derive(Debug, Clone, PartialEq, Serialize, JsonSchema)]
pub struct ListenInstall {
    /// earshot's venv the extra went into.
    pub venv: String,
    /// The install command that ran.
    pub command: String,
    /// Size of the venv before and after, and what the install added (MB).
    pub venv_mb_before: f64,
    pub venv_mb_after: f64,
    pub added_mb: f64,
    /// Whether `earshot doctor --fetch` downloaded the listening models (about 1.1 GB, in
    /// earshot's model cache, not the venv).
    pub models_fetched: bool,
    /// Wall time of the install and the model download (s).
    pub seconds: f64,
}

/// Runs long commands (no timeout) and measures folders; tests inject a fake.
pub trait Exec {
    /// Run `program args` to the end.
    fn exec(&self, program: &Path, args: &[&str]) -> Result<CmdOutput, String>;
    /// Bytes of every file under `path`.
    fn size(&self, path: &Path) -> u64;
}

/// Runs commands on the real machine.
pub struct SystemExec;

impl Exec for SystemExec {
    fn exec(&self, program: &Path, args: &[&str]) -> Result<CmdOutput, String> {
        let o = Command::new(program)
            .args(args)
            .stdin(Stdio::null())
            .output()
            .map_err(|e| format!("cannot start {}: {e}", program.display()))?;
        Ok(CmdOutput {
            success: o.status.success(),
            stdout: String::from_utf8_lossy(&o.stdout).into_owned(),
            stderr: String::from_utf8_lossy(&o.stderr).into_owned(),
        })
    }

    fn size(&self, path: &Path) -> u64 {
        let Ok(meta) = std::fs::symlink_metadata(path) else {
            return 0;
        };
        if !meta.is_dir() {
            return meta.len();
        }
        std::fs::read_dir(path)
            .map(|d| d.flatten().map(|e| self.size(&e.path())).sum())
            .unwrap_or(0)
    }
}

/// The last non-empty lines of a command's error output, for a message.
fn tail(o: &CmdOutput) -> String {
    let text = if o.stderr.trim().is_empty() {
        &o.stdout
    } else {
        &o.stderr
    };
    let lines: Vec<&str> = text.lines().filter(|l| !l.trim().is_empty()).collect();
    lines[lines.len().saturating_sub(3)..].join(" | ")
}

/// Install earshot's listening extra into zapframe's own earshot venv with uv, then let earshot
/// download its listening models.
pub fn install_listen() -> Outcome<ListenInstall> {
    install_listen_with(&SystemRunner, &SystemExec, &Env::from_system())
}

/// [`install_listen`] through `runner` (to find uv and the venv) and `exec` (to run and measure).
pub fn install_listen_with(r: &dyn Runner, x: &dyn Exec, env: &Env) -> Outcome<ListenInstall> {
    let venv = env.data_dir.join("earshot/.venv");
    let (python, earshot) = if env.windows() {
        (
            venv.join("Scripts/python.exe"),
            venv.join("Scripts/earshot.exe"),
        )
    } else {
        (venv.join("bin/python"), venv.join("bin/earshot"))
    };
    if !r.exists(&python) {
        return Err(vec![Issue::new(
            "doctor.install_listen.no_earshot",
            venv.display().to_string(),
            format!(
                "earshot is not installed in zapframe's venv ({})",
                venv.display()
            ),
            install_hint(&env.os, "earshot", &env.data_dir),
        )]);
    }
    let Some(uv) = r.which("uv") else {
        return Err(vec![Issue::new(
            "doctor.install_listen.no_uv",
            "",
            "uv is not installed",
            install_hint(&env.os, "uv", &env.data_dir),
        )]);
    };
    let t0 = Instant::now();
    let before = x.size(&venv);
    let py = python.display().to_string();
    let args = ["pip", "install", "--python", py.as_str(), LISTEN_SPEC];
    let command = format!("{} {}", uv.display(), args.join(" "));
    let fail = |msg: String| {
        vec![Issue::new(
            "doctor.install_listen.failed",
            "",
            msg,
            format!(
                "Check the network and free space (about 3 GB), then run again; or by hand: {command}"
            ),
        )]
    };
    match x.exec(&uv, &args) {
        Ok(o) if o.success => {}
        Ok(o) => return Err(fail(format!("the install failed: {}", tail(&o)))),
        Err(e) => return Err(fail(e)),
    }
    let mut warnings = Vec::new();
    let models_fetched = match x.exec(&earshot, &["doctor", "--fetch", "--json"]) {
        Ok(o) if o.success => true,
        other => {
            let why = match other {
                Ok(o) => tail(&o),
                Err(e) => e,
            };
            warnings.push(Issue::new(
                "doctor.install_listen.models",
                "",
                format!("the listening extra is installed, but its models could not be fetched: {why}"),
                format!("earshot downloads them on the first listening call; or run `{} doctor --fetch`.", earshot.display()),
            ));
            false
        }
    };
    let after = x.size(&venv);
    let mb = |b: u64| (b as f64 / f64::from(1u32 << 20) * 10.0).round() / 10.0;
    Ok(Reported {
        data: ListenInstall {
            venv: venv.display().to_string(),
            command,
            venv_mb_before: mb(before),
            venv_mb_after: mb(after),
            added_mb: mb(after.saturating_sub(before)),
            models_fetched,
            seconds: t0.elapsed().as_secs_f64(),
        },
        warnings,
    })
}

impl DoctorReport {
    /// True when no required check is missing, outdated or error. A `warn` never fails.
    pub fn ok(&self) -> bool {
        !self.checks.iter().any(|c| {
            c.required && matches!(c.status, Status::Missing | Status::Outdated | Status::Error)
        })
    }

    /// Issues for required checks that are missing, outdated or error.
    pub fn errors(&self) -> Vec<Issue> {
        self.issues(true)
    }

    /// Issues for `warn` checks and for failed optional checks.
    pub fn warnings(&self) -> Vec<Issue> {
        self.issues(false)
    }

    fn issues(&self, errors: bool) -> Vec<Issue> {
        let mut out = Vec::new();
        for (i, c) in self.checks.iter().enumerate() {
            let kind = match c.status {
                Status::Ok => continue,
                Status::Warn => "warn",
                s => s.as_str(),
            };
            let is_error = c.required && c.status != Status::Warn;
            if is_error != errors {
                continue;
            }
            let mut message = format!("{}: {}", c.id, c.status.as_str());
            if let Some(v) = &c.found_version {
                let _ = write!(message, ", found {v}");
            }
            if let Some(v) = &c.required_version {
                let _ = write!(message, ", need {v}");
            }
            out.push(Issue::new(
                format!("doctor.{}.{kind}", c.id),
                format!("/checks/{i}"),
                message,
                c.hint.clone().unwrap_or_default(),
            ));
        }
        out
    }

    /// Aligned plain-text table for humans.
    pub fn human(&self) -> String {
        let rows: Vec<[String; 5]> = self
            .checks
            .iter()
            .map(|c| {
                [
                    c.id.clone(),
                    c.status.as_str().to_string(),
                    if c.required { "required" } else { "optional" }.to_string(),
                    c.found_version.clone().unwrap_or_else(|| "-".into()),
                    c.path.clone().unwrap_or_else(|| "-".into()),
                ]
            })
            .collect();
        let head = ["check", "status", "need", "found", "path"].map(String::from);
        let mut widths = [0usize; 5];
        for r in std::iter::once(&head).chain(rows.iter()) {
            for (w, cell) in widths.iter_mut().zip(r) {
                *w = (*w).max(cell.chars().count());
            }
        }
        let mut out = String::new();
        if let Some(i) = &self.install {
            let _ = writeln!(
                out,
                "installed earshot's listening extra into {} in {:.0}s: +{:.0} MB ({:.0} -> {:.0} MB){}\n",
                i.venv,
                i.seconds,
                i.added_mb,
                i.venv_mb_before,
                i.venv_mb_after,
                if i.models_fetched {
                    ", models fetched"
                } else {
                    ", models not fetched yet"
                }
            );
        }
        for r in std::iter::once(&head).chain(rows.iter()) {
            let line: Vec<String> = r
                .iter()
                .zip(widths)
                .map(|(c, w)| format!("{c:<w$}"))
                .collect();
            out.push_str(line.join("  ").trim_end());
            out.push('\n');
        }
        out.trim_end().to_string()
    }
}

/// Output of a probed command.
#[derive(Debug, Clone, Default)]
pub struct CmdOutput {
    pub success: bool,
    pub stdout: String,
    pub stderr: String,
}

/// What GPU enumeration found.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum GpuProbe {
    /// A hardware adapter: `(name, backend)`.
    Hardware(String, String),
    /// Only a CPU or software adapter: `(name, backend)`.
    Software(String, String),
    /// No adapter at all.
    None,
    /// Enumeration panicked or timed out.
    Failed(String),
}

/// Everything doctor needs from the machine; tests inject a fake.
pub trait Runner {
    /// Find `name` on `PATH` (honouring PATHEXT on Windows).
    fn which(&self, name: &str) -> Option<PathBuf>;
    /// Whether a file or directory exists.
    fn exists(&self, path: &Path) -> bool;
    /// Run `program args` with a 5 s timeout; `Err` when it cannot start or times out.
    fn run(&self, program: &Path, args: &[&str]) -> Result<CmdOutput, String>;
    /// Enumerate GPU adapters headlessly.
    fn gpu(&self) -> GpuProbe;
}

/// Paths and platform doctor reasons about.
#[derive(Debug, Clone)]
pub struct Env {
    /// `$ZAPFRAME_HOME`, or the platform data dir + `zapframe`.
    pub data_dir: PathBuf,
    /// `$ZAPFRAME_HYPERFRAMES`, an explicit HyperFrames binary.
    pub hyperframes_override: Option<PathBuf>,
    /// `std::env::consts::OS` value (`macos`, `linux`, `windows`), used for hints and binary names.
    pub os: String,
}

impl Env {
    /// Read the real environment.
    pub fn from_system() -> Self {
        let data_dir = match std::env::var_os("ZAPFRAME_HOME").filter(|v| !v.is_empty()) {
            Some(h) => PathBuf::from(h),
            None => dirs::data_dir()
                .or_else(dirs::data_local_dir)
                .unwrap_or_else(|| PathBuf::from("."))
                .join("zapframe"),
        };
        Self {
            data_dir,
            hyperframes_override: std::env::var_os("ZAPFRAME_HYPERFRAMES")
                .filter(|v| !v.is_empty())
                .map(PathBuf::from),
            os: std::env::consts::OS.to_string(),
        }
    }

    fn windows(&self) -> bool {
        self.os == "windows"
    }
}

/// Probes the real machine.
pub struct SystemRunner;

impl Runner for SystemRunner {
    fn which(&self, name: &str) -> Option<PathBuf> {
        which::which(name).ok()
    }

    fn exists(&self, path: &Path) -> bool {
        path.exists()
    }

    fn run(&self, program: &Path, args: &[&str]) -> Result<CmdOutput, String> {
        let mut child = Command::new(program)
            .args(args)
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .map_err(|e| format!("cannot start {}: {e}", program.display()))?;
        let mut out = child.stdout.take().expect("piped stdout");
        let mut err = child.stderr.take().expect("piped stderr");
        // Detached reader threads: the deadline covers the reads too, so a grandchild that
        // keeps a pipe open cannot block doctor. They are never joined.
        let (tx_out, rx_out) = mpsc::channel();
        let (tx_err, rx_err) = mpsc::channel();
        std::thread::spawn(move || {
            let mut s = String::new();
            let _ = out.read_to_string(&mut s);
            let _ = tx_out.send(s);
        });
        std::thread::spawn(move || {
            let mut s = String::new();
            let _ = err.read_to_string(&mut s);
            let _ = tx_err.send(s);
        });
        let deadline = Instant::now() + PROBE_TIMEOUT;
        let timed_out = |child: &mut std::process::Child| {
            let _ = child.kill();
            let _ = child.wait();
            Err(format!(
                "{} timed out after {}s",
                program.display(),
                PROBE_TIMEOUT.as_secs()
            ))
        };
        let status = loop {
            match child.try_wait() {
                Ok(Some(st)) => break st,
                Ok(None) if Instant::now() >= deadline => return timed_out(&mut child),
                Ok(None) => std::thread::sleep(Duration::from_millis(10)),
                Err(e) => return Err(format!("cannot wait for {}: {e}", program.display())),
            }
        };
        let remaining = |d: Instant| d.saturating_duration_since(Instant::now());
        let Ok(stdout) = rx_out.recv_timeout(remaining(deadline)) else {
            return timed_out(&mut child);
        };
        let Ok(stderr) = rx_err.recv_timeout(remaining(deadline)) else {
            return timed_out(&mut child);
        };
        Ok(CmdOutput {
            success: status.success(),
            stdout,
            stderr,
        })
    }

    fn gpu(&self) -> GpuProbe {
        let (tx, rx) = mpsc::channel();
        // A detached thread: a panic or a hung driver cannot block doctor past the timeout.
        std::thread::spawn(move || {
            let instance =
                wgpu::Instance::new(wgpu::InstanceDescriptor::new_without_display_handle());
            let adapters = pollster::block_on(instance.enumerate_adapters(wgpu::Backends::all()));
            let list: Vec<(String, String, bool)> = adapters
                .iter()
                .map(|a| {
                    let i = a.get_info();
                    (
                        i.name,
                        format!("{:?}", i.backend),
                        i.device_type == wgpu::DeviceType::Cpu,
                    )
                })
                .collect();
            let _ = tx.send(list);
        });
        match rx.recv_timeout(PROBE_TIMEOUT) {
            Ok(list) => classify_adapters(&list),
            Err(mpsc::RecvTimeoutError::Timeout) => GpuProbe::Failed(format!(
                "GPU enumeration timed out after {}s",
                PROBE_TIMEOUT.as_secs()
            )),
            Err(mpsc::RecvTimeoutError::Disconnected) => {
                GpuProbe::Failed("GPU enumeration panicked".into())
            }
        }
    }
}

/// True for adapter names that are software rasterizers.
fn is_software_name(name: &str) -> bool {
    let n = name.to_ascii_lowercase();
    [
        "llvmpipe",
        "lavapipe",
        "softpipe",
        "swiftshader",
        "microsoft basic render",
        "software",
    ]
    .iter()
    .any(|s| n.contains(s))
}

/// Prefer a hardware adapter; otherwise a software one; otherwise none. Items: `(name, backend, is_cpu)`.
fn classify_adapters(list: &[(String, String, bool)]) -> GpuProbe {
    if let Some((n, b, _)) = list.iter().find(|(n, _, cpu)| !cpu && !is_software_name(n)) {
        return GpuProbe::Hardware(n.clone(), b.clone());
    }
    match list.first() {
        Some((n, b, _)) => GpuProbe::Software(n.clone(), b.clone()),
        None => GpuProbe::None,
    }
}

/// A parsed `major.minor[.patch]` version.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Version {
    pub major: u32,
    pub minor: u32,
    /// The dotted text as found, e.g. `6.1.1`.
    pub text: String,
}

/// Extract the first dotted version from tool output such as `v24.20.0`,
/// `ffmpeg version n7.1-2-gabc ...` or `Python 3.12.4`. `None` when there is none
/// (for example an ffmpeg git build reporting only a hash).
pub fn parse_version(output: &str) -> Option<Version> {
    for line in output.lines() {
        for token in line.split_whitespace() {
            let t = token
                .strip_prefix(['v', 'n', 'V', 'N'])
                .filter(|r| r.starts_with(|c: char| c.is_ascii_digit()))
                .unwrap_or(token);
            if !t.starts_with(|c: char| c.is_ascii_digit()) {
                continue;
            }
            let end = t
                .find(|c: char| !c.is_ascii_digit() && c != '.')
                .unwrap_or(t.len());
            let text = t[..end].trim_end_matches('.');
            let mut parts = text.split('.');
            let (Some(major), Some(minor)) = (parts.next(), parts.next()) else {
                continue;
            };
            if let (Ok(major), Ok(minor)) = (major.parse(), minor.parse()) {
                return Some(Version {
                    major,
                    minor,
                    text: text.to_string(),
                });
            }
        }
    }
    None
}

fn combined(o: &CmdOutput) -> String {
    format!("{}\n{}", o.stdout, o.stderr)
}

fn install_hint(os: &str, id: &str, data_dir: &Path) -> String {
    let dd = data_dir.display().to_string();
    // Quote paths with spaces (macOS `Application Support`) so the hint is copy-pasteable.
    let q = |sub: &str| {
        let p = format!("{dd}/{sub}");
        if p.contains(' ') {
            format!("\"{p}\"")
        } else {
            p
        }
    };
    let pick = |mac: &str, linux: &str, win: &str| match os {
        "macos" => mac.to_string(),
        "windows" => win.to_string(),
        _ => linux.to_string(),
    };
    match id {
        "node" => pick(
            "brew install node",
            "install Node 22+ (nvm install 22, or apt install nodejs from NodeSource)",
            "winget install OpenJS.NodeJS",
        ),
        "hyperframes" => {
            format!(
                "npm install --prefix {} hyperframes@{HYPERFRAMES_VERSION}",
                q("node")
            )
        }
        "ffmpeg" | "ffprobe" => pick(
            "brew install ffmpeg",
            "apt install ffmpeg",
            "winget install ffmpeg",
        ),
        "python3" => pick(
            "brew install python",
            "apt install python3",
            "winget install Python.Python.3.12",
        ),
        "uv" => pick(
            "brew install uv",
            "curl -LsSf https://astral.sh/uv/install.sh | sh",
            "winget install astral-sh.uv",
        ),
        // Install from the Leonxlnx repo: the PyPI name `earshot` belongs to an unrelated
        // voice-activity-detection package.
        "earshot" => format!(
            "uv venv --python 3.12 {venv}, then: uv pip install --python {venv} \"earshot @ git+https://github.com/Leonxlnx/earshot@v1.0.0\"",
            venv = q("earshot/.venv")
        ),
        "gpu" => pick(
            "a Metal capable Mac is required",
            "install GPU drivers (Mesa Vulkan: apt install mesa-vulkan-drivers)",
            "install the GPU vendor driver (DirectX 12 / Vulkan)",
        ),
        _ => String::new(),
    }
}

fn check(id: &str, required: bool, status: Status) -> Check {
    Check {
        id: id.into(),
        required,
        status,
        found_version: None,
        required_version: None,
        path: None,
        hint: None,
    }
}

/// What a tool must satisfy.
struct Spec<'a> {
    id: &'a str,
    required: bool,
    /// Executable names tried in order on `PATH` (after `extra`).
    names: &'a [&'a str],
    /// Explicit candidate paths tried before `PATH`.
    extra: Vec<PathBuf>,
    args: &'a [&'a str],
    /// Minimum `(major, minor)`.
    min: Option<(u32, u32)>,
    required_version: Option<String>,
}

/// Locate, run and compare one tool. Returns the check and the resolved path (if any).
fn probe_tool(r: &dyn Runner, env: &Env, s: &Spec) -> (Check, Option<PathBuf>) {
    let hint = install_hint(&env.os, s.id, &env.data_dir);
    let mut c = check(s.id, s.required, Status::Missing);
    c.required_version = s.required_version.clone();
    c.hint = Some(hint.clone());

    let mut candidates: Vec<PathBuf> = s.extra.iter().filter(|p| r.exists(p)).cloned().collect();
    candidates.extend(s.names.iter().filter_map(|n| r.which(n)));
    let mut last_err = None;
    for path in candidates {
        c.path = Some(path.display().to_string());
        match r.run(&path, s.args) {
            Ok(o) if o.success => {
                let Some(v) = parse_version(&combined(&o)) else {
                    c.status = Status::Warn;
                    c.hint = Some(format!(
                        "could not read a version from `{}`; check it runs: {hint}",
                        path.display()
                    ));
                    return (c, Some(path));
                };
                c.found_version = Some(v.text.clone());
                c.hint = None;
                c.status = match s.min {
                    Some(min) if (v.major, v.minor) < min => {
                        c.hint = Some(format!("upgrade: {hint}"));
                        Status::Outdated
                    }
                    _ => Status::Ok,
                };
                return (c, Some(path));
            }
            Ok(o) => {
                last_err = Some(format!(
                    "`{} {}` exited with failure: {}",
                    path.display(),
                    s.args.join(" "),
                    o.stderr.trim()
                ))
            }
            Err(e) => last_err = Some(e),
        }
    }
    match last_err {
        Some(e) => {
            c.status = Status::Error;
            c.hint = Some(format!("{e}; reinstall: {hint}"));
            let path = c.path.clone().map(PathBuf::from);
            (c, path)
        }
        None => (c, None),
    }
}

fn exe(env: &Env, name: &str) -> String {
    if env.windows() {
        format!("{name}.cmd")
    } else {
        name.to_string()
    }
}

/// The HyperFrames binary that `doctor` accepts (same lookup order), or `None` when it is
/// missing or unusable. A version other than the pinned one is still returned (doctor warns).
pub fn find_hyperframes() -> Option<PathBuf> {
    let c = check_hyperframes(&SystemRunner, &Env::from_system());
    match c.status {
        Status::Ok | Status::Warn => c.path.map(PathBuf::from),
        _ => None,
    }
}

/// zapframe's data directory (`$ZAPFRAME_HOME`, or the platform data dir + `zapframe`).
pub fn data_dir() -> PathBuf {
    Env::from_system().data_dir
}

/// A runnable earshot binary, or `None` (zapframe then uses its procedural sounds).
/// `$ZAPFRAME_EARSHOT` overrides the lookup: a path to use, or a missing path to turn earshot off.
pub fn find_earshot() -> Option<PathBuf> {
    if let Some(p) = std::env::var_os("ZAPFRAME_EARSHOT").filter(|v| !v.is_empty()) {
        let p = PathBuf::from(p);
        return p.is_file().then_some(p);
    }
    let c = check_earshot(&SystemRunner, &Env::from_system());
    match c.status {
        Status::Ok | Status::Warn => c.path.map(PathBuf::from).filter(|p| p.is_file()),
        _ => None,
    }
}

fn check_hyperframes(r: &dyn Runner, env: &Env) -> Check {
    let pinned = HYPERFRAMES_VERSION.to_string();
    let hint = install_hint(&env.os, "hyperframes", &env.data_dir);
    let mut extra = Vec::new();
    if let Some(p) = &env.hyperframes_override {
        if !r.exists(p) {
            let mut c = check("hyperframes", true, Status::Error);
            c.required_version = Some(pinned);
            c.path = Some(p.display().to_string());
            c.hint = Some(format!(
                "$ZAPFRAME_HYPERFRAMES points to a missing file; unset it or run: {hint}"
            ));
            return c;
        }
        extra.push(p.clone());
    } else {
        extra.push(
            env.data_dir
                .join("node/node_modules/.bin")
                .join(exe(env, "hyperframes")),
        );
    }
    let spec = Spec {
        id: "hyperframes",
        required: true,
        names: &["hyperframes"],
        extra,
        args: &["--version"],
        min: None,
        required_version: Some(pinned.clone()),
    };
    let (mut c, _) = probe_tool(r, env, &spec);
    if c.status == Status::Ok && c.found_version.as_deref() != Some(pinned.as_str()) {
        c.status = Status::Warn;
        c.hint = Some(format!(
            "zapframe is pinned to hyperframes {pinned}: {hint}"
        ));
    }
    c
}

fn check_ffmpeg(r: &dyn Runner, env: &Env) -> Check {
    let spec = Spec {
        id: "ffmpeg",
        required: true,
        names: &["ffmpeg"],
        extra: Vec::new(),
        args: &["-version"],
        // 7.0.x drops the last frame when compositing the overlay sequence (seen on 7.0.2).
        min: Some((7, 1)),
        required_version: Some(">= 7.1 with libx264".into()),
    };
    let (mut c, path) = probe_tool(r, env, &spec);
    if let (Status::Ok, Some(path)) = (c.status, path) {
        let has_x264 = r
            .run(&path, &["-hide_banner", "-encoders"])
            .map(|o| o.stdout.contains("libx264"))
            .unwrap_or(false);
        if !has_x264 {
            c.status = Status::Error;
            c.hint = Some(format!(
                "this ffmpeg has no libx264 encoder; install a full build: {}",
                install_hint(&env.os, "ffmpeg", &env.data_dir)
            ));
        }
    }
    c
}

fn check_earshot(r: &dyn Runner, env: &Env) -> Check {
    let venv = env.data_dir.join("earshot/.venv");
    let bin = if env.windows() {
        venv.join("Scripts/earshot.exe")
    } else {
        venv.join("bin/earshot")
    };
    let spec = Spec {
        id: "earshot",
        required: false,
        names: &["earshot"],
        extra: vec![bin],
        args: &["--version"],
        min: None,
        required_version: None,
    };
    let (mut c, _) = probe_tool(r, env, &spec);
    // A venv without a runnable entry point still counts as installed.
    if c.status != Status::Ok && r.exists(&venv) {
        c.status = Status::Ok;
        c.path = Some(venv.display().to_string());
        c.hint = None;
    }
    c
}

/// The Python beside an earshot binary (its venv's), or inside a venv folder.
fn earshot_python(earshot: &Path, windows: bool) -> PathBuf {
    let exe = if windows { "python.exe" } else { "python" };
    if earshot.file_name().is_some_and(|n| n == ".venv") {
        earshot
            .join(if windows { "Scripts" } else { "bin" })
            .join(exe)
    } else {
        earshot.with_file_name(exe)
    }
}

/// Whether earshot can listen (`match`, `critique`): its listening extra is installed in the
/// Python it runs with.
fn check_listen(r: &dyn Runner, env: &Env, earshot: &Check) -> Check {
    let mut c = check("earshot_listen", false, Status::Missing);
    c.required_version = Some("torch, transformers, librosa".into());
    let install = "listening (`earshot match`, about 2-3 GB: torch, transformers, librosa, and 1.1 GB of models): run `zapframe doctor --install-listen`";
    let path = match (&earshot.status, &earshot.path) {
        (Status::Ok | Status::Warn, Some(p)) => earshot_python(Path::new(p), env.windows()),
        _ => {
            c.hint = Some(format!(
                "install earshot first ({}), then {install}",
                install_hint(&env.os, "earshot", &env.data_dir)
            ));
            return c;
        }
    };
    c.path = Some(path.display().to_string());
    if !r.exists(&path) {
        c.hint = Some(format!("no Python beside earshot; {install}"));
        return c;
    }
    match r.run(&path, &["-c", LISTEN_PROBE]) {
        Ok(o) if o.success && o.stdout.trim() == "listen ok" => {
            c.status = Status::Ok;
            c.found_version = Some("torch, transformers, librosa".into());
        }
        Ok(o) if o.success => {
            c.found_version = Some(o.stdout.trim().to_string());
            c.hint = Some(install.to_string());
        }
        Ok(o) => {
            c.status = Status::Error;
            c.hint = Some(format!("{}; {install}", tail(&o)));
        }
        Err(e) => {
            c.status = Status::Error;
            c.hint = Some(format!("{e}; {install}"));
        }
    }
    c
}

/// Whether the earshot zapframe uses can listen. `$ZAPFRAME_EARSHOT_LISTEN` overrides it: `1` or
/// `0` (tests use it with a fake earshot).
pub fn earshot_listens() -> bool {
    if let Some(v) = std::env::var_os("ZAPFRAME_EARSHOT_LISTEN").filter(|v| !v.is_empty()) {
        return v == "1" || v == "true";
    }
    let Some(bin) = find_earshot() else {
        return false;
    };
    let env = Env::from_system();
    let mut earshot = check("earshot", false, Status::Ok);
    earshot.path = Some(bin.display().to_string());
    check_listen(&SystemRunner, &env, &earshot).status == Status::Ok
}

fn check_gpu(r: &dyn Runner, env: &Env) -> Check {
    let hint = install_hint(&env.os, "gpu", &env.data_dir);
    let mut c = check("gpu", true, Status::Missing);
    c.required_version = Some("hardware adapter".into());
    match r.gpu() {
        GpuProbe::Hardware(n, b) => {
            c.status = Status::Ok;
            c.found_version = Some(format!("{n} ({b})"));
        }
        GpuProbe::Software(n, b) => {
            c.status = Status::Warn;
            c.found_version = Some(format!("{n} ({b})"));
            c.hint = Some(format!(
                "only a software adapter was found, so rendering falls back to the CPU; {hint}"
            ));
        }
        GpuProbe::None => c.hint = Some(hint),
        GpuProbe::Failed(e) => {
            c.status = Status::Error;
            c.hint = Some(format!("{e}; {hint}"));
        }
    }
    c
}

/// Run every check against the real machine.
pub fn run() -> DoctorReport {
    run_with(&SystemRunner, &Env::from_system())
}

/// Run every check through `runner` with `env`.
pub fn run_with(runner: &dyn Runner, env: &Env) -> DoctorReport {
    let simple = |id, required, names, args, min: Option<(u32, u32)>, rv: Option<String>| {
        let spec = Spec {
            id,
            required,
            names,
            extra: Vec::new(),
            args,
            min,
            required_version: rv,
        };
        probe_tool(runner, env, &spec).0
    };
    let python_names: &[&str] = if env.windows() {
        &["python3", "python"]
    } else {
        &["python3"]
    };
    let earshot = check_earshot(runner, env);
    let listen = check_listen(runner, env, &earshot);
    let checks = vec![
        simple(
            "node",
            true,
            &["node"],
            &["--version"],
            Some((22, 0)),
            Some(">= 22".into()),
        ),
        check_hyperframes(runner, env),
        check_ffmpeg(runner, env),
        simple(
            "ffprobe",
            true,
            &["ffprobe"],
            &["-version"],
            Some((7, 1)),
            Some(">= 7.1".into()),
        ),
        simple(
            "python3",
            false,
            python_names,
            &["--version"],
            Some((3, 10)),
            Some(">= 3.10".into()),
        ),
        simple("uv", false, &["uv"], &["--version"], None, None),
        earshot,
        listen,
        check_gpu(runner, env),
    ];
    DoctorReport {
        checks,
        install: None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::{HashMap, HashSet};

    #[derive(Default)]
    struct Fake {
        on_path: HashMap<String, PathBuf>,
        existing: HashSet<PathBuf>,
        /// Key: `<program stem> <args joined>`.
        outputs: HashMap<String, Result<CmdOutput, String>>,
        gpu: Option<GpuProbe>,
    }

    impl Fake {
        fn tool(mut self, name: &str, args: &str, stdout: &str) -> Self {
            self.on_path
                .insert(name.into(), PathBuf::from(format!("/bin/{name}")));
            self.outputs.insert(
                format!("{name} {args}"),
                Ok(CmdOutput {
                    success: true,
                    stdout: stdout.into(),
                    stderr: String::new(),
                }),
            );
            self
        }
        fn out(mut self, name: &str, args: &str, stdout: &str) -> Self {
            self.outputs.insert(
                format!("{name} {args}"),
                Ok(CmdOutput {
                    success: true,
                    stdout: stdout.into(),
                    stderr: String::new(),
                }),
            );
            self
        }
        fn gpu(mut self, g: GpuProbe) -> Self {
            self.gpu = Some(g);
            self
        }
        /// Everything healthy.
        fn healthy() -> Self {
            Fake::default()
                .tool("node", "--version", "v24.20.0")
                .tool("hyperframes", "--version", "0.9.104")
                .tool(
                    "ffmpeg",
                    "-version",
                    "ffmpeg version 7.1 Copyright (c) 2000-2025",
                )
                .out("ffmpeg", "-hide_banner -encoders", " V....D libx264  H.264")
                .tool("ffprobe", "-version", "ffprobe version 7.1 Copyright")
                .tool("python3", "--version", "Python 3.12.4")
                .tool("uv", "--version", "uv 0.9.3 (Homebrew 2025-10-01)")
                .tool("earshot", "--version", "earshot 0.1.0")
                .listen("listen ok")
                .gpu(GpuProbe::Hardware("Apple M2".into(), "Metal".into()))
        }
        /// earshot's Python (beside `/bin/earshot`) answers the listen probe with `answer`.
        fn listen(mut self, answer: &str) -> Self {
            self.existing.insert(PathBuf::from("/bin/python"));
            self.out("python", &format!("-c {LISTEN_PROBE}"), answer)
        }
    }

    impl Runner for Fake {
        fn which(&self, name: &str) -> Option<PathBuf> {
            self.on_path.get(name).cloned()
        }
        fn exists(&self, path: &Path) -> bool {
            self.existing.contains(path)
        }
        fn run(&self, program: &Path, args: &[&str]) -> Result<CmdOutput, String> {
            let stem = program.file_stem().unwrap().to_string_lossy().to_string();
            self.outputs
                .get(&format!("{stem} {}", args.join(" ")))
                .cloned()
                .unwrap_or_else(|| Err(format!("unexpected command {stem} {args:?}")))
        }
        fn gpu(&self) -> GpuProbe {
            self.gpu.clone().unwrap_or(GpuProbe::None)
        }
    }

    fn env() -> Env {
        Env {
            data_dir: PathBuf::from("/data/zapframe"),
            hyperframes_override: None,
            os: "macos".into(),
        }
    }

    fn get<'a>(r: &'a DoctorReport, id: &str) -> &'a Check {
        r.checks.iter().find(|c| c.id == id).unwrap()
    }

    #[cfg(unix)]
    #[test]
    fn probe_timeout_covers_reads_when_a_grandchild_holds_the_pipe() {
        // The shell exits at once but its background `sleep` keeps stdout open.
        let start = Instant::now();
        let r = SystemRunner.run(Path::new("/bin/sh"), &["-c", "sleep 30 & exit 0"]);
        assert!(
            start.elapsed() < Duration::from_secs(6),
            "{:?}",
            start.elapsed()
        );
        assert!(r.unwrap_err().contains("timed out"));
    }

    #[test]
    fn parses_real_world_versions() {
        let v = |s: &str| parse_version(s).map(|v| v.text);
        assert_eq!(v("v24.20.0").as_deref(), Some("24.20.0"));
        assert_eq!(
            v("ffmpeg version 9.1 Copyright (c) 2000-2026 the FFmpeg developers").as_deref(),
            Some("9.1")
        );
        assert_eq!(
            v("ffmpeg version n7.1-2-gabc1234 Copyright (c) 2000-2025").as_deref(),
            Some("7.1")
        );
        assert_eq!(
            v("ffmpeg version 6.1.1-3ubuntu5 Copyright (c) 2000-2023").as_deref(),
            Some("6.1.1")
        );
        assert_eq!(v("Python 3.12.4").as_deref(), Some("3.12.4"));
        assert_eq!(
            v("uv 0.9.3 (Homebrew 2025-10-01)").as_deref(),
            Some("0.9.3")
        );
        assert_eq!(v("0.9.104\n").as_deref(), Some("0.9.104"));
        assert_eq!(
            v("ffmpeg version N-118000-gdeadbeef Copyright (c) 2000-2025"),
            None
        );
        let p = parse_version("Python 3.12.4").unwrap();
        assert_eq!((p.major, p.minor), (3, 12));
    }

    #[test]
    fn healthy_machine_is_ok() {
        let r = run_with(&Fake::healthy(), &env());
        assert!(r.ok());
        assert!(r.errors().is_empty() && r.warnings().is_empty());
        assert!(
            r.checks.iter().all(|c| c.status == Status::Ok),
            "{:?}",
            r.checks
        );
        assert_eq!(r.checks.len(), 9);
    }

    #[test]
    fn listening_is_reported_by_its_own_optional_check() {
        let r = run_with(&Fake::healthy(), &env());
        let c = get(&r, "earshot_listen");
        assert_eq!((c.status, c.required), (Status::Ok, false));
        assert_eq!(c.path.as_deref(), Some("/bin/python"));

        let r = run_with(
            &Fake::healthy().listen("missing: torch, transformers"),
            &env(),
        );
        assert!(r.ok());
        let c = get(&r, "earshot_listen");
        assert_eq!(c.status, Status::Missing);
        assert!(
            c.hint
                .as_deref()
                .unwrap()
                .contains("zapframe doctor --install-listen"),
            "{c:?}"
        );
        assert_eq!(r.warnings()[0].code, "doctor.earshot_listen.missing");

        let mut no_earshot = Fake::healthy();
        no_earshot.on_path.remove("earshot");
        let r = run_with(&no_earshot, &env());
        let c = get(&r, "earshot_listen");
        assert_eq!(c.status, Status::Missing);
        assert!(
            c.hint.as_deref().unwrap().contains("earshot first"),
            "{c:?}"
        );
    }

    /// Runs nothing: records the commands and reports sizes from a list.
    struct FakeExec {
        calls: std::cell::RefCell<Vec<String>>,
        sizes: std::cell::RefCell<Vec<u64>>,
        fail: Option<&'static str>,
    }

    impl FakeExec {
        fn new(fail: Option<&'static str>) -> Self {
            FakeExec {
                calls: Default::default(),
                sizes: std::cell::RefCell::new(vec![300 << 20, 2_900 << 20]),
                fail,
            }
        }
    }

    impl Exec for FakeExec {
        fn exec(&self, program: &Path, args: &[&str]) -> Result<CmdOutput, String> {
            let line = format!("{} {}", program.display(), args.join(" "));
            self.calls.borrow_mut().push(line.clone());
            let failed = self.fail.is_some_and(|f| line.contains(f));
            Ok(CmdOutput {
                success: !failed,
                stdout: "{}".into(),
                stderr: if failed {
                    "no space left".into()
                } else {
                    String::new()
                },
            })
        }
        fn size(&self, _path: &Path) -> u64 {
            self.sizes.borrow_mut().remove(0)
        }
    }

    fn managed() -> Fake {
        let mut f = Fake::healthy();
        f.existing
            .insert(PathBuf::from("/data/zapframe/earshot/.venv/bin/python"));
        f
    }

    #[test]
    fn install_listen_adds_the_extra_with_uv_then_fetches_the_models() {
        let x = FakeExec::new(None);
        let r = install_listen_with(&managed(), &x, &env()).unwrap();
        let calls = x.calls.borrow();
        assert_eq!(
            calls[0],
            format!(
                "/bin/uv pip install --python /data/zapframe/earshot/.venv/bin/python {LISTEN_SPEC}"
            )
        );
        assert_eq!(
            calls[1],
            "/data/zapframe/earshot/.venv/bin/earshot doctor --fetch --json"
        );
        let d = &r.data;
        assert_eq!(
            (d.venv_mb_before, d.venv_mb_after, d.added_mb),
            (300.0, 2900.0, 2600.0)
        );
        assert!(d.models_fetched && d.seconds >= 0.0);
        assert!(r.warnings.is_empty());
    }

    #[test]
    fn install_listen_fails_with_codes_and_hints() {
        // No managed earshot venv.
        let e = install_listen_with(&Fake::healthy(), &FakeExec::new(None), &env()).unwrap_err();
        assert_eq!(e[0].code, "doctor.install_listen.no_earshot");
        assert!(e[0].hint.contains("uv venv"), "{}", e[0].hint);
        // No uv.
        let mut f = managed();
        f.on_path.remove("uv");
        let e = install_listen_with(&f, &FakeExec::new(None), &env()).unwrap_err();
        assert_eq!(e[0].code, "doctor.install_listen.no_uv");
        // uv fails.
        let e = install_listen_with(&managed(), &FakeExec::new(Some("pip install")), &env())
            .unwrap_err();
        assert_eq!(e[0].code, "doctor.install_listen.failed");
        assert!(e[0].message.contains("no space left"), "{}", e[0].message);
        // The models cannot be fetched: installed, with a warning.
        let r = install_listen_with(&managed(), &FakeExec::new(Some("--fetch")), &env()).unwrap();
        assert!(!r.data.models_fetched);
        assert_eq!(r.warnings[0].code, "doctor.install_listen.models");
    }

    #[test]
    fn missing_required_tool_is_an_error() {
        let mut f = Fake::healthy();
        f.on_path.remove("node");
        let r = run_with(&f, &env());
        assert!(!r.ok());
        assert_eq!(get(&r, "node").status, Status::Missing);
        let e = r.errors();
        assert_eq!(e.len(), 1);
        assert_eq!(e[0].code, "doctor.node.missing");
        assert_eq!(e[0].hint, "brew install node");
    }

    #[test]
    fn missing_optional_tool_is_a_warning() {
        let mut f = Fake::healthy();
        f.on_path.remove("uv");
        let r = run_with(&f, &env());
        assert!(r.ok());
        assert!(r.errors().is_empty());
        let w = r.warnings();
        assert_eq!(w.len(), 1);
        assert_eq!(w[0].code, "doctor.uv.missing");
    }

    #[test]
    fn hyperframes_version_mismatch_warns() {
        let f = Fake::healthy().out("hyperframes", "--version", "0.9.100");
        let r = run_with(&f, &env());
        assert!(r.ok());
        assert_eq!(get(&r, "hyperframes").status, Status::Warn);
        let w = r.warnings();
        assert_eq!(w[0].code, "doctor.hyperframes.warn");
        assert!(
            w[0].hint
                .contains("npm install --prefix /data/zapframe/node hyperframes@0.9.104")
        );
    }

    #[test]
    fn hyperframes_prefers_data_dir_over_path() {
        let mut f = Fake::healthy();
        // Built with the same joins as the lookup, so separators match on Windows too.
        let local = PathBuf::from("/data/zapframe")
            .join("node/node_modules/.bin")
            .join("hyperframes");
        f.existing.insert(local.clone());
        let r = run_with(&f, &env());
        assert_eq!(
            get(&r, "hyperframes").path.as_deref(),
            Some(local.to_str().unwrap())
        );
    }

    #[test]
    fn hyperframes_override_missing_is_an_error() {
        let mut e = env();
        e.hyperframes_override = Some(PathBuf::from("/nope/hyperframes"));
        let r = run_with(&Fake::healthy(), &e);
        assert!(!r.ok());
        assert_eq!(r.errors()[0].code, "doctor.hyperframes.error");
    }

    #[test]
    fn ffmpeg_without_libx264_is_an_error() {
        let f = Fake::healthy().out("ffmpeg", "-hide_banner -encoders", " V....D mpeg4  MPEG-4");
        let r = run_with(&f, &env());
        assert!(!r.ok());
        assert_eq!(get(&r, "ffmpeg").status, Status::Error);
        assert_eq!(r.errors()[0].code, "doctor.ffmpeg.error");
    }

    #[test]
    fn ffmpeg_7_0_is_outdated() {
        let f = Fake::healthy().out(
            "ffmpeg",
            "-version",
            "ffmpeg version 7.0.2-static https://johnvansickle.com/ffmpeg/",
        );
        let r = run_with(&f, &env());
        assert_eq!(get(&r, "ffmpeg").status, Status::Outdated);
    }

    #[test]
    fn old_ffmpeg_is_outdated() {
        let f = Fake::healthy().out(
            "ffmpeg",
            "-version",
            "ffmpeg version 6.1.1-3ubuntu5 Copyright",
        );
        let r = run_with(&f, &env());
        assert!(!r.ok());
        assert_eq!(get(&r, "ffmpeg").status, Status::Outdated);
        assert_eq!(r.errors()[0].code, "doctor.ffmpeg.outdated");
    }

    #[test]
    fn old_optional_python_only_warns() {
        let f = Fake::healthy().out("python3", "--version", "Python 3.9.1");
        let r = run_with(&f, &env());
        assert!(r.ok());
        assert_eq!(r.warnings()[0].code, "doctor.python3.outdated");
    }

    #[test]
    fn failing_probe_is_an_error() {
        let mut f = Fake::healthy();
        f.outputs.insert(
            "node --version".into(),
            Err("node timed out after 5s".into()),
        );
        let r = run_with(&f, &env());
        assert!(!r.ok());
        assert_eq!(r.errors()[0].code, "doctor.node.error");
    }

    #[test]
    fn gpu_software_warns_and_none_is_missing() {
        let soft = Fake::healthy().gpu(GpuProbe::Software("llvmpipe".into(), "Vulkan".into()));
        let r = run_with(&soft, &env());
        assert!(r.ok());
        assert_eq!(r.warnings()[0].code, "doctor.gpu.warn");

        let none = Fake::healthy().gpu(GpuProbe::None);
        let r = run_with(&none, &env());
        assert!(!r.ok());
        assert_eq!(r.errors()[0].code, "doctor.gpu.missing");
    }

    #[test]
    fn adapter_classification() {
        let a = |n: &str, cpu| (n.to_string(), "Vulkan".to_string(), cpu);
        assert!(
            matches!(classify_adapters(&[a("llvmpipe (LLVM 17)", false), a("NVIDIA RTX", false)]), GpuProbe::Hardware(n, _) if n == "NVIDIA RTX")
        );
        assert!(matches!(
            classify_adapters(&[a("SwiftShader Device", false)]),
            GpuProbe::Software(..)
        ));
        assert!(matches!(
            classify_adapters(&[a("Microsoft Basic Render Driver", false)]),
            GpuProbe::Software(..)
        ));
        assert!(matches!(
            classify_adapters(&[a("Whatever", true)]),
            GpuProbe::Software(..)
        ));
        assert_eq!(classify_adapters(&[]), GpuProbe::None);
    }

    #[test]
    fn earshot_venv_counts_when_binary_is_absent() {
        let mut f = Fake::healthy();
        f.on_path.remove("earshot");
        f.existing
            .insert(PathBuf::from("/data/zapframe/earshot/.venv"));
        let r = run_with(&f, &env());
        assert_eq!(get(&r, "earshot").status, Status::Ok);
    }

    #[test]
    fn report_serializes_snake_case_and_human_is_aligned() {
        let mut f = Fake::healthy();
        f.on_path.remove("uv");
        let r = run_with(&f, &env());
        let v = serde_json::to_value(&r).unwrap();
        let uv = v["checks"]
            .as_array()
            .unwrap()
            .iter()
            .find(|c| c["id"] == "uv")
            .unwrap();
        assert_eq!(uv["status"], "missing");
        assert_eq!(uv["required"], false);
        let h = r.human();
        let lines: Vec<&str> = h.lines().collect();
        assert_eq!(lines.len(), 10);
        let col = lines[0].find("status").unwrap();
        assert!(lines.iter().all(|l| l.len() > col));
    }
}
