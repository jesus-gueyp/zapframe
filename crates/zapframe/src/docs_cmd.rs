//! `zapframe docs` and `zapframe examples`: the scene semantics guide and the example scenes,
//! shipped inside the binary so an agent working in any folder can read them.

use serde::Serialize;
use std::path::Path;
use zf_core::{Issue, Outcome, Reported};

const GUIDE: &str = include_str!("../../../docs/scene-semantics.md");

/// Example scenes: (name, what it shows, JSON).
const EXAMPLES: &[(&str, &str, &str)] = &[
    (
        "lake-drop",
        "Night lake: a drop, ripples, moon reflection, a seated figure, loop, ambient music",
        include_str!("../../../examples/scenes/north-star/lake-drop.json"),
    ),
    (
        "campfire-knight",
        "Knight by a campfire: fire, smoke, embers, fire-driven light, crackles, chiptune",
        include_str!("../../../examples/scenes/north-star/campfire-knight.json"),
    ),
    (
        "rain-window",
        "Rain on a window: glass, drops behind glass, bokeh city lights, rain bed",
        include_str!("../../../examples/scenes/north-star/rain-window.json"),
    ),
    (
        "m1-skeleton",
        "The smallest full scene: palette, light, hook text, 10 s",
        include_str!("../../../examples/scenes/m1-skeleton.json"),
    ),
    (
        "walking",
        "A library character: walk cycle over a scrolling street, stop, drink",
        include_str!("../../../examples/scenes/test/walking.json"),
    ),
    (
        "cat-rig",
        "A rigged sprite: bones, sway, follow-through, ear twitch, breathing",
        include_str!("../../../examples/scenes/test/cat-rig.json"),
    ),
    (
        "sprite-dsl",
        "Hand-drawn sprites in the DSL (palette grids, anchors, materials)",
        include_str!("../../../examples/scenes/test/sprite-dsl.json"),
    ),
    (
        "fire-embers-flag",
        "Fire, embers and a cloth flag in the wind",
        include_str!("../../../examples/scenes/test/fire-embers-flag.json"),
    ),
    (
        "painterly",
        "A full-screen painted backdrop from DSL fills (dithered sky, lit shapes, textured ground) and a rigged character",
        include_str!("../../../examples/scenes/test/painterly.json"),
    ),
    (
        "scene-cut",
        "Two settings with their own lights: a campfire night dissolves into a dawn meadow, fades",
        include_str!("../../../examples/scenes/test/scene-cut.json"),
    ),
];

/// One `##` section of the guide.
#[derive(Debug, Clone, Serialize)]
pub struct Topic {
    /// Lowercase, hyphenated title: what `zapframe docs <topic>` takes.
    pub topic: String,
    pub title: String,
    /// `###` subsection titles.
    pub subsections: Vec<String>,
}

#[derive(Debug, Clone, Serialize)]
pub struct Docs {
    /// Every topic (always present).
    pub topics: Vec<Topic>,
    /// The asked topic's markdown, with its subsections.
    pub topic: Option<String>,
    pub text: Option<String>,
}

fn slug(title: &str) -> String {
    let mut s = String::new();
    for c in title.to_lowercase().chars() {
        if c.is_alphanumeric() {
            s.push(c);
        } else if !s.ends_with('-') && !s.is_empty() {
            s.push('-');
        }
    }
    s.trim_end_matches('-').to_string()
}

/// The guide's `##` sections, with their markdown.
fn sections() -> Vec<(Topic, String)> {
    let mut out: Vec<(Topic, String)> = Vec::new();
    for line in GUIDE.lines() {
        if let Some(title) = line.strip_prefix("## ") {
            out.push((
                Topic {
                    topic: slug(title),
                    title: title.trim().to_string(),
                    subsections: Vec::new(),
                },
                String::new(),
            ));
        }
        if let Some((topic, text)) = out.last_mut() {
            if let Some(sub) = line.strip_prefix("### ") {
                topic.subsections.push(sub.trim().to_string());
            }
            text.push_str(line);
            text.push('\n');
        }
    }
    out
}

pub fn docs(topic: Option<&str>) -> Outcome<Docs> {
    let all = sections();
    let topics: Vec<Topic> = all.iter().map(|(t, _)| t.clone()).collect();
    let Some(want) = topic else {
        return Ok(Reported::clean(Docs {
            topics,
            topic: None,
            text: None,
        }));
    };
    let want = slug(want);
    // An exact topic, else the first topic or subsection whose slug contains the word.
    let found = all.iter().find(|(t, _)| t.topic == want).or_else(|| {
        all.iter().find(|(t, _)| {
            t.topic.contains(&want) || t.subsections.iter().any(|s| slug(s).contains(&want))
        })
    });
    match found {
        Some((t, text)) => Ok(Reported::clean(Docs {
            topics,
            topic: Some(t.topic.clone()),
            text: Some(text.clone()),
        })),
        None => Err(vec![Issue::new(
            "docs.unknown_topic",
            "",
            format!("no guide topic matches \"{want}\""),
            format!(
                "run `zapframe docs` for the list; topics: {}",
                topics
                    .iter()
                    .map(|t| t.topic.as_str())
                    .collect::<Vec<_>>()
                    .join(", ")
            ),
        )]),
    }
}

pub fn human_docs(d: &Docs) -> String {
    match &d.text {
        Some(t) => t.trim_end().to_string(),
        None => {
            let mut s = String::from("scene guide topics (`zapframe docs <topic>`):\n");
            for t in &d.topics {
                s.push_str(&format!("  {:<22} {}\n", t.topic, t.title));
            }
            s.trim_end().to_string()
        }
    }
}

#[derive(Debug, Clone, Serialize)]
pub struct Example {
    pub name: String,
    pub about: String,
}

#[derive(Debug, Clone, Serialize)]
pub struct Examples {
    pub examples: Vec<Example>,
    /// Where the asked example was written.
    pub written: Option<String>,
}

pub fn examples(name: Option<&str>, out: Option<&Path>) -> Outcome<Examples> {
    let list: Vec<Example> = EXAMPLES
        .iter()
        .map(|(n, a, _)| Example {
            name: n.to_string(),
            about: a.to_string(),
        })
        .collect();
    let Some(name) = name else {
        return Ok(Reported::clean(Examples {
            examples: list,
            written: None,
        }));
    };
    let Some((n, _, json)) = EXAMPLES.iter().find(|(n, _, _)| *n == name) else {
        return Err(vec![Issue::new(
            "examples.unknown",
            "",
            format!("no example named \"{name}\""),
            format!(
                "one of: {}",
                EXAMPLES
                    .iter()
                    .map(|(n, _, _)| *n)
                    .collect::<Vec<_>>()
                    .join(", ")
            ),
        )]);
    };
    let path = out
        .map(Path::to_path_buf)
        .unwrap_or_else(|| Path::new(&format!("{n}.json")).to_path_buf());
    if path.symlink_metadata().is_ok() {
        return Err(vec![exists(&path)]);
    }
    if let Some(dir) = path.parent().filter(|d| !d.as_os_str().is_empty()) {
        std::fs::create_dir_all(dir).map_err(|e| {
            vec![Issue::new(
                "examples.io",
                dir.display().to_string(),
                e.to_string(),
                "check the directory is writable",
            )]
        })?;
    }
    // `create_new` refuses an existing file or symlink, without a check-then-write race.
    let file = std::fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(&path);
    let mut file = match file {
        Ok(f) => f,
        Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => {
            return Err(vec![exists(&path)]);
        }
        Err(e) => {
            return Err(vec![Issue::new(
                "examples.io",
                path.display().to_string(),
                e.to_string(),
                "check the directory is writable",
            )]);
        }
    };
    std::io::Write::write_all(&mut file, json.as_bytes()).map_err(|e| {
        vec![Issue::new(
            "examples.io",
            path.display().to_string(),
            e.to_string(),
            "check the directory is writable",
        )]
    })?;
    Ok(Reported::clean(Examples {
        examples: list,
        written: Some(path.display().to_string()),
    }))
}

fn exists(path: &Path) -> Issue {
    Issue::new(
        "examples.exists",
        path.display().to_string(),
        "the output file already exists".to_string(),
        "pass another --out path; zapframe never overwrites a scene",
    )
}

pub fn human_examples(e: &Examples) -> String {
    match &e.written {
        Some(p) => format!("wrote {p}"),
        None => {
            let mut s = String::from("example scenes (`zapframe examples <name> --out x.json`):\n");
            for x in &e.examples {
                s.push_str(&format!("  {:<18} {}\n", x.name, x.about));
            }
            s.trim_end().to_string()
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_example_is_a_valid_scene() {
        for (name, _, json) in EXAMPLES {
            let r = zf_scene::parse_str(json);
            assert!(r.is_ok(), "{name}: {:?}", r.err());
        }
    }

    #[test]
    fn topics_resolve_exactly_and_by_word() {
        let all = docs(None).unwrap().data;
        assert!(all.topics.iter().any(|t| t.topic == "audio"));
        assert!(all.topics.iter().any(|t| t.topic == "sprite-dsl"));
        let a = docs(Some("Audio")).unwrap().data;
        assert!(a.text.unwrap().starts_with("## Audio"));
        // A subsection word finds its section.
        let s = docs(Some("safe zones")).unwrap().data;
        assert_eq!(s.topic.as_deref(), Some("overlays-and-the-draft-preview"));
        assert_eq!(
            docs(Some("nope-nothing")).unwrap_err()[0].code,
            "docs.unknown_topic"
        );
    }

    #[test]
    fn writes_an_example_once() {
        let dir = tempfile::tempdir().unwrap();
        let p = dir.path().join("a/lake.json");
        let e = examples(Some("lake-drop"), Some(&p)).unwrap().data;
        assert_eq!(e.written.as_deref(), Some(p.display().to_string().as_str()));
        assert_eq!(
            examples(Some("lake-drop"), Some(&p)).unwrap_err()[0].code,
            "examples.exists"
        );
        assert_eq!(
            examples(Some("x"), None).unwrap_err()[0].code,
            "examples.unknown"
        );
    }
}
