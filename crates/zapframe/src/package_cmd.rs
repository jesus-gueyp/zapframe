//! `zapframe package`: validate the agent's texts and write the per-network social pack.

use serde::Serialize;
use std::path::{Path, PathBuf};
use zf_core::{Issue, Outcome, Reported};
use zf_social::networks;
use zf_social::pack::{self, NetworkFiles, PackInput};

pub struct PackageArgs<'a> {
    pub dir: &'a Path,
    pub copy: &'a Path,
    pub networks: &'a [String],
    pub out: Option<&'a Path>,
}

#[derive(Debug, Serialize)]
pub struct PackageReport {
    pub out: PathBuf,
    pub networks: Vec<NetworkFiles>,
    pub measured_score: f32,
    pub agent_score: f32,
    pub combined_score: f32,
    pub cover_s: f64,
    /// Every file written, relative to `out`.
    pub files: Vec<String>,
}

fn one(code: &str, path: &Path, msg: String, hint: &str) -> Vec<Issue> {
    vec![Issue::new(code, path.display().to_string(), msg, hint)]
}

pub fn package(a: PackageArgs<'_>) -> Outcome<PackageReport> {
    let project = zf_project::load(a.dir)?.data;
    let rel = project.scene.as_deref().ok_or_else(|| {
        one(
            "package.scene_missing",
            a.dir,
            "the project has no scene yet".into(),
            "write the scene and run `zapframe project scene <file>` first",
        )
    })?;
    let scene_path = a.dir.join(rel);
    let text = std::fs::read_to_string(&scene_path).map_err(|e| {
        one(
            "package.scene_missing",
            &scene_path,
            format!("cannot read the scene {}: {e}", scene_path.display()),
            "check the project's scene path",
        )
    })?;
    let scene = zf_scene::parse_str(&text)?.data;
    let duration_s = scene.canvas.duration_s;

    let out_dir = a.dir.join("out");
    let social = out_dir.join(format!("{}-social.mp4", scene.name));
    let master = out_dir.join(format!("{}-master.mp4", scene.name));
    if !social.is_file() {
        return Err(one(
            "package.video_missing",
            &social,
            format!("the social video {} does not exist", social.display()),
            "run `zapframe render scene.json --profile social --out out`",
        ));
    }
    let mut warnings = Vec::new();
    let master = if master.is_file() {
        Some(master)
    } else {
        warnings.push(Issue::new(
            "package.master_missing",
            master.display().to_string(),
            "the master video was not found; the pack lists only the social video",
            "run `zapframe render scene.json --profile master --out out` if you want it listed",
        ));
        None
    };

    let copy = zf_social::copy::load(a.copy)?.data;
    let mut ids: Vec<String> = Vec::new();
    let wanted: Vec<String> = if a.networks.is_empty() {
        copy.networks.keys().cloned().collect()
    } else {
        a.networks.to_vec()
    };
    for id in wanted {
        if !ids.contains(&id) {
            ids.push(id);
        }
    }
    let (errors, copy_warnings) = zf_social::copy::validate(&copy, &ids, duration_s);
    if !errors.is_empty() {
        return Err(errors);
    }
    warnings.extend(copy_warnings);

    let nets: Vec<&'static networks::Network> =
        ids.iter().filter_map(|i| networks::find(i)).collect();
    for n in &nets {
        if duration_s > f64::from(n.max_duration_s.value) {
            warnings.push(Issue::new(
                "package.network.duration",
                format!("/networks/{}", n.id),
                format!(
                    "the video lasts {duration_s:.0} s; {} allows {} s",
                    n.name, n.max_duration_s.value
                ),
                "shorten the scene or drop this network",
            ));
        }
    }

    let signals = match zf_social::hook::measure(&social, Some(&scene)) {
        Ok(r) => {
            warnings.extend(r.warnings);
            r.data
        }
        Err(e) => {
            let msg = e
                .iter()
                .map(|i| i.message.clone())
                .collect::<Vec<_>>()
                .join("; ");
            warnings.push(Issue::new(
                "package.hook_unmeasured",
                social.display().to_string(),
                format!("the hook could not be measured: {msg}"),
                "the pack uses the agent's hook score only; run `zapframe hook-report` to see why",
            ));
            zf_social::hook::HookSignals::default()
        }
    };

    let answer = |q: &str| {
        project
            .answers
            .iter()
            .find(|x| x.question == q)
            .map(|x| x.choice.as_str())
    };
    let out = a
        .out
        .map_or_else(|| out_dir.join("package"), Path::to_path_buf);
    let w = pack::write(&PackInput {
        social: &social,
        master: master.as_deref(),
        duration_s,
        scene: Some(&scene),
        networks: &nets,
        copy: &copy,
        signals: &signals,
        ending: answer("ending"),
        call_to_action: answer("call_to_action"),
        warnings: &warnings,
        out: &out,
    })?
    .data;
    Ok(Reported {
        data: PackageReport {
            out: w.out,
            networks: w.networks,
            measured_score: w.measured_score,
            agent_score: w.agent_score,
            combined_score: w.combined_score,
            cover_s: w.cover_s,
            files: w.files,
        },
        warnings,
    })
}

pub fn human(r: &PackageReport) -> String {
    let nets: Vec<&str> = r.networks.iter().map(|n| n.id.as_str()).collect();
    format!(
        "pack for {} in {} (hook {:.1}/10 combined, cover at {:.2} s)",
        nets.join(", "),
        r.out.display(),
        r.combined_score,
        r.cover_s
    )
}
