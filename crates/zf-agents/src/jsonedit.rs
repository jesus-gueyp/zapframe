//! Minimal-change edits to a JSON object file: set or remove one key at a nested path. Keys keep
//! their order and every untouched value keeps its exact text; only the objects on the edited path
//! are re-indented (two spaces).

use serde::de::{Deserialize, Deserializer, MapAccess, Visitor};
use serde_json::value::RawValue;

struct Entries(Vec<(String, Box<RawValue>)>);

impl<'de> Deserialize<'de> for Entries {
    fn deserialize<D: Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        struct V;
        impl<'de> Visitor<'de> for V {
            type Value = Entries;
            fn expecting(&self, f: &mut std::fmt::Formatter) -> std::fmt::Result {
                f.write_str("a JSON object")
            }
            fn visit_map<A: MapAccess<'de>>(self, mut m: A) -> Result<Entries, A::Error> {
                let mut v = Vec::new();
                while let Some((k, raw)) = m.next_entry::<String, Box<RawValue>>()? {
                    v.push((k, raw));
                }
                Ok(Entries(v))
            }
        }
        d.deserialize_map(V)
    }
}

fn entries(text: &str) -> Result<Vec<(String, String)>, String> {
    let text = if text.trim().is_empty() { "{}" } else { text };
    let e: Entries = serde_json::from_str(text).map_err(|e| e.to_string())?;
    Ok(e.0
        .into_iter()
        .map(|(k, v)| (k, v.get().to_string()))
        .collect())
}

fn emit(entries: &[(String, String)], depth: usize) -> String {
    if entries.is_empty() {
        return "{}".into();
    }
    let ind = "  ".repeat(depth + 1);
    let body: Vec<String> = entries
        .iter()
        .map(|(k, v)| format!("{ind}{}: {v}", serde_json::to_string(k).expect("key")))
        .collect();
    format!("{{\n{}\n{}}}", body.join(",\n"), "  ".repeat(depth))
}

fn pretty(v: &serde_json::Value, depth: usize) -> String {
    let s = serde_json::to_string_pretty(v).expect("value serializes");
    s.replace('\n', &format!("\n{}", "  ".repeat(depth + 1)))
}

fn set_in(
    text: &str,
    path: &[&str],
    key: &str,
    value: &serde_json::Value,
    depth: usize,
) -> Result<String, String> {
    let mut e = entries(text)?;
    let (target, new) = match path.split_first() {
        None => (key, pretty(value, depth)),
        Some((first, rest)) => {
            let child = e
                .iter()
                .find(|(k, _)| k == first)
                .map_or("{}", |(_, v)| v.as_str());
            let child = set_in(child, rest, key, value, depth + 1)
                .map_err(|m| format!("`{first}`: {m}"))?;
            (*first, child)
        }
    };
    match e.iter_mut().find(|(k, _)| k == target) {
        Some(slot) => slot.1 = new,
        None => e.push((target.to_string(), new)),
    }
    Ok(emit(&e, depth))
}

/// `text` with `path.key = value` (missing objects on `path` are created).
pub fn set(
    text: &str,
    path: &[&str],
    key: &str,
    value: &serde_json::Value,
) -> Result<String, String> {
    Ok(set_in(text, path, key, value, 0)? + "\n")
}

fn remove_in(text: &str, path: &[&str], key: &str, depth: usize) -> Result<Option<String>, String> {
    let mut e = entries(text)?;
    match path.split_first() {
        None => {
            let before = e.len();
            e.retain(|(k, _)| k != key);
            if e.len() == before {
                return Ok(None);
            }
        }
        Some((first, rest)) => {
            let Some(slot) = e.iter_mut().find(|(k, _)| k == first) else {
                return Ok(None);
            };
            match remove_in(&slot.1, rest, key, depth + 1) {
                Ok(Some(child)) => slot.1 = child,
                // Not an object on the path: nothing of ours there.
                Ok(None) | Err(_) => return Ok(None),
            }
        }
    }
    Ok(Some(emit(&e, depth)))
}

/// `text` without `path.key`, or `None` when it is not there.
pub fn remove(text: &str, path: &[&str], key: &str) -> Result<Option<String>, String> {
    entries(text)?;
    Ok(remove_in(text, path, key, 0)?.map(|s| s + "\n"))
}

/// The value at `path.key`, if any.
pub fn get(text: &str, path: &[&str], key: &str) -> Result<Option<serde_json::Value>, String> {
    let v: serde_json::Value = if text.trim().is_empty() {
        serde_json::json!({})
    } else {
        serde_json::from_str(text).map_err(|e| e.to_string())?
    };
    let mut cur = &v;
    for p in path {
        match cur.get(p) {
            Some(c) => cur = c,
            None => return Ok(None),
        }
    }
    Ok(cur.get(key).cloned())
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    const FOREIGN: &str = r#"{
  "$schema": "https://opencode.ai/config.json",
  "theme":   "dark",
  "mcp": {"servers": {"other": {"type": "remote", "url": "https://x"}}},
  "zeta": [1, 2,   3]
}"#;

    #[test]
    fn set_keeps_order_and_untouched_text() {
        let out = set(
            FOREIGN,
            &["mcp", "servers"],
            "zapframe",
            &json!({"type": "local"}),
        )
        .unwrap();
        let keys: Vec<_> = ["$schema", "theme", "mcp", "zeta"]
            .iter()
            .map(|k| out.find(&format!("\"{k}\"")).unwrap())
            .collect();
        assert!(keys.windows(2).all(|w| w[0] < w[1]), "{out}");
        assert!(out.contains("[1, 2,   3]"));
        assert!(out.contains(r#"{"type": "remote", "url": "https://x"}"#));
        let v: serde_json::Value = serde_json::from_str(&out).unwrap();
        assert_eq!(v["mcp"]["servers"]["zapframe"]["type"], "local");
        assert_eq!(v["theme"], "dark");
        // Idempotent and reversible.
        assert_eq!(
            set(
                &out,
                &["mcp", "servers"],
                "zapframe",
                &json!({"type": "local"})
            )
            .unwrap(),
            out
        );
        let back = remove(&out, &["mcp", "servers"], "zapframe")
            .unwrap()
            .unwrap();
        let v: serde_json::Value = serde_json::from_str(&back).unwrap();
        assert_eq!(
            v,
            serde_json::from_str::<serde_json::Value>(FOREIGN).unwrap()
        );
    }

    #[test]
    fn set_creates_missing_objects_and_handles_empty_text() {
        let out = set("", &["mcpServers"], "zapframe", &json!({"command": "zf"})).unwrap();
        assert_eq!(
            get(&out, &["mcpServers"], "zapframe").unwrap(),
            Some(json!({"command": "zf"}))
        );
    }

    #[test]
    fn remove_missing_is_none_and_invalid_is_error() {
        assert_eq!(
            remove(FOREIGN, &["mcp", "servers"], "zapframe").unwrap(),
            None
        );
        assert_eq!(remove(FOREIGN, &["nope"], "zapframe").unwrap(), None);
        assert!(set("[1]", &[], "a", &json!(1)).is_err());
        assert!(set("{oops", &[], "a", &json!(1)).is_err());
        assert!(set(r#"{"mcp": 3}"#, &["mcp"], "a", &json!(1)).is_err());
    }
}
