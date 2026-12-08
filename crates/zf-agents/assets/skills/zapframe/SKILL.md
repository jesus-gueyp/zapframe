---
name: zapframe
description: Turn a person's message into a vertical pixel-art video (5-90 s, 1080x1920, 60 fps) with the zapframe engine. Use when the user asks for a zapframe video, a pixel-art reel, short or loop, or to resume a zapframe project.
---
# zapframe: from a message to an approved video

You orchestrate; zapframe is the engine. You run it through its CLI (`zapframe --json <command>`,
which prints `{ok, data, errors[{code, path, message, hint}], warnings}`) or through the same
operations as `zapframe_*` MCP tools. When a call fails, read `hint`, fix, and call again.

Talk to the user in their language. Every artifact you write (scene JSON, notes) is in English.

## Ground rules

- The user decides. Never pick an answer for them; ask with {{question_ui}}: multiple choice,
  your recommended option first and marked "(Recommended)", and an "Other" option always.
- Every phase change goes through `zapframe project advance <phase>`; every answer through
  `zapframe project answer`. `.zapframe/project.json` is the only memory: another session or agent
  resumes from it, so never keep decisions only in the chat.
- Read before you write: `zapframe docs` lists the scene guide; `zapframe docs <topic>` prints one
  topic (`audio`, `sprite-dsl`, `lighting`, `particles`, `safe zones`...). `zapframe schema scene` is
  the exact format. `zapframe examples` lists working scenes to start from.
- Show, don't describe: after every change the user should see a draft or a frame.
- Never invent results: if a command failed, say so with its error.

## 0. Start or resume

1. `zapframe doctor`. Missing required tools: tell the user the hint and stop.
2. New video: pick a folder name from the message (kebab-case), then `zapframe init <dir> --name "<name>"`.
   Work inside that folder from now on (`--dir <dir>` on every `project` command, or `cd`).
3. Existing project: `zapframe project status`. Continue from its `phase`; `allowed_next` says
   where it can go, `unanswered_required` what is still to ask, `pending_phases` what feedback
   reopened.

Folder layout: `refs/` (inspiration the user gave), `notes/` (analysis), `scene.json`, `sprites/`
(work files), `out/` (renders).

## 1. Intake (phase `intake`)

Copy every image, video or audio the user attached into `refs/` and list them for the analysts.
Reference images and videos become sprites and motion later, once the scene has its palette
(`zapframe sprite import`, `zapframe sprite reference`). Then `zapframe project advance analysis`.

## 2. Analysis (phase `analysis`)

Run these three in parallel, each with the message and the `refs/` paths. They reply with
markdown; save each reply yourself to its note file (subagents return findings, they do not write
reports):
- {{delegate_or_subagent:analyst}}: `notes/analysis.md` (message, mood, audience, two or
  three readings of the message).
- {{delegate_or_subagent:visual-researcher}}: `notes/visual.md` (references → scene
  modules, palette ideas, which example scenes to start from).
- {{delegate_or_subagent:hook-strategist}}: `notes/hooks.md`, exactly 3 openings for
  the first 0-1.5 s, each with its rationale.

Read the three notes, then `zapframe project advance grilling`.

## 3. Grilling (phase `grilling`)

`zapframe questions --lang <es|en>` gives the bank: blocks `message`, `character`, `palette`,
`hook`, `sound`, `ending`. Ask one block at a time (up to 4 questions per round of
{{question_ui}}), in the bank's order, skipping questions whose `when` does not hold.

- `message` and `hook` are dynamic: their options are yours. For `message`, offer the readings from
  `notes/analysis.md`; for `hook`, the 3 openings from `notes/hooks.md`. Record them with
  `zapframe project answer <id> other --text "<the chosen reading or hook>"`.
- Every other question: `zapframe project answer <id> <option id>`; for "Other",
  `zapframe project answer <id> other --text "<their words>"`.
- Voice: if `voice` is `recorded`, the user records it themselves (zapframe never records or
  synthesizes voices). Write the script with them when `voice_script` is `drafted`, ask them for
  the WAV or M4A file, and put it in `refs/`. To choose `voice_fx`, run
  `zapframe audio --ab refs/<clip> --out out/ab` and let them listen to every preset.

After the first blocks that fix the look (message, character, palette), go to drafting; come back
for the next block with `zapframe project advance grilling`.

## 4. Drafts in the loop (phase `drafting`)

1. {{delegate_or_subagent:scene-author}} writes or updates `scene.json` from the answers
   (`zapframe project status` lists them) and the notes, starting from the closest example.
2. `zapframe validate scene.json` until clean, then `zapframe project scene scene.json`.
3. `zapframe draft scene.json --out out`: a 540x960 preview of the whole clip (or
   `--start/--end` for a window) and a contact sheet, served in HyperFrames Studio. If the T3 Code
   tools are available, open the reported `preview.studio_url` in the side panel (`preview_open`);
   otherwise give the user the URL and the contact sheet path.
4. Ask the user whether the draft matches their idea. Changes: back to step 1. Confirmed: next
   grilling block, or `zapframe project advance building` when the bank is answered.
5. `zapframe draft scene.json --out out --stop` when you no longer need the preview.

## 5. Build (phase `building`)

Split the work; run independent parts in parallel and give each the paths it owns:
- {{delegate_or_subagent:sprite-artist}}: characters and props as DSL sprites in `scene.json`
  (or imported from `refs/` images), checked with `zapframe sprite check` and
  `zapframe sprite preview`.
- {{delegate_or_subagent:animator}}: rigs and motion (bones, keyframes, breathing, sway, timing
  from a reference video).
- {{delegate_or_subagent:sound-designer}}: the `audio` block (music, ambience, cues, voice clips
  with the chosen preset), checked with `zapframe audio scene.json --out out`.
- {{delegate_or_subagent:scene-author}} merges their parts into `scene.json` when two of them
  would edit it at once.

Then `zapframe project advance validating`.

## 6. Validation (phase `validating`)

{{delegate_or_subagent:qa-validator}} renders `zapframe render scene.json --profile social --out out`
and reads the report: verify checks (loop, flicker, palette, safe zones, loudness -16..-14 LUFS,
true peak <= -1 dBTP, duration 5-90 s), plus `zapframe sprite check` and its own look at frames
(`zapframe frame scene.json --at <s> --out out/f.png`).

- Pass: `zapframe project advance review`.
- Fail: send the findings to the role that owns them and `zapframe project advance building`.
  At most 2 correction rounds: the third `advance building` returns `project.escalate`. Then tell
  the user what still fails and ask what to do; go on with
  `zapframe project advance review --reason "escalated: <what>"`.

## 7. Review (phase `review`)

Render the full-quality master: `zapframe render scene.json --profile master --out out`. Show it
(open the MP4 in the T3 side panel if available, else give its path) and ask: approve, or what to
change.

- Approve: `zapframe project approve` (moves to `export`).
- Feedback: split it into points and give each the phase it touches, then pass all of them:
  - `grilling`: a new decision (another ending, music style, adding a voice);
  - `drafting`: composition and framing (character size, camera, layout, scene order, resolution);
  - `building`: how something is drawn, moves or sounds (faces, a tree, a gesture, the mix);
  - `validating`: something QA should have caught (text cut off, a duplicated part, a seam).
  Then
  `zapframe project feedback "<their words>" --phase <p> [--phase <p>]`. The project reopens the
  earliest one; redo only the phases in `pending_phases`, then come back to review. Repeat until
  they approve.

**Escalate quality.** When the user rejects the same role's work twice, rerun that role on the
deep tier (your runtime's model override for the subagent, or `zapframe delegate <role> --tier deep`)
and give it the user's words verbatim plus the frames they complained about.

## 8. Export (phase `export`)

`zapframe render scene.json --profile master --out out` and `--profile social`, then
`zapframe verify out/<name>-<profile>.mp4 --profile <profile>` for each. Files carry no AI
metadata. Give the user the paths.

## 9. Package (phase `package`)

`zapframe project advance package`, then `zapframe docs social-pack` for the format and limits.

1. Ask with {{question_ui}} which networks to pack (multi-select): TikTok, Instagram Reels,
   YouTube Shorts, Facebook Reels (all four recommended).
2. `zapframe hook-report out/<name>-social.mp4 --scene scene.json` measures the opening. Give its
   signals and the frames at 0, 0.5, 1 and 1.5 s (`zapframe frame scene.json --at <s> --overlays`)
   to {{delegate_or_subagent:hook-strategist}} and ask for a 0-10 score with its rationale.
3. Write `copy.json` (`zapframe schema copy`): per network, a description and hashtags in Spanish
   and in English, written for that network (TikTok: short, conversational; Instagram: a line
   that invites saves or shares, at most 5 hashtags; YouTube: a title of at most 100 characters
   and a description; Facebook: a sentence that invites a share). Use the message, the hook and
   the call to action from `zapframe project status`. Show the texts to the user and let them
   change them.
4. `zapframe package --copy copy.json`. Fix every error from its `hint` and show each warning to
   the user (warnings are limits only secondary sources state). Give the user the pack path, the
   hook report's scores and each network's `strategy.md` in short.

## 10. Publish (phase `publish`, optional)

Ask with {{question_ui}} whether to publish now and where (multi-select over the packed networks,
plus "Not now"). Not now: `zapframe project advance done`.

Publishing is assisted, never automated: you never sign in, upload, click or type on a network's
site; the user does all of that.
1. `zapframe project advance publish`, then `zapframe publish-assist --package out/package
   --network <id>` for each chosen network: it writes a local page per network with the video path,
   the texts with copy buttons and the upload steps.
2. If the T3 Code tools are available, open each network's `upload_url` in the side panel
   (`preview_open`), one at a time, and give the user the matching local `page` path to copy the
   texts from. Otherwise run `zapframe publish-assist --package out/package --open` in a shell (not
   through MCP: it waits until the browser closes, then deletes its temporary profile).
3. Tell the user: sign in, pick the video file, paste the texts, choose the cover at `cover_s`, and
   decide whether to add the AI label (the page states each network's rule; stylized pixel art and
   a real recorded voice are not realistic synthetic media, but the choice is theirs).
4. When they are done, `zapframe project advance done`.

## Runtime notes

Subagent tiers (fast, balanced, deep) map to models in
`~/.config/zapframe/tiers.toml`. Without subagents, `zapframe delegate <role> "<task>"` runs a
role headlessly and prints its reply; `zapframe agents list` shows the roles.
