# Scene semantics v2

This is the canonical description of what a zapframe scene renders. It started from the bake-off
semantics (`bakeoff/scene/SEMANTICS.md`, v1) and describes what the renderer implements as of
milestone M2. Where v2 changes v1, the change is called out. Anything not specified here is the
renderer's artistic choice.

Coordinates are internal pixels, origin top-left, y down. Time `t` is in seconds and frame `n` is at
`t = n / fps`. Colours are sRGB hex; all lighting maths run in linear RGB. The output is the internal
canvas upscaled by an integer factor with nearest neighbour to 1080x1920.

## Determinism

- Every frame is a pure function of its number `n` and the scene. Rendering frame `n` twice, in any
  call order, gives identical bytes on the same machine (`render_frame(n)` replays the simulation
  from its start when it is behind).
- RNG is mulberry32. Stars draw from `seed`, a silhouette from its own `seed`, and the splash of drop
  `i` from `mulberry32(seed + i + 1)`.
- Loop orders are fixed: layers back to front, lights and drops in scene order.

## Perfect loop (`canvas.loop: true`)

- Analytic signals are periodic over the duration `T`: star twinkle and light flicker frequencies
  snap to the nearest `k / T` and breath periods to `T / k`. Each snap is a `scene.loop.snapped`
  warning; a scene that already sits on the grid has no warnings.
- Events repeat every `T`: a drop at `t_impact` also acts at `t_impact - T`, so frame 0 already carries
  the ripples and splash of an impact late in the previous period.
- Stateful simulations prewarm over one period before frame 0.
- The last `loop_crossfade_s` (default 0.5 s) blends, in linear light before quantization, toward the
  prewarm frames one period back, so frame `N - 1` flows into frame 0. `zf_render::loop_seam` measures
  the seam: the change from the last to the first frame divided by the change from the last-but-one to
  the last. A seamless loop is about 1; the north-star scene is checked to stay at or below 1.5.

## Lighting

Applies to `rect` layers with `lit: true`, lit sprites and the water of a scene that has `lights`. A
scene without lights renders every layer flat, byte for byte as before lights existed.

- `lit = albedo * (ambient + sum directional * max(0, n.dir) + sum point)`.
- Ambient and directional colours are pre-multiplied by their `strength`. Flat surfaces use
  `n = (0, 0, 1)`; sprites with `normals: bevel` tilt their normals over 3 px from the alpha edge.
- Point light: `color * I(t) * (1 - d/radius)^2 * n.L` for `d < radius`, where `L` points to the light
  raised `12` px in front of the canvas (so flat surfaces dim with distance but never go black next
  to the light) and `I(t) = intensity * (1 + sum amp * sin(2 pi hz t + phase))`.
- Shadows: with `casts_shadows`, march 1 px steps from the pixel toward the light; an occluder pixel
  other than the pixel's own multiplies that light's term by `shadow_strength` (default 0.15).
  Occluders are rects with `occludes_light` and sprites with `occludes_light`.
- Rim light: an edge pixel of a sprite (an empty 4-neighbour) glows toward each point light its edge
  normal faces, by `rim.color * strength * max(0, en.dir) * falloff`.
- Atmosphere: after lighting a layer mixes toward `atmosphere.color` by `strength * depth`; additive
  layers (stars, halo) fade by `1 - strength * depth` instead.
- Water is the exception: it takes diffuse light from ambient and directional lights only. Point
  lights reach it as glints and light columns (see below). v1 lit the lake with the lantern too, which
  painted a hard-edged disc of light on the water behind the dock; v2 drops that.

## Palette and output

- Every pixel is quantized to the nearest palette colour by Euclidean distance in OKLab, so every
  output pixel is an exact palette colour.
- Only the sky gradient is dithered (Bayer 4x4 in screen space: between the nearest two colours `a`
  and `c`, with `t` the projection between them, take `c` when `t + b * 0.5 > 0.5` and
  `b = bayer4[y % 4][x % 4] / 16 - 0.5`). Dither positions are world-stable, so static areas never
  flicker.
- Palette advice for water: pick sky, water and reflection colours from one ramp (same hue family,
  steps of about 0.04 in OKLab lightness). A reflection that mixes two ramps of different hue lands
  between them and the nearest-colour step shows as a hard band.

## Water

The first `water` layer of a lit scene is simulated; further water layers render as a flat gradient.

### Wave simulation

- Height field `H` on a lattice of `grid_scale` cells per pixel, `270 * grid_scale` by
  `(y1 - y0) * grid_scale`, stepped by explicit leapfrog with `dt <= 1/240` (an even number of
  sub-steps per frame):

  ```
  H_tt = c^2 (H_xx + s(y)^2 H_yy) - 2 * damping * H_t
  c = wave_speed_px_s,  s(y) = lerp(squash_far, squash_near, (y - y0) / (y1 - y0))
  ```
- Borders reflect, with a damped band of 8 cells along the edge. A scene whose speed is too fast for
  the lattice fails validation (`scene.water.unstable`).
- Drop impact: at `t_impact` a Gaussian depression `-strength * exp(-(dx^2 + (dy / s)^2) / radius^2)`
  is added to both time levels, so the impact starts at rest.
- Falling drop: before the impact a 1x2 px `drop_color` speck falls from `fall_from_y` to `y` in
  `fall_time_s`, with constant acceleration from rest.
- Normal: `n = normalize(-dH/dx * normal_strength, -dH/dy * normal_strength, 1)`, bilinear height at
  the pixel centre.

### Glints

A Blinn-Phong specular of every directional and point light on the rippled surface, viewer straight
on (half vector `normalize(L + (0, 0, 1))`, exponent 32), with the same falloff as the diffuse term.
Flat water barely glints away from a light; a ripple that tilts the normal toward the half vector
lights up, which makes ripples readable on a dark lake.

### Reflection

- Base colour `lerp(color_far, color_near, depth)` with `depth = (y - y0) / (y1 - y0)`, lit and glinted
  as above.
- Fresnel `F = lerp(fresnel_far, fresnel_near, depth)`.
- The water mirrors every layer drawn before it that sits above the waterline and needs no lighting:
  sky gradient, stars, disc with its halo, silhouette (the water draws what the canvas shows there,
  not a separate sky). A water pixel at `(x, y)` reads the mirrored pixel
  `(x + n.x * 14, 2 * y0 - y + n.y * 8)` (clamped to the canvas above the waterline) and mixes it in by
  `F`. The ripple normal therefore shakes the moon's real reflection, stars and treeline, and flat
  water mirrors them still. The reflection is not dithered.
- Reflection needs lights: in a scene without lights the lake is the flat gradient.

### Light columns

Each `reflection.columns` entry names a `disc` layer or `point` light. Below the source (a disc: from
`y0`; a point light: from its y plus the 12 px it hangs above the surface) the column adds the source
colour (times the light's flickering intensity) as per-row segments:

- Every row has a world-stable hash (of the row and column index, never of the frame) that sets the
  segment's sideways offset, its width and whether the row is lit at all, so the column breaks into
  dashes of light instead of a pole.
- The ripple normal moves a segment sideways by `n.x * distort_px` and shifts which hash a row sees by
  `n.y * 5` rows, so the dashes shimmer where ripples pass.
- With `nt` the distance below the source over the distance to `y1`: the half width is
  `halfwidth_px * (1 - 0.7 nt)` (times 0.3 to 1.0 per row), the share of lit rows falls from about
  0.7 to 0.3 and the brightness `F * 0.9 * (1 - 0.55 nt)`. Strongly tilted water lights more rows.

### Splash

Every impact emits `particles` 1 px specks in `splash.color`, emissive (not lit), drawn with the
water layer:

- Angles are evenly spaced over the upper half circle: `pi * (i + 1) / (particles + 1)`.
- Speed is `lerp(speed_px_s, r_i)`, `r_i` from `mulberry32(seed + drop_index + 1)` drawn in particle
  order.
- Particles follow `y = y0 + vy * age + 0.5 * g * age^2`, `x = x0 + vx * age` and disappear after
  `life_s` or when they fall back to their spawn height.
- With a loop the same events repeat every `T`, including the part of a splash that crosses the seam.

## Layers

Back to front, as in v1: sky gradient (linear RGB gradient), stars (1 px, level
`min_level + (1 - min_level) * (0.5 + 0.5 * sin(2 pi f t + phi))`, added onto the sky), disc with
additive halo `strength * (1 - d / halo_r)^2`, silhouette (columns `segment_w` wide, heights from the
silhouette seed), water, then rects (posts, planks with 1 px gaps and a top edge row, lantern) and
sprites. A lantern rests on the planks when its rect's bottom equals the planks' top; v1's scene left it
8 px above. Sprite breath shifts the rows in `rows` up by
`round(amplitude * (0.5 - 0.5 * cos(2 pi t / period)))`, the row below the shifted block repeating the
row above it.
