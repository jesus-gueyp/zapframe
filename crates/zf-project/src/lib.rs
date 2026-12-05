//! Project store: `.zapframe/project.json` holds the phase, assets, answers and feedback of one
//! video project. All commands are idempotent and report problems as `zf_core::Issue`s.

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
/// The only `format_version` this crate reads and writes.
const FORMAT_VERSION: u32 = 1;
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

/// Contents of `.zapframe/project.json`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct Project {
    /// Always 1; bumped when the file layout changes incompatibly.
    pub format_version: u32,
    /// Human name: non-empty, at most 64 characters, no control characters.
    pub name: String,
    /// Creation time, seconds since the Unix epoch.
    pub created_unix: u64,
    /// Current pipeline phase.
    pub phase: Phase,
    /// Past phase transitions, oldest first.
    pub phase_history: Vec<serde_json::Value>,
    /// Input assets (images, audio, text) attached to the project.
    pub assets: Vec<serde_json::Value>,
    /// Answers given to the grilling questions.
    pub answers: Vec<serde_json::Value>,
    /// Review feedback collected from the user.
    pub feedback: Vec<serde_json::Value>,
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
                format!("{} does not exist", file.display()),
                "run `zapframe init <dir>` to create the project first",
            )
        } else {
            io_issue(file, "read the project file", &e)
        }
    })?;
    let project: Project =
        serde_json::from_slice(&bytes).map_err(|e| corrupt(file, "", e.to_string()))?;
    if project.format_version != FORMAT_VERSION {
        return Err(corrupt(
            file,
            "/format_version",
            format!(
                "format_version is {}, expected {FORMAT_VERSION}",
                project.format_version
            ),
        ));
    }
    if let Err(issue) = validate_name(&project.name) {
        return Err(corrupt(file, "/name", issue.message));
    }
    Ok(project)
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
    let nanos = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_nanos())
        .unwrap_or(0);
    // pid + per-process counter + time: unique across threads and processes, so concurrent
    // writers never share (or delete) each other's temp file.
    static COUNTER: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
    let seq = COUNTER.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
    let tmp = target.with_file_name(format!(
        ".{PROJECT_FILE}.tmp-{}-{seq}-{nanos}",
        std::process::id()
    ));
    let written = (|| {
        let mut f = fs::OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(&tmp)?;
        f.write_all(contents)?;
        f.sync_all()
    })();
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
        created_unix: SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map(|d| d.as_secs())
            .unwrap_or(0),
        phase: Phase::Intake,
        phase_history: Vec::new(),
        assets: Vec::new(),
        answers: Vec::new(),
        feedback: Vec::new(),
    };
    let state_dir = root.join(STATE_DIR);
    fs::create_dir_all(&state_dir)
        .map_err(|e| vec![io_issue(&state_dir, "create the state directory", &e)])?;
    let mut text = serde_json::to_string_pretty(&project).expect("project serializes");
    text.push('\n');
    match write_new(&file, text.as_bytes()) {
        Ok(()) => Ok(Reported::clean(info(&project, root, file, true))),
        // Another process created it between the precheck and now: open theirs.
        Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => existing(root, file),
        Err(e) => Err(vec![io_issue(&file, "write the project file", &e)]),
    }
}

/// Read and validate `.zapframe/project.json` in `dir`.
pub fn load(dir: &Path) -> Outcome<Project> {
    let root = absolute(dir).map_err(|i| vec![i])?;
    let project = read_project(&project_file_of(&root)).map_err(|i| vec![i])?;
    Ok(Reported::clean(project))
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
        assert_eq!(v["format_version"], 1);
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
            .replace("\"format_version\": 1", "\"format_version\": 2");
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
        assert_eq!(load(tmp.path()).unwrap_err()[0].code, "project.not_found");
    }

    #[test]
    fn schema_is_object() {
        assert!(schema().is_object());
    }
}
