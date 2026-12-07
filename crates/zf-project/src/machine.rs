//! The phase state machine of a project: transitions, correction rounds, the review loop and the
//! grilling answers. Every operation reads `.zapframe/project.json`, applies one change, writes it
//! back atomically and returns the resulting [`Status`].

use crate::bank::{self, OTHER, Question};
use crate::{Answer, Feedback, Phase, PhaseChange, Project, names, now_unix, open, save};
use schemars::JsonSchema;
use serde::Serialize;
use std::path::{Path, PathBuf};
use zf_core::{Issue, Outcome, Reported};

/// Automatic correction rounds (validating -> building) allowed per build cycle.
pub const MAX_CORRECTION_ROUNDS: u32 = 2;

/// Phases review feedback can reopen.
pub const REOPENABLE: [Phase; 4] = [
    Phase::Grilling,
    Phase::Drafting,
    Phase::Building,
    Phase::Validating,
];

/// Returned by every `zapframe project` command.
#[derive(Debug, Clone, PartialEq, Serialize, JsonSchema)]
pub struct Status {
    pub name: String,
    /// Absolute path of the project directory.
    pub root: PathBuf,
    pub phase: Phase,
    /// Phases `zapframe project advance` accepts from here. In `review` it is empty: use
    /// `approve` (to export) or `feedback`.
    pub allowed_next: Vec<Phase>,
    /// Current scene file, relative to the project root.
    pub scene: Option<String>,
    /// Ids of the answered grilling questions.
    pub answered: Vec<String>,
    /// Required questions of the bank that apply and are not answered yet, in bank order.
    pub unanswered_required: Vec<String>,
    pub review_round: u32,
    pub correction_rounds: u32,
    pub approved: bool,
    /// Phases the latest feedback touched that have not been passed again yet.
    pub pending_phases: Vec<Phase>,
    pub last_feedback: Option<Feedback>,
}

fn status_of(root: &Path, p: &Project) -> Status {
    Status {
        name: p.name.clone(),
        root: root.to_path_buf(),
        phase: p.phase,
        allowed_next: allowed_next(p),
        scene: p.scene.clone(),
        answered: p.answers.iter().map(|a| a.question.clone()).collect(),
        unanswered_required: unanswered_required(&p.answers),
        review_round: p.review_round,
        correction_rounds: p.correction_rounds,
        approved: p.approved,
        pending_phases: p.pending_phases.clone(),
        last_feedback: p.feedback.last().cloned(),
    }
}

/// Phases `advance` accepts from the project's current phase.
pub fn allowed_next(p: &Project) -> Vec<Phase> {
    let mut v = Vec::new();
    if p.phase != Phase::Review
        && let Some(n) = p.phase.next()
    {
        v.push(n);
    }
    match p.phase {
        Phase::Drafting => v.push(Phase::Grilling),
        Phase::Package => v.push(Phase::Done),
        Phase::Validating if p.correction_rounds < MAX_CORRECTION_ROUNDS => {
            v.push(Phase::Building);
        }
        _ => {}
    }
    v
}

fn applies(q: &Question, answers: &[Answer]) -> bool {
    q.when.as_ref().is_none_or(|w| {
        answers
            .iter()
            .any(|a| a.question == w.question && w.any_of.contains(&a.choice))
    })
}

fn unanswered_required(answers: &[Answer]) -> Vec<String> {
    bank::bank()
        .questions
        .iter()
        .filter(|q| q.required && applies(q, answers))
        .filter(|q| !answers.iter().any(|a| a.question == q.id))
        .map(|q| q.id.clone())
        .collect()
}

fn one(i: Issue) -> Vec<Issue> {
    vec![i]
}

fn wrong_phase(action: &str, current: Phase, hint: &str) -> Issue {
    Issue::new(
        "project.wrong_phase",
        "/phase",
        format!("`{action}` is not valid in phase {}", current.name()),
        hint.to_string(),
    )
}

/// The project's status, unchanged.
pub fn status(dir: &Path) -> Outcome<Status> {
    let (root, p) = open(dir).map_err(one)?;
    Ok(Reported::clean(status_of(&root, &p)))
}

fn commit(root: &Path, p: &Project, warnings: Vec<Issue>) -> Outcome<Status> {
    save(root, p).map_err(one)?;
    Ok(Reported {
        data: status_of(root, p),
        warnings,
    })
}

fn move_to(p: &mut Project, to: Phase, reason: String) {
    p.phase_history.push(PhaseChange {
        from: p.phase,
        to,
        at_unix: now_unix(),
        reason,
    });
    p.phase = to;
}

/// Move the project to phase `to`.
///
/// Forward moves go one step at a time; `drafting -> grilling` (next grilling block) and
/// `package -> done` (publishing is optional) are also allowed. `validating -> building` is an
/// automatic correction round, at most [`MAX_CORRECTION_ROUNDS`] per build cycle, then
/// `project.escalate`. `review -> export` only happens through [`approve`]. Advancing to the
/// current phase is a no-op.
pub fn advance(dir: &Path, to: Phase, reason: Option<&str>) -> Outcome<Status> {
    let (root, mut p) = open(dir).map_err(one)?;
    let from = p.phase;
    if to == from {
        return Ok(Reported::clean(status_of(&root, &p)));
    }
    if from == Phase::Validating && to == Phase::Building {
        if p.correction_rounds >= MAX_CORRECTION_ROUNDS {
            return Err(one(Issue::new(
                "project.escalate",
                "/correction_rounds",
                format!(
                    "{MAX_CORRECTION_ROUNDS} automatic correction rounds already ran in this build cycle"
                ),
                "stop correcting automatically and ask the user: show them the QA failures, then \
                 `zapframe project advance review --reason \"escalated: ...\"` so they review it and \
                 answer with feedback or approve",
            )));
        }
        p.correction_rounds += 1;
    } else if !allowed_next(&p).contains(&to) {
        let hint = match from {
            Phase::Review => "from review run `zapframe project approve` (moves to export) or \
                              `zapframe project feedback <text> --phase <phase>`"
                .to_string(),
            Phase::Done => "the project is done; no phase follows".to_string(),
            _ => format!(
                "from {} you can advance to: {}",
                from.name(),
                names(&allowed_next(&p))
            ),
        };
        return Err(one(Issue::new(
            "project.transition",
            "/phase",
            format!("cannot move from {} to {}", from.name(), to.name()),
            hint,
        )));
    }

    let mut warnings = Vec::new();
    if from == Phase::Drafting && to == Phase::Building {
        let missing = unanswered_required(&p.answers);
        if !missing.is_empty() {
            warnings.push(Issue::new(
                "project.questions.unanswered",
                "/answers",
                format!(
                    "building with unanswered required questions: {}",
                    missing.join(", ")
                ),
                "answer them with `zapframe project answer`, or confirm the defaults with the user",
            ));
        }
    }
    if to.index() > from.index() {
        p.pending_phases.retain(|x| *x != from);
    }
    if to == Phase::Review {
        p.correction_rounds = 0;
    }
    move_to(&mut p, to, reason.unwrap_or_default().to_string());
    commit(&root, &p, warnings)
}

/// Record review feedback and reopen the earliest of `phases` (grilling, drafting, building or
/// validating). Only valid in `review`.
pub fn feedback(dir: &Path, text: &str, phases: &[Phase]) -> Outcome<Status> {
    let mut errors = Vec::new();
    if text.trim().is_empty() {
        errors.push(Issue::new(
            "project.feedback.empty",
            "/text",
            "feedback text is empty",
            "pass the user's words as the feedback text",
        ));
    }
    if phases.is_empty() {
        errors.push(Issue::new(
            "project.feedback.no_phase",
            "/phases",
            "feedback names no phase to reopen",
            format!(
                "pass at least one --phase touched by the change: {}",
                names(&REOPENABLE)
            ),
        ));
    }
    for (i, ph) in phases.iter().enumerate() {
        if !REOPENABLE.contains(ph) {
            errors.push(Issue::new(
                "project.feedback.phase",
                format!("/phases/{i}"),
                format!("feedback cannot reopen phase {}", ph.name()),
                format!("use one of: {}", names(&REOPENABLE)),
            ));
        }
    }
    if !errors.is_empty() {
        return Err(errors);
    }
    let (root, mut p) = open(dir).map_err(one)?;
    if p.phase != Phase::Review {
        return Err(one(wrong_phase(
            "feedback",
            p.phase,
            "feedback is recorded in review; advance to review first",
        )));
    }
    let mut touched: Vec<Phase> = phases.to_vec();
    touched.sort_by_key(|ph| ph.index());
    touched.dedup();
    let round = p.review_round + 1;
    let earliest = touched[0];
    p.review_round = round;
    p.approved = false;
    p.correction_rounds = 0;
    p.pending_phases = touched.clone();
    p.feedback.push(Feedback {
        text: text.trim().to_string(),
        phases: touched,
        round,
        at_unix: now_unix(),
    });
    move_to(&mut p, earliest, format!("feedback round {round}"));
    commit(&root, &p, Vec::new())
}

/// The user approved the review: set `approved` and move to export. Approving again in export is a
/// no-op.
pub fn approve(dir: &Path) -> Outcome<Status> {
    let (root, mut p) = open(dir).map_err(one)?;
    if p.phase == Phase::Export && p.approved {
        return Ok(Reported::clean(status_of(&root, &p)));
    }
    if p.phase != Phase::Review {
        return Err(one(wrong_phase(
            "approve",
            p.phase,
            "approve after the user saw the full render in review; advance to review first",
        )));
    }
    p.approved = true;
    move_to(&mut p, Phase::Export, "approved".to_string());
    commit(&root, &p, Vec::new())
}

/// Record the answer to one grilling question; a new answer replaces the previous one.
pub fn answer(dir: &Path, question: &str, choice: &str, text: Option<&str>) -> Outcome<Status> {
    let b = bank::bank();
    let Some(q) = b.get(question) else {
        let ids: Vec<&str> = b.questions.iter().map(|q| q.id.as_str()).collect();
        return Err(one(Issue::new(
            "project.answer.unknown_question",
            "/question",
            format!("unknown question `{question}`"),
            format!("use one of: {} (see `zapframe questions`)", ids.join(", ")),
        )));
    };
    let text = text.map(str::trim).filter(|t| !t.is_empty());
    let needs_text = |why: &str| {
        Issue::new(
            "project.answer.text_required",
            "/text",
            format!("question `{question}` with choice `{choice}` needs a text"),
            why.to_string(),
        )
    };
    if choice == OTHER {
        if text.is_none() {
            return Err(one(needs_text("pass the user's own answer with --text")));
        }
    } else if q.dynamic {
        if choice.trim().is_empty() {
            return Err(one(Issue::new(
                "project.answer.unknown_choice",
                "/choice",
                "choice is empty",
                "pass the id of the option the user picked (e.g. 1, 2, 3) or `other`",
            )));
        }
        if text.is_none() {
            return Err(one(needs_text(
                "this question's options come from the agent: pass the chosen option's text with --text",
            )));
        }
    } else if !q.options.iter().any(|o| o.id == choice) {
        let mut ids: Vec<&str> = q.options.iter().map(|o| o.id.as_str()).collect();
        ids.push(OTHER);
        return Err(one(Issue::new(
            "project.answer.unknown_choice",
            "/choice",
            format!("`{choice}` is not an option of `{question}`"),
            format!("use one of: {}", ids.join(", ")),
        )));
    }

    let (root, mut p) = open(dir).map_err(one)?;
    if p.phase.index() >= Phase::Export.index() {
        return Err(one(wrong_phase(
            "answer",
            p.phase,
            "answers are closed once the review is approved; record changes before export",
        )));
    }
    let mut warnings = Vec::new();
    if !applies(q, &p.answers) {
        let w = q
            .when
            .as_ref()
            .expect("only conditional questions can fail to apply");
        warnings.push(Issue::new(
            "project.answer.not_applicable",
            "/question",
            format!(
                "`{question}` only applies when `{}` is one of: {}",
                w.question,
                w.any_of.join(", ")
            ),
            format!("answer `{}` first, or ignore this question", w.question),
        ));
    }
    p.answers.retain(|a| a.question != question);
    p.answers.push(Answer {
        question: question.to_string(),
        choice: choice.to_string(),
        text: text.map(str::to_string),
        at_unix: now_unix(),
    });
    commit(&root, &p, warnings)
}

/// Set the project's current scene file. It must exist inside the project root and validate.
pub fn set_scene(dir: &Path, scene: &Path) -> Outcome<Status> {
    let (root, mut p) = open(dir).map_err(one)?;
    let canonical = scene.canonicalize().map_err(|e| {
        one(Issue::new(
            "project.scene.not_found",
            "/scene",
            format!("cannot open scene {}: {e}", scene.display()),
            "pass the path of an existing scene JSON file inside the project",
        ))
    })?;
    let root_canonical = root.canonicalize().unwrap_or_else(|_| root.clone());
    let rel = canonical.strip_prefix(&root_canonical).map_err(|_| {
        one(Issue::new(
            "project.scene.outside_root",
            "/scene",
            format!(
                "{} is outside the project {}",
                canonical.display(),
                root_canonical.display()
            ),
            "copy or write the scene inside the project directory, then set that path",
        ))
    })?;
    let summary = zf_scene::load_and_validate(&canonical)?;
    let rel: String = rel
        .components()
        .map(|c| c.as_os_str().to_string_lossy().into_owned())
        .collect::<Vec<_>>()
        .join("/");
    if p.scene.as_deref() == Some(rel.as_str()) {
        return Ok(Reported {
            data: status_of(&root, &p),
            warnings: summary.warnings,
        });
    }
    p.scene = Some(rel);
    commit(&root, &p, summary.warnings)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{init, load};
    use std::fs;
    use tempfile::TempDir;

    fn project() -> TempDir {
        let tmp = tempfile::tempdir().unwrap();
        init(tmp.path(), Some("clip")).unwrap();
        tmp
    }

    fn code<T: std::fmt::Debug>(r: Outcome<T>) -> String {
        r.unwrap_err()[0].code.clone()
    }

    fn go(dir: &Path, path: &[Phase]) {
        for ph in path {
            advance(dir, *ph, None).unwrap();
        }
    }

    /// intake -> review, one step at a time.
    fn to_review(dir: &Path) {
        go(
            dir,
            &[
                Phase::Analysis,
                Phase::Grilling,
                Phase::Drafting,
                Phase::Building,
                Phase::Validating,
                Phase::Review,
            ],
        );
    }

    #[test]
    fn full_forward_path_with_approve() {
        let t = project();
        to_review(t.path());
        let s = approve(t.path()).unwrap().data;
        assert_eq!(s.phase, Phase::Export);
        assert!(s.approved);
        go(t.path(), &[Phase::Package, Phase::Publish, Phase::Done]);
        let p = load(t.path()).unwrap().data;
        assert_eq!(p.phase, Phase::Done);
        assert_eq!(p.phase_history.len(), 10);
        assert_eq!(p.phase_history[0].from, Phase::Intake);
        assert_eq!(p.phase_history[6].reason, "approved");
    }

    #[test]
    fn skipping_a_phase_is_a_transition_error_listing_targets() {
        let t = project();
        let e = advance(t.path(), Phase::Grilling, None).unwrap_err();
        assert_eq!(e[0].code, "project.transition");
        assert!(e[0].hint.contains("analysis"), "{}", e[0].hint);
        assert_eq!(load(t.path()).unwrap().data.phase, Phase::Intake);
    }

    #[test]
    fn drafting_back_to_grilling_is_allowed() {
        let t = project();
        go(
            t.path(),
            &[Phase::Analysis, Phase::Grilling, Phase::Drafting],
        );
        assert_eq!(
            advance(t.path(), Phase::Grilling, Some("next block"))
                .unwrap()
                .data
                .phase,
            Phase::Grilling
        );
        let p = load(t.path()).unwrap().data;
        assert_eq!(p.phase_history.last().unwrap().reason, "next block");
    }

    #[test]
    fn package_may_skip_publish_but_export_may_not_skip_package() {
        let t = project();
        to_review(t.path());
        approve(t.path()).unwrap();
        assert_eq!(
            code(advance(t.path(), Phase::Done, None)),
            "project.transition"
        );
        go(t.path(), &[Phase::Package, Phase::Done]);
        assert_eq!(
            status(t.path()).unwrap().data.allowed_next,
            Vec::<Phase>::new()
        );
        assert_eq!(
            code(advance(t.path(), Phase::Intake, None)),
            "project.transition"
        );
    }

    #[test]
    fn same_phase_is_a_no_op() {
        let t = project();
        let file = t.path().join(".zapframe/project.json");
        let before = fs::read(&file).unwrap();
        let s = advance(t.path(), Phase::Intake, None).unwrap().data;
        assert_eq!(s.phase, Phase::Intake);
        assert_eq!(fs::read(&file).unwrap(), before);
    }

    #[test]
    fn third_correction_round_escalates_and_review_resets_counter() {
        let t = project();
        go(
            t.path(),
            &[
                Phase::Analysis,
                Phase::Grilling,
                Phase::Drafting,
                Phase::Building,
                Phase::Validating,
            ],
        );
        for round in 1..=2 {
            let s = advance(t.path(), Phase::Building, None).unwrap().data;
            assert_eq!(s.correction_rounds, round);
            advance(t.path(), Phase::Validating, None).unwrap();
        }
        let s = status(t.path()).unwrap().data;
        assert_eq!(s.allowed_next, vec![Phase::Review]);
        let e = advance(t.path(), Phase::Building, None).unwrap_err();
        assert_eq!(e[0].code, "project.escalate");
        assert!(e[0].hint.contains("ask the user"));
        assert_eq!(load(t.path()).unwrap().data.phase, Phase::Validating);

        let s = advance(t.path(), Phase::Review, None).unwrap().data;
        assert_eq!(s.correction_rounds, 0);
        feedback(t.path(), "fix the colors", &[Phase::Validating]).unwrap();
        assert_eq!(
            advance(t.path(), Phase::Building, None)
                .unwrap()
                .data
                .correction_rounds,
            1
        );
    }

    #[test]
    fn review_to_export_only_through_approve() {
        let t = project();
        to_review(t.path());
        let e = advance(t.path(), Phase::Export, None).unwrap_err();
        assert_eq!(e[0].code, "project.transition");
        assert!(e[0].hint.contains("approve"));
        assert!(status(t.path()).unwrap().data.allowed_next.is_empty());
    }

    #[test]
    fn approve_outside_review_fails_and_repeat_is_no_op() {
        let t = project();
        assert_eq!(code(approve(t.path())), "project.wrong_phase");
        to_review(t.path());
        approve(t.path()).unwrap();
        let file = t.path().join(".zapframe/project.json");
        let before = fs::read(&file).unwrap();
        assert_eq!(approve(t.path()).unwrap().data.phase, Phase::Export);
        assert_eq!(fs::read(&file).unwrap(), before);
    }

    #[test]
    fn feedback_reopens_earliest_and_tracks_pending() {
        let t = project();
        to_review(t.path());
        let s = feedback(
            t.path(),
            "  the bird is too small  ",
            &[Phase::Validating, Phase::Drafting, Phase::Drafting],
        )
        .unwrap()
        .data;
        assert_eq!(s.phase, Phase::Drafting);
        assert_eq!(s.review_round, 1);
        assert!(!s.approved);
        assert_eq!(s.pending_phases, vec![Phase::Drafting, Phase::Validating]);
        let fb = s.last_feedback.unwrap();
        assert_eq!(fb.text, "the bird is too small");
        assert_eq!(fb.round, 1);
        assert_eq!(fb.phases, vec![Phase::Drafting, Phase::Validating]);

        let s = advance(t.path(), Phase::Building, None).unwrap().data;
        assert_eq!(s.pending_phases, vec![Phase::Validating]);
        let s = advance(t.path(), Phase::Validating, None).unwrap().data;
        assert_eq!(s.pending_phases, vec![Phase::Validating]);
        let s = advance(t.path(), Phase::Review, None).unwrap().data;
        assert!(s.pending_phases.is_empty());
        let s = feedback(t.path(), "louder", &[Phase::Building])
            .unwrap()
            .data;
        assert_eq!(s.review_round, 2);
        assert_eq!(s.phase, Phase::Building);
        assert_eq!(load(t.path()).unwrap().data.feedback.len(), 2);
    }

    #[test]
    fn feedback_validation() {
        let t = project();
        assert_eq!(
            code(feedback(t.path(), "x", &[Phase::Building])),
            "project.wrong_phase"
        );
        to_review(t.path());
        assert_eq!(
            code(feedback(t.path(), " ", &[Phase::Building])),
            "project.feedback.empty"
        );
        assert_eq!(
            code(feedback(t.path(), "x", &[])),
            "project.feedback.no_phase"
        );
        let e = feedback(t.path(), "x", &[Phase::Building, Phase::Export]).unwrap_err();
        assert_eq!(e[0].code, "project.feedback.phase");
        assert_eq!(e[0].path, "/phases/1");
        assert_eq!(load(t.path()).unwrap().data.phase, Phase::Review);
    }

    #[test]
    fn answer_validation() {
        let t = project();
        let d = t.path();
        let e = answer(d, "nope", "x", None).unwrap_err();
        assert_eq!(e[0].code, "project.answer.unknown_question");
        assert!(e[0].hint.contains("emotion"));
        let e = answer(d, "music", "jazz", None).unwrap_err();
        assert_eq!(e[0].code, "project.answer.unknown_choice");
        assert!(
            e[0].hint.contains("ambient, chiptune, none, other"),
            "{}",
            e[0].hint
        );
        assert_eq!(
            code(answer(d, "music", "other", None)),
            "project.answer.text_required"
        );
        assert_eq!(
            code(answer(d, "music", "other", Some("  "))),
            "project.answer.text_required"
        );
        assert_eq!(
            code(answer(d, "hook", "2", None)),
            "project.answer.text_required"
        );
        assert!(load(d).unwrap().data.answers.is_empty());

        answer(d, "music", "ambient", None).unwrap();
        let s = answer(d, "music", "other", Some("lo-fi piano"))
            .unwrap()
            .data;
        assert_eq!(s.answered, vec!["music"]);
        let p = load(d).unwrap().data;
        assert_eq!(p.answers.len(), 1);
        assert_eq!(p.answers[0].choice, "other");
        assert_eq!(p.answers[0].text.as_deref(), Some("lo-fi piano"));

        answer(d, "hook", "2", Some("a drop hits the lake")).unwrap();
        assert_eq!(load(d).unwrap().data.answers[1].choice, "2");
    }

    #[test]
    fn answers_close_at_export() {
        let t = project();
        to_review(t.path());
        answer(t.path(), "emotion", "joy", None).unwrap();
        approve(t.path()).unwrap();
        assert_eq!(
            code(answer(t.path(), "emotion", "calm", None)),
            "project.wrong_phase"
        );
    }

    #[test]
    fn unanswered_required_follows_when() {
        let t = project();
        let d = t.path();
        let s = status(d).unwrap().data;
        assert!(s.unanswered_required.contains(&"voice".to_string()));
        assert!(!s.unanswered_required.contains(&"voice_fx".to_string()));
        let r = answer(d, "voice_fx", "robot", None).unwrap();
        assert_eq!(r.warnings[0].code, "project.answer.not_applicable");
        answer(d, "voice", "recorded", None).unwrap();
        let s = status(d).unwrap().data;
        assert!(!s.unanswered_required.contains(&"voice".to_string()));
        assert!(s.unanswered_required.contains(&"voice_who".to_string()));
        assert!(!s.unanswered_required.contains(&"voice_fx".to_string()));
    }

    #[test]
    fn building_with_unanswered_questions_warns() {
        let t = project();
        go(
            t.path(),
            &[Phase::Analysis, Phase::Grilling, Phase::Drafting],
        );
        let r = advance(t.path(), Phase::Building, None).unwrap();
        assert_eq!(r.warnings[0].code, "project.questions.unanswered");
    }

    fn v1(dir: &Path, answers: &str) -> PathBuf {
        let file = dir.join(".zapframe/project.json");
        fs::create_dir_all(file.parent().unwrap()).unwrap();
        fs::write(
            &file,
            format!(
                r#"{{"format_version":1,"name":"old","created_unix":5,"phase":"grilling",
                "phase_history":[],"assets":[],"answers":{answers},"feedback":[]}}"#
            ),
        )
        .unwrap();
        file
    }

    #[test]
    fn v1_file_with_empty_arrays_migrates_on_write() {
        let t = tempfile::tempdir().unwrap();
        let file = v1(t.path(), "[]");
        let p = load(t.path()).unwrap().data;
        assert_eq!(p.format_version, 2);
        assert_eq!(p.phase, Phase::Grilling);
        assert_eq!(p.created_unix, 5);
        answer(t.path(), "emotion", "calm", None).unwrap();
        let v: serde_json::Value = serde_json::from_slice(&fs::read(&file).unwrap()).unwrap();
        assert_eq!(v["format_version"], 2);
        assert_eq!(v["answers"][0]["choice"], "calm");
        assert_eq!(v["review_round"], 0);
    }

    #[test]
    fn v1_file_with_entries_is_corrupt() {
        let t = tempfile::tempdir().unwrap();
        let file = v1(t.path(), r#"[{"q":1}]"#);
        let before = fs::read(&file).unwrap();
        let e = load(t.path()).unwrap_err();
        assert_eq!(e[0].code, "project.corrupt");
        assert_eq!(e[0].path, "/answers");
        assert!(e[0].hint.contains("[]"));
        assert_eq!(
            code(advance(t.path(), Phase::Drafting, None)),
            "project.corrupt"
        );
        assert_eq!(fs::read(&file).unwrap(), before);
    }

    #[test]
    fn writes_leave_no_temp_files() {
        let t = project();
        go(t.path(), &[Phase::Analysis, Phase::Grilling]);
        let n = fs::read_dir(t.path().join(".zapframe")).unwrap().count();
        assert_eq!(n, 1);
    }

    fn example_scene() -> PathBuf {
        PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../examples/scenes/m1-skeleton.json")
    }

    #[test]
    fn scene_is_stored_relative_and_validated() {
        let t = project();
        fs::create_dir_all(t.path().join("scenes")).unwrap();
        let target = t.path().join("scenes/main.json");
        fs::copy(example_scene(), &target).unwrap();
        let s = set_scene(t.path(), &target).unwrap().data;
        assert_eq!(s.scene.as_deref(), Some("scenes/main.json"));
        assert_eq!(
            load(t.path()).unwrap().data.scene.as_deref(),
            Some("scenes/main.json")
        );

        assert_eq!(
            code(set_scene(t.path(), &t.path().join("missing.json"))),
            "project.scene.not_found"
        );
        assert_eq!(
            code(set_scene(t.path(), &example_scene())),
            "project.scene.outside_root"
        );
        let bad = t.path().join("bad.json");
        fs::write(&bad, "{}").unwrap();
        assert!(code(set_scene(t.path(), &bad)).starts_with("scene."));
        assert_eq!(
            load(t.path()).unwrap().data.scene.as_deref(),
            Some("scenes/main.json")
        );
    }

    #[test]
    fn schema_has_typed_records() {
        let s = serde_json::to_string(&crate::schema()).unwrap();
        for name in ["PhaseChange", "Answer", "Feedback", "pending_phases"] {
            assert!(s.contains(name), "{name}");
        }
    }
}
