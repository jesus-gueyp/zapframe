//! CLI contract of `zapframe init`, `zapframe project …` and `zapframe questions`: envelopes and
//! exit codes (0 ok, 1 errors).

use std::path::{Path, PathBuf};
use std::process::Command;

fn zapframe(args: &[&str]) -> (i32, serde_json::Value) {
    let out = Command::new(env!("CARGO_BIN_EXE_zapframe"))
        .args(args)
        .output()
        .expect("run zapframe");
    let json = serde_json::from_slice(&out.stdout).unwrap_or(serde_json::Value::Null);
    (out.status.code().expect("exit code"), json)
}

fn human(args: &[&str]) -> (i32, String) {
    let out = Command::new(env!("CARGO_BIN_EXE_zapframe"))
        .args(args)
        .output()
        .expect("run zapframe");
    (
        out.status.code().expect("exit code"),
        String::from_utf8_lossy(&out.stdout).into_owned(),
    )
}

fn s(p: &Path) -> String {
    p.to_string_lossy().into_owned()
}

/// `project <args…> --dir <dir>` with `--json`.
fn project(dir: &Path, args: &[&str]) -> (i32, serde_json::Value) {
    let d = s(dir);
    let mut all = vec!["--json", "project"];
    all.extend_from_slice(args);
    all.extend_from_slice(&["--dir", &d]);
    zapframe(&all)
}

fn ok(r: (i32, serde_json::Value)) -> serde_json::Value {
    assert_eq!(r.0, 0, "{}", r.1);
    assert_eq!(r.1["ok"], true);
    r.1["data"].clone()
}

fn err(r: (i32, serde_json::Value)) -> String {
    assert_eq!(r.0, 1, "{}", r.1);
    assert_eq!(r.1["ok"], false);
    assert!(r.1["data"].is_null());
    assert!(!r.1["errors"][0]["hint"].as_str().unwrap().is_empty());
    r.1["errors"][0]["code"].as_str().unwrap().to_string()
}

fn new_project() -> tempfile::TempDir {
    let tmp = tempfile::tempdir().unwrap();
    let d = ok(zapframe(&[
        "--json",
        "init",
        &s(tmp.path()),
        "--name",
        "clip",
    ]));
    assert_eq!(d["created"], true);
    tmp
}

fn to_review(dir: &Path) {
    for ph in [
        "analysis",
        "grilling",
        "drafting",
        "building",
        "validating",
        "review",
    ] {
        ok(project(dir, &["advance", ph]));
    }
}

#[test]
fn init_still_creates_and_reopens() {
    let tmp = tempfile::tempdir().unwrap();
    let d = ok(zapframe(&[
        "--json",
        "init",
        &s(tmp.path()),
        "--name",
        "clip",
    ]));
    assert_eq!(d["created"], true);
    assert_eq!(d["phase"], "intake");
    let d = ok(zapframe(&["--json", "init", &s(tmp.path())]));
    assert_eq!(d["created"], false);
    assert_eq!(d["name"], "clip");
    let file: serde_json::Value =
        serde_json::from_slice(&std::fs::read(tmp.path().join(".zapframe/project.json")).unwrap())
            .unwrap();
    assert_eq!(file["format_version"], 2);
}

#[test]
fn status_reports_state_and_missing_project_fails() {
    let t = new_project();
    let d = ok(project(t.path(), &["status"]));
    assert_eq!(d["phase"], "intake");
    assert_eq!(d["allowed_next"], serde_json::json!(["analysis"]));
    assert!(d["scene"].is_null());
    assert!(d["unanswered_required"].as_array().unwrap().len() >= 10);
    assert_eq!(d["review_round"], 0);

    let empty = tempfile::tempdir().unwrap();
    assert_eq!(err(project(empty.path(), &["status"])), "project.not_found");
}

#[test]
fn advance_rules() {
    let t = new_project();
    let d = ok(project(
        t.path(),
        &["advance", "analysis", "--reason", "intake done"],
    ));
    assert_eq!(d["phase"], "analysis");
    assert_eq!(
        err(project(t.path(), &["advance", "building"])),
        "project.transition"
    );
    assert_eq!(
        err(project(t.path(), &["advance", "nowhere"])),
        "project.phase.unknown"
    );
    let d = ok(project(t.path(), &["advance", "analysis"]));
    assert_eq!(d["phase"], "analysis");
}

#[test]
fn correction_rounds_escalate() {
    let t = new_project();
    for ph in ["analysis", "grilling", "drafting", "building", "validating"] {
        ok(project(t.path(), &["advance", ph]));
    }
    for _ in 0..2 {
        ok(project(t.path(), &["advance", "building"]));
        ok(project(t.path(), &["advance", "validating"]));
    }
    assert_eq!(
        err(project(t.path(), &["advance", "building"])),
        "project.escalate"
    );
}

#[test]
fn review_loop_feedback_and_approve() {
    let t = new_project();
    assert_eq!(err(project(t.path(), &["approve"])), "project.wrong_phase");
    to_review(t.path());
    assert_eq!(
        err(project(t.path(), &["advance", "export"])),
        "project.transition"
    );
    assert_eq!(
        err(project(t.path(), &["feedback", "too dark"])),
        "project.feedback.no_phase"
    );
    assert_eq!(
        err(project(
            t.path(),
            &["feedback", "too dark", "--phase", "bogus"]
        )),
        "project.phase.unknown"
    );
    let d = ok(project(
        t.path(),
        &[
            "feedback",
            "too dark",
            "--phase",
            "validating",
            "--phase",
            "building",
        ],
    ));
    assert_eq!(d["phase"], "building");
    assert_eq!(d["review_round"], 1);
    assert_eq!(
        d["pending_phases"],
        serde_json::json!(["building", "validating"])
    );
    assert_eq!(d["last_feedback"]["text"], "too dark");
    ok(project(t.path(), &["advance", "validating"]));
    let d = ok(project(t.path(), &["advance", "review"]));
    assert_eq!(d["pending_phases"], serde_json::json!([]));
    let d = ok(project(t.path(), &["approve"]));
    assert_eq!(d["phase"], "export");
    assert_eq!(d["approved"], true);
}

#[test]
fn answer_validates_against_bank() {
    let t = new_project();
    let d = ok(project(t.path(), &["answer", "music", "chiptune"]));
    assert_eq!(d["answered"], serde_json::json!(["music"]));
    assert_eq!(
        err(project(t.path(), &["answer", "nope", "x"])),
        "project.answer.unknown_question"
    );
    let (code, v) = project(t.path(), &["answer", "music", "jazz"]);
    assert_eq!(err((code, v.clone())), "project.answer.unknown_choice");
    assert!(
        v["errors"][0]["hint"]
            .as_str()
            .unwrap()
            .contains("chiptune")
    );
    assert_eq!(
        err(project(t.path(), &["answer", "music", "other"])),
        "project.answer.text_required"
    );
    ok(project(
        t.path(),
        &["answer", "music", "other", "--text", "lo-fi"],
    ));
    ok(project(
        t.path(),
        &["answer", "hook", "1", "--text", "a splash"],
    ));
}

#[test]
fn scene_must_exist_inside_and_validate() {
    let t = new_project();
    let fixture =
        PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../examples/scenes/m1-skeleton.json");
    let target = t.path().join("scene.json");
    std::fs::copy(&fixture, &target).unwrap();
    let d = ok(project(t.path(), &["scene", &s(&target)]));
    assert_eq!(d["scene"], "scene.json");
    assert_eq!(
        err(project(
            t.path(),
            &["scene", &s(&t.path().join("none.json"))]
        )),
        "project.scene.not_found"
    );
    assert_eq!(
        err(project(t.path(), &["scene", &s(&fixture)])),
        "project.scene.outside_root"
    );
}

#[test]
fn questions_prints_bank() {
    let d = ok(zapframe(&["--json", "questions"]));
    let qs = d["questions"].as_array().unwrap();
    assert!((12..=16).contains(&qs.len()));
    assert_eq!(qs[1]["options"][0]["recommended"], true);
    assert!(qs[1]["prompt"]["es"].is_string());

    let d = ok(zapframe(&["--json", "questions", "--block", "sound"]));
    let qs = d["questions"].as_array().unwrap();
    assert!(qs.iter().all(|q| q["block"] == "sound"));
    assert!(qs.iter().any(|q| q["id"] == "voice_fx"));

    assert_eq!(
        err(zapframe(&["--json", "questions", "--block", "bogus"])),
        "questions.block.unknown"
    );

    let (code, out) = human(&["questions", "--block", "sound", "--lang", "es"]);
    assert_eq!(code, 0);
    assert!(out.contains("(recomendado)"));
    assert!(out.contains("Otro"));
    let (_, out) = human(&["questions", "--block", "ending"]);
    assert!(out.contains("1. Seamless loop (recommended)"), "{out}");
    assert!(out.contains("5. Other"), "{out}");
}

#[test]
fn schema_project_reflects_typed_records() {
    let d = ok(zapframe(&["--json", "schema", "project"]));
    let text = d.to_string();
    for name in ["PhaseChange", "Answer", "Feedback", "correction_rounds"] {
        assert!(text.contains(name), "{name}");
    }
}
