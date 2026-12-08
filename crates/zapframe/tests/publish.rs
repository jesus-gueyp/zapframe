//! `zapframe publish-assist`: local pages per network, and `--open` with a temporary browser
//! profile that is deleted when the browser closes.

use std::path::Path;
use std::process::Command;

fn run(args: &[&str], env: &[(&str, &str)]) -> (i32, serde_json::Value) {
    let mut c = Command::new(env!("CARGO_BIN_EXE_zapframe"));
    c.arg("--json").args(args);
    for (k, v) in env {
        c.env(k, v);
    }
    let out = c.output().unwrap();
    let v = serde_json::from_slice(&out.stdout).unwrap_or_else(|e| {
        panic!(
            "{e}: {}{}",
            String::from_utf8_lossy(&out.stdout),
            String::from_utf8_lossy(&out.stderr)
        )
    });
    (out.status.code().unwrap_or(-1), v)
}

/// A pack folder as `zapframe package` writes it, with TikTok only.
fn fake_pack(dir: &Path) {
    std::fs::create_dir_all(dir.join("tiktok")).unwrap();
    std::fs::write(dir.join("tiktok/caption.es.txt"), "Hola\n\n#pixelart\n").unwrap();
    std::fs::write(dir.join("tiktok/caption.en.txt"), "Hi\n\n#pixelart\n").unwrap();
    let index = serde_json::json!({
        "generator": "zapframe-package", "checked": "2026-12-08",
        "social_video": "/v/x-social.mp4", "master_video": null, "duration_s": 10.0, "cover_s": 0.5,
        "hook": {"measured": 5.0, "agent": 7.0, "combined": 6.0},
        "networks": [{"id": "tiktok", "name": "TikTok",
            "files": ["tiktok/caption.es.txt", "tiktok/caption.en.txt"],
            "upload_url": "https://www.tiktok.com/tiktokstudio/upload", "upload_steps": ["Sign in"],
            "ai_label": "Label realistic AI content.", "warnings": []}],
    });
    std::fs::write(dir.join("package.json"), index.to_string()).unwrap();
}

#[test]
fn writes_pages_without_opening_anything() {
    let dir = tempfile::tempdir().unwrap();
    fake_pack(dir.path());
    let pkg = dir.path().to_str().unwrap();
    let (code, v) = run(&["publish-assist", "--package", pkg], &[]);
    assert_eq!(code, 0, "{v}");
    let pages = v["data"]["pages"].as_array().unwrap();
    assert_eq!(pages.len(), 1);
    assert_eq!(pages[0]["id"], "tiktok");
    assert!(Path::new(pages[0]["page"].as_str().unwrap()).exists());
    assert!(v["data"]["opened"].is_null());
}

#[test]
fn a_missing_pack_fails_with_exit_1() {
    let dir = tempfile::tempdir().unwrap();
    let (code, v) = run(
        &["publish-assist", "--package", dir.path().to_str().unwrap()],
        &[],
    );
    assert_eq!(code, 1);
    assert_eq!(v["errors"][0]["code"], "publish.package_missing");
}

#[cfg(unix)]
#[test]
fn open_uses_a_temporary_profile_that_is_deleted_after_the_browser_closes() {
    use std::os::unix::fs::PermissionsExt;
    let dir = tempfile::tempdir().unwrap();
    let pkg = dir.path().join("pack");
    fake_pack(&pkg);
    // A fake Chromium: records its arguments and whether the profile folder exists while it runs.
    let log = dir.path().join("args.txt");
    let browser = dir.path().join("chromium");
    std::fs::write(
        &browser,
        format!(
            "#!/bin/sh\nfor a in \"$@\"; do echo \"$a\" >> '{log}'; done\n\
             for a in \"$@\"; do case \"$a\" in --user-data-dir=*) d=\"${{a#--user-data-dir=}}\"; \
             [ -d \"$d\" ] && echo PROFILE_EXISTS >> '{log}';; esac; done\nexit 0\n",
            log = log.display()
        ),
    )
    .unwrap();
    std::fs::set_permissions(&browser, std::fs::Permissions::from_mode(0o755)).unwrap();
    let (code, v) = run(
        &[
            "publish-assist",
            "--package",
            pkg.to_str().unwrap(),
            "--open",
        ],
        &[("ZAPFRAME_BROWSER", browser.to_str().unwrap())],
    );
    assert_eq!(code, 0, "{v}");
    let args = std::fs::read_to_string(&log).unwrap();
    assert!(args.contains("PROFILE_EXISTS"), "{args}");
    assert!(
        args.contains("https://www.tiktok.com/tiktokstudio/upload"),
        "{args}"
    );
    assert!(args.contains("index.html"), "{args}");
    let profile = args
        .lines()
        .find_map(|l| l.strip_prefix("--user-data-dir="))
        .unwrap();
    assert!(
        !Path::new(profile).exists(),
        "profile {profile} was not deleted"
    );
    assert_eq!(v["data"]["opened"]["profile_deleted"], true);
}

#[test]
fn open_without_a_browser_is_an_error_with_the_index_to_open_by_hand() {
    let dir = tempfile::tempdir().unwrap();
    fake_pack(dir.path());
    let (code, v) = run(
        &[
            "publish-assist",
            "--package",
            dir.path().to_str().unwrap(),
            "--open",
        ],
        &[("ZAPFRAME_BROWSER", "/nonexistent/browser")],
    );
    assert_eq!(code, 1, "{v}");
    assert_eq!(v["errors"][0]["code"], "publish.browser_missing");
    assert!(
        v["errors"][0]["hint"]
            .as_str()
            .unwrap()
            .contains("index.html")
    );
}

#[test]
fn doctor_network_rules_prints_the_dated_table() {
    let (code, v) = run(&["doctor", "--network-rules"], &[]);
    assert_eq!(code, 0, "{v}");
    assert_eq!(v["data"]["checked"], zf_social_checked());
    let ids: Vec<&str> = v["data"]["networks"]
        .as_array()
        .unwrap()
        .iter()
        .map(|n| n["id"].as_str().unwrap())
        .collect();
    assert_eq!(
        ids,
        [
            "tiktok",
            "instagram_reels",
            "youtube_shorts",
            "facebook_reels"
        ]
    );
    assert!(v["data"]["age_days"].as_i64().unwrap() >= 0);
}

fn zf_social_checked() -> &'static str {
    "2026-12-08"
}
