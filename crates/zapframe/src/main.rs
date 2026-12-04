//! zapframe CLI. Every subcommand prints a `zf_core::Envelope` with `--json`, or a short human
//! summary without it. Exit codes: 0 ok, 1 the command reported errors, 2 usage error (clap).

use clap::{Parser, Subcommand, ValueEnum};
use serde::Serialize;
use std::path::PathBuf;
use std::process::ExitCode;
use zf_core::{Envelope, Issue};

#[derive(Parser)]
#[command(
    name = "zapframe",
    version,
    about = "Turn a human message into a vertical pixel-art video"
)]
struct Cli {
    /// Print the machine-readable result envelope instead of human text.
    #[arg(long, global = true)]
    json: bool,
    #[command(subcommand)]
    command: Command,
}

#[derive(Subcommand)]
enum Command {
    /// Check every external dependency (Node, HyperFrames, ffmpeg, Python/uv, earshot, GPU).
    Doctor,
    /// Print the JSON Schema of a zapframe format.
    Schema {
        #[arg(value_enum)]
        name: SchemaName,
    },
    /// Validate a scene file.
    Validate { scene: PathBuf },
    /// Create a project (`.zapframe/project.json`) in a directory; reopening is idempotent.
    Init {
        #[arg(default_value = ".")]
        dir: PathBuf,
        /// Project name; defaults to the directory name.
        #[arg(long)]
        name: Option<String>,
    },
}

#[derive(Clone, Copy, ValueEnum)]
enum SchemaName {
    Scene,
    Project,
    Doctor,
    Envelope,
}

fn emit<T: Serialize>(json: bool, env: &Envelope<T>, human: impl FnOnce(&T) -> String) -> ExitCode {
    if json {
        println!(
            "{}",
            serde_json::to_string(env).expect("envelope serializes")
        );
    } else {
        if let Some(data) = &env.data {
            let text = human(data);
            if !text.is_empty() {
                println!("{text}");
            }
        }
        for w in &env.warnings {
            eprintln!(
                "warning [{}] {} {}\n  hint: {}",
                w.code, w.path, w.message, w.hint
            );
        }
        for e in &env.errors {
            eprintln!(
                "error [{}] {} {}\n  hint: {}",
                e.code, e.path, e.message, e.hint
            );
        }
    }
    if env.ok {
        ExitCode::SUCCESS
    } else {
        ExitCode::from(1)
    }
}

/// Report a clap parse failure. Help and version print as clap does (exit 0); with `--json` any
/// other failure becomes an envelope on stdout, otherwise clap's own text goes to stderr. Exit 2.
fn usage_error(e: &clap::Error) -> ExitCode {
    use clap::error::ErrorKind;
    if matches!(e.kind(), ErrorKind::DisplayHelp | ErrorKind::DisplayVersion) {
        let _ = e.print();
        return ExitCode::SUCCESS;
    }
    if std::env::args_os().any(|a| a == "--json") {
        let rendered = e.to_string();
        let message = rendered
            .lines()
            .next()
            .unwrap_or_default()
            .trim_start_matches("error: ")
            .to_string();
        let env = Envelope::<serde_json::Value> {
            ok: false,
            data: None,
            errors: vec![Issue::new(
                "cli.usage",
                "",
                message,
                "run `zapframe --help` for valid commands and flags",
            )],
            warnings: Vec::new(),
        };
        println!(
            "{}",
            serde_json::to_string(&env).expect("envelope serializes")
        );
        return ExitCode::from(2);
    }
    let _ = e.print();
    ExitCode::from(2)
}

fn main() -> ExitCode {
    let cli = match Cli::try_parse() {
        Ok(cli) => cli,
        Err(e) => return usage_error(&e),
    };
    match cli.command {
        Command::Doctor => {
            let report = zf_doctor::run();
            let env = Envelope::with_data(
                report.ok(),
                report.clone(),
                report.errors(),
                report.warnings(),
            );
            emit(cli.json, &env, |r| r.human())
        }
        Command::Schema { name } => {
            let schema = match name {
                SchemaName::Scene => zf_scene::schema(),
                SchemaName::Project => zf_project::schema(),
                SchemaName::Doctor => {
                    serde_json::to_value(schemars::schema_for!(zf_doctor::DoctorReport))
                        .expect("schema")
                }
                SchemaName::Envelope => {
                    serde_json::to_value(schemars::schema_for!(Envelope<serde_json::Value>))
                        .expect("schema")
                }
            };
            let env = Envelope::with_data(true, schema, Vec::<Issue>::new(), Vec::new());
            emit(cli.json, &env, |s| {
                serde_json::to_string_pretty(s).expect("schema serializes")
            })
        }
        Command::Validate { scene } => {
            let env = Envelope::from_outcome(zf_scene::load_and_validate(&scene));
            emit(cli.json, &env, |s| format!("valid scene: {}", s.name))
        }
        Command::Init { dir, name } => {
            let env = Envelope::from_outcome(zf_project::init(&dir, name.as_deref()));
            emit(cli.json, &env, |p| format!("project ready: {}", p.name))
        }
    }
}
