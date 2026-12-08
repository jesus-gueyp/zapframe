//! zapframe CLI. Every subcommand prints a `zf_core::Envelope` with `--json`, or a short human
//! summary without it. Exit codes: 0 ok, 1 the command reported errors, 2 usage error (clap).

use clap::{Parser, Subcommand, ValueEnum};
use serde::Serialize;
use std::path::PathBuf;
use std::process::ExitCode;
use zf_core::{Envelope, Issue};

mod agents_cmd;
mod audio_cmd;
mod docs_cmd;
mod draft_cmd;
mod frame_cmd;
mod hook_cmd;
mod mcp_cmd;
mod package_cmd;
mod project_cmd;
mod publish_cmd;
mod reference_cmd;
mod render_cmd;
mod sprite_cmd;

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
    /// Check every external dependency (Node, HyperFrames, ffmpeg, Python/uv, earshot and its
    /// listening extra, GPU).
    Doctor {
        /// Install earshot's listening extra (torch, transformers, librosa: about 2-3 GB, plus
        /// 1.1 GB of models) into zapframe's earshot venv with uv, then check again. With it, every
        /// earshot sound of a soundtrack is checked against its `want` with `earshot match`.
        #[arg(long)]
        install_listen: bool,
        /// Instead of the dependencies, print the dated network rules the social pack uses
        /// (upload pages, text limits, AI-label rules, sources) and warn when they are older than
        /// 90 days.
        #[arg(long)]
        network_rules: bool,
    },
    /// Print the JSON Schema of a zapframe format.
    Schema {
        #[arg(value_enum)]
        name: SchemaName,
    },
    /// Validate a scene file.
    Validate { scene: PathBuf },
    /// Track a project's phases, grilling answers and review feedback (`.zapframe/project.json`).
    Project {
        #[command(subcommand)]
        command: project_cmd::ProjectCommand,
    },
    /// Read the scene guide (shipped in the binary): the topic list, or one topic's text.
    Docs {
        /// A topic, or a word from a topic or subsection title (e.g. `audio`, `safe zones`).
        topic: Option<String>,
    },
    /// List the example scenes, or write one to start from.
    Examples {
        name: Option<String>,
        /// Where to write the example (default `<name>.json`); never overwrites.
        #[arg(long)]
        out: Option<PathBuf>,
    },
    /// List the grilling question bank.
    Questions(project_cmd::QuestionsArgs),
    /// Install, check or remove zapframe's skills and subagents in each agent runtime.
    Agents {
        #[command(subcommand)]
        command: agents_cmd::AgentsCommand,
    },
    /// Run one zapframe role headlessly in an agent runtime (for runtimes without subagents).
    Delegate(agents_cmd::DelegateArgs),
    /// Serve the CLI operations as MCP tools over stdio.
    Mcp(mcp_cmd::McpArgs),
    /// Create a project (`.zapframe/project.json`) in a directory; reopening is idempotent.
    Init {
        #[arg(default_value = ".")]
        dir: PathBuf,
        /// Project name; defaults to the directory name.
        #[arg(long)]
        name: Option<String>,
    },
    /// Render a scene to a verified MP4 (GPU pixel layer, text overlays, scrubbed metadata).
    Render {
        scene: PathBuf,
        /// Output directory for `<name>-<profile>.mp4` and its `.report.json`.
        #[arg(long, default_value = "out")]
        out: PathBuf,
        #[arg(long, value_enum, default_value = "master")]
        profile: ProfileArg,
        /// Keep the intermediate work directory (overlay project and frames).
        #[arg(long)]
        keep_work: bool,
    },
    /// Fast review loop: render the pixel layer at 540x960 and 60 fps (whole clip or a
    /// `--start`/`--end` window; no overlay render, no QA passes) into a HyperFrames project at
    /// `<out>/<name>-draft/` that plays it under the live text overlays, write a contact sheet, and
    /// serve the project with `hyperframes preview` in the background. Inside T3 Code the agent
    /// opens the reported `studio_url` in the side panel. `--stop` stops that preview server.
    Draft {
        scene: PathBuf,
        #[arg(long, default_value = "out")]
        out: PathBuf,
        /// Window start in seconds (default 0).
        #[arg(long, conflicts_with = "stop")]
        start: Option<f64>,
        /// Window end in seconds (default: the scene's duration).
        #[arg(long, conflicts_with = "stop")]
        end: Option<f64>,
        /// Write the project and video but do not start the preview server.
        #[arg(long, conflicts_with = "stop")]
        no_preview: bool,
        /// Preferred preview port.
        #[arg(long, conflicts_with = "stop")]
        port: Option<u16>,
        /// Stop the preview server of this scene's draft instead of drafting.
        #[arg(long)]
        stop: bool,
    },
    /// Build a scene's soundtrack alone (music, ambience, cues, event sounds, voice; normalized to
    /// -15 LUFS, true peak <= -1.5 dBTP) into `<out>/<name>.wav`. With `--ab <clip>`, run one
    /// recorded voice clip through every voice preset instead, as loudness-matched WAVs to compare.
    Audio {
        /// The scene (not needed with `--ab`).
        #[arg(required_unless_present = "ab")]
        scene: Option<PathBuf>,
        #[arg(long, default_value = "out")]
        out: PathBuf,
        /// A recorded voice clip to put through every preset (none, deep, high, radio, monster, robot).
        #[arg(long, conflicts_with = "scene")]
        ab: Option<PathBuf>,
    },
    /// Render one frame of the pixel layer (no text overlays, no encode) to a PNG, through the same
    /// renderer path as `render` (simulations replay, loop crossfade included). Use it to check a
    /// composition instead of a draft render.
    Frame {
        scene: PathBuf,
        /// Time in seconds; the frame is `round(at * fps)`.
        #[arg(long)]
        at: f64,
        /// Output PNG path.
        #[arg(long)]
        out: PathBuf,
        /// Pixels per scene pixel, 1 to 64; default is the scene's output scale (1080x1920).
        #[arg(long)]
        scale: Option<u32>,
        /// Compose the text overlays (hook, captions) at that time over the pixel layer, as
        /// `render` does (needs HyperFrames).
        #[arg(long)]
        overlays: bool,
    },
    /// Author and QA sprites: contact-sheet preview, lint, and import from a reference image or video.
    Sprite {
        #[command(subcommand)]
        command: SpriteCommand,
    },
    /// Verify an exported MP4: codec, size, fps, frame count, faststart and no identifying metadata.
    Verify {
        mp4: PathBuf,
        #[arg(long, value_enum, default_value = "master")]
        profile: ProfileArg,
        /// Expected frame count of the output file; defaults to `output_frames` in the sibling `.report.json`.
        #[arg(long)]
        frames: Option<u32>,
    },
    /// Measure the hook of an exported video: what changes, moves and sounds in its first 1.5 s,
    /// and whether the hook text sits inside every network's safe zone.
    HookReport {
        /// The exported MP4 (the social profile is what viewers see).
        video: PathBuf,
        /// The scene, to locate the hook text and check it against the safe zones.
        #[arg(long)]
        scene: Option<PathBuf>,
    },
    /// Write the social pack: per network, the agent's es/en texts (validated against the
    /// network's limits), the reach strategy, the labelling rule, the cover frame and the hook report.
    Package {
        /// The project folder (holds `.zapframe/project.json`).
        #[arg(long, default_value = ".")]
        dir: PathBuf,
        /// The texts the agent wrote (`zapframe schema copy`).
        #[arg(long)]
        copy: PathBuf,
        /// A network to pack (repeatable): tiktok, instagram_reels, youtube_shorts,
        /// facebook_reels. Default: the networks in the copy file.
        #[arg(long = "network")]
        networks: Vec<String>,
        /// Output folder; default `<dir>/out/package`.
        #[arg(long)]
        out: Option<PathBuf>,
    },
    /// Assisted publishing: write one local page per network with the video path, the texts to
    /// paste (copy buttons) and the upload link. Nothing is uploaded or clicked for you.
    PublishAssist {
        /// The pack folder written by `zapframe package`.
        #[arg(long, default_value = "out/package")]
        package: PathBuf,
        /// A network to publish to (repeatable); default every network in the pack.
        #[arg(long = "network")]
        networks: Vec<String>,
        /// Also open the pages and upload pages in a browser on a temporary profile, and delete
        /// the profile when the browser closes (waits until then). In T3 Code, open the upload
        /// pages in the side panel instead.
        #[arg(long)]
        open: bool,
    },
}

#[derive(Subcommand)]
enum SpriteCommand {
    /// Write a contact-sheet PNG of one sprite: expanded and scaled up (nearest neighbour) on a
    /// dark and a light ground with anchors marked in magenta, plus a lit panel rendered with the
    /// scene's lights when it has any and a GPU adapter is available.
    Preview {
        scene: PathBuf,
        /// Id of the sprite in the scene's `sprites`.
        #[arg(long)]
        sprite: String,
        /// Output PNG path.
        #[arg(long)]
        out: PathBuf,
        /// Pixels per sprite cell, 1 to 16; default fits the sheet to about 480 px.
        #[arg(long)]
        scale: Option<usize>,
    },
    /// Import a reference image (PNG or JPEG) as a DSL sprite: remove the background, crop to the
    /// subject, pixelize to `--height` cells, map to the scene palette in OKLab (no dithering),
    /// clean up specks and write one sprite object ready to paste into the scene's `sprites`.
    /// Deterministic. The result is a starting point to correct by hand; see "Starting from a
    /// reference image" in docs/scene-semantics.md.
    Import {
        /// Reference image, PNG or JPEG.
        image: PathBuf,
        /// Scene whose `palette` the colours are mapped to.
        #[arg(long)]
        scene: PathBuf,
        /// Subject height in cells, 1 to 960 (the outline adds 2), at most 540 cells wide: 60 to 160
        /// for a character, up to 960 for a full-screen background of the 540x960 canvas (use
        /// `--bg none --outline none` for a backdrop).
        #[arg(long)]
        height: usize,
        /// Output JSON file with one sprite object.
        #[arg(long)]
        out: PathBuf,
        /// Sprite id; default is the image file name, lower-cased with `_` for other characters.
        #[arg(long)]
        id: Option<String>,
        /// Background: `auto` (alpha when the image has transparency, otherwise flood fill from
        /// the borders over colours within OKLab distance 0.08 of the dominant border colour),
        /// `none` (keep everything) or `#rrggbb` (that colour is background everywhere).
        #[arg(long, default_value = "auto")]
        bg: String,
        /// Outline: `auto` (a palette colour darker than the subject's darkest, closest in hue),
        /// `none`, or `#rrggbb` / a palette index.
        #[arg(long, default_value = "auto")]
        outline: String,
        /// Group the used colours into materials by hue, ramps sorted dark to light, and write the
        /// legend as `material.shade`; otherwise it holds palette indices.
        #[arg(long)]
        materials: bool,
        /// Reduce the subject to at most this many colours (k-means in OKLab) before the palette
        /// mapping, for cleaner colour clusters.
        #[arg(long)]
        colors: Option<usize>,
        /// Direction the sprite faces. The reference is assumed to face right; `left` mirrors it.
        #[arg(long, value_enum, default_value = "right")]
        facing: FacingArg,
        /// Also write a PNG with the cropped reference next to the result, same height.
        #[arg(long)]
        preview: Option<PathBuf>,
    },
    /// Turn a reference video (a single-file container: mp4, mov, webm, mkv, gif, avi, ts, flv, ogg or apng; playlists are refused) into key poses and
    /// real motion timing. Samples the video at `--fps`, separates the subject (by default with a
    /// background flood fill or a median plate), measures it per frame, splits
    /// the timeline into `hold` and `move` segments (with peak-speed time and ease for moves),
    /// picks key poses and imports them as DSL sprites that share one palette, legend and outline
    /// so they can become `variants` of one part. Writes into `--out`: `timing.json`, one sprite
    /// JSON per pose, `contact.png` (sampled frames with timestamps, key poses framed in magenta)
    /// and `motion.png` (energy over time with segments shaded). Needs a fixed camera for timing:
    /// a moving one is measured (`camera_motion`) and warned about. Deterministic. Needs ffmpeg and
    /// ffprobe; see "Starting from a reference video" in docs/scene-semantics.md.
    Reference {
        /// Reference video.
        video: PathBuf,
        /// Scene whose `palette` the colours are mapped to.
        #[arg(long)]
        scene: PathBuf,
        /// Output directory (created).
        #[arg(long)]
        out: PathBuf,
        /// Sampling rate in frames per second, 0.5 to 60; at most 360 samples per run.
        #[arg(long, default_value_t = 12.0)]
        fps: f64,
        /// Start of the range to analyse, in seconds.
        #[arg(long)]
        start: Option<f64>,
        /// End of the range to analyse, in seconds (default: the end of the video).
        #[arg(long)]
        end: Option<f64>,
        /// Height in cells of the tallest key pose, 1 to 960 (the outline adds 2); the other poses
        /// keep the same scale.
        #[arg(long, default_value_t = 48)]
        height: usize,
        /// Background: `auto` (flood fill from the borders on every frame; plain background),
        /// `median` (median plate over the sampled frames; textured background, static camera,
        /// subject that leaves each pixel most of the time), `none` or `#rrggbb`.
        #[arg(long, default_value = "auto")]
        bg: String,
        /// Most key poses to import, 1 to 32.
        #[arg(long, default_value_t = 6)]
        poses: usize,
        /// Sprite id prefix (`<id>_01`, `<id>_02`, ...); default is the video file name.
        #[arg(long)]
        id: Option<String>,
        /// Outline: `auto`, `none`, or `#rrggbb` / a palette index; the same for every pose.
        #[arg(long, default_value = "auto")]
        outline: String,
        /// Group the used colours into materials by hue, shared by every pose.
        #[arg(long)]
        materials: bool,
        /// Reduce each pose to at most this many colours before the palette mapping.
        #[arg(long)]
        colors: Option<usize>,
        /// Direction the sprite faces. The reference is assumed to face right; `left` mirrors it.
        #[arg(long, value_enum, default_value = "right")]
        facing: FacingArg,
    },
    /// Lint sprites: orphan pixels (no 4-neighbour of the same material or colour), materials
    /// drawn with a single shade, unused materials, more than 16 colours (also on every part
    /// variant), painterly fills cut off, empty, hidden or lit from opposite sides, parts on the
    /// wrong bone (by region and by name: hair and ears on the head, hands on the forearm), and,
    /// for each `sprite_instance`, parts uncovered or passed through once posed. Findings are
    /// warnings; an invalid sprite is an error. Checks every sprite unless `--sprite` is given.
    Check {
        scene: PathBuf,
        /// Id of one sprite to check.
        #[arg(long)]
        sprite: Option<String>,
    },
}

#[derive(Clone, Copy, PartialEq, Eq, ValueEnum)]
enum FacingArg {
    Left,
    Right,
}

#[derive(Clone, Copy, ValueEnum)]
enum ProfileArg {
    Master,
    Social,
    Draft,
}

impl From<ProfileArg> for zf_export::Profile {
    fn from(p: ProfileArg) -> Self {
        match p {
            ProfileArg::Master => Self::Master,
            ProfileArg::Social => Self::Social,
            ProfileArg::Draft => Self::Draft,
        }
    }
}

#[derive(Clone, Copy, ValueEnum)]
enum SchemaName {
    Scene,
    Project,
    Doctor,
    Envelope,
    /// The texts the agent writes for `zapframe package`.
    Copy,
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
        Command::Doctor {
            network_rules: true,
            ..
        } => {
            let r = zf_social::networks::rules(zf_social::networks::today_days());
            let env = Envelope::with_data(true, r.data, Vec::new(), r.warnings);
            emit(cli.json, &env, |d| {
                let mut s = format!(
                    "network rules checked {} ({} days ago; stale after {}):\n",
                    d.checked, d.age_days, d.stale_after_days
                );
                for n in &d.networks {
                    s.push_str(&format!("  {:<16} {}\n", n.id, n.upload_url));
                }
                s.trim_end().to_string()
            })
        }
        Command::Doctor { install_listen, .. } => {
            let mut install = None;
            let mut warnings = Vec::new();
            if install_listen {
                if !cli.json {
                    eprintln!(
                        "installing earshot's listening extra (about 2-3 GB, then 1.1 GB of models); this takes a few minutes..."
                    );
                }
                match zf_doctor::install_listen() {
                    Ok(r) => {
                        install = Some(r.data);
                        warnings = r.warnings;
                    }
                    Err(errors) => {
                        let env = Envelope::<zf_doctor::DoctorReport>::with_data(
                            false,
                            zf_doctor::run(),
                            errors,
                            Vec::new(),
                        );
                        return emit(cli.json, &env, |r| r.human());
                    }
                }
            }
            let mut report = zf_doctor::run();
            report.install = install;
            warnings.extend(report.warnings());
            let env = Envelope::with_data(report.ok(), report.clone(), report.errors(), warnings);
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
                SchemaName::Copy => zf_social::copy::schema(),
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
        Command::Project { command } => project_cmd::run(cli.json, command),
        Command::Docs { topic } => {
            let env = Envelope::from_outcome(docs_cmd::docs(topic.as_deref()));
            emit(cli.json, &env, docs_cmd::human_docs)
        }
        Command::Examples { name, out } => {
            let env = Envelope::from_outcome(docs_cmd::examples(name.as_deref(), out.as_deref()));
            emit(cli.json, &env, docs_cmd::human_examples)
        }
        Command::Questions(args) => project_cmd::questions(cli.json, args),
        Command::Agents { command } => agents_cmd::run(cli.json, command),
        Command::Delegate(args) => agents_cmd::delegate(cli.json, args),
        Command::Mcp(args) => mcp_cmd::run(args),
        Command::Init { dir, name } => {
            let env = Envelope::from_outcome(zf_project::init(&dir, name.as_deref()));
            emit(cli.json, &env, |p| format!("project ready: {}", p.name))
        }
        Command::Render {
            scene,
            out,
            profile,
            keep_work,
        } => {
            let env = Envelope::from_outcome(render_cmd::render(render_cmd::RenderArgs {
                scene: &scene,
                out: &out,
                profile: profile.into(),
                keep_work,
            }));
            emit(cli.json, &env, render_cmd::human)
        }
        Command::Draft {
            scene,
            out,
            start,
            end,
            no_preview,
            port,
            stop,
        } => {
            if stop {
                let env = Envelope::from_outcome(draft_cmd::stop(&scene, &out));
                return emit(cli.json, &env, draft_cmd::human_stop);
            }
            let env = Envelope::from_outcome(draft_cmd::draft(draft_cmd::DraftArgs {
                scene: &scene,
                out: &out,
                start,
                end,
                preview: !no_preview,
                port,
            }));
            emit(cli.json, &env, draft_cmd::human)
        }
        Command::Audio { scene, out, ab } => match (ab, scene) {
            (Some(clip), _) => {
                let env = Envelope::from_outcome(audio_cmd::ab(&clip, &out));
                emit(cli.json, &env, audio_cmd::human_ab)
            }
            (None, Some(scene)) => {
                let env = Envelope::from_outcome(audio_cmd::audio(&scene, &out));
                emit(cli.json, &env, audio_cmd::human)
            }
            (None, None) => unreachable!("clap requires a scene without --ab"),
        },
        Command::Frame {
            scene,
            at,
            out,
            scale,
            overlays,
        } => {
            let env = Envelope::from_outcome(frame_cmd::frame(frame_cmd::FrameArgs {
                scene: &scene,
                at,
                out: &out,
                scale,
                overlays,
            }));
            emit(cli.json, &env, frame_cmd::human)
        }
        Command::Sprite { command } => match command {
            SpriteCommand::Preview {
                scene,
                sprite,
                out,
                scale,
            } => {
                let env = Envelope::from_outcome(sprite_cmd::preview(sprite_cmd::PreviewArgs {
                    scene: &scene,
                    sprite: &sprite,
                    out: &out,
                    scale,
                }));
                emit(cli.json, &env, sprite_cmd::preview_human)
            }
            SpriteCommand::Import {
                image,
                scene,
                height,
                out,
                id,
                bg,
                outline,
                materials,
                colors,
                facing,
                preview,
            } => {
                let env = Envelope::from_outcome(sprite_cmd::import(sprite_cmd::ImportArgs {
                    image: &image,
                    scene: &scene,
                    height,
                    out: &out,
                    id: id.as_deref(),
                    bg: &bg,
                    outline: &outline,
                    materials,
                    colors,
                    flip: facing == FacingArg::Left,
                    preview: preview.as_deref(),
                }));
                emit(cli.json, &env, sprite_cmd::import_human)
            }
            SpriteCommand::Reference {
                video,
                scene,
                out,
                fps,
                start,
                end,
                height,
                bg,
                poses,
                id,
                outline,
                materials,
                colors,
                facing,
            } => {
                let env = Envelope::from_outcome(reference_cmd::reference(
                    reference_cmd::ReferenceArgs {
                        video: &video,
                        scene: &scene,
                        out: &out,
                        fps,
                        start,
                        end,
                        height,
                        bg: &bg,
                        poses,
                        id: id.as_deref(),
                        outline: &outline,
                        materials,
                        colors,
                        flip: facing == FacingArg::Left,
                    },
                ));
                emit(cli.json, &env, reference_cmd::human)
            }
            SpriteCommand::Check { scene, sprite } => {
                let env = Envelope::from_outcome(sprite_cmd::check(&scene, sprite.as_deref()));
                emit(cli.json, &env, sprite_cmd::check_human)
            }
        },
        Command::Verify {
            mp4,
            profile,
            frames,
        } => {
            let env = Envelope::from_outcome(render_cmd::verify(&mp4, profile.into(), frames));
            emit(cli.json, &env, |v| {
                format!("{}: {}", v.file.display(), v.summary)
            })
        }
        Command::HookReport { video, scene } => {
            let env = Envelope::from_outcome(hook_cmd::hook_report(&video, scene.as_deref()));
            emit(cli.json, &env, hook_cmd::human)
        }
        Command::Package {
            dir,
            copy,
            networks,
            out,
        } => {
            let env = Envelope::from_outcome(package_cmd::package(package_cmd::PackageArgs {
                dir: &dir,
                copy: &copy,
                networks: &networks,
                out: out.as_deref(),
            }));
            emit(cli.json, &env, package_cmd::human)
        }
        Command::PublishAssist {
            package,
            networks,
            open,
        } => {
            let env =
                Envelope::from_outcome(publish_cmd::publish_assist(publish_cmd::PublishArgs {
                    package: &package,
                    networks: &networks,
                    open,
                }));
            emit(cli.json, &env, publish_cmd::human)
        }
    }
}
