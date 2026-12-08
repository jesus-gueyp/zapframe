//! Project store: `.zapframe/project.json` holds the phase, assets, answers and feedback of one
//! video project. All commands are idempotent and report problems as `zf_core::Issue`s.
//!
//! [`machine`] holds the phase state machine (advance, feedback, approve, answer, status) and
//! [`bank`] the grilling question bank.

pub mod bank;
pub mod machine;

use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
use std::fs;
use std::io::Write;
use std::path::{Path, PathBuf};
use std::time::{SystemTime, UNIX_EPOCH};
use zf_core::{Issue, Outcome, Reported};

/// Directory (inside the project root) that holds zapframe state.
const STATE_DIR: &str = ".zapframe";
/// File name of the project store inside [`STATE_DIR`].
const PROJECT_FILE: &str = "project.json";
/// The `format_version` this crate writes. Version 1 files are read and migrated in memory.
const FORMAT_VERSION: u32 = 2;
/// Longest accepted project name, in characters.
const MAX_NAME_CHARS: usize = 64;

/// Pipeline phase of a project, serialized as a snake_case string.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum Phase {
    Intake,
    Analysis,
    Grilling,
    Drafting,
    Building,
    Validating,
    Review,
    Export,
    Package,
    Publish,
    Done,
}

impl Phase {
    /// Every phase, in pipeline order.
    pub const ALL: [Phase; 11] = [
        Phase::Intake,
        Phase::Analysis,
        Phase::Grilling,
        Phase::Drafting,
        Phase::Building,
        Phase::Validating,
        Phase::Review,
        Phase::Export,
        Phase::Package,
        Phase::Publish,
        Phase::Done,
    ];

    /// The snake_case name used in JSON and on the command line.
    pub fn name(self) -> &'static str {
        match self {
            Phase::Intake => "intake",
            Phase::Analysis => "analysis",
            Phase::Grilling => "grilling",
            Phase::Drafting => "drafting",
            Phase::Building => "building",
            Phase::Validating => "validating",
            Phase::Review => "review",
            Phase::Export => "export",
            Phase::Package => "package",
            Phase::Publish => "publish",
            Phase::Done => "done",
        }
    }

    /// Position in the pipeline, 0 for `intake`.
    pub fn index(self) -> usize {
        Phase::ALL.iter().position(|p| *p == self).expect("listed")
    }

    /// The next phase in pipeline order, `None` after `done`.
    pub fn next(self) -> Option<Phase> {
        Phase::ALL.get(self.index() + 1).copied()
    }

    /// Parse a phase name; the error is a `project.phase.unknown` issue at `path`.
    pub fn parse(s: &str, path: &str) -> Result<Phase, Issue> {
        Phase::ALL
            .into_iter()
            .find(|p| p.name() == s)
            .ok_or_else(|| {
                Issue::new(
                    "project.phase.unknown",
                    path,
                    format!("unknown phase `{s}`"),
                    format!("use one of: {}", names(&Phase::ALL)),
                )
            })
    }
}

/// Comma-separated phase names.
pub(crate) fn names(phases: &[Phase]) -> String {
    phases
        .iter()
        .map(|p| p.name())
        .collect::<Vec<_>>()
        .join(", ")
}

/// One phase transition.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct PhaseChange {
    pub from: Phase,
    pub to: Phase,
    /// Seconds since the Unix epoch.
    pub at_unix: u64,
    /// Why it moved (free text from the agent, or set by `feedback`/`approve`).
    pub reason: String,
}

/// The latest answer to one grilling question.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct Answer {
    /// Question id from the bank (`zapframe questions`).
    pub question: String,
    /// Option id, `other`, or (for a dynamic question) the agent's option id.
    pub choice: String,
    /// Free text: required for `other` and for dynamic questions.
    #[serde(default)]
    pub text: Option<String>,
    pub at_unix: u64,
}

/// One round of review feedback.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct Feedback {
    /// The user's words.
    pub text: String,
    /// Phases this change touches; the earliest one was reopened.
    pub phases: Vec<Phase>,
    /// Review round this feedback opened (1 for the first feedback).
    pub round: u32,
    pub at_unix: u64,
}

/// Contents of `.zapframe/project.json`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct Project {
    /// Always 2; bumped when the file layout changes incompatibly (version 1 is migrated on read).
    pub format_version: u32,
    /// Human name: non-empty, at most 64 characters, no control characters.
    pub name: String,
    /// Creation time, seconds since the Unix epoch.
    pub created_unix: u64,
    /// Current pipeline phase.
    pub phase: Phase,
    /// Past phase transitions, oldest first.
    pub phase_history: Vec<PhaseChange>,
    /// Input assets (images, audio, text) attached to the project.
    pub assets: Vec<serde_json::Value>,
    /// Latest answer per grilling question.
    pub answers: Vec<Answer>,
    /// Review feedback collected from the user, oldest first.
    pub feedback: Vec<Feedback>,
    /// Current scene file, relative to the project root, `/`-separated.
    pub scene: Option<String>,
    /// Number of feedback rounds so far.
    pub review_round: u32,
    /// Automatic correction rounds (validating -> building) in the current build cycle; at most 2.
    pub correction_rounds: u32,
    /// True once the user approved the review; feedback sets it back to false.
    pub approved: bool,
    /// Phases the latest feedback touched that have not been passed again yet.
    pub pending_phases: Vec<Phase>,
}

/// Version 1 layout: the arrays were never written by any command.
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct ProjectV1 {
    #[allow(dead_code)]
    format_version: u32,
    name: String,
    created_unix: u64,
    phase: Phase,
    phase_history: Vec<serde_json::Value>,
    assets: Vec<serde_json::Value>,
    answers: Vec<serde_json::Value>,
    feedback: Vec<serde_json::Value>,
}

/// Returned by `zapframe init`.
#[derive(Debug, Clone, PartialEq, Serialize, JsonSchema)]
pub struct ProjectInfo {
    /// Project name.
    pub name: String,
    /// Absolute path of the project directory.
    pub root: PathBuf,
    /// Absolute path of `.zapframe/project.json`.
    pub project_file: PathBuf,
    /// Current pipeline phase.
    pub phase: Phase,
    /// True when this call created the project, false when it already existed.
    pub created: bool,
}

/// JSON Schema of `.zapframe/project.json`.
pub fn schema() -> serde_json::Value {
    serde_json::to_value(schemars::schema_for!(Project)).expect("schema serializes")
}

fn io_issue(path: &Path, action: &str, err: &std::io::Error) -> Issue {
    Issue::new(
        "project.io",
        path.display().to_string(),
        format!("cannot {action}: {err}"),
        "check that the directory exists, is writable and has free space, then rerun the command",
    )
}

fn validate_name(name: &str) -> Result<(), Issue> {
    let bad = |message: &str| {
        Issue::new(
            "project.name.invalid",
            "/name",
            message.to_string(),
            "pass --name with 1 to 64 characters and no control characters (newlines, tabs, escapes)",
        )
    };
    if name.trim().is_empty() {
        return Err(bad("name is empty"));
    }
    if name.chars().count() > MAX_NAME_CHARS {
        return Err(bad("name is longer than 64 characters"));
    }
    if name.chars().any(char::is_control) {
        return Err(bad("name contains a control character"));
    }
    Ok(())
}

/// The project root of a `.zapframe/project.json` path.
fn root_of(file: &Path) -> &Path {
    file.parent().and_then(Path::parent).unwrap_or(file)
}

fn corrupt(file: &Path, pointer: &str, detail: String) -> Issue {
    let path = if pointer.is_empty() {
        file.display().to_string()
    } else {
        pointer.to_string()
    };
    Issue::new(
        "project.corrupt",
        path,
        format!("{} is not a valid project file: {detail}", file.display()),
        format!(
            "fix the JSON by hand, or move {} away and run `zapframe init` again; zapframe never overwrites it",
            file.display()
        ),
    )
}

fn project_file_of(root: &Path) -> PathBuf {
    root.join(STATE_DIR).join(PROJECT_FILE)
}

fn read_project(file: &Path) -> Result<Project, Issue> {
    let bytes = fs::read(file).map_err(|e| {
        if e.kind() == std::io::ErrorKind::NotFound {
            Issue::new(
                "project.not_found",
                file.display().to_string(),
                format!("no zapframe project in {}", root_of(file).display()),
                "run the command from the project folder or pass `--dir <project>`; \
                 `zapframe init <dir>` creates a new one",
            )
        } else {
            io_issue(file, "read the project file", &e)
        }
    })?;
    let raw: serde_json::Value =
        serde_json::from_slice(&bytes).map_err(|e| corrupt(file, "", e.to_string()))?;
    let project = match raw
        .get("format_version")
        .and_then(serde_json::Value::as_u64)
    {
        Some(1) => migrate_v1(file, raw)?,
        Some(v) if v != u64::from(FORMAT_VERSION) => {
            return Err(corrupt(
                file,
                "/format_version",
                format!("format_version is {v}, expected 1 or {FORMAT_VERSION}"),
            ));
        }
        _ => {
            serde_json::from_value::<Project>(raw).map_err(|e| corrupt(file, "", e.to_string()))?
        }
    };
    if let Err(issue) = validate_name(&project.name) {
        return Err(corrupt(file, "/name", issue.message));
    }
    Ok(project)
}

/// Upgrade a version 1 file in memory. Its arrays were never written by any command, so only
/// empty ones are accepted.
fn migrate_v1(file: &Path, raw: serde_json::Value) -> Result<Project, Issue> {
    let v1: ProjectV1 =
        serde_json::from_value(raw).map_err(|e| corrupt(file, "", e.to_string()))?;
    for (field, items) in [
        ("phase_history", &v1.phase_history),
        ("answers", &v1.answers),
        ("feedback", &v1.feedback),
    ] {
        if !items.is_empty() {
            return Err(Issue::new(
                "project.corrupt",
                format!("/{field}"),
                format!(
                    "{} is a version 1 project file with entries in `{field}`, which no zapframe command ever wrote",
                    file.display()
                ),
                format!(
                    "set `{field}` to [] in {} (or move the file away and run `zapframe init` again), then rerun the command",
                    file.display()
                ),
            ));
        }
    }
    Ok(Project {
        format_version: FORMAT_VERSION,
        name: v1.name,
        created_unix: v1.created_unix,
        phase: v1.phase,
        phase_history: Vec::new(),
        assets: v1.assets,
        answers: Vec::new(),
        feedback: Vec::new(),
        scene: None,
        review_round: 0,
        correction_rounds: 0,
        approved: false,
        pending_phases: Vec::new(),
    })
}

pub(crate) fn now_unix() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0)
}

fn absolute(dir: &Path) -> Result<PathBuf, Issue> {
    std::path::absolute(dir).map_err(|e| io_issue(dir, "resolve the absolute path", &e))
}

/// Publish `contents` at `target` without ever replacing an existing file.
///
/// Writes a temp file next to it and hard-links it into place; the link fails with
/// `AlreadyExists` when another writer won the race. Where hard links are unsupported it falls
/// back to creating `target` exclusively and writing it directly.
fn write_new(target: &Path, contents: &[u8]) -> std::io::Result<()> {
    let tmp = temp_path(target);
    let written = write_temp(&tmp, contents);
    let result = written.and_then(|()| match fs::hard_link(&tmp, target) {
        Err(e)
            if matches!(
                e.kind(),
                std::io::ErrorKind::Unsupported | std::io::ErrorKind::PermissionDenied
            ) =>
        {
            let mut f = fs::OpenOptions::new()
                .write(true)
                .create_new(true)
                .open(target)?;
            f.write_all(contents)?;
            f.sync_all()
        }
        other => other,
    });
    let _ = fs::remove_file(&tmp);
    result
}

/// Replace `target` atomically: write a temp file next to it, then rename it over.
fn write_replace(target: &Path, contents: &[u8]) -> std::io::Result<()> {
    let tmp = temp_path(target);
    let result = write_temp(&tmp, contents).and_then(|()| fs::rename(&tmp, target));
    if result.is_err() {
        let _ = fs::remove_file(&tmp);
    }
    result
}

fn write_temp(tmp: &Path, contents: &[u8]) -> std::io::Result<()> {
    let mut f = fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(tmp)?;
    f.write_all(contents)?;
    f.sync_all()
}

fn temp_path(target: &Path) -> PathBuf {
    let nanos = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_nanos())
        .unwrap_or(0);
    // pid + per-process counter + time: unique across threads and processes, so concurrent
    // writers never share (or delete) each other's temp file.
    static COUNTER: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
    let seq = COUNTER.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
    target.with_file_name(format!(
        ".{PROJECT_FILE}.tmp-{}-{seq}-{nanos}",
        std::process::id()
    ))
}

fn info(project: &Project, root: PathBuf, project_file: PathBuf, created: bool) -> ProjectInfo {
    ProjectInfo {
        name: project.name.clone(),
        root,
        project_file,
        phase: project.phase,
        created,
    }
}

/// Create (or open, if it already exists) a project in `dir`.
///
/// `dir` is created when missing. An existing valid project is returned with `created: false`
/// and left untouched; an existing invalid one is `project.corrupt` and also left untouched.
pub fn init(dir: &Path, name: Option<&str>) -> Outcome<ProjectInfo> {
    if let Some(n) = name {
        validate_name(n).map_err(|i| vec![i])?;
    }
    fs::create_dir_all(dir).map_err(|e| vec![io_issue(dir, "create the project directory", &e)])?;
    let root = absolute(dir).map_err(|i| vec![i])?;
    let file = project_file_of(&root);

    let existing = |root: PathBuf, file: PathBuf| -> Outcome<ProjectInfo> {
        let project = read_project(&file).map_err(|i| vec![i])?;
        Ok(Reported::clean(info(&project, root, file, false)))
    };
    if file
        .try_exists()
        .map_err(|e| vec![io_issue(&file, "check for the project file", &e)])?
    {
        return existing(root, file);
    }

    let name = match name {
        Some(n) => n.to_string(),
        None => {
            let n = root
                .file_name()
                .map(|s| s.to_string_lossy().into_owned())
                .unwrap_or_default();
            validate_name(&n).map_err(|mut i| {
                i.message = format!(
                    "cannot derive a name from directory {}: {}",
                    root.display(),
                    i.message
                );
                vec![i]
            })?;
            n
        }
    };
    let project = Project {
        format_version: FORMAT_VERSION,
        name,
        created_unix: now_unix(),
        phase: Phase::Intake,
        phase_history: Vec::new(),
        assets: Vec::new(),
        answers: Vec::new(),
        feedback: Vec::new(),
        scene: None,
        review_round: 0,
        correction_rounds: 0,
        approved: false,
        pending_phases: Vec::new(),
    };
    let state_dir = root.join(STATE_DIR);
    fs::create_dir_all(&state_dir)
        .map_err(|e| vec![io_issue(&state_dir, "create the state directory", &e)])?;
    match write_new(&file, render(&project).as_bytes()) {
        Ok(()) => Ok(Reported::clean(info(&project, root, file, true))),
        // Another process created it between the precheck and now: open theirs.
        Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => existing(root, file),
        Err(e) => Err(vec![io_issue(&file, "write the project file", &e)]),
    }
}

fn render(project: &Project) -> String {
    let mut text = serde_json::to_string_pretty(project).expect("project serializes");
    text.push('\n');
    text
}

/// Read and validate `.zapframe/project.json` in `dir` (a version 1 file is migrated in memory).
pub fn load(dir: &Path) -> Outcome<Project> {
    let (_, project) = open(dir).map_err(|i| vec![i])?;
    Ok(Reported::clean(project))
}

/// Absolute project root and its project.
pub(crate) fn open(dir: &Path) -> Result<(PathBuf, Project), Issue> {
    let root = absolute(dir)?;
    let project = read_project(&project_file_of(&root))?;
    Ok((root, project))
}

/// Write `project` to `root`'s project file atomically (always as the current format version).
pub(crate) fn save(root: &Path, project: &Project) -> Result<(), Issue> {
    let file = project_file_of(root);
    let mut project = project.clone();
    project.format_version = FORMAT_VERSION;
    write_replace(&file, render(&project).as_bytes())
        .map_err(|e| io_issue(&file, "write the project file", &e))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn codes(r: Outcome<ProjectInfo>) -> Vec<String> {
        r.unwrap_err().into_iter().map(|i| i.code).collect()
    }

    #[test]
    fn init_creates_file() {
        let tmp = tempfile::tempdir().unwrap();
        let dir = tmp.path().join("new/nested");
        let info = init(&dir, Some("clip")).unwrap().data;
        assert!(info.created);
        assert_eq!(info.name, "clip");
        assert_eq!(info.phase, Phase::Intake);
        assert!(info.root.is_absolute());
        assert!(info.project_file.is_file());
        let v: serde_json::Value =
            serde_json::from_slice(&fs::read(&info.project_file).unwrap()).unwrap();
        assert_eq!(v["format_version"], 2);
        assert_eq!(v["phase"], "intake");
        assert_eq!(v["phase_history"], serde_json::json!([]));
    }

    #[test]
    fn second_init_is_idempotent() {
        let tmp = tempfile::tempdir().unwrap();
        let first = init(tmp.path(), Some("clip")).unwrap().data;
        let before = fs::read(&first.project_file).unwrap();
        let second = init(tmp.path(), Some("other")).unwrap().data;
        assert!(first.created);
        assert!(!second.created);
        assert_eq!(second.name, "clip");
        assert_eq!(fs::read(&first.project_file).unwrap(), before);
    }

    #[test]
    fn concurrent_inits_create_exactly_once() {
        let tmp = tempfile::tempdir().unwrap();
        let barrier = std::sync::Barrier::new(8);
        let created: Vec<bool> = std::thread::scope(|s| {
            let handles: Vec<_> = (0..8)
                .map(|_| {
                    s.spawn(|| {
                        barrier.wait();
                        init(tmp.path(), Some("clip")).unwrap().data.created
                    })
                })
                .collect();
            handles.into_iter().map(|h| h.join().unwrap()).collect()
        });
        assert_eq!(created.iter().filter(|c| **c).count(), 1);
        assert_eq!(load(tmp.path()).unwrap().data.name, "clip");
        let leftovers = fs::read_dir(tmp.path().join(STATE_DIR)).unwrap().count();
        assert_eq!(leftovers, 1, "temp files must be cleaned up");
    }

    #[test]
    fn corrupt_file_errors_and_stays_untouched() {
        let tmp = tempfile::tempdir().unwrap();
        let file = tmp.path().join(".zapframe/project.json");
        fs::create_dir_all(file.parent().unwrap()).unwrap();
        fs::write(&file, b"{ not json").unwrap();
        assert_eq!(codes(init(tmp.path(), None)), ["project.corrupt"]);
        assert_eq!(load(tmp.path()).unwrap_err()[0].code, "project.corrupt");
        assert_eq!(fs::read(&file).unwrap(), b"{ not json");
    }

    #[test]
    fn wrong_format_version_is_corrupt() {
        let tmp = tempfile::tempdir().unwrap();
        let info = init(tmp.path(), Some("clip")).unwrap().data;
        let text = fs::read_to_string(&info.project_file)
            .unwrap()
            .replace("\"format_version\": 2", "\"format_version\": 3");
        fs::write(&info.project_file, &text).unwrap();
        let err = init(tmp.path(), None).unwrap_err();
        assert_eq!(err[0].code, "project.corrupt");
        assert_eq!(err[0].path, "/format_version");
        assert_eq!(fs::read_to_string(&info.project_file).unwrap(), text);
    }

    #[test]
    fn bad_names_are_rejected() {
        let tmp = tempfile::tempdir().unwrap();
        for bad in ["", "   ", "line\nbreak", &"x".repeat(65)] {
            assert_eq!(
                codes(init(tmp.path(), Some(bad))),
                ["project.name.invalid"],
                "{bad:?}"
            );
        }
        assert!(!tmp.path().join(".zapframe").exists());
        assert!(init(tmp.path(), Some(&"x".repeat(64))).is_ok());
    }

    #[test]
    fn default_name_is_dir_name() {
        let tmp = tempfile::tempdir().unwrap();
        let dir = tmp.path().join("my-video");
        assert_eq!(init(&dir, None).unwrap().data.name, "my-video");
    }

    #[test]
    fn load_round_trips() {
        let tmp = tempfile::tempdir().unwrap();
        init(tmp.path(), Some("clip")).unwrap();
        let p = load(tmp.path()).unwrap().data;
        assert_eq!(p.name, "clip");
        assert_eq!(p.phase, Phase::Intake);
        assert!(p.assets.is_empty() && p.answers.is_empty() && p.feedback.is_empty());
        let again: Project = serde_json::from_value(serde_json::to_value(&p).unwrap()).unwrap();
        assert_eq!(again, p);
    }

    #[test]
    fn load_missing_is_not_found() {
        let tmp = tempfile::tempdir().unwrap();
        let e = &load(tmp.path()).unwrap_err()[0];
        assert_eq!(e.code, "project.not_found");
        // Says where it looked and how to point elsewhere.
        assert!(
            e.message
                .contains(&absolute(tmp.path()).unwrap().display().to_string())
        );
        assert!(e.hint.contains("--dir"));
    }

    #[test]
    fn schema_is_object() {
        assert!(schema().is_object());
    }
}
