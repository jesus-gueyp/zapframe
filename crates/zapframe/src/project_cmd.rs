//! `zapframe project …` and `zapframe questions`: the phase state machine, grilling answers and
//! review feedback of a video project (`.zapframe/project.json`).

use clap::{Args, Subcommand, ValueEnum};
use std::path::PathBuf;
use std::process::ExitCode;
use zf_core::{Envelope, Issue, Outcome, Reported};
use zf_project::Phase;
use zf_project::bank::{self, Bank, Block, I18n};
use zf_project::machine::{self, Status};

#[derive(Subcommand)]
pub enum ProjectCommand {
    /// Show the phase, allowed next phases, scene, answers and review state.
    Status {
        /// Project directory.
        #[arg(long, default_value = ".")]
        dir: PathBuf,
    },
    /// Move to another phase (one step forward; drafting->grilling, validating->building and
    /// package->done are also allowed).
    Advance {
        /// Target phase: intake, analysis, grilling, drafting, building, validating, review,
        /// export, package, publish or done.
        phase: String,
        /// Why the project moves (kept in the phase history).
        #[arg(long)]
        reason: Option<String>,
        #[arg(long, default_value = ".")]
        dir: PathBuf,
    },
    /// Record the answer to a grilling question (see `zapframe questions`).
    Answer {
        /// Question id.
        question: String,
        /// Option id, `other`, or the agent's option id for a dynamic question.
        choice: String,
        /// Free text: required for `other` and for dynamic questions.
        #[arg(long)]
        text: Option<String>,
        #[arg(long, default_value = ".")]
        dir: PathBuf,
    },
    /// Record review feedback and reopen the earliest touched phase.
    Feedback {
        /// The user's words.
        text: String,
        /// Phase the change touches (grilling, drafting, building, validating); repeatable.
        #[arg(long = "phase")]
        phases: Vec<String>,
        #[arg(long, default_value = ".")]
        dir: PathBuf,
    },
    /// The user approved the review: move to export.
    Approve {
        #[arg(long, default_value = ".")]
        dir: PathBuf,
    },
    /// Set the current scene file (must exist inside the project and validate).
    Scene {
        path: PathBuf,
        #[arg(long, default_value = ".")]
        dir: PathBuf,
    },
}

#[derive(Clone, Copy, ValueEnum)]
pub enum Lang {
    En,
    Es,
}

#[derive(Args)]
pub struct QuestionsArgs {
    /// Only this block: message, character, palette, hook, sound or ending.
    #[arg(long)]
    block: Option<String>,
    /// Language of the human output (JSON always carries both).
    #[arg(long, value_enum, default_value = "en")]
    lang: Lang,
}

fn human_status(s: &Status) -> String {
    let phases = |v: &[Phase]| {
        if v.is_empty() {
            "-".to_string()
        } else {
            v.iter().map(|p| p.name()).collect::<Vec<_>>().join(", ")
        }
    };
    let next = if s.phase == Phase::Review {
        "approve or feedback".to_string()
    } else {
        phases(&s.allowed_next)
    };
    let mut lines = vec![
        format!("{}: {} (next: {next})", s.name, s.phase.name()),
        format!("scene: {}", s.scene.as_deref().unwrap_or("-")),
        format!(
            "answered: {}; unanswered required: {}",
            s.answered.len(),
            if s.unanswered_required.is_empty() {
                "-".to_string()
            } else {
                s.unanswered_required.join(", ")
            }
        ),
    ];
    if s.review_round > 0 || s.correction_rounds > 0 || s.approved {
        lines.push(format!(
            "review round {}, correction rounds {}, approved {}, pending: {}",
            s.review_round,
            s.correction_rounds,
            s.approved,
            phases(&s.pending_phases)
        ));
    }
    lines.join("\n")
}

fn parse_phases(names: &[String]) -> Result<Vec<Phase>, Vec<Issue>> {
    let mut errors = Vec::new();
    let mut phases = Vec::new();
    for (i, n) in names.iter().enumerate() {
        match Phase::parse(n, &format!("/phases/{i}")) {
            Ok(p) => phases.push(p),
            Err(e) => errors.push(e),
        }
    }
    if errors.is_empty() {
        Ok(phases)
    } else {
        Err(errors)
    }
}

pub fn run(json: bool, cmd: ProjectCommand) -> ExitCode {
    let outcome: Outcome<Status> = match cmd {
        ProjectCommand::Status { dir } => machine::status(&dir),
        ProjectCommand::Advance { phase, reason, dir } => Phase::parse(&phase, "/phase")
            .map_err(|e| vec![e])
            .and_then(|to| machine::advance(&dir, to, reason.as_deref())),
        ProjectCommand::Answer {
            question,
            choice,
            text,
            dir,
        } => machine::answer(&dir, &question, &choice, text.as_deref()),
        ProjectCommand::Feedback { text, phases, dir } => {
            parse_phases(&phases).and_then(|p| machine::feedback(&dir, &text, &p))
        }
        ProjectCommand::Approve { dir } => machine::approve(&dir),
        ProjectCommand::Scene { path, dir } => machine::set_scene(&dir, &path),
    };
    crate::emit(json, &Envelope::from_outcome(outcome), human_status)
}

fn text(t: &I18n, lang: Lang) -> &str {
    match lang {
        Lang::En => &t.en,
        Lang::Es => &t.es,
    }
}

fn human_bank(b: &Bank, lang: Lang) -> String {
    let (rec, other, dynamic, required) = match lang {
        Lang::En => (
            "(recommended)",
            "Other",
            "options supplied by the agent",
            "required",
        ),
        Lang::Es => (
            "(recomendado)",
            "Otro",
            "opciones propuestas por el agente",
            "obligatoria",
        ),
    };
    let mut out = Vec::new();
    for q in &b.questions {
        let mut head = format!("[{}] {} — {}", q.block.name(), q.id, text(&q.prompt, lang));
        if q.required {
            head.push_str(&format!(" ({required})"));
        }
        if let Some(w) = &q.when {
            head.push_str(&format!(" [{} = {}]", w.question, w.any_of.join("|")));
        }
        out.push(head);
        if q.dynamic {
            out.push(format!("  1-3. {dynamic}"));
        }
        for (i, o) in q.options.iter().enumerate() {
            let mark = if o.recommended {
                format!(" {rec}")
            } else {
                String::new()
            };
            out.push(format!(
                "  {}. {}{mark} — {}",
                i + 1,
                text(&o.label, lang),
                text(&o.description, lang)
            ));
        }
        let n = if q.dynamic { 4 } else { q.options.len() + 1 };
        out.push(format!("  {n}. {other}"));
    }
    out.join("\n")
}

pub fn questions(json: bool, args: QuestionsArgs) -> ExitCode {
    let outcome: Outcome<Bank> = match args.block.as_deref() {
        None => Ok(Reported::clean(bank::bank().clone())),
        Some(name) => match Block::parse(name) {
            Some(b) => Ok(Reported::clean(bank::bank().filtered(Some(b)))),
            None => Err(vec![Issue::new(
                "questions.block.unknown",
                "/block",
                format!("unknown block `{name}`"),
                format!("use one of: {}", Block::ALL.map(Block::name).join(", ")),
            )]),
        },
    };
    let lang = args.lang;
    crate::emit(json, &Envelope::from_outcome(outcome), |b| {
        human_bank(b, lang)
    })
}
