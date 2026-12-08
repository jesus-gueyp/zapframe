//! `publish-assist` pages: one local page per network with the video path, the texts to paste and
//! the upload link. Nothing is sent anywhere.

use std::path::Path;
use zf_social::publish::{self, PagesArgs};

/// A minimal pack as `zapframe package` writes it, for `ids`.
fn fake_pack(dir: &Path, ids: &[&str]) {
    let mut nets = Vec::new();
    for id in ids {
        let net = zf_social::networks::find(id).unwrap();
        std::fs::create_dir_all(dir.join(id)).unwrap();
        let mut files = Vec::new();
        for lang in ["es", "en"] {
            let caption = format!("Caption {lang} for {id} <b>&\n\n#pixelart #{lang}");
            std::fs::write(dir.join(id).join(format!("caption.{lang}.txt")), caption).unwrap();
            files.push(format!("{id}/caption.{lang}.txt"));
            if net.title.is_some() {
                std::fs::write(
                    dir.join(id).join(format!("title.{lang}.txt")),
                    format!("Title {lang}\n"),
                )
                .unwrap();
                files.push(format!("{id}/title.{lang}.txt"));
            }
        }
        nets.push(serde_json::json!({
            "id": id, "name": net.name, "files": files, "upload_url": net.upload_url,
            "upload_steps": net.upload_steps, "ai_label": net.ai_label, "warnings": [],
        }));
    }
    let index = serde_json::json!({
        "generator": "zapframe-package",
        "checked": zf_social::networks::CHECKED,
        "social_video": "/videos/x-social.mp4",
        "master_video": null,
        "duration_s": 12.0,
        "cover_s": 0.5,
        "hook": {"measured": 6.0, "agent": 8.0, "combined": 7.0},
        "networks": nets,
    });
    std::fs::write(dir.join("package.json"), index.to_string()).unwrap();
}

#[test]
fn writes_one_page_per_network_and_an_index() {
    let dir = tempfile::tempdir().unwrap();
    let ids = [
        "tiktok",
        "instagram_reels",
        "youtube_shorts",
        "facebook_reels",
    ];
    fake_pack(dir.path(), &ids);
    let r = publish::write_pages(&PagesArgs {
        package: dir.path(),
        networks: &[],
    })
    .unwrap()
    .data;
    assert_eq!(r.pages.len(), 4);
    for (p, id) in r.pages.iter().zip(ids) {
        assert_eq!(p.id, id);
        let html = std::fs::read_to_string(&p.page).unwrap();
        let net = zf_social::networks::find(id).unwrap();
        assert!(html.contains(net.upload_url), "{id}: upload link");
        assert!(html.contains("/videos/x-social.mp4"), "{id}: video path");
        assert!(html.contains(net.ai_label), "{id}: label rule");
        // Texts are escaped, never injected as HTML.
        assert!(html.contains("&lt;b&gt;&amp;"), "{id}: escaped caption");
        assert!(!html.contains("<b>&"), "{id}: raw caption");
        assert!(html.contains("#pixelart #es") && html.contains("#pixelart #en"));
        assert_eq!(
            html.contains("Title es"),
            net.title.is_some(),
            "{id}: title"
        );
        assert!(html.contains("Nothing is uploaded or clicked for you"));
        assert_eq!(p.upload_url, net.upload_url);
    }
    let index = std::fs::read_to_string(&r.index).unwrap();
    for p in &r.pages {
        let name = p.page.file_name().unwrap().to_str().unwrap();
        assert!(index.contains(name), "index links {name}");
    }
}

#[test]
fn picks_only_the_asked_networks() {
    let dir = tempfile::tempdir().unwrap();
    fake_pack(dir.path(), &["tiktok", "youtube_shorts"]);
    let r = publish::write_pages(&PagesArgs {
        package: dir.path(),
        networks: &["youtube_shorts".to_string()],
    })
    .unwrap()
    .data;
    assert_eq!(r.pages.len(), 1);
    assert_eq!(r.pages[0].id, "youtube_shorts");
    assert!(!dir.path().join("publish/tiktok.html").exists());
}

#[test]
fn a_network_outside_the_pack_or_unknown_is_an_error() {
    let dir = tempfile::tempdir().unwrap();
    fake_pack(dir.path(), &["tiktok"]);
    for (id, code) in [
        ("youtube_shorts", "publish.network.not_packed"),
        ("myspace", "publish.network.unknown"),
    ] {
        let e = publish::write_pages(&PagesArgs {
            package: dir.path(),
            networks: &[id.to_string()],
        })
        .unwrap_err();
        assert_eq!(e[0].code, code, "{id}");
    }
}

#[test]
fn a_folder_without_a_pack_is_an_error() {
    let dir = tempfile::tempdir().unwrap();
    let e = publish::write_pages(&PagesArgs {
        package: dir.path(),
        networks: &[],
    })
    .unwrap_err();
    assert_eq!(e[0].code, "publish.package_missing");
    std::fs::write(dir.path().join("package.json"), r#"{"generator":"other"}"#).unwrap();
    let e = publish::write_pages(&PagesArgs {
        package: dir.path(),
        networks: &[],
    })
    .unwrap_err();
    assert_eq!(e[0].code, "publish.package_missing");
}

#[test]
fn network_rules_report_their_age_and_go_stale_after_90_days() {
    use zf_social::networks::{days_from_iso, rules};
    let checked = days_from_iso(zf_social::networks::CHECKED).unwrap();
    let fresh = rules(checked + 10);
    assert_eq!(fresh.data.age_days, 10);
    assert!(fresh.warnings.is_empty());
    assert_eq!(fresh.data.networks.len(), 4);
    let stale = rules(checked + 91);
    assert_eq!(stale.warnings[0].code, "doctor.network_rules_stale");
    assert_eq!(days_from_iso("1970-01-02"), Some(1));
    assert_eq!(days_from_iso("2026-12-08"), Some(20_795));
    assert_eq!(days_from_iso("not a date"), None);
}

#[test]
fn links_come_from_the_network_table_not_from_the_pack_file() {
    let dir = tempfile::tempdir().unwrap();
    fake_pack(dir.path(), &["tiktok"]);
    let p = dir.path().join("package.json");
    let mut v: serde_json::Value =
        serde_json::from_str(&std::fs::read_to_string(&p).unwrap()).unwrap();
    v["networks"][0]["upload_url"] = "--evil-switch https://evil.example/".into();
    v["networks"][0]["ai_label"] = "<script>x</script>".into();
    std::fs::write(&p, v.to_string()).unwrap();
    let r = publish::write_pages(&PagesArgs {
        package: dir.path(),
        networks: &[],
    })
    .unwrap()
    .data;
    let net = zf_social::networks::find("tiktok").unwrap();
    assert_eq!(r.pages[0].upload_url, net.upload_url);
    let html = std::fs::read_to_string(&r.pages[0].page).unwrap();
    assert!(!html.contains("evil.example") && !html.contains("<script>x"));

    // An id zapframe does not know is refused.
    v["networks"][0]["id"] = "evilnet".into();
    std::fs::write(&p, v.to_string()).unwrap();
    let e = publish::write_pages(&PagesArgs {
        package: dir.path(),
        networks: &[],
    })
    .unwrap_err();
    assert_eq!(e[0].code, "publish.network.unknown");
}
