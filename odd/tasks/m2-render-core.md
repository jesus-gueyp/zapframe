Objective: M2 render core. Lights, normals, shadows, wave/fluid/particle/cloth sims and perfect loops, proven by 3 north-star clips the user approves.
Branch: m2/render-core (from main). Delivery: single-pr, conventional commits per unit. Test runner: `cargo test --workspace`, clippy `-D warnings`, fmt, CI on 3 OS.

## Specs
- S1 PLAN §7 M2: "Render core: lights, normals, shadows, palette/dither, wave, fluid, particle and cloth sims". Exit criteria: "The 3 north-star clips reviewed and approved by the user; flicker metric under threshold; ≥ 60 fps internal render on an M-series Mac".
- S2 PLAN §4 quality bar, verbatim:
  - "Water ripples use a damped 2D wave equation on a sim grid that is finer than the pixel grid, then down-sampled to height-normals for lighting (the drop-in-a-lake test)."
  - "Fire and smoke use a stable-fluids solver."
  - "Cloth uses Verlet integration."
  - "Foliage uses a wind field plus per-plant spring constants." (assumption: deferred to M3 with the character rig; no north-star clip needs it)
  - "Light. Per-pixel normals, multiple coloured lights, warm and cool contrast, flicker driven by the fire simulation, cast shadows away from each light, rim light, atmospheric perspective by depth layer."
  - "Sub-pixel motion is expressed through palette-ramp shading, never blur." / "Dithering is stable in world space, so static areas never flicker."
  - North-star clips: "a drop falling into a lake at night, with moon reflection and ripples; the campfire knight from the prototype; rain on a window with a city bokeh behind it."
- S3 User decisions 2026-12-04 (verbatim choices):
  - Duration: "10 s, loop perfecto (Recomendado)" — each clip is 10 s and its last frame flows into its first.
  - Knight: "Rehacer la fogata previa (Recomendado)" — same composition as the approved campfire video (`../campfire`, the pixel-art version, not ASCII), now with real light, shadows, simulated fire and smoke.
  - Text: "Sin texto (Recomendado)" — no overlays on north-star clips.
  - Review: "Video + frames en el panel (Recomendado)" — each iteration shows the draft MP4 and 3 full-size key frames in the T3 panel; the user approves or comments clip by clip.
- S4 Lake scene flaws from the bake-off (render-bakeoff L5) are fixed in SEMANTICS v2: "the lantern reflection column reads as a pole, the ripples are nearly invisible under the spec lighting, the lantern floats 8 px above the planks, and the lake is too dark."
- S5 Determinism stays: same scene gives identical frames on the same machine (`frames_blake3`), including with stateful sims. `render_frame(n)` keeps working for any n (assumption: by replaying the sim from its prewarm start).
- S6 Perfect loop (technical design, assumption): `canvas.loop: true` makes analytic signals periodic over the duration T (flicker and twinkle frequencies snapped to k/T with a warning), schedules sim events periodically, prewarms stateful sims by one period, and crossfades the final window in linear light toward the prewarm frames, so output frame N-1 flows into frame 0. A QA check measures the loop seam.
- S7 Flicker metric: "flicker (cell-change rate in static regions)" (PLAN §3.6) is computed per render and reported; threshold set from the north-star clips and enforced in tests.

## Tasks
- T1 S2 light: pack lights (ambient, directional, point with flicker), lit rects/sprites, per-pixel normals (sprite bevel from alpha), cast shadows from `casts_shadows` lights via occluders, rim light, atmospheric perspective by depth. Route: delegated (context backstop; one unit). Status: done.
- T2 S5 S6 stateful frames + perfect-loop framework + water wave sim (moved from T3). Route: delegated (context backstop). Status: done.
- T3 S2 S4 water reflections, light columns, splash, SEMANTICS v2 (docs/scene-semantics.md), lake north-star scene. Route: delegated. Status: done, awaiting user review (v1 shown).
- T4a S2 engine: particles, stable-fluids fire and smoke, fire-driven light, Verlet cloth. Route: delegated. Status: done.
- T3b S2 S3 lake v2: reflect lit layers (dock, character), remove the hard bands, integrate the moon reflection into the broken column. Route: delegated after T4b. Pending.
- T4b S2 S3 campfire knight north-star scene (rebuild of `../campfire` pixel version), fire look. Route: delegated. Status: done (partial look: ground light bands, knight front not warm enough), awaiting user review.
- T5 S2 rain on glass (beads, trails, refraction) + city bokeh north-star → user review. Pending.
- T6 S1 S7 flicker metric, loop-seam check, ≥ 60 fps benchmark, CI, PLAN/README updates, close. Pending.

## Log
- L1 2026-12-04 User: "1. Abre los PRs en cadena y haz merge de ellos. Procura que sean conventionall commit los commits y que el MR use la skill que usualmente usamos para proyectos de Yoomi. 2. Procede con M2. Más tarde te daré acceso a un machine de Windows que quizá podemos usar para acelerar las pruebas y el CI en Windows, es una pc que tiene GPU dedicada"
- L2 2026-12-04 PRs #1–#3 merged into main with conventional merge commits (4e4d928, b8b7316, ec32373). M2 decisions S3 taken via questions. RDD is off globally, so no native review; checks are tests + CI + user review of clips.
- L3 2026-12-04 T1 done by a writer: lights packed (header word 7), lit rects and sprites, bevel normals, an occluder pass with 1 px march shadows, rim light, atmosphere plus per-layer depth, and 9 new validation codes; layer records grew to 24 words; 7 of 8 storage bindings are now used. A scene without lights stays byte-identical (pinned by SHA on m1-skeleton and full_scene). Benchmark: 600 frames in 0.26→0.27 s. All workspace tests pass. Frame 120 of lake-drop shows the warm lantern on the planks.
- L4 2026-12-04 T2 done by a writer: stateful sims with replay (render_frame is independent of call order), `canvas.loop` + `loop_crossfade_s` (prewarm over one period, HDR crossfade, snapped signals warn `scene.loop.snapped`), and the water leapfrog sim with impulses, falling drops, height normals and a Blinn-Phong glint (ripples were invisible with diffuse only), plus a CFL check `scene.water.unstable`. Lake loop seam ratio 1.07. 600 lit-lake frames take 0.47 s (1272 fps). The device now needs 9 storage buffers per stage (`render.limits` if missing), so CI must confirm lavapipe and WARP. 150 tests pass.
- L5 2026-12-04 T3 done: lake v1 shown to the user, review pending. CI run 47461138298 failed on Ubuntu with SIGSEGV in the zf-render sim tests on lavapipe. It does not reproduce locally in Docker (ubuntu 24.04 lavapipe, arm64 and amd64, CPU and memory limited). The next run (47466548889, T3) passed on Ubuntu. A gdb step now backtraces any future crash.
- L6 2026-12-04 T4a done by a writer (status partial: no RED evidence, tests written after the code). particles (closed-form and periodic), fire (stable fluids with smoke), a light driven by the fire (`driven_by`), Verlet cloth. Storage buffers went from 9 to 8 (one PIX buffer and one SIM buffer), pinned by a test. Fire, 300 embers and a flag render 600 frames in 0.87 s; loop seam 1.08. 181 tests pass. Look issues to fix in T4b: the flame reads as a column without tongues, smoke is invisible, and the fire light paints a disc on the sky.
- L7 2026-12-04 User on lake v1, about the 3 points I raised (1: dock and character not reflected, 2: two hard horizontal bands in the water from the mirrored sky gradient, 3: the moon's disc reflection sits low and competes with the column): "Ajustalos." Queued as T3b after T4b, because both edit render.wgsl.
- L8 2026-12-04 CI 47470224311 (beff580): Ubuntu SIGSEGV again, now in zf-render tests/fx. gdb shows it on thread "zf-gpu-setup" during device and pipeline creation, inside libvulkan_lvp (AMD EPYC 7763 runner), while other test threads are also compiling. Hypothesis: concurrent lavapipe/LLVM shader compilation. Fix to apply after T4b: a process-wide mutex around GPU setup in Renderer::new. Windows job of run 47466548889 is still running after more than 1 h (WARP).
- L9 2026-12-04 T4b done by a writer. New opt-in fields: `fire.flame_min`, `fire.lick`, `fire.smoke.start_px`, `point.height_px`. Smoke takes ambient and directional light only; the old "disc" was the point light lighting the smoke. The scene has 47 colours and renders 600 frames in 4.7 s total, verify 11/11; 194 tests pass. Open look issues: the ground light pool is posterised into 5–6 concentric bands, and the knight's front is only mildly warm. GPU setup is now serialised by a process-wide mutex (fix for L8, commit 3205bd7).
