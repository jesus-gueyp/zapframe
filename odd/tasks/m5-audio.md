# M5 Audio
Objective: PLAN §7 M5 — earshot integration, procedural music, voice FX presets, mix, loudness, sync. Branch `m5/audio`.
Delivery: ask-on-risk; one PR at the end (user granted commit/PR/merge permission). Test runner: `cargo test --workspace`.

## Specs
- S1 PLAN §7 M5: "Audio: earshot integration, procedural music, voice FX presets, mix, loudness, sync". Exit criteria: "-16…-14 LUFS, ≤ -1 dBTP; voice FX presets (deep, high, radio, monster, robot) A/B approved by the user".
- S2 ADR 0003: "Voice comes only from audio files the user records elsewhere and supplies (zapframe does not record)"; "FX in `zf-audio`: pitch (PSOLA), formant, saturation and distortion, EQ, reverb."; "Music is procedural and seeded."; "Ambience and SFX come from earshot (Python, MIT), run as an optional subprocess or MCP server, pinned in a `uv` venv."; "Mixing hits -16…-14 LUFS with a true peak ≤ -1 dBTP." Not in v1: TTS, third-party music. PLAN §2 `zf-audio`: "Mixer, procedural music (seeded drones, pads, arps, key/tempo from the brief), voice FX (PSOLA pitch, formant shift, saturation and distortion, EQ, reverb, de-noise gate), event sync from render (sparks → crackles), EBU R128 loudness (`ebur128`) and a true-peak limiter. Drives **earshot** for ambience and SFX." PLAN §2 deps: earshot optional, "zapframe still works without it (procedural ambience fallback)".
- S3 User 2026-12-07, music: "Ambient + chiptune (Recomendado)" — "Dos estilos por escena: ambient (drones, pads, arps) y chiptune (pulse, triangle, noise). El chiptune encaja con el pixel art. Es más trabajo."
- S4 User 2026-12-07, voice A/B: "Grabo un clip mío (Recomendado)" — "Me pasas un WAV o M4A de 5–15 s con tu voz. Es el caso real de uso."
- S5 User 2026-12-07, sync: "Auto + cues (Recomendado)" — "Los eventos de la simulación (chispas, gotas, salpicaduras) disparan SFX solos, y además hay cues manuales con tiempo en el JSON de la escena."
- S6 User 2026-12-07, draft: "Sí, mezcla completa (Recomendado)" — "pixel.mp4 del draft lleva la mezcla a 128 kbps y se oye en Studio. Los sonidos de earshot se guardan en caché por hash." The draft loop stays under 15 s (M4 exit criterion).
- S7 PLAN §5: every profile carries "AAC-LC 48 kHz stereo": master 320 kbps, social 256 kbps, draft 128 kbps; metadata scrub covers the audio stream (`-flags:a +bitexact`).

## Tasks
- T1 S2 S5 scene `audio` block (music, ambience, cues, auto events, voice clips), validation, schema, docs. Route: inline. Status: done (feat(scene) commit).
- T2 S1 S2 `zf-audio` core: buffers, decode via ffmpeg, mixer, EBU R128 loudness, true-peak limiter to -15 LUFS / -1.5 dBTP, WAV writer. Route: inline. Status: done (feat(audio) commit).
- T3 S3 procedural music, ambient and chiptune, seeded, loop-aware. Route: delegated writer (parallel with T4: disjoint files, several hundred lines each). Status: done (feat(audio) commit; writer self-verified, parent reran the suite).
- T4 S2 S4 voice FX: PSOLA pitch, formant shift, saturation, EQ, reverb, gate; presets deep, high, radio, monster, robot. Route: delegated writer (parallel with T3). Status: code done (feat(audio) commit); tuning pending the A/B (T7).
- T5 S2 S5 S6 earshot bridge with a hash cache and a procedural fallback; auto events from the scene (drop impacts, sparks, fire, rain). Route: inline. Status: done (feat(audio) commit).
- T6 S1 S6 S7 render/draft mux the mix (AAC 48 kHz stereo, per-profile bitrate), verify checks audio stream, loudness and true peak; `zapframe audio` command. Route: inline. Status: done (feat(cli) commit).
- T7 S1 S4 A/B of the five presets on the user's clip; user approval. Route: inline, waits on the user's recording. Status: done (approved 2026-12-07).
- T8 S1 close: docs, README/PLAN, CI, exit evidence. Route: inline. Status: done (PLAN exit evidence, CI soundtrack step).

## Log
- L1 2026-12-07 User: "Arranca" (start M5 after M4 merged). Choices in S3-S6.
- L2 2026-12-07 Findings: export has no audio stream yet (video-only argv); earshot 1.0.0 installed in the zapframe data dir, `earshot make "<want>" --dur 5 -o x.wav --json` takes about 2.5 s; drop impacts are explicit (`t_impact`), particles are a closed form of time, so auto events come from the scene without rendering.
- L3 2026-12-07 T1-T6 evidence: scene `audio` block + 8 validation codes; zf-audio (music ambient/chiptune: 60 s loop renders in 0.22 s release; voice presets: all six on 15 s in 0.24 s release; EBU R128 via ebur128 + 4x true-peak look-ahead limiter to -15 LUFS / -1.5 dBTP; earshot bridge with FNV cache in the data dir, parallel calls, procedural fallback; auto events from drops, sparks, fire, rain). Encoder muxes AAC-LC 48 kHz (320/256/128 kbps); verify adds audio, loudness (-16..-14 via ffmpeg ebur128) and true_peak (<= -1) checks; draft checks audio without loudness. North-star scenes got audio blocks: social renders of lake-drop, campfire-knight and rain-window pass 16/16 (lake-drop -15.0 LUFS, -1.5 dBTP). campfire-knight draft with audio 2.4 s total (audio 0.1 s cached). Workspace tests 416 passed, clippy clean. Not heard by a person yet; earshot's listen extra is not installed, so no automatic listening check.
- L4 2026-12-07 User: "Me gusta mucho el resultado. Aquí está el audio:" (50 s M4A clip). `zapframe audio --ab` wrote six takes, all -15.1 LUFS / -1.5 dBFS peak. Awaiting A/B verdict per preset.
- L5 2026-12-07 User: "Aprobado" (all five presets, no changes). PLAN M5 marked done; CI step builds the campfire soundtrack without earshot and asserts -16..-14 LUFS, <= -1 dBTP (local: -15.13 LUFS, -1.45 dBTP).
