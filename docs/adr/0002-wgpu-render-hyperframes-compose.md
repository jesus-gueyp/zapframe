# 0002 — Rust/wgpu renders pixels; HyperFrames composes

Date: 2026-12-04. Status: accepted after the M0.5 bake-off (PLAN §7.1, odd/tasks/render-bakeoff.md L4).

**Context.** The CPU, GPU and memory targets need a native GPU renderer. The product is
built around HyperFrames (HTML → video), which runs on Chromium.

**Decision.**
- `zf-render` (wgpu) renders the pixel layer, with its lights, shadows and simulations, at
  internal resolution, upscales it by an integer factor and streams raw frames to ffmpeg.
- The layer enters a generated HyperFrames composition as one lossless video, and HyperFrames
  adds text, hook titles and drafts.
- The final encode and the metadata scrub happen in Rust.

**Consequences.**
- The best render performance, with a single source of truth for the visuals.
- The HyperFrames pass only composites.
- Cost: a lossless intermediate file per render. The fallback is a Rust-only text path.

**Bake-off evidence (lake-drop, 6 s, 60 fps, Apple M4).** Both engines produced near-identical
images from the same spec: 0.3–1% of internal pixels differ, both are deterministic with 0
off-palette pixels. wgpu rendered in 0.8 s against 9.4 s for HyperFrames on a CPU canvas, and stayed
at 0.8 s with a 4x finer simulation, where HyperFrames went to 15.3 s. Peak memory was ~0.9 GB
against ~2.6 GB. Character quality does not depend on the engine; it is handled in M3.
