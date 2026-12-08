//! Assisted publishing (ADR 0004): one local page per network with the video path, the texts to
//! paste (with copy buttons), the upload link and its steps, and the labelling rule. zapframe
//! never signs in, uploads or clicks: the user does, in their own browser.

use crate::networks;
use crate::pack::GENERATOR;
use serde::Serialize;
use std::path::{Path, PathBuf};
use zf_core::{Issue, Outcome, Reported};

pub struct PagesArgs<'a> {
    /// The pack folder (`zapframe package` output, holds `package.json`).
    pub package: &'a Path,
    /// Networks to open; empty means every network in the pack.
    pub networks: &'a [String],
}

#[derive(Debug, Clone, Serialize)]
pub struct Page {
    pub id: String,
    pub name: String,
    /// The local page to show next to the upload page.
    pub page: PathBuf,
    /// `file://` URL of `page`.
    pub page_url: String,
    /// The network's upload page, opened by the user (signed in by them).
    pub upload_url: String,
}

#[derive(Debug, Clone, Serialize)]
pub struct Pages {
    pub index: PathBuf,
    pub index_url: String,
    pub video: String,
    pub pages: Vec<Page>,
}

fn io(path: &Path, what: &str, e: &std::io::Error) -> Vec<Issue> {
    vec![Issue::new(
        "publish.io",
        path.display().to_string(),
        format!("cannot {what}: {e}"),
        "check the folder exists and is writable",
    )]
}

fn not_a_pack(package: &Path) -> Vec<Issue> {
    vec![Issue::new(
        "publish.package_missing",
        package.display().to_string(),
        "no social pack here (no package.json written by `zapframe package`)",
        "run `zapframe package --copy copy.json` first, or pass `--package <its out folder>`",
    )]
}

/// HTML-escape text for element content and attribute values.
fn esc(s: &str) -> String {
    let mut o = String::with_capacity(s.len());
    for c in s.chars() {
        match c {
            '&' => o.push_str("&amp;"),
            '<' => o.push_str("&lt;"),
            '>' => o.push_str("&gt;"),
            '"' => o.push_str("&quot;"),
            '\'' => o.push_str("&#39;"),
            _ => o.push(c),
        }
    }
    o
}

/// `file://` URL of an absolute path, percent-encoding what a URL cannot hold.
fn file_url(p: &Path) -> String {
    let s = p.display().to_string().replace('\\', "/");
    let mut o = String::from(if s.starts_with('/') {
        "file://"
    } else {
        "file:///"
    });
    for b in s.bytes() {
        match b {
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'/' | b'-' | b'_' | b'.' | b'~' | b':' => {
                o.push(b as char)
            }
            _ => o.push_str(&format!("%{b:02X}")),
        }
    }
    o
}

const STYLE: &str = r#"
:root { --bg: #f7f5f0; --fg: #1c1b19; --muted: #5d5a54; --card: #ffffff; --line: #ddd8cd; --accent: #1f5f8b; --warn: #8a5a00; }
@media (prefers-color-scheme: dark) { :root { --bg: #161513; --fg: #ece9e2; --muted: #a7a298; --card: #201f1c; --line: #3a3833; --accent: #7cb7e0; --warn: #e0b35a; } }
* { box-sizing: border-box; }
body { margin: 0; background: var(--bg); color: var(--fg); font: 15px/1.5 system-ui, -apple-system, "Segoe UI", sans-serif; }
main { max-width: 760px; margin: 0 auto; padding: 24px 16px 48px; }
h1 { font-size: 22px; margin: 0 0 4px; } h2 { font-size: 16px; margin: 0 0 8px; }
.note { color: var(--muted); margin: 0 0 20px; }
section { background: var(--card); border: 1px solid var(--line); border-radius: 8px; padding: 14px 16px; margin: 0 0 14px; }
pre { white-space: pre-wrap; word-break: break-word; margin: 0 0 8px; font: 14px/1.45 ui-monospace, SFMono-Regular, Menlo, monospace; }
button { font: inherit; padding: 5px 12px; border-radius: 6px; border: 1px solid var(--line); background: var(--bg); color: var(--fg); cursor: pointer; }
a { color: var(--accent); } ol { margin: 6px 0 0; padding-left: 22px; } .warn { color: var(--warn); }
ul.nets { list-style: none; padding: 0; } ul.nets li { margin: 0 0 8px; }
"#;

const SCRIPT: &str = r#"
function copyText(id, btn) {
  const text = document.getElementById(id).textContent;
  const done = () => { const t = btn.textContent; btn.textContent = "Copied"; setTimeout(() => btn.textContent = t, 1200); };
  if (navigator.clipboard && window.isSecureContext !== false) {
    navigator.clipboard.writeText(text).then(done, () => fallback(text, done));
  } else { fallback(text, done); }
}
function fallback(text, done) {
  const a = document.createElement("textarea"); a.value = text; document.body.appendChild(a);
  a.select(); try { document.execCommand("copy"); done(); } finally { a.remove(); }
}
"#;

fn page_html(title: &str, body: &str) -> String {
    format!(
        "<!doctype html>\n<html lang=\"en\"><head><meta charset=\"utf-8\">\
         <meta name=\"viewport\" content=\"width=device-width, initial-scale=1\">\
         <title>{}</title><style>{STYLE}</style><script>{SCRIPT}</script></head>\
         <body><main>{body}</main></body></html>\n",
        esc(title)
    )
}

/// A block of text with a copy button.
fn copy_block(n: &mut usize, label: &str, text: &str) -> String {
    *n += 1;
    let id = format!("t{n}");
    format!(
        "<section><h2>{}</h2><pre id=\"{id}\">{}</pre>\
         <button type=\"button\" onclick=\"copyText('{id}', this)\">Copy</button></section>",
        esc(label),
        esc(text.trim_end())
    )
}

/// Write `publish/<id>.html` per network and `publish/index.html` into the pack folder.
pub fn write_pages(a: &PagesArgs<'_>) -> Outcome<Pages> {
    let index_path = a.package.join("package.json");
    let text = std::fs::read_to_string(&index_path).map_err(|_| not_a_pack(a.package))?;
    let pack: serde_json::Value = serde_json::from_str(&text).map_err(|_| not_a_pack(a.package))?;
    if pack["generator"] != GENERATOR {
        return Err(not_a_pack(a.package));
    }
    let packed: Vec<&serde_json::Value> = pack["networks"]
        .as_array()
        .map(|v| v.iter().collect())
        .unwrap_or_default();
    let packed_id = |v: &serde_json::Value| v["id"].as_str().unwrap_or_default().to_string();

    let chosen: Vec<&serde_json::Value> = if a.networks.is_empty() {
        packed.clone()
    } else {
        let mut out = Vec::new();
        for id in a.networks {
            if networks::find(id).is_none() {
                return Err(vec![Issue::new(
                    "publish.network.unknown",
                    format!("/networks/{id}"),
                    format!("unknown network \"{id}\""),
                    format!("one of: {}", networks::ids().join(", ")),
                )]);
            }
            match packed.iter().find(|v| packed_id(v) == *id) {
                Some(v) => out.push(*v),
                None => {
                    return Err(vec![Issue::new(
                        "publish.network.not_packed",
                        format!("/networks/{id}"),
                        format!("the pack has no texts for \"{id}\""),
                        "add the network to the copy file and run `zapframe package` again",
                    )]);
                }
            }
        }
        out
    };

    let video = pack["social_video"]
        .as_str()
        .unwrap_or_default()
        .to_string();
    let dir = a.package.join("publish");
    std::fs::create_dir_all(&dir).map_err(|e| io(&dir, "create the folder", &e))?;
    let abs_dir = dir.canonicalize().unwrap_or_else(|_| dir.clone());

    let mut pages = Vec::new();
    for v in chosen {
        let id = packed_id(v);
        // Links, steps and rules come from zapframe's own table, never from package.json (a file
        // anyone can edit): the upload URL is also handed to a browser by `--open`.
        let Some(net) = networks::find(&id) else {
            return Err(vec![Issue::new(
                "publish.network.unknown",
                format!("/networks/{id}"),
                format!("the pack lists an unknown network \"{id}\""),
                format!(
                    "write the pack again with `zapframe package`; networks: {}",
                    networks::ids().join(", ")
                ),
            )]);
        };
        let name = net.name.to_string();
        let upload = net.upload_url.to_string();
        let files: Vec<String> = v["files"]
            .as_array()
            .map(|f| {
                f.iter()
                    .filter_map(|x| x.as_str().map(String::from))
                    .collect()
            })
            .unwrap_or_default();
        let read = |rel: &str| -> Option<String> {
            files
                .iter()
                .any(|f| f == rel)
                .then(|| std::fs::read_to_string(a.package.join(rel)).ok())
                .flatten()
        };

        let mut n = 0;
        let mut body = format!(
            "<h1>{}</h1><p class=\"note\">Nothing is uploaded or clicked for you: open the upload \
             page, sign in, pick the video and paste the texts below.</p>",
            esc(&name)
        );
        let steps: String = net
            .upload_steps
            .iter()
            .map(|x| format!("<li>{}</li>", esc(x)))
            .collect();
        let unverified = !net.upload_url_verified;
        body.push_str(&format!(
            "<section><h2>Upload page</h2><p><a href=\"{u}\" target=\"_blank\" rel=\"noopener\">{u}</a></p>\
             {}<ol>{steps}</ol></section>",
            if unverified {
                format!(
                    "<p class=\"warn\">This address comes from a secondary source (checked {}); if it \
                     does not open the upload screen, use the network's own Create or Upload button.</p>",
                    esc(networks::CHECKED)
                )
            } else {
                String::new()
            },
            u = esc(&upload)
        ));
        body.push_str(&copy_block(&mut n, "Video file", &video));
        if files.iter().any(|f| f == &format!("{id}/cover.png")) {
            let cover = a.package.join(&id).join("cover.png");
            let cover = cover.canonicalize().unwrap_or(cover);
            body.push_str(&format!(
                "<section><h2>Cover</h2><p>Pick the frame at {:.2} s with the network's cover \
                 slider, or upload this image where the network allows it.</p>\
                 <pre>{}</pre></section>",
                pack["cover_s"].as_f64().unwrap_or(0.0),
                esc(&cover.display().to_string())
            ));
        }
        for (lang, label) in [("es", "Spanish"), ("en", "English")] {
            if let Some(t) = read(&format!("{id}/title.{lang}.txt")) {
                body.push_str(&copy_block(&mut n, &format!("Title ({label})"), &t));
            }
            if let Some(t) = read(&format!("{id}/caption.{lang}.txt")) {
                body.push_str(&copy_block(&mut n, &format!("Description ({label})"), &t));
            }
        }
        body.push_str(&format!(
            "<section><h2>AI label</h2><p>{}</p><p>Stylized pixel art and a real recorded voice are \
             not realistic synthetic media under this rule as of {}. Whether to add the label is \
             your call.</p></section>",
            esc(net.ai_label),
            esc(networks::CHECKED)
        ));
        let page = abs_dir.join(format!("{id}.html"));
        std::fs::write(&page, page_html(&format!("{name}: upload"), &body))
            .map_err(|e| io(&page, "write the page", &e))?;
        pages.push(Page {
            page_url: file_url(&page),
            page,
            id,
            name,
            upload_url: upload,
        });
    }

    let mut list = String::new();
    for p in &pages {
        let file = p
            .page
            .file_name()
            .and_then(|f| f.to_str())
            .unwrap_or_default();
        list.push_str(&format!(
            "<li><a href=\"{}\">{}</a>: texts and steps · <a href=\"{u}\" target=\"_blank\" \
             rel=\"noopener\">upload page</a></li>",
            esc(file),
            esc(&p.name),
            u = esc(&p.upload_url)
        ));
    }
    let index = abs_dir.join("index.html");
    let body = format!(
        "<h1>Publish</h1><p class=\"note\">One page per network. Nothing is uploaded or clicked for \
         you; you sign in and post.</p><section><ul class=\"nets\">{list}</ul></section>"
    );
    std::fs::write(&index, page_html("Publish", &body))
        .map_err(|e| io(&index, "write the page", &e))?;
    Ok(Reported::clean(Pages {
        index_url: file_url(&index),
        index,
        video,
        pages,
    }))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn escapes_and_builds_file_urls() {
        assert_eq!(
            esc(r#"<a href="x">&'"#),
            "&lt;a href=&quot;x&quot;&gt;&amp;&#39;"
        );
        assert_eq!(
            file_url(Path::new("/a b/ñ.html")),
            "file:///a%20b/%C3%B1.html"
        );
        assert_eq!(file_url(Path::new("C:\\x\\y.html")), "file:///C:/x/y.html");
    }
}
