Objective: M1 walking skeleton. Scene → wgpu flat render → ffmpeg 60 fps MP4 → metadata scrub → verify, plus a minimal HyperFrames text overlay. One command: `zapframe render`.
Branch: m1/walking-skeleton (based on m0/foundation). Delivery: single-pr. Test runner: `cargo test --workspace`, clippy `-D warnings`, fmt, CI on 3 OS.

## Specs
- S1 PLAN §7 M1: "**Walking skeleton**: a tiny scene → wgpu flat render → ffmpeg 60 fps MP4 → scrub → verify, plus a minimal HyperFrames text layer". Exit criteria: "10 s 1080×1920 at 60 fps exported on all 3 OS; verify passes; frame-exact determinism on the same machine".
- S2 `zf-render` (wgpu 31, headless). It renders every scene-v0 layer type **flat**, meaning no lighting and no simulation; both come in M2.
  - Per-layer behaviour:
    - `sky_gradient`: linear-RGB gradient through its stops, Bayer-4 dithered when `dither: "bayer4"`.
    - `stars`: mulberry32 positions and twinkle, exactly as in bakeoff/scene/SEMANTICS.md.
    - `disc` and its halo.
    - `silhouette`: column heights from its own mulberry32 seed.
    - `rect`: `edge_color` and `gaps` are honoured; `lit` is ignored in M1.
    - `sprite_instance`: the breath formula from SEMANTICS.md.
    - `water`: a flat vertical gradient from `color_far` to `color_near`. The sim, reflections, drops and splash come in M2.
  - Lights are ignored in M1.
  - Every pixel is quantized to the nearest palette colour in OKLab, and dithering picks between the two nearest, as in SEMANTICS.md. Output is palette-exact.
  - Pixels are upscaled ×scale by nearest neighbour to 1080×1920 RGBA8.
  - Determinism: the same scene and frame give identical bytes on the same machine.
  - Adapter choice: prefer a hardware adapter; otherwise use a software adapter (lavapipe, WARP, SwiftShader) and report which was used. No adapter at all gives error `render.no_adapter`, with an install hint per OS.
- S3 `zf-export` (ffmpeg).
  - Frames are piped as raw RGBA, with no PNG round-trip, plus an optional RGBA overlay PNG sequence composited on top.
  - Profiles (PLAN §5):
    - `master`: 1080×1920, 60 fps, H.264 High, yuv420p, 16 Mbps VBR, maxrate 20M, bufsize 20M.
    - `social`: 12M VBR, maxrate 16M.
    - `draft`: 540×960, 30 fps, CRF 28. Downscaled with `neighbor`, keeping every second frame.
  - Common to all profiles:
    - BT.709 conversion and tags (`scale=out_color_matrix=bt709:out_range=tv:flags=accurate_rnd+full_chroma_int`, `-colorspace bt709 -color_primaries bt709 -color_trc bt709`).
    - Closed GOP with a 1 s keyframe interval.
    - `+faststart`.
  - Scrub (D8): `-map_metadata -1 -fflags +bitexact -flags:v +bitexact -flags:a +bitexact -bsf:v filter_units=remove_types=6`.
  - `verify(mp4, expect)` fails when any of these do not hold:
    - Container and codec: the codec is h264; the profile, pix_fmt, size and fps match the expectation; the frame count matches (via `ffprobe -count_frames`); BT.709 tags are present; `moov` comes before `mdat`.
    - Metadata: no `udta`/`meta`/`XMP_`/`uuid`/`jumb`/`c2pa` boxes carry text. No denylisted string appears in any non-`mdat` box (case-insensitive: `lavf`, `lavc`, `x264`, `ffmpeg`, `ai`-as-word, `openai`, `anthropic`, `claude`, `midjourney`, `stable diffusion`, `generated`, `generator`, `prompt`, `c2pa`, `jumbf`, `trainedalgorithmicmedia`, `digitalsourcetype`, `hyperframes`, `zapframe`). The `mdat` does not contain the x264 SEI signature `x264 - core`.
- S4 `zf-hyperframes`: the minimal text layer.
  - Scene v0 gains optional `overlays: [{type: "text", id, text, y_px, size_px, color, opacity, shadow, start_s, end_s}]`.
    - `y_px` is the text centre in 1080×1920 output coordinates.
    - `size_px` is 24–120.
    - Side margins are at least 120 px, so the text wraps inside 840 px.
    - `color` is any hex value: overlays sit above the pixel art and are exempt from the palette rule. This is documented.
    - Validation: non-empty text, ranges, `start_s < end_s ≤ duration`, unique ids across layers and overlays.
  - zapframe writes a HyperFrames project in a work dir:
    - A transparent composition (1080×1920, scene fps, scene duration) that draws each overlay with a bundled OFL pixel font.
    - It fades 150 ms in and out around `[start_s, end_s]`.
    - It uses a soft shadow when `shadow` is set.
  - It renders the overlay with `hyperframes render --format png-sequence` (RGBA), using the binary that zf-doctor's lookup finds.
  - Overlay frames are deterministic: the same input gives the same bytes on the same machine.
  - If there are no overlays, HyperFrames is not run.
- S5 CLI.
  - `zapframe render <scene> [--out DIR] [--profile master|social|draft] [--keep-work]` validates the scene, renders, composites the overlay, encodes, scrubs and verifies.
    - It writes `<out>/<name>-<profile>.mp4` and `<out>/<name>-<profile>.report.json`.
    - The report holds `frames` (pixel-layer frames), `output_frames` (frames in the delivered file; `verify` reads it and `--frames` overrides it), `frames_blake3` (BLAKE3 over all raw pixel-layer frames), the overlay SHA-256, the adapter, timings per stage, and the verify result.
    - The envelope `data` is that report. The exit code is 1 when validation, render, encode or verify fail.
  - `zapframe verify <mp4> [--profile ...]` runs the S3 verification alone.
  - Both commands have human output and `--json`.
  - Fixture `examples/scenes/m1-skeleton.json`, 10 s at 60 fps:
    - night sky gradient with bayer4, stars, moon disc with halo, treeline silhouette, ground rect, a breathing sprite;
    - one text overlay: "Recuerda tomar un descanso." at y_px 1450, size 48, colour #fff1dc, opacity 0.85, shadow.
- S6 CI: every OS renders `m1-skeleton.json` with `--profile master`, and verify must pass.
  - Linux installs mesa lavapipe (`mesa-vulkan-drivers`) for a software Vulkan adapter, plus ffmpeg.
  - macOS uses brew ffmpeg; Windows uses choco or winget ffmpeg.
  - Node 22 plus hyperframes 0.9.104 are installed into the managed prefix (`$ZAPFRAME_HOME/node`).
  - The run renders twice and asserts that the raw-frame BLAKE3 (`frames_blake3`) is identical.

## Interfaces (the parent wires the CLI; writers keep these signatures)
- `zf_render::Renderer::new(&Scene) -> Result<Renderer, Vec<Issue>>`, plus these methods:
  - `.adapter() -> AdapterReport{name, backend, software: bool}`
  - `.frame_count() -> u32`
  - `.render_all(&mut self, sink: &mut dyn FnMut(u32, &[u8]) -> Result<(), Issue>) -> Result<(), Vec<Issue>>`, where each frame is RGBA8 1080×1920 in order 0..n. It may pipeline readback internally.
  - `.render_frame(n, &mut [u8]) -> Result<(), Issue>`
- `zf_export::{Profile, EncodeSpec{profile, fps, frames, overlay: Option<OverlaySeq>, out: PathBuf}, Encoder::start(EncodeSpec) -> Result<Encoder, Vec<Issue>>}`
  - `Encoder` methods: `.push_frame(&[u8]) -> Result<(), Issue>` and `.finish() -> Result<EncodeReport, Vec<Issue>>`.
  - `verify(&Path, &Expect) -> Outcome<VerifyReport>` and `Expect::for_profile(Profile, frames_at_60fps)`.
  - `OverlaySeq{dir: PathBuf, pattern: String /* ffmpeg -i pattern, e.g. frame_%06d.png */, start_number: u32}`
- `zf_hyperframes::render_overlay(&Scene, work_dir: &Path, hyperframes_bin: &Path) -> Outcome<Option<OverlayOutput{seq: zf_export::OverlaySeq, sha256: String}>>`. To avoid a dependency cycle, zf-hyperframes depends on zf-export for `OverlaySeq`.
- `zf_doctor::find_hyperframes() -> Option<PathBuf>`, a new pub helper exposing the S5 lookup.

## Tasks
- T1 S2 zf-render: done, delegated (writer trigger: parallel unit, surface `crates/zf-render`).
- T2 S3 zf-export: done, delegated (parallel, `crates/zf-export`).
- T3 S4 zf-hyperframes + scene overlays + font asset: done, delegated (parallel, `crates/zf-hyperframes`, `crates/zf-scene`, `assets/fonts`).
- T4 S5 CLI wiring + fixture + `find_hyperframes` + report: inline, done.
- T5 S6 CI + seam check + review: inline, done (CI run 47450591363 green on 3 OS).

## Log
- L1 2026-12-04 User: "procede" (install deps and start M1). Installed hyperframes 0.9.104 into `~/Library/Application Support/zapframe/node`. Installed earshot v1.0.0 from git into `…/zapframe/earshot/.venv` (Python 3.12), because the PyPI name `earshot` is an unrelated VAD package. Doctor hint fixed (6e029ca). Doctor is all green on this Mac.
- L2 2026-12-04 T1-T3 done by writers. zf-render: 7 tests, 600 frames in 0.31 s on Apple M4/Metal. zf-export: 9 tests; added `-metadata:s:v:0 encoder=` and a `setparams` filter because ffmpeg 9.1 kept the encoder tag and dropped the colour tags. zf-hyperframes plus scene overlays: Pixelify Sans OFL font; the overlay renders 10 s in 15.7 s on an idle machine (260 s under build contention). T4 done inline: `find_hyperframes`, `render_cmd.rs` (render, verify and report), the m1-skeleton fixture. The raw-frame hash is BLAKE3 instead of SHA-256 for speed: 5 GB of frames per 10 s clip. Local result: master render 17.7 s total (overlay 14.0, render+encode 3.2, verify 0.5), verify 11/11 passed, `frames_blake3` f0977c03… and `overlay_sha256` 9c197d9e… identical across runs, draft profile ok. Only stream/format tags: handler VideoHandler, isom brands. 100 workspace tests pass.
- L3 2026-12-04 The deep review found 3 major issues (the `ai` denylist false positives in binary tables, the wrong expected frames for draft/30 fps, no cleanup on failure) and 5 minor ones. One balanced writer fixed all of them; 107 tests pass. CI run 47442380038 failed in two places: on macOS, setup-ffmpeg is x64-only, so macOS now uses brew; on Linux, ffmpeg 7 re-applies the stream encoder tag, so verify found lavc/x264 outside mdat. Fix: `zf_export::scrub_remux`, a second stream-copy pass that drops all metadata, run in `Encoder::finish`. The Linux CI job keeps ffmpeg 7 to cover this.
- L4 2026-12-04 CI run 47444583387: macOS and Windows green, including render, verify and determinism. Linux render failed with verify.frames 599/600 on ffmpeg 7.0.2 (johnvansickle static, from setup-ffmpeg); it does not reproduce on 7.1.6 or 9.1 locally. Decision: the ffmpeg/ffprobe floor is now 7.1 in doctor (with a test), and Linux CI uses the BtbN n8.1 build (BtbN no longer publishes 7.1).
- L5 2026-12-04 M1 exit criteria met. CI run 47450591363 is green on ubuntu, macos and windows: a 10 s 1080x1920 60 fps export, verify 11/11, and frames_blake3 plus overlay_sha256 identical across two runs on every OS. Software adapters in CI: Linux llvmpipe/Vulkan, total 33 s (render+encode 21 s); Windows WARP/Dx12, total 497 s (render+encode 475 s), so WARP is about 20x slower than llvmpipe. Follow-ups: the Windows software path needs optimizing, or a warning in doctor; one local overlay run took 196 s against the usual 14 s, to investigate in M4.
