//! Result envelope shared by every zapframe command and MCP tool.
//!
//! Every command returns `{ok, data, errors, warnings}`. Each issue carries a stable `code`,
//! a JSON-pointer-like `path` into the input, a human `message` and an actionable `hint`, so an
//! agent can correct its input without reading the source.

use schemars::JsonSchema;
use serde::Serialize;

/// One problem found while running a command.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, JsonSchema)]
pub struct Issue {
    /// Stable machine code, e.g. `scene.palette.invalid_hex`.
    pub code: String,
    /// Location in the input, e.g. `/palette/3`; empty when not tied to an input.
    pub path: String,
    pub message: String,
    /// What to change to fix it.
    pub hint: String,
}

impl Issue {
    pub fn new(
        code: impl Into<String>,
        path: impl Into<String>,
        message: impl Into<String>,
        hint: impl Into<String>,
    ) -> Self {
        Self {
            code: code.into(),
            path: path.into(),
            message: message.into(),
            hint: hint.into(),
        }
    }
}

/// `Ok` carries data (and possibly warnings); `Err` carries at least one error.
pub type Outcome<T> = Result<Reported<T>, Vec<Issue>>;

/// Data plus non-fatal warnings.
#[derive(Debug, Clone, PartialEq)]
pub struct Reported<T> {
    pub data: T,
    pub warnings: Vec<Issue>,
}

impl<T> Reported<T> {
    pub fn clean(data: T) -> Self {
        Self {
            data,
            warnings: Vec::new(),
        }
    }
}

/// The JSON shape every command prints with `--json`.
#[derive(Debug, Clone, Serialize, JsonSchema)]
pub struct Envelope<T> {
    pub ok: bool,
    pub data: Option<T>,
    pub errors: Vec<Issue>,
    pub warnings: Vec<Issue>,
}

impl<T> Envelope<T> {
    pub fn from_outcome(outcome: Outcome<T>) -> Self {
        match outcome {
            Ok(r) => Self {
                ok: true,
                data: Some(r.data),
                errors: Vec::new(),
                warnings: r.warnings,
            },
            Err(errors) => Self {
                ok: false,
                data: None,
                errors,
                warnings: Vec::new(),
            },
        }
    }

    /// For reports that carry data even when they fail (e.g. `doctor`).
    pub fn with_data(ok: bool, data: T, errors: Vec<Issue>, warnings: Vec<Issue>) -> Self {
        Self {
            ok,
            data: Some(data),
            errors,
            warnings,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn envelope_serializes_contract_fields() {
        let env = Envelope::from_outcome(Err::<Reported<()>, _>(vec![Issue::new(
            "a.b", "/x", "bad", "fix",
        )]));
        let v = serde_json::to_value(&env).unwrap();
        assert_eq!(v["ok"], false);
        assert!(v["data"].is_null());
        assert_eq!(v["errors"][0]["code"], "a.b");
        assert_eq!(v["warnings"].as_array().unwrap().len(), 0);
    }
}
