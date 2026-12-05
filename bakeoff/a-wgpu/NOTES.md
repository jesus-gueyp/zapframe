# Candidate A: Rust + wgpu

Headless wgpu (Metal on the M4), WGSL compute shaders, raw RGB24 frames piped to ffmpeg.

## Build and run

```
cd bakeoff/a-wgpu && ./run.sh
```

`run.sh` builds in release mode, renders into `../out/a-wgpu/` (clip.mp4, frames/, frames.sha256,
timing.json) and runs `check_palette.py`, an independent stdlib-only check that every pixel of the
7 sample PNGs is an exact palette colour (prints `off-palette pixels (7 PNGs): 0`). Idempotent.
Needs `cargo`, `ffmpeg` and `python3` on PATH. The crate has its own `[workspace]`, so it is not a
member of any other workspace. wgpu 30.0.2.

## What runs where

- GPU (WGSL): wave-equation leapfrog (4 substeps per frame, `dt = 1/240`), drop impulses, and one
  shading kernel per internal pixel that does sky/stars/moon/treeline/lake/dock/lantern/character,
  lighting, shadow march, OKLab nearest-palette quantization (with Bayer4 on the sky), the x4
  nearest upscale and RGB24 packing. Output is a 1080x1920 RGB24 storage buffer per frame.
- CPU: scene parsing, mulberry32 RNG setup (stars, treeline, splash speeds), and per-frame scalars in
  f64 (star levels, lantern flicker `I(t)`, breath shift, falling-drop and particle positions).
- Readback is double-buffered (two MAP_READ staging buffers). Frame n-1 is hashed (SHA-256) and written to
  ffmpeg while the GPU renders frame n.
- Every output byte comes from a palette table lookup, so off-palette pixels are impossible by construction.

## Output contract notes

- `render_s`: wall time of a second, render-only pass (no ffmpeg, frames hashed and discarded) run after the
  export. Its hash is asserted equal to the export's hash, which doubles as an in-process determinism check.
- `encode_s`: wall time from ffmpeg spawn to exit during the export pass. Rendering is pipelined into it, so it
  overlaps with render time.
- `total_s`: wall time of the export (scene load, GPU init, render+encode, PNGs). The render-only pass is not
  included.
- `max_rss_mb`: `getrusage` peak of this process plus the largest child (ffmpeg), summed. This is an upper
  bound of the concurrent peak.
- ffmpeg uses the requested flags plus `-vf scale=out_color_matrix=bt709:out_range=tv:flags=accurate_rnd+full_chroma_int`
  and bt709/tv colour tags. Without them the RGB to YUV conversion is BT.601 untagged and colours shift in players.
  `frames.sha256` is over the raw RGB24 frames before this step.
- Sample PNGs are written with no row filter (stdlib checker stays fast); they are lossless RGB8.

## Artistic / interpretation choices (not fixed by SEMANTICS.md)

Deviations from SEMANTICS.md: none. Where the spec was open:

- Lattice: cell centres at `(i + 0.5) / grid_scale` px. H is sampled at the pixel centre with bilinear
  filtering; `dH/dx`, `dH/dy` are central differences of the bilinear field one lattice step either side.
- Gaussian impulse uses `s(y)` at the lattice cell's own y, and is added to both time levels so the pond starts
  at rest (zero velocity) at impact.
- Impact timing: the state at frame n is the state after `4n` substeps. An impulse with `t_impact` is applied to
  the state at step `round(t_impact * 240)`, so frame 60 (t = 1.0) is the first frame with the depression and the
  splash at age 0.
- Boundary: clamped (Neumann) neighbours give reflection, plus an 8-cell border band that multiplies H by
  `1 - 0.04 * k^2` each substep (`k` falls from 1 at the edge to 0) for the damped part.
- Falling drop: `y = from + (y_impact - from) * q^2`, `q = (t - t_impact + fall_time) / fall_time`, drawn 1x2 px with
  its top at `floor(y)`. Visible only before impact.
- Splash angles `pi * (i + 1) / (N + 1)` for i in 0..N (evenly spaced, never exactly horizontal), speed from
  `mulberry32(seed + drop_index + 1)`, one draw per particle in order. `x = x0 + vx*a`, `y = y0 + vy*a + g*a^2/2`.
  Particles are drawn above the lake and below the dock.
- Sky reflection samples the sky gradient (linear, undithered), the twinkling stars and the treeline silhouette
  at the mirrored position. The moon is left to its dedicated column. Reflected stars quantize to dark mauve or
  teal palette entries because the added star light is neutral on a blue base.
- Moon disc is flat palette colour (not dithered), as is the treeline. Halo is added to the sky before dithering.
- Dock: gap columns are at `(x - x0) % gap_every == gap_every - 1` and cut through the top edge row. Posts are
  drawn from the plank top to `post_bottom_y`; as shadow occluders only the visible part (below the planks)
  counts. Gap colour is lit like the planks.
- Lantern: body rows `y-h .. y-1`, columns `x-w/2 .. x+w/2-1`; glass 2x3 centred, centre `(40.0, 293.5)`.
- Shadow march steps from the pixel centre toward the glass centre while `step < distance`; a step counts if its
  pixel differs from the start pixel and is a post or character pixel.
- Bayer 4x4 matrix is the standard `[[0,8,2,10],[12,4,14,6],[3,11,1,9],[15,7,13,5]]`.
- OKLab inputs are clamped to [0, 1] after lighting.
- Breath: `floor(v + 0.5)` (JS `Math.round`) in f64 on the CPU, so the shift does not depend on GPU float rounding.

## Observations for the spec owner

- The lantern column spans the whole lake height, 4 px wide at the top, so above the dock it merges with the
  lantern body (same x range, similar colour) and reads as a pole. Restricting the column to rows below the
  lantern would look better, but it is not what SEMANTICS.md says, so it is not done here.
- With the given parameters the ripples are subtle: peak depression decays to about 0.05 within 0.5 s, and the
  normal only tilts by 0.1 or less outside the first few frames. They show mainly as small star and treeline
  reflection shifts and column wobble.
- The lantern is at y = 297 while the plank top is y = 305, so it floats 8 px above the deck.
