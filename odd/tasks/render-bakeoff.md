Objective: M0.5 render bake-off. Build the same lake-drop clip with Rust/wgpu (A) and with HyperFrames only (B), measure both, and let the user pick the engine.
Branch: bakeoff/render. Delivery: single-pr. Test runner: each candidate's run.sh plus bakeoff/tools/metrics.py.

## Specs
- S1 "Igual podemos hacer una prueba para comparar el resultado en ambos, basado en la prueba de motor que mencionas. Así podemos decidir con cual quedarnos." Both candidates render `bakeoff/scene/lake-drop.json` per `bakeoff/scene/SEMANTICS.md` and honour its output contract.
- S2 Candidate A: Rust + wgpu (GPU), with raw frames piped to ffmpeg.
- S3 Candidate B: HyperFrames only (WebGL2 or 2D canvas inside the HyperFrames composition), rendered by the `hyperframes` CLI.
- S4 Metrics per PLAN §7.1: user picks blind, export time, peak memory, determinism (two runs give identical sha256), off-palette pixels = 0, flicker in static regions, agent ergonomics (adding fireflies).
- S5 The result is written back into ADR 0002 after the user decides.

## Tasks
- T1 S1 scene spec + semantics: inline, done.
- T2 S1,S2 candidate A in `bakeoff/a-wgpu/`: delegated (writer trigger: parallel unit with T3, disjoint surface).
- T3 S1,S3 candidate B in `bakeoff/b-hyperframes/`: delegated (writer trigger: parallel unit with T2, disjoint surface).
- T4 S4 metrics script plus runs: inline.
- T5 S4 ergonomics test (fresh subagent adds fireflies to each candidate): delegated, one per candidate.
- T6 S4 blind A/B shown to the user: inline.
- T7 S5 ADR 0002 update: inline, done (user chose A). T5 and T6 skipped by user decision.

## Log
- L1 2026-12-04 User: "Este riesgo se puede evitar si cambiamos Rust wgpu por hyperframe completo? Aunque sea chromium. Quizá también podemos usar alguna otra herramienta que nos permita generar pixel art desde código. Igual podemos hacer una prueba para comparar el resultado en ambos, basado en la prueba de motor que mencionas. Así podemos decidir con cual quedarnos."
- L2 2026-12-04 User approved starting the bake-off now ("Sí, arranca ahora"). Repo pushed private ("sube todo"; plan not public).
- L3 2026-12-04 T1 done: lake-drop.json (palette of 32, 3 drops at 1.0, 2.6 and 4.1 s, lantern with flicker and shadows, character grid with breathing) and SEMANTICS.md (exact algorithms and output contract).
- L4 2026-12-04 T2 and T3 done. Both renders are deterministic (A sha 1fd28cb8…, B sha 0a22553c…, each reproduced on a rerun), have 0 off-palette pixels, are exact x4 nearest, and change 0 static sky pixels between f60 and f61. A vs B differ in only 0.3-1.0% of internal pixels, so the same spec gives near-identical images. B added ripple relief and glints beyond the spec. Timing at grid_scale 2: A render 0.84 s, total 1.4 s, RSS 873 MB; B render 9.4 s, total 10.5 s, RSS ~2.6 GB (ps sum overstates). Stress test at grid_scale 4: A render 0.81 s (unchanged); B render 15.3 s (+62%). B chose 2D canvas on the CPU over WebGL2, for determinism across workers.
- L5 2026-12-04 Spec flaws found by both writers: the lantern reflection column reads as a pole, the ripples are nearly invisible under the spec lighting, the lantern floats 8 px above the planks, and the lake is too dark. These belong to the scene, not the engine. To be fixed in SEMANTICS v2 during M2.
- L6 2026-12-04 User chose "A: Rust/wgpu + HyperFrames (Recomendado)". ADR 0002 accepted with the evidence; PLAN D2 updated.
