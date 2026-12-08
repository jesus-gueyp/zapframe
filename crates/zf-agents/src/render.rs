//! Template rendering and the per-runtime file renderers.

use crate::tiers::Tiers;
use crate::{Role, Runtime, SKILL_SOURCE, Tier, frontmatter, roles};
use std::path::{Path, PathBuf};

/// Whether the reader of a rendered text has zapframe's subagents.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Subagents {
    Yes,
    No,
    /// A file read by runtimes with and without subagents (`~/.agents/skills`).
    Maybe,
}

/// What a template renders to for one reader.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Flavor {
    pub name: &'static str,
    pub subagents: Subagents,
    pub question_ui: &'static str,
}

const QUESTION_TOOL: &str = "the AskUserQuestion tool";
const QUESTION_FALLBACK: &str = "your question tool if any, else numbered options in chat";

impl Flavor {
    pub fn of(rt: Runtime) -> Flavor {
        let (subagents, question_ui) = match rt {
            Runtime::Claude => (Subagents::Yes, QUESTION_TOOL),
            Runtime::Codex | Runtime::Opencode => (Subagents::Yes, QUESTION_FALLBACK),
            Runtime::Pi | Runtime::Generic => (Subagents::No, QUESTION_FALLBACK),
        };
        Flavor {
            name: rt.name(),
            subagents,
            question_ui,
        }
    }

    /// The `~/.agents/skills` reader: Codex (subagents) and Pi (none).
    pub const SHARED: Flavor = Flavor {
        name: "shared",
        subagents: Subagents::Maybe,
        question_ui: QUESTION_FALLBACK,
    };
}

/// Render `src` (see the crate docs for the template language).
pub fn render_template(src: &str, flavor: &Flavor) -> Result<String, String> {
    let mut out = String::with_capacity(src.len());
    let mut rest = src;
    while let Some(start) = rest.find("{{") {
        out.push_str(&rest[..start]);
        let after = &rest[start + 2..];
        let end = after.find("}}").ok_or_else(|| {
            format!(
                "unclosed `{{{{` near `{}`",
                rest[start..].lines().next().unwrap_or("")
            )
        })?;
        let inner = after[..end].trim();
        let (name, arg) = match inner.split_once(':') {
            Some((n, a)) => (n.trim(), Some(a.trim())),
            None => (inner, None),
        };
        out.push_str(&var(name, arg, flavor)?);
        rest = &after[end + 2..];
    }
    out.push_str(rest);
    Ok(out)
}

fn var(name: &str, arg: Option<&str>, f: &Flavor) -> Result<String, String> {
    match (name, arg) {
        ("question_ui", None) => Ok(f.question_ui.to_string()),
        ("runtime", None) => Ok(f.name.to_string()),
        ("delegate_or_subagent", Some(role)) => {
            if !roles().iter().any(|r| r.name == role) {
                return Err(format!(
                    "`{{{{delegate_or_subagent:{role}}}}}`: unknown role"
                ));
            }
            let sub = format!("use the `zapframe-{role}` subagent");
            let del = format!("run `zapframe delegate {role} \"<task>\"`");
            Ok(match f.subagents {
                Subagents::Yes => sub,
                Subagents::No => del,
                Subagents::Maybe => format!("{sub} if your runtime has one, else {del}"),
            })
        }
        _ => Err(format!(
            "unknown template variable `{{{{{name}{}}}}}`",
            arg.map(|a| format!(":{a}")).unwrap_or_default()
        )),
    }
}

/// A YAML scalar that survives any text (JSON strings are YAML double-quoted strings).
fn yaml(s: &str) -> String {
    serde_json::to_string(s).expect("string serializes")
}

/// One file a runtime install writes.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Planned {
    pub path: PathBuf,
    pub content: String,
}

/// The rendered orchestrator skill (frontmatter `name`, `description` + body).
pub fn skill(flavor: &Flavor) -> Result<String, String> {
    let (k, body) = frontmatter(SKILL_SOURCE)?;
    let name = k.get("name").ok_or("skill: missing `name`")?;
    let description = k.get("description").ok_or("skill: missing `description`")?;
    Ok(format!(
        "---\nname: {name}\ndescription: {}\n---\n{}",
        yaml(description),
        render_template(&body, flavor)?
    ))
}

/// The Claude Code subagent file `~/.claude/agents/zapframe-<role>.md`.
pub fn claude_agent(role: &Role, tiers: &Tiers) -> Result<String, String> {
    let mut fm = format!(
        "---\nname: {}\ndescription: {}\n",
        role.agent_name(),
        yaml(&role.description)
    );
    if let Some(tools) = &role.tools {
        fm.push_str(&format!("tools: {tools}\n"));
    }
    if let Some(m) = tiers.model(Runtime::Claude, role.tier) {
        fm.push_str(&format!("model: {m}\n"));
    }
    Ok(format!(
        "{fm}---\n{}",
        render_template(&role.body, &Flavor::of(Runtime::Claude))?
    ))
}

/// The Codex custom agent `~/.codex/agents/zapframe-<role>.toml`.
pub fn codex_agent(role: &Role, tiers: &Tiers) -> Result<String, String> {
    let mut doc = toml_edit::DocumentMut::new();
    doc["name"] = toml_edit::value(role.agent_name());
    doc["description"] = toml_edit::value(role.description.clone());
    if let Some(m) = tiers.model(Runtime::Codex, role.tier) {
        doc["model"] = toml_edit::value(m);
    }
    doc["model_reasoning_effort"] = toml_edit::value(Tiers::codex_effort(role.tier));
    doc["developer_instructions"] =
        toml_edit::value(render_template(&role.body, &Flavor::of(Runtime::Codex))?);
    Ok(doc.to_string())
}

/// The OpenCode agent `~/.config/opencode/agents/zapframe-<role>.md`.
pub fn opencode_agent(role: &Role, tiers: &Tiers) -> Result<String, String> {
    let mut fm = format!(
        "---\ndescription: {}\nmode: subagent\n",
        yaml(&role.description)
    );
    if let Some(m) = tiers.model(Runtime::Opencode, role.tier) {
        fm.push_str(&format!("model: {m}\n"));
    }
    Ok(format!(
        "{fm}---\n{}",
        render_template(&role.body, &Flavor::of(Runtime::Opencode))?
    ))
}

/// The generic `AGENTS.md` snippet (no frontmatter; delegate phrasing).
pub fn generic_agents_md() -> Result<String, String> {
    let (_, body) = frontmatter(SKILL_SOURCE)?;
    Ok(format!(
        "<!-- Written by `zapframe agents install --runtime generic`. -->\n{}",
        render_template(&body, &Flavor::of(Runtime::Generic))?
    ))
}

/// The role body sent to a headless run of `rt` by `zapframe delegate`.
pub fn role_prompt(role: &Role, rt: Runtime) -> Result<String, String> {
    render_template(&role.body, &Flavor::of(rt))
}

/// Every file installing `rt` writes under `home` (`generic_dir` for `generic`).
pub fn plan(
    rt: Runtime,
    home: &Path,
    tiers: &Tiers,
    generic_dir: Option<&Path>,
) -> Result<Vec<Planned>, String> {
    let mut out = Vec::new();
    let mut push = |path: PathBuf, content: String| out.push(Planned { path, content });
    let skill_dir = |base: &str| home.join(base).join("skills/zapframe/SKILL.md");
    match rt {
        Runtime::Claude => {
            push(skill_dir(".claude"), skill(&Flavor::of(rt))?);
            for r in roles() {
                let p = home.join(format!(".claude/agents/{}.md", r.agent_name()));
                push(p, claude_agent(&r, tiers)?);
            }
        }
        Runtime::Codex => {
            push(skill_dir(".agents"), skill(&Flavor::SHARED)?);
            for r in roles() {
                let p = home.join(format!(".codex/agents/{}.toml", r.agent_name()));
                push(p, codex_agent(&r, tiers)?);
            }
        }
        Runtime::Opencode => {
            push(skill_dir(".config/opencode"), skill(&Flavor::of(rt))?);
            for r in roles() {
                let p = home.join(format!(".config/opencode/agents/{}.md", r.agent_name()));
                push(p, opencode_agent(&r, tiers)?);
            }
        }
        Runtime::Pi => push(skill_dir(".agents"), skill(&Flavor::SHARED)?),
        Runtime::Generic => {
            if let Some(dir) = generic_dir {
                push(dir.join("AGENTS.md"), generic_agents_md()?);
            }
        }
    }
    Ok(out)
}

/// The tier a role runs at (`override_tier` wins).
pub fn effective_tier(role: &Role, override_tier: Option<Tier>) -> Tier {
    override_tier.unwrap_or(role.tier)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::frontmatter;

    fn tiers() -> Tiers {
        Tiers::default()
    }

    #[test]
    fn variables_render_per_flavor() {
        let src = "ask with {{question_ui}}; {{delegate_or_subagent:animator}} ({{runtime}})";
        assert_eq!(
            render_template(src, &Flavor::of(Runtime::Claude)).unwrap(),
            "ask with the AskUserQuestion tool; use the `zapframe-animator` subagent (claude)"
        );
        let pi = render_template(src, &Flavor::of(Runtime::Pi)).unwrap();
        assert!(pi.contains("numbered options in chat"));
        assert!(pi.contains("run `zapframe delegate animator \"<task>\"`"));
        let shared = render_template(src, &Flavor::SHARED).unwrap();
        assert!(shared.contains("subagent if your runtime has one, else run `zapframe delegate"));
    }

    #[test]
    fn template_errors() {
        let f = Flavor::of(Runtime::Claude);
        assert!(
            render_template("{{nope}}", &f)
                .unwrap_err()
                .contains("unknown")
        );
        assert!(render_template("{{delegate_or_subagent:ghost}}", &f).is_err());
        assert!(render_template("{{delegate_or_subagent}}", &f).is_err());
        assert!(
            render_template("{{question_ui", &f)
                .unwrap_err()
                .contains("unclosed")
        );
        assert_eq!(
            render_template("no vars { } }}", &f).unwrap(),
            "no vars { } }}"
        );
    }

    #[test]
    fn every_runtime_plan_renders_without_leftover_braces() {
        let home = Path::new("/h");
        for rt in Runtime::DETECTABLE {
            let files = plan(rt, home, &tiers(), None).unwrap();
            assert!(!files.is_empty());
            for f in &files {
                assert!(!f.content.contains("{{"), "{rt}: {}", f.path.display());
                assert!(f.path.starts_with(home));
            }
        }
        let g = plan(Runtime::Generic, home, &tiers(), Some(Path::new("/proj"))).unwrap();
        assert_eq!(g[0].path, Path::new("/proj/AGENTS.md"));
        assert!(g[0].content.contains("zapframe delegate"));
        assert!(
            plan(Runtime::Generic, home, &tiers(), None)
                .unwrap()
                .is_empty()
        );
    }

    #[test]
    fn claude_files_have_expected_frontmatter() {
        let files = plan(Runtime::Claude, Path::new("/h"), &tiers(), None).unwrap();
        assert_eq!(files.len(), 9);
        assert_eq!(
            files[0].path,
            Path::new("/h/.claude/skills/zapframe/SKILL.md")
        );
        let (k, _) = frontmatter(&files[0].content).unwrap();
        assert_eq!(k["name"], "zapframe");
        assert!(k["description"].starts_with('"'));
        let sprite = files
            .iter()
            .find(|f| f.path.ends_with("zapframe-sprite-artist.md"))
            .unwrap();
        let (k, body) = frontmatter(&sprite.content).unwrap();
        assert_eq!(k["name"], "zapframe-sprite-artist");
        assert_eq!(k["model"], "opus");
        assert!(k.contains_key("tools"));
        assert!(!body.is_empty());
        let qa = files
            .iter()
            .find(|f| f.path.ends_with("zapframe-qa-validator.md"))
            .unwrap();
        assert_eq!(frontmatter(&qa.content).unwrap().0["model"], "haiku");
    }

    #[test]
    fn codex_agent_is_valid_toml_with_effort() {
        let files = plan(Runtime::Codex, Path::new("/h"), &tiers(), None).unwrap();
        assert_eq!(
            files[0].path,
            Path::new("/h/.agents/skills/zapframe/SKILL.md")
        );
        let deep = files
            .iter()
            .find(|f| f.path == Path::new("/h/.codex/agents/zapframe-sprite-artist.toml"))
            .unwrap();
        let v: toml::Table = deep.content.parse().unwrap();
        assert_eq!(v["name"].as_str(), Some("zapframe-sprite-artist"));
        assert_eq!(v["model_reasoning_effort"].as_str(), Some("high"));
        assert!(v.get("model").is_none());
        assert!(!v["developer_instructions"].as_str().unwrap().is_empty());
        assert!(!v["description"].as_str().unwrap().is_empty());
    }

    #[test]
    fn opencode_agents_are_subagents_without_model_by_default() {
        let files = plan(Runtime::Opencode, Path::new("/h"), &tiers(), None).unwrap();
        let a = files
            .iter()
            .find(|f| {
                f.path
                    .ends_with(".config/opencode/agents/zapframe-analyst.md")
            })
            .unwrap();
        let (k, _) = frontmatter(&a.content).unwrap();
        assert_eq!(k["mode"], "subagent");
        assert!(!k.contains_key("model"));
        assert!(!k.contains_key("name"));
    }

    #[test]
    fn codex_and_pi_share_one_identical_skill() {
        let c = plan(Runtime::Codex, Path::new("/h"), &tiers(), None).unwrap();
        let p = plan(Runtime::Pi, Path::new("/h"), &tiers(), None).unwrap();
        assert_eq!(p.len(), 1);
        assert_eq!(c[0], p[0]);
    }
}
