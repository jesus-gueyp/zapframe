# zapframe — build plan

zapframe turns a human message into a short vertical pixel-art video (Reels, Shorts, TikTok).
The host AI agent (Claude Code, Codex, OpenCode, Pi, …) orchestrates the work through installed
skills and subagents. A Rust engine does the heavy lifting: GPU rendering, simulation, audio DSP,
HyperFrames composition, export, metadata hygiene and the social package.

Status: M6 (orchestration) done on 2026-12-07; see §7. Decisions are recorded in `docs/adr/`.

## 1. Decisions taken (with the user, 2026-12-04)

| # | Topic | Decision | ADR |
|---|---|---|---|
| D1 | Orchestrator brain | The **host agent** orchestrates (grilling, task split, validation loops). zapframe is the engine: CLI + MCP server + skills/agents installed per runtime, in the style of `elvisgastelum/agent-config`. No LLM API keys inside zapframe. | 0001 |
| D2 | Render engine | **Rust + wgpu** renders the pixel layer on the GPU; **HyperFrames** composes text, hook titles and drafts. Chosen by the user after the M0.5 bake-off (§7.1): same image, 11x faster render, flat cost as the simulation grows. | 0002 |
| D3 | Audio sources | **User recordings, supplied as files** (zapframe does not record; voice FX applied), and **procedural music**. Ambience and SFX come from **earshot**. No TTS, no third-party music in v1. | 0003 |
| D4 | Publishing | **Assisted, not automated.** zapframe opens each network's upload page in the T3 side-panel browser with the file and texts ready; the user signs in and clicks. No credentials, no tokens, no web automation (TikTok, YouTube and Meta terms forbid automated access; Meta allows programmatic access only through its APIs). The browser profile is ephemeral and deleted afterwards. | 0004 |
| D5 | Copy | Descriptions and hashtags are **bilingual, es and en**, per network. | — |
| D6 | Duration | **5–90 s**, which fits all four networks (Facebook Reels caps at 90 s). | — |
| D7 | Repo | Public, **MIT**, `github.com/jesus-gueyp/zapframe`. Targets macOS (Metal), Linux (Vulkan) and Windows (DX12). | 0005 |
| D8 | Metadata | Output files carry **no AI-related metadata**. Encoder tags and SEI are stripped too, and a verifier proves it. | 0006 |
| D9 | Hardware floor | Integrated GPUs and Intel Macs are supported (slower renders are acceptable). | — |
| D10 | Art styles | Pixel art only in v1. Other styles (ASCII first) come after M8; no plug-in boundary is built before then. | — |
| D11 | Repo visibility | The GitHub repo is **public** with the plan and ADRs included (user, 2026-12-04: "hazlo publico"). | — |

## 2. Architecture

```
 user ──► host agent (Claude Code / Codex / OpenCode / Pi)
            │  skill: zapframe-orchestrator   (phases, grilling, review loop)
            │  subagents by tier: fast / balanced / deep  (mapped per runtime)
            ▼
       zapframe MCP server  ◄──►  zapframe CLI   (same core; JSON in/out)
            │
   ┌────────┼──────────────┬──────────────┬───────────────┬──────────────┐
   ▼        ▼              ▼              ▼               ▼              ▼
 zf-scene  zf-render      zf-audio       zf-hyperframes  zf-export      zf-social
 schema,   wgpu: light,   earshot (sub-  project gen,    ffmpeg pipe,   captions es/en,
 timeline, shadow, sim,   process/MCP),  drafts, text,   profiles,      hashtags, hook
 seeds     palette,       music synth,   preview server  metadata       report, assisted
           dither, ×N     voice FX, mix, (Node CLI)      scrub+verify   upload pages
                          loudness
            ▲
       zf-project: state machine + `.zapframe/` project store (resumable by any agent)
```

### Cargo workspace (`crates/`)

| Crate | Role |
|---|---|
| `zapframe` (bin) | CLI: `init`, `doctor`, `brief`, `draft`, `render`, `audio`, `export`, `verify`, `package`, `publish-assist`, `agents install|status|uninstall`, `mcp`. All subcommands support `--json`. |
| `zf-mcp` | MCP stdio server (via `rmcp`) exposing the same operations as tools, plus their JSON Schemas. |
| `zf-scene` | Scene spec (serde + `schemars` → JSON Schema shipped to agents). Entities, layers, lights, materials, simulations, sprites, camera, timeline, seeds. Validation with actionable errors. |
| `zf-render` | wgpu renderer at internal resolution (default 270×480 → ×4 = 1080×1920; 360×640 → ×3 optional). Deferred 2D lighting from normal/height maps; point, spot, directional and emissive lights with falloff and flicker; soft 2D shadows (SDF or height-field raymarch); OKLab palette quantization through a LUT; world-space stable dithering; bloom done in palette space. Simulations as compute shaders: 2D wave equation (ripples), particles, low-res stable fluids (smoke, mist), Verlet cloth (flags, capes), wind fields for foliage. |
| `zf-sprite` | Agent-authorable sprite DSL (palette-indexed text grids plus named anchors), a bone rig with keyframes and procedural secondary motion (breathing, sway), sprite import from reference images (pixelize + palette map). |
| `zf-audio` | Mixer, procedural music (seeded drones, pads, arps, key/tempo from the brief), voice FX (PSOLA pitch, formant shift, saturation and distortion, EQ, reverb, de-noise gate), event sync from render (sparks → crackles), EBU R128 loudness (`ebur128`) and a true-peak limiter. Drives **earshot** for ambience and SFX. |
| `zf-hyperframes` | Generates the HyperFrames project: a composition that embeds the Rust layer as a lossless video, text, captions and hook-title layers, and draft variants. Wraps the `hyperframes` CLI (preview, snapshot, render, check). |
| `zf-export` | ffmpeg pipeline. Raw frames are piped from wgpu readback (double-buffered staging, no PNG round-trip). Profiles are listed in §5. Metadata scrub and verifier. |
| `zf-social` | Per-network caption, hashtag and strategy pack (es/en), a hook report, safe-zone checks, and assisted-upload launcher pages. |
| `zf-project` | Phase state machine, `.zapframe/project.json`, an asset registry with hashes, an answer log from grilling, and a feedback-loop history. |
| `zf-agents` | Installs skills, subagents and commands into each runtime (Claude Code `.claude/`, Codex `.codex/`, OpenCode, Pi, generic `AGENTS.md`). Maps tiers to models through `~/.config/zapframe/tiers.toml`. Keeps a manifest for status, drift and uninstall (agent-config pattern). |

### External dependencies (checked by `zapframe doctor`)

- Node ≥ 22 and `hyperframes`, pinned to a version installed into a zapframe-managed prefix (the global `npx` is not reliable).
- ffmpeg ≥ 7 with libx264.
- Python ≥ 3.10 through `uv`, and `earshot` pinned to a version in an isolated venv. Optional: zapframe still works without it (procedural ambience fallback).
- A GPU adapter through wgpu. If none is found, zapframe falls back to wgpu's software adapter with a warning.

## 3. Workflow (the orchestrator skill)

Every phase writes to `.zapframe/project.json`, so any agent or session can resume the work.

1. **Intake.** The user's prompt and any inspiration media (images, video, audio) are copied into the project. The engine extracts objective features: keyframes, an OKLab k-means palette, motion energy, tempo and loudness. The host model handles the semantic reading.
2. **Analysis (subagents).** An analyst works out the message, mood and audience. A visual researcher maps references to scene modules. A hook strategist proposes 3 openings (0–1.5 s), each with its rationale.
3. **Grilling.** Multiple-choice questions, with the recommended option first and an "Other" option always present. Uses the runtime's question UI (Claude `AskUserQuestion`); otherwise numbered options in chat. The question bank covers:
   - message and emotion, character and setting, palette and time of day;
   - the hook;
   - **sound: ambience, music and/or voice** (if voice: who records it, the dialogue script, the FX preset);
   - ending and call to action.
4. **Drafts in the loop.** After each block of answers: `zapframe draft` → a 540×960, 60 fps preview (the whole clip, or a `--start`/`--end` window) plus a contact sheet, in a HyperFrames project served by `hyperframes preview`. It is opened in the **T3 side panel** when the `t3-code` MCP is present (the skill calls `preview_open` on the HyperFrames preview URL); otherwise the URL and file path are printed. The user confirms the interpretation before the next block.
5. **Build.** Subagents per tier:
   - scene author (balanced), sprite artist (deep), animator (balanced), sound designer (balanced);
   - QA validator (fast for metrics, deep for judgement).
6. **Validation cycles.** The QA runs objective checks:
   - loop and continuity;
   - flicker (cell-change rate in static regions);
   - palette count, and no antialiasing (no off-palette pixels);
   - text contrast and safe zones per network;
   - loudness (-16…-14 LUFS) and true peak (≤ -1 dBTP);
   - audio/visual sync;
   - duration of 5–90 s.

   Failures go back to the authoring subagent. There are at most 2 automatic correction rounds, then the issue is escalated to the user.
7. **Review loop.** A full-quality render is shown and the user answers approve or feedback. Feedback reopens only the affected phases (the state machine tracks which phases each change touched), and the loop repeats until the user approves.
8. **Export.** 60 fps masters (§5), a metadata scrub, and a verification report.
9. **Package.** The files plus, **per network**, a bilingual description, hashtags and a reach strategy:
   - Facebook, Instagram, YouTube Shorts and TikTok each get their own pack.
   - The strategy follows how each network ranks: retention and completion, rewatch/loop, shares and saves, posting window, cover frame, captions and on-screen text, trending audio caveat.
   - A hook score with the rationale is included.
10. **Assisted publishing (optional).** The user picks the networks. Each upload page is opened in the T3 panel browser; the user signs in, and zapframe shows the file path and texts to paste. Nothing is automated on the network's site. The browser profile is ephemeral and deleted afterwards.

## 4. Pixel-art quality bar ("lo más apegado a un movimiento realista")

- **Physically driven motion.**
  - Water ripples use a damped 2D wave equation on a sim grid that is finer than the pixel grid, then down-sampled to height-normals for lighting (the drop-in-a-lake test).
  - Fire and smoke use a stable-fluids solver.
  - Cloth uses Verlet integration.
  - Foliage uses a wind field plus per-plant spring constants.
  - Characters use a bone rig with secondary motion (breath, weight shift, follow-through).
- **Light.** Per-pixel normals, multiple coloured lights, warm and cool contrast, flicker driven by the fire simulation, cast shadows away from each light, rim light, atmospheric perspective by depth layer.
- **Pixel discipline.**
  - Integer upscale with nearest-neighbour sampling.
  - A palette of 24–48 colours chosen per scene in OKLab.
  - No antialiasing.
  - Sub-pixel motion is expressed through palette-ramp shading, never blur.
  - Dithering is stable in world space, so static areas never flicker.
- **North-star tests**, the acceptance clips for milestone M2:
  - a drop falling into a lake at night, with moon reflection and ripples;
  - the campfire knight from the prototype;
  - rain on a window with a city bokeh behind it.

## 5. Export profiles

All profiles are 1080×1920 at 60 fps, H.264 High, yuv420p, BT.709 tags, closed GOP with a 1 s keyframe interval, `+faststart`, AAC-LC 48 kHz stereo.

| Profile | Video | Audio | Why |
|---|---|---|---|
| `master` | 16 Mbps VBR (max 20 Mbps) | 320 kbps | Archive and YouTube. |
| `social` | 12 Mbps VBR (max 16 Mbps) | 256 kbps | Fits the Instagram limit (≤ 25 Mbps VBR, ≤ 300 MB), the TikTok limit (23–60 fps, ≤ 4 GB) and Facebook Reels (24–60 fps). |
| `draft` | 540×960, 60 fps, CRF 28 | 128 kbps | Review loops (60 fps like the final export, decided 2026-12-06). |

Pixel art compresses very well, so the target bitrate is enforced through `nal-hrd`/VBV and the high-frequency palette edges survive platform re-encodes.

Metadata scrub (D8):
- `-map_metadata -1`, `-fflags +bitexact`, `-flags:v +bitexact`, `-flags:a +bitexact`;
- the `filter_units=remove_types=6` bitstream filter removes the x264 SEI options string;
- `zapframe verify` scans the container (moov/udta/meta, XMP, C2PA/JUMBF boxes) and the elementary streams, and fails on any match from a denylist (AI, model, generator, prompt, Claude, OpenAI, …).

Disclosure note: removing metadata does not decide disclosure. The package states each network's labelling rule. As of 2026-12 that rule applies to realistic or photorealistic synthetic media, which stylized pixel art and a real recorded voice are not. Whether to label stays the user's call.

## 6. Agent-agnostic contract

- One JSON Schema per scene, project and command result, shipped inside the binary (`zapframe schema <name>`).
- Every command is idempotent and returns `{ok, data, errors[{code, path, hint}]}`, so agents self-correct from `hint`.
- The skills are written once, then rendered per runtime by `zf-agents`.
- Tiers map to models per runtime, for example Claude fast=haiku, balanced=sonnet, deep=opus, and Codex mini/default/high, overridable in `tiers.toml`.
- Runtimes without subagents run a `zapframe delegate <role>` fallback that launches the runtime headlessly (agent-config pattern).
- The question UI degrades to numbered options in chat.

## 7. Milestones

A walking skeleton comes first: every later milestone deepens one stage of a pipeline that already runs end to end.

| M | Scope | Exit criteria |
|---|---|---|
| M0 | Workspace, CI matrix (macOS/Linux/Windows), `doctor`, scene schema v0, project store, `--json` contract | CI green on 3 OS; `zapframe doctor --json` reports every dependency |
| M1 | **Walking skeleton**: a tiny scene → wgpu flat render → ffmpeg 60 fps MP4 → scrub → verify, plus a minimal HyperFrames text layer | 10 s 1080×1920 at 60 fps exported on all 3 OS; verify passes; frame-exact determinism on the same machine |
| M2 | Render core: lights, normals, shadows, palette/dither, wave, fluid, particle and cloth sims | The 3 north-star clips reviewed and approved by the user; flicker metric under threshold; ≥ 60 fps internal render on an M-series Mac. **Done 2026-12-05.** Lake, campfire knight and rain window approved by the user. Whole-clip QA on an Apple M4 (lake / campfire / rain): flicker 0.0082 / 0.0076 / 0.0003, threshold 0.015 (`qa.flicker`: share of static cells, i.e. pre-quantisation colour moving under 1/255 in sqrt space, whose palette colour changes); loop seam 0.76 / 1.15 / 0.86 times the median frame step, threshold 2.0 (`qa.loop_seam`); internal render 956 / 461 / 946 fps (`timings.internal_fps`). Both QA checks fail `render` and `verify` over threshold. |
| M3 | `zf-sprite` DSL, rig and import; character library seed (seated figure, standing figure, animals) | An agent authors a new character from a text brief that passes QA within 2 correction rounds. **Done 2026-12-06.** Text-only authoring was judged insufficient after three spike rounds, so the user chose briefs plus their own reference images or videos (`sprite import`, `sprite reference`), hand correction and a rig. Library seed approved by the user: cat (`cat-lick`), two macaws (`macaws`, approved after 1 correction round), seated person (`seated`, 2 rounds) and walking person (`walking`, 2 rounds), each passing render QA (`verify` 13/13). Log: `odd/tasks/m3-sprites.md`. |
| M4 | HyperFrames bridge: drafts, preview server, T3 panel, hook titles, safe-zone overlays | Draft loop under 15 s per iteration; preview opens in T3. **Done 2026-12-06.** `zapframe draft` renders the pixel layer only (540x960, 60 fps, no overlay render or QA passes) into a HyperFrames project served by `hyperframes preview`: the 10 s `m1-skeleton` drafts in 3.3 s total on an Apple M4 (render+encode 2.3 s, preview start 0.7 s) against 19.7 s for `render --profile draft`. The Studio opened in the T3 Code side panel (the CLI reports `t3` and `studio_url`; the agent opens the panel) with the video track, live text and hook tracks, and one guide track per network. `hook` overlay with `pop`, `slam`, `typewriter` and `slide` entrances and per-entrance draft variants. Safe zones for TikTok, Instagram Reels, YouTube Shorts and Facebook Reels (sources checked 2026-12-06) as `validate` warnings and draft guides. Log: `odd/tasks/m4-hyperframes.md`. |
| M5 | Audio: earshot integration, procedural music, voice FX presets, mix, loudness, sync | -16…-14 LUFS, ≤ -1 dBTP; voice FX presets (deep, high, radio, monster, robot) A/B approved by the user. **Done 2026-12-07.** Scene `audio` block (music, ambience, cues, auto events, voice clips). Seeded procedural music in two styles, ambient and chiptune, loop-aware (tempo snaps to whole bars). Ambience and cues from earshot 1.0.0 with a hash cache and a procedural fallback; auto sounds from drop impacts, sparks, fire and rain. Mix normalized by EBU R128 (`ebur128`) with a 4x true-peak look-ahead limiter to -15 LUFS / -1.5 dBTP; `verify` measures -16..-14 LUFS and <= -1 dBTP with ffmpeg. Social renders of lake-drop, campfire-knight and rain-window pass 16/16 checks (lake-drop -15.0 LUFS, -1.5 dBTP); the campfire draft with audio takes 2.4 s. Voice presets A/B on the user's own 50 s recording, all takes at -15.1 LUFS: approved by the user. Log: `odd/tasks/m5-audio.md`. |
| M6 | Orchestration: skills and subagents for 4 runtimes, grilling bank, state machine, review loop, `delegate` fallback | A full run in Claude Code and one other runtime, from prompt to approved video. **Done 2026-12-07 for Claude Code; the other runtimes are generated but untested** (user, 2026-12-07: only Claude is available, so it is documented as tested on Claude only and open to the other providers). `zapframe agents install|status|uninstall` renders the `zapframe` skill and eight role subagents (analyst, visual researcher, hook strategist, scene author, sprite artist, animator, sound designer, QA validator) for Claude Code, Codex, OpenCode, Pi and a generic `AGENTS.md`, with tiers in `tiers.toml`, a manifest, conflict checks and config backups. `zapframe mcp` serves every CLI command except `agents` and `delegate` as an MCP tool (rmcp). `.zapframe/project.json` v2 holds the phase state machine (at most 2 automatic correction rounds, then escalation), the 15-question grilling bank (es/en) and the review loop that reopens only the phases a piece of feedback touches. `zapframe delegate <role>` runs a role headlessly for runtimes without subagents. Exit run: a 14 s Christmas video from the user's prompt, 11 grilling answers, 4 review rounds, approved on the fifth master; master and social pass 15/15 verify checks at -15.0 LUFS. Engine gaps found in that run are GitHub issues. Log: `odd/tasks/m6-orchestration.md`. |
| M7 | Social pack es/en, hook report, assisted publishing in T3 | Packs for 4 networks; upload pages open in the T3 panel with nothing automated. **Done 2026-12-08.** `zapframe package` checks the agent's es/en texts against a dated network table (`doctor --network-rules`) and writes captions, strategy, AI-label rule and cover per network; `hook-report` measures the first 1.5 s; `publish-assist` writes local pages and opens nothing on the networks' sites. Exit run: m1-skeleton social render, 4-network pack, upload pages opened in the T3 panel (each redirects to its sign-in). |
| M8 | Release: `cargo-dist` binaries (3 OS), install script, docs, MIT, public repo | `curl … | sh` install then `zapframe doctor` succeeds on a clean machine |

### 7.1 M0.5 — Render bake-off (runs before M1)

Both candidates render the **same scene spec** (one JSON file), so the comparison is fair and the
spec work carries over to whichever wins.

- **Clip:** 6 s, 1080×1920, 60 fps, internal 270×480. A drop falls into a night lake: wave
  simulation, moon reflection on the ripples, a warm light source with cast shadows, a stable
  dither in the sky, plus one small seated character breathing.
- **Candidate A:** Rust + wgpu (compute shaders for the wave sim, fragment shaders for light and
  palette), raw frames piped to ffmpeg.
- **Candidate B:** HyperFrames only. Same algorithms in a WebGL2 canvas (or 2D canvas on the CPU
  if WebGL2 is not deterministic under the HyperFrames renderer), rendered by `hyperframes render`.
- **Character authoring** is tested separately in both, with the same sprite DSL, because it does
  not depend on the renderer.

| Metric | How it is measured |
|---|---|
| Visual quality | The user watches both clips side by side, unlabeled (A/B order randomized), and picks. |
| Export time | Wall time for the full 60 fps export, on this Mac and on one integrated-GPU machine if available. |
| Peak memory | Max RSS of the whole pipeline. |
| Determinism | Two renders on the same machine must hash identically; one render on a second machine compared with a pixel-diff tolerance. |
| Agent ergonomics | A fresh subagent adds one element (fireflies) to each candidate from a one-line brief; count correction rounds and errors. |
| Pixel discipline | Off-palette pixel count (must be 0) and flicker rate in static regions. |

Decision rule: visual quality decides first; if the user sees no difference, the faster and
simpler candidate wins. ADR 0002 is rewritten with the result.

## 8. Risks

| Risk | Impact | Mitigation |
|---|---|---|
| Agents cannot draw good characters from text | Quality bar fails | Sprite DSL with palette ramps and anchors, a curated rig library, import from reference images, a deep-tier sprite artist with a QA loop. Spike in M3 before scaling. |
| Agent-drawn characters look poor (independent of the render engine) | Quality bar fails | See the first row; also evaluate Aseprite/LibreSprite CLI scripting as a sprite authoring backend in M3. |
| GPU float results differ across backends | No cross-machine bit-exactness | Determinism is guaranteed per machine; cross-backend golden tests use tolerance. Palette quantization absorbs tiny drifts. |
| HyperFrames is pre-1.0 (0.9.x) and its API moves | Bridge breakage | Pin the version, adapter layer, contract tests against `hyperframes check`. |
| earshot is young (created 2026-10) and Python-only | Install friction, API drift | Optional dependency, pinned, isolated `uv` venv, procedural fallback. |
| The HyperFrames composite pass is slower than raw wgpu | Long exports | The Rust layer goes in as one lossless video, so HyperFrames only adds text. A Rust-only text path is the fallback. |
| Network rules (specs, disclosure) change | Stale pack | Spec table dated in `zf-social`, with a `zapframe doctor --network-rules` reminder. |

## 9. Open questions

None open. Former questions resolved on 2026-12-04 as D3 (voice as files only), D9 (hardware
floor) and D10 (styles after M8). The render engine (D2) is decided by the bake-off.
