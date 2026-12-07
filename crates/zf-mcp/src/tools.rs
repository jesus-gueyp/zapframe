//! clap → MCP tool conversion and the reverse mapping from tool arguments to argv.

use clap::ArgAction;
use serde_json::{Map, Value, json};
use std::any::TypeId;
use zf_core::Issue;

/// JSON type of one argument value.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Kind {
    String,
    Integer,
    Number,
    Boolean,
}

impl Kind {
    fn json_type(self) -> &'static str {
        match self {
            Kind::String => "string",
            Kind::Integer => "integer",
            Kind::Number => "number",
            Kind::Boolean => "boolean",
        }
    }
}

/// One tool argument: a positional (`flag` is `None`) or an option.
#[derive(Debug, Clone, PartialEq)]
pub struct Param {
    /// Property name in the input schema (the clap arg id, `-` replaced by `_`).
    pub name: String,
    /// `--long` (or `-s` when the option has no long name); `None` for a positional.
    pub flag: Option<String>,
    /// Type of one value.
    pub kind: Kind,
    /// The option may repeat: the property is an array and the flag is repeated.
    pub multiple: bool,
    pub required: bool,
    pub description: Option<String>,
    pub default: Option<String>,
    /// Allowed values (value enums); empty when free.
    pub choices: Vec<String>,
}

/// One MCP tool built from a leaf subcommand.
#[derive(Debug, Clone, PartialEq)]
pub struct ToolDef {
    /// `<root>_<path joined by _>`, `-` replaced by `_`.
    pub name: String,
    pub description: String,
    /// Subcommand path below the root, e.g. `["sprite", "preview"]`.
    pub path: Vec<String>,
    /// Positionals first in index order, then options in declaration order.
    pub params: Vec<Param>,
}

/// Build one tool per leaf subcommand of `root`. `exclude` holds subcommand paths joined by a
/// space (`"mcp"`, `"sprite preview"`); an excluded path drops its whole subtree. Global args,
/// `help`, `version` and hidden args or commands are skipped.
pub fn tools_from_clap(root: &clap::Command, exclude: &[&str]) -> Vec<ToolDef> {
    let mut root = root.clone();
    root.build();
    let mut out = Vec::new();
    for sub in root.get_subcommands() {
        walk(root.get_name(), sub, &mut Vec::new(), exclude, &mut out);
    }
    out
}

fn walk(
    root: &str,
    cmd: &clap::Command,
    path: &mut Vec<String>,
    exclude: &[&str],
    out: &mut Vec<ToolDef>,
) {
    if cmd.get_name() == "help" || cmd.is_hide_set() {
        return;
    }
    path.push(cmd.get_name().to_string());
    if !exclude.contains(&path.join(" ").as_str()) {
        let subs: Vec<_> = cmd.get_subcommands().collect();
        if subs.is_empty() {
            out.push(tool(root, cmd, path));
        } else {
            for sub in subs {
                walk(root, sub, path, exclude, out);
            }
        }
    }
    path.pop();
}

fn tool(root: &str, cmd: &clap::Command, path: &[String]) -> ToolDef {
    let name = std::iter::once(root.to_string())
        .chain(path.iter().cloned())
        .collect::<Vec<_>>()
        .join("_")
        .replace('-', "_");
    let description = cmd
        .get_long_about()
        .or(cmd.get_about())
        .map(|s| s.to_string())
        .unwrap_or_default();
    let mut positionals: Vec<&clap::Arg> = cmd.get_positionals().collect();
    positionals.sort_by_key(|a| a.get_index().unwrap_or(usize::MAX));
    let options = cmd
        .get_arguments()
        .filter(|a| !a.is_positional())
        .filter(|a| !a.is_global_set() && !a.is_hide_set())
        .filter(|a| !matches!(a.get_id().as_str(), "help" | "version" | "json"))
        .filter(|a| {
            !matches!(
                a.get_action(),
                ArgAction::Help | ArgAction::HelpShort | ArgAction::HelpLong | ArgAction::Version
            )
        });
    let params = positionals
        .into_iter()
        .filter(|a| !a.is_hide_set())
        .chain(options)
        .map(param)
        .collect();
    ToolDef {
        name,
        description,
        path: path.to_vec(),
        params,
    }
}

fn param(arg: &clap::Arg) -> Param {
    let flag = if arg.is_positional() {
        None
    } else if let Some(long) = arg.get_long() {
        Some(format!("--{long}"))
    } else {
        arg.get_short().map(|s| format!("-{s}"))
    };
    let is_bool = matches!(arg.get_action(), ArgAction::SetTrue | ArgAction::SetFalse);
    let is_count = matches!(arg.get_action(), ArgAction::Count);
    let multiple = matches!(arg.get_action(), ArgAction::Append)
        || arg.get_num_args().is_some_and(|n| n.max_values() > 1);
    let kind = if is_bool {
        Kind::Boolean
    } else if is_count {
        Kind::Integer
    } else {
        numeric_kind(arg).unwrap_or(Kind::String)
    };
    let choices = if is_bool || is_count {
        Vec::new()
    } else {
        arg.get_possible_values()
            .iter()
            .filter(|v| !v.is_hide_set())
            .map(|v| v.get_name().to_string())
            .collect()
    };
    let default = if is_bool || is_count {
        None
    } else {
        arg.get_default_values()
            .first()
            .map(|v| v.to_string_lossy().into_owned())
    };
    Param {
        name: arg.get_id().as_str().replace('-', "_"),
        flag,
        kind,
        multiple: multiple && !is_bool && !is_count,
        required: arg.is_required_set(),
        description: arg
            .get_long_help()
            .or(arg.get_help())
            .map(|s| s.to_string()),
        default,
        choices,
    }
}

fn numeric_kind(arg: &clap::Arg) -> Option<Kind> {
    let id = arg.get_value_parser().type_id();
    let ints = [
        TypeId::of::<u8>(),
        TypeId::of::<u16>(),
        TypeId::of::<u32>(),
        TypeId::of::<u64>(),
        TypeId::of::<usize>(),
        TypeId::of::<i8>(),
        TypeId::of::<i16>(),
        TypeId::of::<i32>(),
        TypeId::of::<i64>(),
        TypeId::of::<isize>(),
    ];
    if ints.iter().any(|t| id == *t) {
        Some(Kind::Integer)
    } else if id == TypeId::of::<f64>() || id == TypeId::of::<f32>() {
        Some(Kind::Number)
    } else {
        None
    }
}

impl Param {
    fn value_schema(&self) -> Value {
        let mut s = Map::new();
        s.insert("type".into(), json!(self.kind.json_type()));
        if !self.choices.is_empty() {
            s.insert("enum".into(), json!(self.choices));
        }
        Value::Object(s)
    }

    fn schema(&self) -> Value {
        let mut s = if self.multiple {
            let mut m = Map::new();
            m.insert("type".into(), json!("array"));
            m.insert("items".into(), self.value_schema());
            m
        } else {
            match self.value_schema() {
                Value::Object(m) => m,
                _ => unreachable!("value schema is an object"),
            }
        };
        if let Some(d) = &self.description {
            s.insert("description".into(), json!(d));
        }
        if let Some(d) = &self.default {
            let v = match self.kind {
                Kind::Integer => d.parse::<i64>().map(Value::from).ok(),
                Kind::Number => d.parse::<f64>().ok().map(Value::from),
                _ => None,
            }
            .unwrap_or_else(|| json!(d));
            s.insert("default".into(), if self.multiple { json!([v]) } else { v });
        }
        Value::Object(s)
    }

    /// Render one JSON value as a CLI string, checking its type.
    fn value_arg(&self, v: &Value) -> Result<String, String> {
        let s = match (self.kind, v) {
            (Kind::String, Value::String(s)) => s.clone(),
            (Kind::String, Value::Number(n)) => n.to_string(),
            (Kind::String, Value::Bool(b)) => b.to_string(),
            (Kind::Integer, Value::Number(n)) if n.is_i64() || n.is_u64() => n.to_string(),
            (Kind::Number, Value::Number(n)) => n.to_string(),
            (Kind::Integer | Kind::Number, Value::String(s)) if s.parse::<f64>().is_ok() => {
                s.clone()
            }
            (k, other) => {
                return Err(format!(
                    "`{}` must be {}, got {other}",
                    self.name,
                    k.json_type()
                ));
            }
        };
        if !self.choices.is_empty() && !self.choices.contains(&s) {
            return Err(format!(
                "`{}` must be one of {}, got `{s}`",
                self.name,
                self.choices.join(", ")
            ));
        }
        Ok(s)
    }
}

impl ToolDef {
    /// JSON Schema (an object) of the tool arguments.
    pub fn input_schema(&self) -> Map<String, Value> {
        let properties: Map<String, Value> = self
            .params
            .iter()
            .map(|p| (p.name.clone(), p.schema()))
            .collect();
        let required: Vec<&str> = self
            .params
            .iter()
            .filter(|p| p.required)
            .map(|p| p.name.as_str())
            .collect();
        let mut s = Map::new();
        s.insert("type".into(), json!("object"));
        s.insert("properties".into(), Value::Object(properties));
        if !required.is_empty() {
            s.insert("required".into(), json!(required));
        }
        s.insert("additionalProperties".into(), json!(false));
        s
    }

    /// The argv after the root command: subcommand path, options as `--long=value` (repeated for
    /// arrays; booleans add the bare flag only when true), then `--` and the positionals in index
    /// order. `null` counts as absent. Errors are `mcp.invalid_params` issues.
    pub fn argv(&self, args: &Map<String, Value>) -> Result<Vec<String>, Issue> {
        let invalid = |path: &str, message: String| {
            let allowed: Vec<&str> = self.params.iter().map(|p| p.name.as_str()).collect();
            Issue::new(
                "mcp.invalid_params",
                path,
                message,
                format!(
                    "`{}` takes: {}",
                    self.name,
                    if allowed.is_empty() {
                        "no arguments".to_string()
                    } else {
                        allowed.join(", ")
                    }
                ),
            )
        };
        if let Some(unknown) = args
            .keys()
            .find(|k| !self.params.iter().any(|p| &p.name == *k))
        {
            return Err(invalid(
                &format!("/{unknown}"),
                format!("unknown argument `{unknown}` for `{}`", self.name),
            ));
        }
        let mut argv = self.path.clone();
        let mut positionals = Vec::new();
        let mut gap: Option<&str> = None;
        for p in &self.params {
            let path = format!("/{}", p.name);
            let value = args.get(&p.name).filter(|v| !v.is_null());
            let Some(value) = value else {
                if p.required {
                    return Err(invalid(&path, format!("missing required `{}`", p.name)));
                }
                if p.flag.is_none() {
                    gap.get_or_insert(&p.name);
                }
                continue;
            };
            let values: Vec<String> = if p.kind == Kind::Boolean && !p.multiple {
                match value {
                    Value::Bool(true) => vec![String::new()],
                    Value::Bool(false) => Vec::new(),
                    other => {
                        return Err(invalid(
                            &path,
                            format!("`{}` must be boolean, got {other}", p.name),
                        ));
                    }
                }
            } else {
                let items: Vec<&Value> = match (p.multiple, value) {
                    (true, Value::Array(a)) => a.iter().collect(),
                    (_, Value::Array(_)) => {
                        return Err(invalid(
                            &path,
                            format!("`{}` takes one value, not an array", p.name),
                        ));
                    }
                    (_, v) => vec![v],
                };
                items
                    .into_iter()
                    .map(|v| p.value_arg(v))
                    .collect::<Result<_, _>>()
                    .map_err(|m| invalid(&path, m))?
            };
            match &p.flag {
                Some(flag) => {
                    for v in values {
                        if p.kind == Kind::Boolean {
                            argv.push(flag.clone());
                        } else {
                            argv.push(format!("{flag}={v}"));
                        }
                    }
                }
                None => {
                    if let Some(missing) = gap {
                        return Err(invalid(
                            &path,
                            format!("`{}` needs `{missing}` to be given too", p.name),
                        ));
                    }
                    positionals.extend(values);
                }
            }
        }
        if !positionals.is_empty() {
            argv.push("--".into());
            argv.extend(positionals);
        }
        Ok(argv)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use clap::{Arg, Command, value_parser};

    fn synthetic() -> Command {
        Command::new("app")
            .arg(
                Arg::new("json")
                    .long("json")
                    .global(true)
                    .action(ArgAction::SetTrue),
            )
            .subcommand(Command::new("mcp").about("serve"))
            .subcommand(Command::new("hidden").hide(true))
            .subcommand(
                Command::new("group").about("a group").subcommand(
                    Command::new("do-it")
                        .about("short about")
                        .long_about("long about text")
                        .arg(Arg::new("input").help("the input file").required(true))
                        .arg(Arg::new("extra"))
                        .arg(
                            Arg::new("out")
                                .long("out")
                                .help("output dir")
                                .default_value("out"),
                        )
                        .arg(
                            Arg::new("keep_work")
                                .long("keep-work")
                                .action(ArgAction::SetTrue),
                        )
                        .arg(Arg::new("tag").long("tag").action(ArgAction::Append))
                        .arg(
                            Arg::new("mode")
                                .long("mode")
                                .value_parser(["fast", "slow"])
                                .default_value("fast"),
                        )
                        .arg(
                            Arg::new("fps")
                                .long("fps")
                                .value_parser(value_parser!(f64))
                                .default_value("12"),
                        )
                        .arg(
                            Arg::new("height")
                                .long("height")
                                .value_parser(value_parser!(usize))
                                .required(true),
                        ),
                ),
            )
            .subcommand(Command::new("plain").about("no args"))
    }

    fn do_it() -> ToolDef {
        tools_from_clap(&synthetic(), &["mcp"])
            .into_iter()
            .find(|t| t.name == "app_group_do_it")
            .expect("leaf tool")
    }

    fn obj(v: Value) -> Map<String, Value> {
        v.as_object().expect("object").clone()
    }

    #[test]
    fn walks_leaves_and_excludes() {
        let names: Vec<String> = tools_from_clap(&synthetic(), &["mcp"])
            .into_iter()
            .map(|t| t.name)
            .collect();
        assert_eq!(names, ["app_group_do_it", "app_plain"]);
    }

    #[test]
    fn schema_maps_every_arg_kind() {
        let t = do_it();
        assert_eq!(t.description, "long about text");
        assert_eq!(t.path, ["group", "do-it"]);
        let s = Value::Object(t.input_schema());
        assert_eq!(
            s,
            json!({
                "type": "object",
                "additionalProperties": false,
                "required": ["input", "height"],
                "properties": {
                    "input": {"type": "string", "description": "the input file"},
                    "extra": {"type": "string"},
                    "out": {"type": "string", "description": "output dir", "default": "out"},
                    "keep_work": {"type": "boolean"},
                    "tag": {"type": "array", "items": {"type": "string"}},
                    "mode": {"type": "string", "enum": ["fast", "slow"], "default": "fast"},
                    "fps": {"type": "number", "default": 12.0},
                    "height": {"type": "integer"}
                }
            })
        );
    }

    #[test]
    fn json_global_and_help_are_not_params() {
        let t = do_it();
        assert!(
            t.params
                .iter()
                .all(|p| !matches!(p.name.as_str(), "json" | "help" | "version"))
        );
    }

    #[test]
    fn argv_round_trip() {
        let t = do_it();
        let argv = t
            .argv(&obj(json!({
                "input": "a.json",
                "extra": "-weird",
                "keep_work": true,
                "tag": ["x", "y"],
                "mode": "slow",
                "fps": 24.5,
                "height": 48
            })))
            .expect("argv");
        assert_eq!(
            argv,
            [
                "group",
                "do-it",
                "--keep-work",
                "--tag=x",
                "--tag=y",
                "--mode=slow",
                "--fps=24.5",
                "--height=48",
                "--",
                "a.json",
                "-weird"
            ]
        );
        // The argv parses back through clap to the same values.
        let mut full = vec!["app".to_string()];
        full.extend(argv);
        let m = synthetic().try_get_matches_from(full).expect("clap parses");
        let (_, m) = m.subcommand().expect("group");
        let (_, m) = m.subcommand().expect("do-it");
        assert_eq!(m.get_one::<String>("input").unwrap(), "a.json");
        assert_eq!(m.get_one::<String>("extra").unwrap(), "-weird");
        assert!(m.get_flag("keep_work"));
        let tags: Vec<&String> = m.get_many::<String>("tag").unwrap().collect();
        assert_eq!(tags, ["x", "y"]);
        assert_eq!(*m.get_one::<f64>("fps").unwrap(), 24.5);
        assert_eq!(*m.get_one::<usize>("height").unwrap(), 48);
    }

    #[test]
    fn false_bool_and_null_are_omitted() {
        let t = do_it();
        let argv = t
            .argv(&obj(
                json!({"input": "a", "height": 1, "keep_work": false, "extra": null}),
            ))
            .expect("argv");
        assert_eq!(argv, ["group", "do-it", "--height=1", "--", "a"]);
    }

    #[test]
    fn unknown_property_names_allowed_ones() {
        let e = do_it()
            .argv(&obj(json!({"input": "a", "height": 1, "bogus": 1})))
            .expect_err("unknown");
        assert_eq!(e.code, "mcp.invalid_params");
        assert_eq!(e.path, "/bogus");
        assert!(e.message.contains("bogus"), "{}", e.message);
        assert_eq!(
            e.hint,
            "`app_group_do_it` takes: input, extra, out, keep_work, tag, mode, fps, height"
        );
    }

    #[test]
    fn type_and_enum_and_required_errors() {
        let t = do_it();
        let e = t
            .argv(&obj(json!({"input": "a", "height": "tall"})))
            .expect_err("type");
        assert_eq!(e.path, "/height");
        let e = t
            .argv(&obj(json!({"input": "a", "height": 1, "mode": "medium"})))
            .expect_err("enum");
        assert!(e.message.contains("fast, slow"), "{}", e.message);
        let e = t.argv(&obj(json!({"height": 1}))).expect_err("required");
        assert_eq!(e.path, "/input");
        let e = t
            .argv(&obj(json!({"input": "a", "height": 1, "keep_work": "yes"})))
            .expect_err("bool");
        assert_eq!(e.path, "/keep_work");
    }
}
