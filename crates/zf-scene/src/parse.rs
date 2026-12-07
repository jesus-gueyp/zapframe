//! JSON text to [`Scene`], with precise error paths and codes.

use crate::model::Scene;
use zf_core::{Issue, Outcome, Reported};

/// Parse scene JSON. Stops at the first parse error (syntax, type, missing or unknown field).
pub fn parse_str(text: &str) -> Outcome<Scene> {
    let mut de = serde_json::Deserializer::from_str(text);
    let result = serde_path_to_error::deserialize::<_, Scene>(&mut de)
        .map_err(|e| refine(text, &pointer(e.path()), e.inner()))
        .and_then(|scene| de.end().map(|()| scene).map_err(|e| convert("", &e)));
    result.map(Reported::clean).map_err(|issue| vec![issue])
}

/// serde loses the path inside internally tagged enums (layers, lights). When the error is inside
/// one, parse that element again as its concrete variant to recover the full path.
fn refine(text: &str, path: &str, err: &serde_json::Error) -> Issue {
    let fallback = || convert(path, err);
    let mut parts = path.split('/').skip(1);
    let (Some(list @ ("layers" | "lights" | "overlays")), Some(idx), None) =
        (parts.next(), parts.next(), parts.next())
    else {
        return fallback();
    };
    let Ok(idx) = idx.parse::<usize>() else {
        return fallback();
    };
    let Ok(root) = serde_json::from_str::<serde_json::Value>(text) else {
        return fallback();
    };
    let Some(mut elem) = root.get(list).and_then(|l| l.get(idx)).cloned() else {
        return fallback();
    };
    let Some(kind) = elem.as_object_mut().and_then(|o| o.remove("type")) else {
        return fallback();
    };
    let kind = kind.as_str().unwrap_or_default();
    macro_rules! variant {
        ($t:ty) => {
            match serde_path_to_error::deserialize::<_, $t>(elem.clone()) {
                Ok(_) => None,
                Err(e) => Some((pointer(e.path()), e.into_inner())),
            }
        };
    }
    use crate::model::*;
    let found = match (list, kind) {
        ("layers", "sky_gradient") => variant!(SkyGradient),
        ("layers", "stars") => variant!(Stars),
        ("layers", "disc") => variant!(Disc),
        ("layers", "silhouette") => variant!(Silhouette),
        ("layers", "water") => variant!(Water),
        ("layers", "rect") => variant!(Rect),
        ("layers", "sprite_instance") => variant!(SpriteInstance),
        ("layers", "particles") => variant!(Particles),
        ("layers", "fire") => variant!(Fire),
        ("layers", "cloth") => variant!(Cloth),
        ("lights", "ambient") => variant!(Ambient),
        ("lights", "directional") => variant!(Directional),
        ("lights", "point") => variant!(Point),
        ("overlays", "text") => variant!(TextOverlay),
        ("overlays", "hook") => variant!(HookOverlay),
        _ => None,
    };
    match found {
        Some((sub, inner)) => convert(&format!("{path}{sub}"), &inner),
        None => fallback(),
    }
}

/// JSON pointer of a serde path; enum variant segments are not part of the document.
fn pointer(path: &serde_path_to_error::Path) -> String {
    use serde_path_to_error::Segment;
    let mut out = String::new();
    for seg in path.iter() {
        match seg {
            Segment::Seq { index } => out.push_str(&format!("/{index}")),
            Segment::Map { key } => out.push_str(&format!("/{}", crate::validate::escape(key))),
            Segment::Enum { .. } | Segment::Unknown => {}
        }
    }
    out
}

/// Backtick-quoted words of a serde message, in order.
fn quoted(msg: &str) -> Vec<&str> {
    msg.split('`').skip(1).step_by(2).collect()
}

fn convert(path: &str, err: &serde_json::Error) -> Issue {
    use serde_json::error::Category;
    let full = err.to_string();
    let msg = full
        .rsplit_once(" at line ")
        .map_or(full.as_str(), |(m, _)| m)
        .to_string();
    let q = quoted(&msg);
    if matches!(err.classify(), Category::Syntax | Category::Eof) {
        return Issue::new(
            "scene.parse",
            "",
            full.clone(),
            format!(
                "Fix the JSON syntax at line {} column {} ({msg}); the file must be one valid JSON object.",
                err.line(),
                err.column()
            ),
        );
    }
    if msg.starts_with("unknown field `") {
        let field = q.first().copied().unwrap_or("");
        let allowed = &q[1.min(q.len())..];
        let path = join(path, field);
        let hint = if allowed.is_empty() {
            format!("Remove `{field}`; this object takes no fields.")
        } else {
            format!(
                "Remove `{field}` or rename it to an allowed field: {}.",
                allowed
                    .iter()
                    .map(|a| format!("`{a}`"))
                    .collect::<Vec<_>>()
                    .join(", ")
            )
        };
        return Issue::new("scene.unknown_field", path, msg.clone(), hint);
    }
    if msg.starts_with("missing field `") {
        let field = q.first().copied().unwrap_or("");
        return Issue::new(
            "scene.missing_field",
            join(path, field),
            msg.clone(),
            format!("Add the required field `{field}` (run `zapframe schema scene` for its type)."),
        );
    }
    if msg.starts_with("unknown variant `") {
        let allowed = &q[1.min(q.len())..];
        let list = allowed
            .iter()
            .map(|a| format!("`{a}`"))
            .collect::<Vec<_>>()
            .join(", ");
        // A plain enum field (`entrance`) names the field; a tagged element its `type`.
        let field = path.rsplit('/').next().unwrap_or("");
        if !field.is_empty() && field != "type" && field.parse::<usize>().is_err() {
            return Issue::new(
                "scene.unknown_value",
                path.to_string(),
                msg.clone(),
                format!("Set `{field}` to one of: {list}."),
            );
        }
        return Issue::new(
            "scene.unknown_type",
            join(path, "type"),
            msg.clone(),
            format!(
                "Set `type` to one of: {}.",
                allowed
                    .iter()
                    .map(|a| format!("`{a}`"))
                    .collect::<Vec<_>>()
                    .join(", ")
            ),
        );
    }
    let hint = if msg.contains("untagged enum Color") {
        "A colour is a palette index (non-negative integer) or a `#rrggbb` string.".to_string()
    } else {
        format!(
            "Change the value at `{}` to the type the schema expects ({msg}); run `zapframe schema scene`.",
            if path.is_empty() { "/" } else { path }
        )
    };
    Issue::new("scene.parse", path, msg, hint)
}

/// Append `field` to `path` unless the path already ends with it.
fn join(path: &str, field: &str) -> String {
    let esc = crate::validate::escape(field);
    if field.is_empty() || path.rsplit('/').next() == Some(esc.as_str()) {
        path.to_string()
    } else {
        format!("{path}/{esc}")
    }
}
