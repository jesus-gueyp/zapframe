# zapframe

Turn a human message into a short vertical pixel-art video for Reels, Shorts and TikTok.
Your AI agent (Claude Code, Codex, OpenCode, Pi) orchestrates; zapframe is the engine:
rendering, simulation, audio, HyperFrames composition, export and the social package.

Status: M6 orchestration (`zapframe agents install` puts the `zapframe` skill and eight role subagents into
Claude Code, Codex, OpenCode and Pi; `zapframe mcp` serves every command as an MCP tool; a phase state machine,
grilling question bank and review loop in `.zapframe/project.json`; `zapframe delegate` for runtimes without
subagents). Built on M5 audio (seeded ambient and chiptune music, earshot ambience and cues, sounds triggered by the
scene's drops, sparks, fire and rain, voice FX presets for the user's own recordings, and a mix normalized to
-15 LUFS with a -1.5 dBTP limiter, muxed into `render` and `draft`). Built on M4 HyperFrames bridge (`zapframe draft`: a 60 fps draft in seconds, served in HyperFrames Studio
and opened in the T3 Code side panel; `hook` titles with four entrances; safe-zone warnings and guides for
TikTok, Instagram Reels, YouTube Shorts and Facebook Reels). Built on M3 sprites (agent-authorable sprite DSL, bone rig with keyframes, variants and secondary
motion, import from reference images and videos), with a character library seed in
`examples/scenes/test/`: `cat-lick`, `macaws`, `seated` and `walking`. Built on the M2 render core
(lights, shadows, palette dither, water, fire, smoke, cloth, rain on glass, perfect loops) and its
north-star clips in `examples/scenes/north-star/` (`lake-drop`, `campfire-knight`, `rain-window`).
See [docs/PLAN.md](docs/PLAN.md) and [docs/adr/](docs/adr/).

## Usage

Requires Rust 1.88+, ffmpeg/ffprobe 7.1+, Node 22 and HyperFrames (only for scenes with text overlays).
earshot is optional: without it, scene sounds are procedural. Its listening extra (torch, transformers,
librosa: about 2-3 GB plus 1.1 GB of models) is optional too: `zapframe doctor --install-listen` adds it, and
from then on every earshot sound of a soundtrack is checked against its words.

```sh
cargo run -p zapframe -- doctor                      # check the toolchain and GPU adapter
cargo run -p zapframe -- doctor --install-listen     # add earshot's listening extra to zapframe's earshot venv (uv), reporting size and time
cargo run -p zapframe -- validate examples/scenes/m1-skeleton.json
cargo run -p zapframe -- render examples/scenes/m1-skeleton.json --out out --profile master
cargo run -p zapframe -- draft examples/scenes/m1-skeleton.json --out out   # fast review: 540x960 60 fps draft, contact sheet, HyperFrames Studio preview with live text and safe-zone guides
cargo run -p zapframe -- draft examples/scenes/m1-skeleton.json --out out --stop   # stop that preview server
cargo run -p zapframe -- audio examples/scenes/north-star/campfire-knight.json --out out   # the soundtrack alone: out/campfire-knight.wav plus its parts and loudness
cargo run -p zapframe -- audio --ab my-line.m4a --out out/ab   # one recorded voice clip through every preset (none, deep, high, radio, monster, robot)
cargo run -p zapframe -- verify out/m1-skeleton-master.mp4 --profile master
cargo run -p zapframe -- frame examples/scenes/m1-skeleton.json --at 2 --out frame.png   # one pixel-layer frame as PNG, no draft render needed
cargo run -p zapframe -- render examples/scenes/test/cat-rig.json --out out   # rigged cat: bones, sway, follow-through, ear twitch, breath
cargo run -p zapframe -- frame examples/scenes/test/painterly.json --at 1 --out painterly.png   # full-screen backdrop painted with DSL fills (dithered sky, lit shapes, textures) and a rigged character
cargo run -p zapframe -- sprite preview examples/scenes/test/sprite-dsl.json --sprite robot --out robot.png   # contact sheet: silhouette, dark, light, lit, breath frames
cargo run -p zapframe -- sprite check examples/scenes/test/sprite-dsl.json   # lint sprites (orphans, materials, colours; parts and details in DSL v1.1)
cargo run -p zapframe -- sprite import ref.png --scene examples/scenes/m1-skeleton.json --height 40 --materials --out ref.sprite.json --preview ref.cmp.png   # reference image -> DSL sprite (pixelize, palette map, outline, ramps)
cargo run -p zapframe -- sprite reference clip.mov --scene examples/scenes/m1-skeleton.json --out ref/   # reference video -> key poses as sprites, timing.json (holds, moves, ease), contact sheet, motion graph
cargo run -p zapframe -- render examples/scenes/test/walking.json --out out   # library character: walk cycle over a scrolling street, stop, drink
cargo run -p zapframe -- hook-report out/m1-skeleton-social.mp4 --scene examples/scenes/m1-skeleton.json   # what changes, moves and sounds in the first 1.5 s, scored 0-10
cargo run -p zapframe -- package --dir my-video --copy my-video/copy.json   # per-network pack: es/en texts checked against each network, strategy, AI-label rule, cover, hook report
cargo run -p zapframe -- publish-assist --package my-video/out/package   # one local page per network with the file, texts to copy and the upload link (nothing is automated)
cargo run -p zapframe -- doctor --network-rules   # the dated network rules the pack uses, with their age
```

Every command accepts `--json` and prints a `{ok, data, errors, warnings}` envelope.

`render` writes `<name>-<profile>.report.json` next to the video. Besides the file checks it holds
the render QA: `qa.flicker` (share of static cells whose palette colour changes, threshold 0.015)
and, for a looping scene, `qa.loop_seam` (the wrap change over the larger of the median frame step and the steps next to the wrap, threshold 2.0),
plus `timings.internal_fps` (render throughput without the encoder). A QA value over its threshold
fails `render` and, through that report, `verify`.

`draft` reports `preview.studio_url`; inside T3 Code (`"t3": true`) the agent opens it in the side
panel. Text overlays and `hook` titles, the safe zones and the draft project are described in
[docs/scene-semantics.md](docs/scene-semantics.md#overlays-and-the-draft-preview); the `audio` block,
the voice presets and the loudness checks in [docs/scene-semantics.md](docs/scene-semantics.md#audio).

## From your agent

```sh
cargo install --path crates/zapframe     # puts `zapframe` on your PATH
zapframe agents install                  # skills, subagents and the MCP server for every detected runtime
zapframe agents status                   # what is installed, and whether you edited it
```

Then ask your agent for a video ("make a zapframe video about ..."). The `zapframe` skill runs the
phases: analysis subagents, grilling with multiple-choice questions, drafts in the loop, the build
roles (scene author, sprite artist, animator, sound designer), QA, and a review loop until you approve.
Progress lives in `.zapframe/project.json` (`zapframe project status`), so any session can resume.

| Runtime | Skill | Subagents | MCP | Tested |
|---|---|---|---|---|
| Claude Code | `~/.claude/skills/zapframe` | `~/.claude/agents/zapframe-*.md` | `claude mcp add --scope user` | yes |
| Codex | `~/.agents/skills/zapframe` | `~/.codex/agents/zapframe-*.toml` | `~/.codex/config.toml` | not yet |
| OpenCode | `~/.config/opencode/skills/zapframe` | `~/.config/opencode/agents/zapframe-*.md` | `opencode.json` | not yet |
| Pi | `~/.agents/skills/zapframe` | none: `zapframe delegate <role>` | `~/.pi/agent/mcp.json` | not yet |

Only Claude Code has been tested end to end; the other runtimes are generated from the same sources
and are open to contributions. Models per tier (fast, balanced, deep) can be set in
`~/.config/zapframe/tiers.toml`. `zapframe agents uninstall` removes only what zapframe wrote and
restores the config files it edited. `zapframe docs` and `zapframe examples` ship the scene guide
and example scenes inside the binary, so the agent can read them from any folder.

License: MIT.
