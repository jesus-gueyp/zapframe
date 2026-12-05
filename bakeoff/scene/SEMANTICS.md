# lake-drop scene semantics (shared by both bake-off candidates)

Both candidates render `lake-drop.json` with exactly these algorithms. The only freedom is how
they are implemented: GPU shaders, CPU, WebGL2 or canvas. Anything not specified here is
the implementer's artistic choice; record each such choice in that candidate's `NOTES.md`.

Coordinates are internal pixels (270×480), origin top-left, y down. Time `t` is in seconds and
frame `n` is at `t = n / 60`, for n = 0..359. Colours are sRGB hex; do the lighting maths in
linear RGB.

## Determinism

- RNG: mulberry32 seeded with `seed`. Draw stars first, then the treeline with its own
  `mulberry32(height_profile_seed)`.
- mulberry32 in 32-bit integer maths:
  ```
  a += 0x6D2B79F5;
  t = imul(a ^ a>>>15, 1|a);
  t ^= t + imul(t ^ t>>>7, 61|t);
  return ((t ^ t>>>14)>>>0) / 4294967296
  ```
- Every frame is a pure function of `n` plus the simulation state. Step the simulation with a
  fixed `dt = 1/240` (4 substeps per frame), starting from rest at t = 0. Rendering frame n twice
  must give identical bytes.

## Layers (back to front)

1. **Sky.** Vertical linear gradient through the stops, in linear RGB. Quantization is
   ordered-dithered with Bayer 4×4 in screen space (see Palette). Only the sky is dithered.
2. **Stars.**
   - For i in 0..count, draw x, y, f, φ, each from the RNG:
     - `x = floor(r()*270)`
     - `y = floor(r()*230)`
     - `f = lerp(twinkle_hz_range, r())`
     - `φ = r()*2π`
   - Level: `L = min_level + (1-min_level) * (0.5 + 0.5*sin(2π f t + φ))`.
   - Colour: `#e8ecf5 * L`, added onto the sky.
   - Size: 1 px.
3. **Moon.** Disc of radius r, plus an additive halo whose falloff is `halo_strength * (1 - d/halo_r)^2`.
4. **Treeline.** Columns of width `segment_w` from x = 0. Each column height is
   `min_h + floor(r()*(max_h-min_h+1))`, filled from `base_y - h` to `base_y`.
5. **Lake** (from y0 to y1).
   - **Height field H.** The grid is `270*grid_scale × (y1-y0)*grid_scale`.
   - **Wave equation.**
     ```
     H_tt = c² (H_xx + s(y)² H_yy) - 2·damping·H_t
     c = wave_speed_px_s
     s(y) = lerp(squash_far, squash_near, (y-y0)/(y1-y0))
     ```
     - Lattice spacing is 1/grid_scale px.
     - Integrate with explicit leapfrog.
     - Boundaries are reflective and damped.
   - **Drop impact.** At `t_impact`, add a Gaussian depression to H:
     ```
     -strength * exp(-(dx² + (dy/s(y))²) / radius_px²)
     ```
   - **Falling drop.** Before impact, a 1×2 px `drop_color` drop falls from `fall_from_y` to y,
     lasting `fall_time_s`, with constant acceleration starting at zero velocity.
   - **Normal.**
     ```
     n = normalize(-dH/dx·normal_strength, -dH/dy·normal_strength, 1)
     ```
     sampled at the pixel centre (bilinear on H).
   - **Base colour.** `lerp(color_far, color_near, depth)`, where `depth = (y-y0)/(y1-y0)`.
   - **Fresnel.** `F = lerp(fresnel_far, fresnel_near, depth)`.
   - **Sky reflection.** Mix in the sky colour sampled at the mirrored y, which is
     `2*y0 - y + n.y*4`, by F.
   - **Moon column.** Pixels within `moon_column_halfwidth_px` of `moon.x + n.x*moon_column_distort_px`
     get `+ moon.color * F * 0.9`. The column narrows linearly to 0 width at y1.
   - **Lantern column.** Same as the moon column, using the lantern x and the lantern light colour
     scaled by the lantern intensity.
   - **Lights.** Lantern and moonlight are applied as described under Lighting.
   - **Splash.** At each impact, emit `particles` particles.
     - Angles are evenly spaced over the upper half circle.
     - Speed is `lerp(speed_px_s, r_i)`, where r_i comes from a dedicated
       `mulberry32(seed + drop_index + 1)`.
     - Particles follow ballistic paths under gravity and are drawn as 1 px.
     - They disappear after `life_s` or when they fall back below their spawn y.
6. **Dock.**
   - Posts first, then planks.
   - Plank gaps are 1 px columns of `gap_color` every `gap_every_px`.
   - The top row of the planks uses `edge_color`.
7. **Lantern.** The body is a rectangle centred on x with its bottom at y. The inner 2×3 glass
   uses `glass_color` and is emissive (no lighting applied).
8. **Character.**
   - Grid rows are drawn top to bottom. The bottom-left of the grid sits at the anchor.
   - Breath: rows in `rows_affected` (inclusive) shift up by `round(amplitude_px * (0.5 - 0.5*cos(2π t / period_s)))`.
     The row directly below the shifted block repeats the colour of its row above, so no hole
     appears.

## Lighting (all lit surfaces: lake, dock, posts, lantern body, character)

- `lit = albedo * (ambient + moonlight·max(0, n·dir) + lantern)`.
- Flat surfaces (dock, character) use `n = (0, 0, 1)`.
- `lantern = color * I(t) * (1 - d/radius)^2` when `d < radius`, else 0.
  - `I(t) = intensity * (1 + Σ amp·sin(2π hz t + phase))`.
  - d is measured from the glass centre.
- **Shadows.** For a pixel p, march from p to the lantern glass centre in 1 px steps. If any step
  lands on an occluder pixel other than p itself, multiply the lantern term by 0.15. Occluders are
  the character pixels and the posts.

## Palette, upscale, output

- **Quantize** every pixel to the nearest palette entry by Euclidean distance in OKLab.
- **Sky dithering.**
  - With `b = bayer4[y%4][x%4]/16 - 0.5`, pick between the nearest two palette entries `a` and `c`.
  - `t` is the pixel's projection between `a` and `c` in OKLab.
  - Use c when `t + b*0.5 > 0.5`.
- Every output pixel must be an exact palette colour, so no off-palette pixels.
- **Upscale** ×4 with nearest neighbour to 1080×1920. No smoothing anywhere.

## Output contract (each candidate)

Run `./run.sh` from the candidate directory. It must produce:

- `../out/<candidate>/clip.mp4`
  - H.264 High, yuv420p, 1080×1920, 60 fps, 360 frames.
  - `-crf 14 -preset slow`, `-movflags +faststart`.
  - No audio.
- `../out/<candidate>/frames/f<n>.png`, lossless RGB at 1080×1920, for n in {0, 60, 61, 156, 250, 300, 359}.
- `../out/<candidate>/frames.sha256`: SHA-256 over all 360 raw RGB24 1080×1920 frames concatenated,
  taken before encoding.
- `../out/<candidate>/timing.json`:
  ```
  {"render_s": <wall time to produce all raw frames>,
   "encode_s": <wall time for ffmpeg>,
   "total_s": <total>,
   "max_rss_mb": <peak resident memory of the whole run, all processes>}
  ```
