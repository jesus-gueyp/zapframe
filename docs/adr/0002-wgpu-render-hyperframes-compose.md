# 0002 — Rust/wgpu renders pixels; HyperFrames composes

Date: 2026-12-04. Status: proposed — decided by the M0.5 bake-off (PLAN §7.1).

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
