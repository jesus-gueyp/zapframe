//! The agent's copy file: per network and language, a description and hashtags (and a title for
//! YouTube), plus the hook judgment. zapframe validates it against `networks` (ADR 0001: no LLM
//! client here, the host agent writes the texts).

use crate::networks::{self, CHECKED, Limit, Network};
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use std::path::Path;
use zf_core::{Issue, Outcome, Reported};

/// Contents of the copy file.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct CopyFile {
    /// Texts per network id (`tiktok`, `instagram_reels`, `youtube_shorts`, `facebook_reels`).
    pub networks: BTreeMap<String, NetworkCopy>,
    /// The hook strategist's judgment of the opening.
    pub hook: HookJudgment,
    /// Cover frame time in seconds; default is the hook text's start.
    #[serde(default)]
    pub cover_s: Option<f64>,
}

/// Both languages of one network. Both are required; a missing one is reported by `package`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct NetworkCopy {
    /// Spanish texts.
    #[serde(default)]
    pub es: Option<Texts>,
    /// English texts.
    #[serde(default)]
    pub en: Option<Texts>,
}

/// The texts of one network in one language.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct Texts {
    /// Title; required for `youtube_shorts`, ignored elsewhere.
    #[serde(default)]
    pub title: Option<String>,
    /// Description without hashtags.
    pub description: String,
    /// Hashtags, each `#` followed by letters, digits or `_`.
    pub hashtags: Vec<String>,
}

/// The agent's hook score and why.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct HookJudgment {
    /// 0 to 10.
    pub score: f32,
    pub rationale: String,
}

/// JSON Schema of the copy file.
pub fn schema() -> serde_json::Value {
    serde_json::to_value(schemars::schema_for!(CopyFile)).expect("copy schema serializes")
}

/// Read and parse the copy file.
pub fn load(path: &Path) -> Outcome<CopyFile> {
    let text = std::fs::read_to_string(path).map_err(|e| {
        vec![Issue::new(
            "package.copy.read",
            "",
            format!("cannot read {}: {e}", path.display()),
            "pass the path of the copy JSON file (`zapframe schema copy` prints its format)",
        )]
    })?;
    let copy = serde_json::from_str(&text).map_err(|e| {
        vec![Issue::new(
            "package.copy.parse",
            format!("/line/{}/column/{}", e.line(), e.column()),
            format!("{}: {e}", path.display()),
            "fix the JSON so it matches `zapframe schema copy`",
        )]
    })?;
    Ok(Reported::clean(copy))
}

/// The caption: the description, a blank line, then the hashtags separated by spaces.
pub fn caption(t: &Texts) -> String {
    if t.hashtags.is_empty() {
        t.description.clone()
    } else {
        format!("{}\n\n{}", t.description, t.hashtags.join(" "))
    }
}

fn valid_hashtag(h: &str) -> bool {
    match h.strip_prefix('#') {
        Some(rest) => !rest.is_empty() && rest.chars().all(|c| c.is_alphanumeric() || c == '_'),
        None => false,
    }
}

/// Validate `copy` for the `ids` networks of a video lasting `duration_s`. Returns (errors, warnings).
pub fn validate(copy: &CopyFile, ids: &[String], duration_s: f64) -> (Vec<Issue>, Vec<Issue>) {
    let mut errors = Vec::new();
    let mut warnings = Vec::new();

    if !(0.0..=10.0).contains(&copy.hook.score) {
        errors.push(Issue::new(
            "package.copy.hook_score",
            "/hook/score",
            format!("hook score {} is outside 0-10", copy.hook.score),
            "give the hook a score from 0 to 10",
        ));
    }
    if let Some(c) = copy.cover_s
        && !(c >= 0.0 && c < duration_s)
    {
        errors.push(Issue::new(
            "package.copy.cover_out_of_range",
            "/cover_s",
            format!("cover_s {c} is outside the video (0 to {duration_s:.2} s)"),
            "pick a time inside the video, or remove cover_s to use the hook text's start",
        ));
    }

    for id in ids {
        let Some(net) = networks::find(id) else {
            errors.push(Issue::new(
                "package.network.unknown",
                format!("/networks/{id}"),
                format!("unknown network `{id}`"),
                format!("use one of: {}", networks::ids().join(", ")),
            ));
            continue;
        };
        let Some(nc) = copy.networks.get(id) else {
            errors.push(Issue::new(
                "package.copy.missing_network",
                format!("/networks/{id}"),
                format!("the copy file has no texts for {}", net.name),
                format!("add `networks.{id}` with `es` and `en` texts, or drop the network"),
            ));
            continue;
        };
        for (lang, texts) in [("es", &nc.es), ("en", &nc.en)] {
            let base = format!("/networks/{id}/{lang}");
            match texts {
                None => errors.push(Issue::new(
                    "package.copy.missing_language",
                    base,
                    format!("{} has no `{lang}` texts", net.name),
                    format!(
                        "add `{lang}` with a description and hashtags (both es and en are required)"
                    ),
                )),
                Some(t) => check_texts(net, t, &base, &mut errors, &mut warnings),
            }
        }
    }
    (errors, warnings)
}

fn over(limit: Limit, issue: Issue, errors: &mut Vec<Issue>, warnings: &mut Vec<Issue>) {
    if limit.verified {
        errors.push(issue);
    } else {
        let mut w = issue;
        w.hint = format!(
            "{}; this limit was checked on {CHECKED} from a secondary source, so it is a warning",
            w.hint
        );
        warnings.push(w);
    }
}

fn check_texts(
    net: &Network,
    t: &Texts,
    base: &str,
    errors: &mut Vec<Issue>,
    warnings: &mut Vec<Issue>,
) {
    if t.description.trim().is_empty() {
        errors.push(Issue::new(
            "package.copy.empty_description",
            format!("{base}/description"),
            "the description is empty",
            "write the description",
        ));
    }
    let len = caption(t).chars().count();
    if len > net.caption.value as usize {
        over(
            net.caption,
            Issue::new(
                "package.copy.too_long",
                base,
                format!(
                    "caption is {len} characters; {} allows {}",
                    net.name, net.caption.value
                ),
                format!(
                    "shorten the description or hashtags by {} characters",
                    len - net.caption.value as usize
                ),
            ),
            errors,
            warnings,
        );
    }
    if let Some(limit) = net.hashtags
        && t.hashtags.len() > limit.value as usize
    {
        over(
            limit,
            Issue::new(
                "package.copy.too_many_hashtags",
                format!("{base}/hashtags"),
                format!(
                    "{} hashtags; {} allows {}",
                    t.hashtags.len(),
                    net.name,
                    limit.value
                ),
                format!("keep at most {} hashtags", limit.value),
            ),
            errors,
            warnings,
        );
    }
    for (i, h) in t.hashtags.iter().enumerate() {
        if !valid_hashtag(h) {
            errors.push(Issue::new(
                "package.copy.hashtag_format",
                format!("{base}/hashtags/{i}"),
                format!("`{h}` is not a valid hashtag"),
                "use `#` followed by letters, digits or `_`, with no spaces (e.g. `#pixelart`)",
            ));
        }
    }
    if let Some(limit) = net.title {
        match t.title.as_deref().map(str::trim) {
            None | Some("") => errors.push(Issue::new(
                "package.copy.title_required",
                format!("{base}/title"),
                format!("{} needs a title", net.name),
                "add a `title`",
            )),
            Some(title) => {
                let n = title.chars().count();
                if n > limit.value as usize {
                    over(
                        limit,
                        Issue::new(
                            "package.copy.title_too_long",
                            format!("{base}/title"),
                            format!(
                                "title is {n} characters; {} allows {}",
                                net.name, limit.value
                            ),
                            format!("shorten the title to {} characters or fewer", limit.value),
                        ),
                        errors,
                        warnings,
                    );
                }
            }
        }
    }
    let d = t.description.to_lowercase();
    if d.contains("http://") || d.contains("https://") || d.contains("www.") {
        warnings.push(Issue::new(
            "package.copy.link",
            format!("{base}/description"),
            "links in captions are not clickable",
            "remove the link and put it in your profile",
        ));
    }
}
