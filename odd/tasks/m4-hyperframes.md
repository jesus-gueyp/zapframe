# M4 HyperFrames bridge
Objective: PLAN §7 M4 — drafts, preview server, T3 panel, hook titles, safe-zone overlays. Branch `m4/hyperframes`.
Delivery: ask-on-risk; one PR at the end (user granted commit/PR/merge permission). Test runner: `cargo test --workspace`.

## Specs
- S1 PLAN §7 M4: "HyperFrames bridge: drafts, preview server, T3 panel, hook titles, safe-zone overlays". Exit criteria: "Draft loop under 15 s per iteration; preview opens in T3".
- S2 PLAN §3.4: "`zapframe draft` → a 540×960, 30 fps, few-seconds preview plus a contact sheet. It is opened in the **T3 side panel** when the `t3-code` MCP is present (the skill calls `preview_open` on the HyperFrames preview URL); otherwise the URL and file path are printed." Superseded on fps by S6.
- S3 User 2026-12-06, preview: "Opcion 1, pero que si el cli y el agent detectamos que se puede usar T3, que se abra automaticamente en la panel lateral." Option 1 was: "`zapframe draft` renderiza el pixel art a 540x960, arma un proyecto HyperFrames con ese video y los textos, y arranca `hyperframes preview` en segundo plano. Devuelve la URL para abrirla en el panel de T3, donde se puede reproducir y avanzar cuadro a cuadro." Finding: the `t3` CLI has no command to open a URL in the side panel, so the CLI detects T3 (`T3CODE_THREAD_ID`) and reports it in the envelope; the agent opens the URL with the t3-code `preview_open` tool (assumption).
- S4 User 2026-12-06, safe zones: "4 redes, guía + aviso (Recomendado)" — "TikTok, Instagram Reels, YouTube Shorts y Facebook Reels. En el preview se ven las zonas que tapa la interfaz de cada red (encendidas o apagadas) y `validate` avisa cuando un texto cae en ellas. Las medidas las investigo con fuentes y las dejo fechadas."
- S5 User 2026-12-06, hook titles: "Nuevo tipo con estilos (Recomendado)" — "Un overlay `hook` con unas 4 entradas animadas (pop, golpe, máquina de escribir, deslizar) en tipografía pixel, con contorno y fondo para que se lea, y varias variantes de borrador para comparar ganchos."
- S6 User 2026-12-06, draft length: "Opcion 1, pero procuremos siempre que los fps sean 60. Es el formato final esperado, que tenga una tasa de refresco super óptima para que sea agradable al ojo humano." Option 1 was: "Por defecto renderiza el clip completo a 540x960 y 30 fps, sin los pases pesados de QA del master; con `--start/--end` se renderiza solo un tramo." So drafts are 540x960 at 60 fps (assumption: the `draft` export profile moves from 30 to 60 fps).

## Tasks
- T1 S1 S2 S6 `zapframe draft`: draft profile 540x960 at 60 fps, full clip or `--start/--end`, without the master's heavy passes, timing reported, contact sheet; draft loop measured against 15 s. Route: inline. Status: done (288e8c2 60 fps; draft command in the T1+T2 commit).
- T2 S1 S3 preview: HyperFrames draft project embedding the draft video plus overlays, `hyperframes preview` in the background, URL and T3 detection in the envelope, stop command; preview opened in the T3 panel. Route: inline. Status: done (T1+T2 commit).
- T3 S1 S5 `hook` overlay: pop, slam, typewriter, slide entrances, pixel font with outline and backing, draft variants to compare hooks. Route: inline. Status: done (T3 commit).
- T4 S1 S4 safe zones: researched, dated per-network UI zones; preview guides with toggles; `validate` warnings for text in a zone. Route: inline (research delegated). Status: pending.
- T5 S1 close: docs, README/PLAN, CI, exit-criteria evidence. Route: inline. Status: pending.

## Log
- L1 2026-12-06 User: "Adelante, arranca" (start M4 after M3 merged). Choices in S3-S6.
- L2 2026-12-06 T1+T2 evidence: m1-skeleton full 10 s draft total 3.3 s (render+encode 2.3, contact 0.1, verify 0.2, preview 0.7) vs 19.7 s for `render --profile draft`; Studio opened in the T3 panel via preview_open showing the video track and the live text track. HF spawns set HYPERFRAMES_NO_TELEMETRY, DO_NOT_TRACK, HYPERFRAMES_NO_UPDATE_CHECK. Workspace tests 361 passed.
- L3 2026-12-06 T3 evidence: `hook` overlay (pop/slam/typewriter/slide, 16-offset hard outline, rgba backing, sizes 48-160); draft writes hook-<entrance>.html variants listed by Studio; thumbnails of the 4 variants checked; final render of a hook scene verified 12/12 with the hook visible. Plain enum unknown values now report `scene.unknown_value` at the field path (was .../field/type). Workspace tests 365 passed.
