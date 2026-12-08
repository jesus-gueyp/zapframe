//! End-to-end checks of the CLI contract: envelope shape and exit codes (0 ok, 1 errors, 2 usage).

use std::path::PathBuf;
use std::process::Command;

fn zapframe(args: &[&str]) -> (i32, serde_json::Value) {
    let out = Command::new(env!("CARGO_BIN_EXE_zapframe"))
        .args(args)
        .output()
        .expect("run zapframe");
    let json = serde_json::from_slice(&out.stdout).unwrap_or(serde_json::Value::Null);
    (out.status.code().expect("exit code"), json)
}

fn repo(rel: &str) -> String {
    let root = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../..");
    root.join(rel).to_string_lossy().into_owned()
}

fn assert_envelope(v: &serde_json::Value) {
    for key in ["ok", "data", "errors", "warnings"] {
        assert!(v.get(key).is_some(), "missing `{key}` in {v}");
    }
}

#[test]
fn validate_fixture_succeeds() {
    let (code, v) = zapframe(&[
        "--json",
        "validate",
        &repo("examples/scenes/lake-drop.json"),
    ]);
    assert_eq!(code, 0);
    assert_envelope(&v);
    assert_eq!(v["ok"], true);
    assert_eq!(v["data"]["frames"], 360);
}

#[test]
fn validate_missing_file_reports_error_with_exit_1() {
    let (code, v) = zapframe(&[
        "--json",
        "validate",
        &repo("examples/scenes/does-not-exist.json"),
    ]);
    assert_eq!(code, 1);
    assert_envelope(&v);
    assert_eq!(v["ok"], false);
    let e = &v["errors"][0];
    assert!(e["code"].as_str().unwrap().starts_with("scene."));
    assert!(!e["hint"].as_str().unwrap().is_empty());
}

#[test]
fn schema_commands_return_objects() {
    for name in ["scene", "project", "doctor", "envelope"] {
        let (code, v) = zapframe(&["--json", "schema", name]);
        assert_eq!(code, 0, "schema {name}");
        assert!(v["data"].is_object(), "schema {name}");
    }
}

#[test]
fn doctor_reports_every_check() {
    let (code, v) = zapframe(&["--json", "doctor"]);
    assert!(code == 0 || code == 1);
    assert_envelope(&v);
    let ids: Vec<&str> = v["data"]["checks"]
        .as_array()
        .unwrap()
        .iter()
        .map(|c| c["id"].as_str().unwrap())
        .collect();
    for id in [
        "node",
        "hyperframes",
        "ffmpeg",
        "ffprobe",
        "python3",
        "uv",
        "earshot",
        "earshot_listen",
        "gpu",
    ] {
        assert!(ids.contains(&id), "doctor is missing check `{id}`: {ids:?}");
    }
}

#[test]
fn install_listen_without_earshot_fails_with_a_code_and_installs_nothing() {
    let home = tempfile::tempdir().unwrap();
    let o = Command::new(env!("CARGO_BIN_EXE_zapframe"))
        .args(["--json", "doctor", "--install-listen"])
        .env("ZAPFRAME_HOME", home.path())
        .output()
        .unwrap();
    let v: serde_json::Value = serde_json::from_slice(&o.stdout).unwrap();
    assert_eq!(o.status.code(), Some(1), "{v}");
    assert_envelope(&v);
    assert_eq!(v["errors"][0]["code"], "doctor.install_listen.no_earshot");
    assert_eq!(std::fs::read_dir(home.path()).unwrap().count(), 0);
}

#[test]
fn usage_error_exits_2() {
    let (code, _) = zapframe(&["no-such-command"]);
    assert_eq!(code, 2);
}

#[test]
fn usage_error_with_json_is_an_envelope_with_exit_2() {
    let (code, v) = zapframe(&["--json", "no-such-command"]);
    assert_eq!(code, 2);
    assert_envelope(&v);
    assert_eq!(v["ok"], false);
    assert!(v["data"].is_null());
    assert_eq!(v["errors"][0]["code"], "cli.usage");
    assert!(!v["errors"][0]["hint"].as_str().unwrap().is_empty());
}
