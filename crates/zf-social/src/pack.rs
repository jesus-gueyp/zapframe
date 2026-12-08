//! Writes the social pack: per network the captions, strategy and cover, plus the hook report
//! and a `package.json` index. Re-running into a folder zapframe wrote is fine; any other
//! non-empty folder is refused, and files zapframe did not write are never deleted.

use crate::copy::{self, CopyFile};
use crate::hook::HookSignals;
use crate::networks::{CHECKED, Network};
use crate::strategy::{self, StrategyInput};
use serde::Serialize;
use std::path::{Path, PathBuf};
use zf_core::{Issue, Outcome, Reported};

/// Marker value of `package.json`'s `generator` key.
pub const GENERATOR: &str = "zapframe-package";

/// What to write.
pub struct PackInput<'a> {
    pub social: &'a Path,
    pub master: Option<&'a Path>,
    pub duration_s: f64,
    pub scene: Option<&'a zf_scene::Scene>,
    pub networks: &'a [&'static Network],
    pub copy: &'a CopyFile,
    pub signals: &'a HookSignals,
    /// Answers to the grilling questions `ending` and `call_to_action`.
    pub ending: Option<&'a str>,
    pub call_to_action: Option<&'a str>,
    /// Warnings gathered so far; each network's are listed in `package.json`.
    pub warnings: &'a [Issue],
    pub out: &'a Path,
}

/// One network's files.
#[derive(Debug, Clone, Serialize)]
pub struct NetworkFiles {
    pub id: String,
    /// Paths relative to the out folder.
    pub files: Vec<String>,
    pub upload_url: String,
}

/// What `write` produced.
#[derive(Debug, Clone, Serialize)]
pub struct Written {
    pub out: PathBuf,
    pub networks: Vec<NetworkFiles>,
    /// Every file written, relative to `out`.
    pub files: Vec<String>,
    pub cover_s: f64,
    pub measured_score: f32,
    pub agent_score: f32,
    pub combined_score: f32,
}

fn io(path: &Path, what: &str, e: &std::io::Error) -> Vec<Issue> {
    vec![Issue::new(
        "package.io",
        path.display().to_string(),
        format!("cannot {what} {}: {e}", path.display()),
        "check the folder exists and is writable",
    )]
}

fn put(out: &Path, rel: &str, text: &str, files: &mut Vec<String>) -> Result<(), Vec<Issue>> {
    let p = out.join(rel);
    std::fs::write(&p, text).map_err(|e| io(&p, "write", &e))?;
    files.push(rel.to_string());
    Ok(())
}

/// Cover time: the agent's `cover_s`, else the scene's first hook overlay start, else 0.5 s.
pub fn cover_time(copy: &CopyFile, scene: Option<&zf_scene::Scene>) -> f64 {
    copy.cover_s
        .or_else(|| {
            scene?.overlays.iter().find_map(|o| match o {
                zf_scene::Overlay::Hook(h) => Some(h.start_s),
                _ => None,
            })
        })
        .unwrap_or(0.5)
}

fn extract_cover(video: &Path, at_s: f64, dest: &Path) -> Result<(), Vec<Issue>> {
    let ffmpeg = zf_export::find_ffmpeg().map_err(|i| vec![i])?;
    let o = std::process::Command::new(ffmpeg)
        .args(["-y", "-v", "error", "-ss"])
        .arg(format!("{at_s:.3}"))
        .arg("-i")
        .arg(video)
        .args(["-frames:v", "1"])
        .arg(dest)
        .output()
        .map_err(|e| io(dest, "run ffmpeg for", &e))?;
    if !o.status.success() || !dest.is_file() {
        return Err(vec![Issue::new(
            "package.cover_failed",
            dest.display().to_string(),
            format!(
                "ffmpeg could not extract the cover at {at_s:.2} s: {}",
                String::from_utf8_lossy(&o.stderr).trim()
            ),
            "set `cover_s` to a time inside the video",
        )]);
    }
    Ok(())
}

fn guard_out(out: &Path) -> Result<(), Vec<Issue>> {
    if !out.exists() {
        return Ok(());
    }
    let empty = std::fs::read_dir(out)
        .map_err(|e| io(out, "read", &e))?
        .next()
        .is_none();
    if empty {
        return Ok(());
    }
    let ours = std::fs::read_to_string(out.join("package.json"))
        .ok()
        .and_then(|t| serde_json::from_str::<serde_json::Value>(&t).ok())
        .is_some_and(|v| v["generator"] == GENERATOR);
    if ours {
        Ok(())
    } else {
        Err(vec![Issue::new(
            "package.out_not_empty",
            out.display().to_string(),
            format!(
                "{} is not empty and was not written by `zapframe package`",
                out.display()
            ),
            "pass an empty or new folder with --out, or move the files away",
        )])
    }
}

fn issue_json(i: &Issue) -> serde_json::Value {
    serde_json::json!({"code": i.code, "path": i.path, "message": i.message, "hint": i.hint})
}

/// Write the pack into `input.out`.
pub fn write(input: &PackInput<'_>) -> Outcome<Written> {
    let out = input.out;
    guard_out(out)?;
    std::fs::create_dir_all(out).map_err(|e| io(out, "create", &e))?;
    let cover_s = cover_time(input.copy, input.scene);
    let mut all_files = Vec::new();
    let mut nets = Vec::new();
    let mut net_json = Vec::new();

    for net in input.networks {
        let id = net.id;
        let nc = input.copy.networks.get(id).ok_or_else(|| {
            vec![Issue::new(
                "package.copy.missing_network",
                format!("/networks/{id}"),
                format!("the copy file has no texts for {}", net.name),
                "validate the copy before writing the pack",
            )]
        })?;
        let dir = out.join(id);
        std::fs::create_dir_all(&dir).map_err(|e| io(&dir, "create", &e))?;
        let mut files = Vec::new();
        for (lang, texts) in [("es", &nc.es), ("en", &nc.en)] {
            let Some(t) = texts else { continue };
            put(
                out,
                &format!("{id}/caption.{lang}.txt"),
                &format!("{}\n", copy::caption(t)),
                &mut files,
            )?;
            if net.title.is_some()
                && let Some(title) = &t.title
            {
                put(
                    out,
                    &format!("{id}/title.{lang}.txt"),
                    &format!("{title}\n"),
                    &mut files,
                )?;
            }
        }
        let md = strategy::render(&StrategyInput {
            network: net,
            ending: input.ending,
            call_to_action: input.call_to_action,
            duration_s: input.duration_s,
            cover_s,
            signals: input.signals,
        });
        put(out, &format!("{id}/strategy.md"), &md, &mut files)?;
        extract_cover(input.social, cover_s, &dir.join("cover.png"))?;
        files.push(format!("{id}/cover.png"));

        let prefix = format!("/networks/{id}");
        let warnings: Vec<_> = input
            .warnings
            .iter()
            .filter(|w| w.path.starts_with(&prefix))
            .map(issue_json)
            .collect();
        net_json.push(serde_json::json!({
            "id": id,
            "name": net.name,
            "files": files,
            "upload_url": net.upload_url,
            "upload_steps": net.upload_steps,
            "ai_label": net.ai_label,
            "warnings": warnings,
        }));
        all_files.extend(files.iter().cloned());
        nets.push(NetworkFiles {
            id: id.to_string(),
            files,
            upload_url: net.upload_url.to_string(),
        });
    }

    let measured = input.signals.measured_score;
    let agent = input.copy.hook.score;
    let combined = (measured + agent) / 2.0;
    let signals_json = serde_json::to_string_pretty(input.signals).expect("signals serialize");
    let report = format!(
        "# Hook report\n\n\
         ## Measured by zapframe (first 1.5 s)\n\n```json\n{signals_json}\n```\n\n\
         Measured score: {measured:.1}/10\n\n\
         ## Judged by the hook strategist\n\n\
         Score: {agent:.1}/10\n\n{}\n\n\
         ## Combined\n\n\
         Combined score = (measured + judged) / 2 = ({measured:.1} + {agent:.1}) / 2 = {combined:.1}/10\n",
        input.copy.hook.rationale
    );
    put(out, "hook-report.md", &report, &mut all_files)?;

    let abs = |p: &Path| {
        p.canonicalize()
            .unwrap_or_else(|_| p.to_path_buf())
            .display()
            .to_string()
    };
    let index = serde_json::json!({
        "generator": GENERATOR,
        "checked": CHECKED,
        "social_video": abs(input.social),
        "master_video": input.master.map(abs),
        "duration_s": input.duration_s,
        "cover_s": cover_s,
        "hook": {"measured": measured, "agent": agent, "combined": combined},
        "networks": net_json,
    });
    let mut text = serde_json::to_string_pretty(&index).expect("index serializes");
    text.push('\n');
    put(out, "package.json", &text, &mut all_files)?;

    Ok(Reported::clean(Written {
        out: out.to_path_buf(),
        networks: nets,
        files: all_files,
        cover_s,
        measured_score: measured,
        agent_score: agent,
        combined_score: combined,
    }))
}
