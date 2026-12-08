//! Copy file validation: codes, severities and paths.

use serde_json::json;
use zf_core::Issue;
use zf_social::copy::{self, CopyFile};

fn texts(desc: &str, tags: &[&str]) -> serde_json::Value {
    json!({"title": "A title", "description": desc, "hashtags": tags})
}

fn file(mutate: impl FnOnce(&mut serde_json::Value)) -> CopyFile {
    let t = texts("Hello there", &["#pixelart", "#navidad"]);
    let net = json!({"es": t, "en": t});
    let mut v = json!({
        "networks": {"tiktok": net, "instagram_reels": net, "youtube_shorts": net, "facebook_reels": net},
        "hook": {"score": 7.0, "rationale": "clear"},
        "cover_s": 1.0
    });
    mutate(&mut v);
    serde_json::from_value(v).unwrap()
}

fn ids(list: &[&str]) -> Vec<String> {
    list.iter().map(|s| s.to_string()).collect()
}

fn has<'a>(v: &'a [Issue], code: &str) -> Option<&'a Issue> {
    v.iter().find(|i| i.code == code)
}

#[test]
fn valid_copy_is_clean() {
    let (e, w) = copy::validate(
        &file(|_| {}),
        &ids(&[
            "tiktok",
            "instagram_reels",
            "youtube_shorts",
            "facebook_reels",
        ]),
        10.0,
    );
    assert!(e.is_empty() && w.is_empty(), "{e:?} {w:?}");
}

#[test]
fn unknown_and_missing_network() {
    let (e, _) = copy::validate(&file(|_| {}), &ids(&["myspace"]), 10.0);
    assert!(has(&e, "package.network.unknown").is_some());
    let c = file(|v| {
        v["networks"].as_object_mut().unwrap().remove("tiktok");
    });
    let (e, _) = copy::validate(&c, &ids(&["tiktok"]), 10.0);
    assert_eq!(
        has(&e, "package.copy.missing_network").unwrap().path,
        "/networks/tiktok"
    );
}

#[test]
fn missing_language_and_empty_description() {
    let c = file(|v| {
        v["networks"]["tiktok"]
            .as_object_mut()
            .unwrap()
            .remove("en");
        v["networks"]["facebook_reels"]["es"]["description"] = json!("  ");
    });
    let (e, _) = copy::validate(&c, &ids(&["tiktok", "facebook_reels"]), 10.0);
    assert_eq!(
        has(&e, "package.copy.missing_language").unwrap().path,
        "/networks/tiktok/en"
    );
    assert_eq!(
        has(&e, "package.copy.empty_description").unwrap().path,
        "/networks/facebook_reels/es/description"
    );
}

#[test]
fn too_long_verified_is_error_unverified_is_warning() {
    let long = "x".repeat(2300);
    let c = file(|v| {
        v["networks"]["tiktok"]["es"]["description"] = json!(long);
        v["networks"]["instagram_reels"]["es"]["description"] = json!(long);
    });
    let (e, w) = copy::validate(&c, &ids(&["tiktok", "instagram_reels"]), 10.0);
    assert!(
        e.iter()
            .any(|i| i.code == "package.copy.too_long" && i.path.contains("tiktok"))
    );
    let warn = w
        .iter()
        .find(|i| i.code == "package.copy.too_long")
        .unwrap();
    assert!(warn.path.contains("instagram_reels") && warn.hint.contains("2026-12-08"));
}

#[test]
fn caption_counts_hashtags() {
    // 2190 + "\n\n" + "#pixelart" (9) = 2201 > 2200
    let c = file(|v| v["networks"]["tiktok"]["es"] = texts(&"x".repeat(2190), &["#pixelart"]));
    let (e, _) = copy::validate(&c, &ids(&["tiktok"]), 10.0);
    assert!(has(&e, "package.copy.too_long").is_some());
}

#[test]
fn too_many_hashtags() {
    let six = ["#a", "#b", "#c", "#d", "#e", "#f"];
    let c = file(|v| v["networks"]["instagram_reels"]["en"] = texts("x", &six));
    let (e, w) = copy::validate(&c, &ids(&["instagram_reels"]), 10.0);
    assert!(e.is_empty());
    assert_eq!(
        has(&w, "package.copy.too_many_hashtags").unwrap().path,
        "/networks/instagram_reels/en/hashtags"
    );
    let many: Vec<String> = (0..61).map(|i| format!("#t{i}")).collect();
    let refs: Vec<&str> = many.iter().map(String::as_str).collect();
    let c = file(|v| v["networks"]["youtube_shorts"]["en"] = texts("x", &refs));
    let (e, _) = copy::validate(&c, &ids(&["youtube_shorts"]), 10.0);
    assert!(has(&e, "package.copy.too_many_hashtags").is_some());
}

#[test]
fn hashtag_format() {
    let c = file(|v| {
        v["networks"]["tiktok"]["es"] = texts("x", &["#ok", "bad", "#a b", "#", "#año_2"])
    });
    let (e, _) = copy::validate(&c, &ids(&["tiktok"]), 10.0);
    let paths: Vec<&str> = e
        .iter()
        .filter(|i| i.code == "package.copy.hashtag_format")
        .map(|i| i.path.as_str())
        .collect();
    assert_eq!(
        paths,
        [
            "/networks/tiktok/es/hashtags/1",
            "/networks/tiktok/es/hashtags/2",
            "/networks/tiktok/es/hashtags/3"
        ]
    );
}

#[test]
fn youtube_title_rules() {
    let c = file(|v| v["networks"]["youtube_shorts"]["es"]["title"] = json!(null));
    let (e, _) = copy::validate(&c, &ids(&["youtube_shorts"]), 10.0);
    assert!(has(&e, "package.copy.title_required").is_some());
    let c = file(|v| v["networks"]["youtube_shorts"]["en"]["title"] = json!("t".repeat(101)));
    let (e, w) = copy::validate(&c, &ids(&["youtube_shorts"]), 10.0);
    assert!(e.is_empty());
    assert!(has(&w, "package.copy.title_too_long").is_some());
    // Other networks do not need a title.
    let c = file(|v| v["networks"]["tiktok"]["es"]["title"] = json!(null));
    assert!(copy::validate(&c, &ids(&["tiktok"]), 10.0).0.is_empty());
}

#[test]
fn link_warns() {
    let c = file(|v| {
        v["networks"]["tiktok"]["es"]["description"] = json!("see https://example.com now")
    });
    let (e, w) = copy::validate(&c, &ids(&["tiktok"]), 10.0);
    assert!(e.is_empty());
    assert!(
        has(&w, "package.copy.link")
            .unwrap()
            .hint
            .contains("profile")
    );
}

#[test]
fn hook_score_and_cover_range() {
    let c = file(|v| {
        v["hook"]["score"] = json!(11.0);
        v["cover_s"] = json!(10.0);
    });
    let (e, _) = copy::validate(&c, &ids(&["tiktok"]), 10.0);
    assert_eq!(
        has(&e, "package.copy.hook_score").unwrap().path,
        "/hook/score"
    );
    assert_eq!(
        has(&e, "package.copy.cover_out_of_range").unwrap().path,
        "/cover_s"
    );
}

#[test]
fn load_reports_read_and_parse_errors() {
    let dir = tempfile::tempdir().unwrap();
    let e = copy::load(&dir.path().join("none.json")).unwrap_err();
    assert_eq!(e[0].code, "package.copy.read");
    let p = dir.path().join("c.json");
    std::fs::write(
        &p,
        r#"{"networks": {}, "hook": {"score": 1, "rationale": "r"}, "extra": 1}"#,
    )
    .unwrap();
    let e = copy::load(&p).unwrap_err();
    assert_eq!(e[0].code, "package.copy.parse");
    assert!(e[0].message.contains("extra"));
}

#[test]
fn schema_mentions_networks() {
    let s = copy::schema();
    assert!(s.is_object());
    assert!(s.to_string().contains("networks"));
}
