# M7 Social pack
Objective: PLAN §7 M7 — social pack es/en, hook report, assisted publishing in T3. Branch `m7/social`.
Delivery: one PR at the end (user choice). Test runner: `cargo test --workspace`.

## Specs
- S1 PLAN §7 M7: "Social pack es/en, hook report, assisted publishing in T3". Exit criteria: "Packs for 4 networks; upload pages open in the T3 panel with nothing automated".
- S2 PLAN §3 step 9: "**Package.** The files plus, **per network**, a bilingual description, hashtags and a reach strategy: Facebook, Instagram, YouTube Shorts and TikTok each get their own pack. The strategy follows how each network ranks: retention and completion, rewatch/loop, shares and saves, posting window, cover frame, captions and on-screen text, trending audio caveat. A hook score with the rationale is included." PLAN D5: "Descriptions and hashtags are **bilingual, es and en**, per network."
- S3 User 2026-12-08, texts: "Agente redacta, zapframe valida (Recomendado)" — "El agente escribe descripción y hashtags por red e idioma; `zapframe package` valida límites de cada red (caracteres, nº de hashtags, enlaces), añade lo determinista (specs, regla de etiquetado, estrategia por red, portada) y escribe el pack."
- S4 User 2026-12-08, hook score: "Medido + juicio (Recomendado)" — "zapframe mide en 0–1.5 s: tiempo hasta el primer cambio visible, movimiento, contraste, texto en pantalla y su legibilidad en zonas seguras, sonido en el primer segundo. El hook-strategist da nota 0–10 con su razón y el informe junta ambas."
- S5 User 2026-12-08, publishing: "Página local + panel (Recomendado)" — "`zapframe publish-assist` escribe una página HTML local por red con la ruta del MP4, los textos con botón de copiar y el enlace de subida. El skill abre la página de subida de cada red en el panel de T3. Fuera de T3 abre el navegador por defecto con un perfil temporal que se borra al cerrar."
- S6 PLAN §3 step 10 and ADR 0004: "The user picks the networks. Each upload page is opened in the T3 panel browser; the user signs in, and zapframe shows the file path and texts to paste. Nothing is automated on the network's site." No credentials requested or stored; no site driven programmatically.
- S7 PLAN §5 disclosure note: "The package states each network's labelling rule. ... Whether to label stays the user's call." PLAN §8 risk: "Spec table dated in `zf-social`, with a `zapframe doctor --network-rules` reminder."
- S8 User 2026-12-08, delivery: "Un PR al final (Recomendado)" — "Como M6: rama m7/social, commits por unidad, un PR cuando el exit criterion se cumpla."
- S9 ADR 0001: no LLM client inside zapframe; the host agent writes the texts and the hook judgment.

## Design (parent, 2026-12-08)
- New crate `zf-social`:
  - `networks`: a dated table of the four networks with id (`tiktok`, `instagram_reels`, `youtube_shorts`, `facebook_reels`, the same as `zf_scene::safe_zones`), upload URL and steps, text limits, video limits, disclosure rule, cover note, source URLs, and `checked` date. Values without a primary source are marked `verified: false`. Breaking them gives a warning, not an error.
  - `copy`: the agent's `copy.json`, with a JSON schema exposed by `zapframe schema copy`. Validation codes are `package.copy.*`.
  - `hook`: signals measured from the social MP4's first 1.5 s, decoded with ffmpeg so the frames include the text overlays, combined with the agent's score.
  - `pack`: writes `out/package/`.
- CLI:
  - `zapframe hook-report <video> [--scene]` prints the measured signals.
  - `zapframe package [--dir] --copy <copy.json> [--network ...] [--out]` writes the pack.
  - `zapframe publish-assist [--package] [--network ...] [--open]` writes the local pages.
  - `zapframe doctor --network-rules` reports how old the table is.

## Tasks
- T0 S1-S9 Parent skeleton: the `zf-social` crate with the module stubs and shared types (`HookSignals`, `measure` signature), `main.rs` stubs and the feature document. Route: inline. Status: done.
- T1 S2 S3 S7 S9 Unit A: network table, `copy.json` format and validation, strategy text, pack writer, `zapframe package`, `zapframe schema copy`. Route: delegated writer (parallel unit A; disjoint surfaces, several hundred lines). Status: done.
- T2 S4 Unit B: hook measurement from the MP4, the measured score, `zapframe hook-report`. Route: delegated writer (parallel unit B). Status: done.
- T3 S5 S6 S7 `zapframe publish-assist` (local pages, copy buttons, `--open` with a temporary browser profile) and `doctor --network-rules`. Route: inline after T1. Status: done.
- T4 S1-S9 Skill sections 9-10, the hook-strategist score, docs (README, PLAN, guide topic), an end-to-end run with 4 networks and upload pages opened in the T3 panel. Route: inline. Status: done.

## Log
- L1 2026-12-08 User: "Ataca primero todos los issues y al terminar pasemos al M7" (issues done: PRs #20-#22). M7 choices in S3-S5 and S8.
- L2 2026-12-08 Research (secondary sources flagged): TikTok caption 2,200 (API) / 4,000 in app (unverified), upload at tiktok.com/tiktokstudio/upload (secondary). Instagram caption 2,200, hashtags capped at 5 since Dec 2025 (secondary). YouTube title 100 and description 5,000 (secondary), more than 60 hashtags ignores them all, 3 shown above the title (primary). Facebook Reels 3-90 s, 9:16, 24-60 fps (primary); caption limit unknown. AI labels: all four networks require them only for realistic synthetic media (primary for Meta and YouTube). Safe zones already live in `zf_scene::safe_zones` (checked 2026-12-06).
- L3 2026-12-08 T0-T2 done. Unit A: `CopyFile` (es/en optional so a missing language is a validation code), 4-network table (TikTok/Instagram max durations 600/180 s are unverified guesses), strategy with every S2 heading plus disclosure, pack in `out/package` (refuses foreign non-empty folders), extra warnings `package.master_missing` and `package.network.duration`. Writer A wrote tests and code in one pass (no observed RED). Unit B: ffmpeg decode of 0-1.5 s at 30 fps scaled to 1080x1920; signals first_change_s (frame_change >= 0.005), motion, contrast, text + covered_by, sound_dbfs; score 2.5/2/1.5/2.5/1.5, tuned on synthetic videos only. Seam: fmt, workspace clippy and tests clean.
- L4 2026-12-08 T3 done, test-first (RED observed for publish pages, CLI and doctor). `publish-assist` writes `publish/<id>.html` and `index.html`. Links, steps, names and AI-label rules come from the static network table; `package.json` is untrusted (security review), so an unknown id is refused. `--open` launches the first Chrome/Edge/Brave/Chromium/Firefox found (or `ZAPFRAME_BROWSER`) with a temporary profile, puts `--` before the URLs for Chromium, waits for the browser to close and deletes the profile. Deviation from S5: not the system default browser, because a temporary profile needs the browser binary. `--open` blocks, so in T3 the skill opens the upload pages in the panel instead. `doctor --network-rules` prints the table with its age (stale after 90 days).
- L5 2026-12-08 T4 done. Skill sections 9 (package) and 10 (publish: T3 panel via `preview_open`, else `--open` in a shell), hook-strategist scores the finished hook, guide topic `social-pack`, README, PLAN M7 done.
- L6 2026-12-08 Exit run in scratch: m1-skeleton social render. The first `hook-report` missed a caption popping in at 0.5 s (mean frame change 0.003 < 0.005). Added a changed-pixel share (channel diff >= 24, share >= 0.2 %; twinkle noise 0.01-0.03 %, caption 0.4 %); RED test with a faint 400x40 box. After the fix: first change 0.53 s, score 2.6/10 (no sound, caption in every network's bottom band). The strategy now says "Fix before posting" when the network covers the hook text (implemented before its test, no RED observed). The pack for 4 networks wrote with only `package.master_missing`. `publish-assist` wrote 4 pages. All 4 upload URLs opened in the T3 panel; each redirected to its sign-in, and TikTok, YouTube and Facebook carried the upload page as the return target. Nothing was clicked or typed.
