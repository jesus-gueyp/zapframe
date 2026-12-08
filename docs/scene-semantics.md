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
- RNG is mulberry32. Stars draw from `seed`, a silhouette from its own `seed`, the splash of drop
  `i` from `mulberry32(seed + i + 1)` and every particle spawn from its own mulberry32 stream (see
  Particles). The fire's noise is a lattice hash of its cell and the step clock, never a stateful
  generator.
- Loop orders are fixed: layers back to front, lights and drops in scene order. No simulation uses
  atomics or any order-dependent float accumulation: every kernel writes only its own cell or point,
  and the one reduction (the fire's heat) is summed by a single thread in row-major order.
- Stateful simulations (water, fire, cloth) advance only through the frame steps, never through the
  frame being asked for, so `render_frame(n)` in any order equals `render_all`.

## Perfect loop (`canvas.loop: true`)

- Analytic signals are periodic over the duration `T`: star twinkle and light flicker frequencies
  snap to the nearest `k / T`, breath periods to `T / k` and the gust frequency of every wind
  (particles, cloth) to the nearest `k / T`, and bokeh twinkle frequencies, bokeh drift periods and
  glass cycles to `k / T` and `T / k`, and rig motion periods (`sway`, `bob`, `weight_shift` `period_s`, `twitch`
  `every_s`) to `T / k`. Each snap is a `scene.loop.snapped` warning; a scene
  that already sits on the grid has no warnings.
- Events repeat every `T`: a drop at `t_impact` also acts at `t_impact - T`, so frame 0 already carries
  the ripples and splash of an impact late in the previous period.
- Particles are periodic by construction (see Particles): the picture at `t + T` is the picture at
  `t`, so their crossfade blends identical frames.
- Bokeh and glass are closed forms of time with a period dividing `T` (see Bokeh and Glass): like
  particles, the picture at `t + T` is the picture at `t`.
- Time windows, opacity keyframes and the scene fade are read modulo `T` (see Time windows, opacity
  and fades), and hidden simulations keep running, so masking never breaks the prewarm.
- Stateful simulations (water, fire, cloth) prewarm over one period before frame 0. A clip that does
  not loop still runs its fires and cloths for 6 s before frame 0, so it starts burning and settled
  rather than from a cold, flat start.
- The last `loop_crossfade_s` (default 0.5 s) blends, in linear light before quantization, toward the
  prewarm frames one period back, so frame `N - 1` flows into frame 0. `zf_render::loop_seam` measures
  the seam: the change from the last to the first frame divided by the change from the last-but-one to
  the last. A seamless loop is about 1; the north-star scene is checked to stay at or below 1.5.

## Lighting

Applies to `rect` layers with `lit: true`, lit sprites and the water of a scene that has `lights`. A
scene without lights renders every layer flat, byte for byte as before lights existed.

- `lit = albedo * (ambient + sum directional * max(0, n.dir) + sum point)`.
- A point light can be driven by a fire (see Fire-driven light).
- Every light can have a time window (`start_s`, `end_s`, `fade_s`) that ramps its strength or
  intensity (see Time windows, opacity and fades).
- Ambient and directional colours are pre-multiplied by their `strength`. Flat surfaces use
  `n = (0, 0, 1)`; sprites with `normals: bevel` tilt their normals over 3 px from the alpha edge, and
  sprites with `normals: dome` round the whole silhouette: the normal of an opaque cell tilts away from
  the centre of the sprite's opaque bounding box like an ellipsoid with that box's half width and half
  height as semi-axes, `n.xy = 0.9 * (cell - centre) / half size` (clamped to length 0.9), so the side
  facing a light reads lit and the far side dark, whatever the sprite's size. Use `dome` for compact
  bodies (a knight, a rock, a shield) and `bevel` for thin or tall shapes (a sword, trees).
- Point light: `color * I(t) * (1 - d/radius)^2 * n.L` for `d < radius`, where `L` points to the light
  raised `height_px` (default `12`) in front of the canvas (so flat surfaces dim with distance but never
  go black next to the light; a taller light, say 70 for a campfire, lights flat faces and a sprite's flat
  front much further away, since `n.L = h / sqrt(d^2 + h^2)` for a flat surface at distance `d`) and `I(t) = intensity * (1 + sum amp * sin(2 pi hz t + phase))`, times the heat of the
  fire that drives the light, if any.
- Shadows: with `casts_shadows`, march 1 px steps from the pixel toward the light; an occluder pixel
  other than the pixel's own multiplies that light's term by `shadow_strength` (default 0.15).
  Occluders are rects with `occludes_light` and sprites with `occludes_light`. An occluder never
  shadows its own layer (the march ignores pixels of the layer being lit): a knight is shaded by its
  normals, so its fire-facing side is lit instead of being eclipsed by the rest of the knight; it still
  casts shadows on every other layer (the ground behind it, a shield beside it). Where occluders
  overlap, the last layer in order is the one that counts.
- Rim light: an edge pixel of a sprite (an empty 4-neighbour) glows toward each point light its edge
  normal faces, by `rim.color * strength * max(0, en.dir) * falloff`.
- Atmosphere: after lighting a layer mixes toward `atmosphere.color` by `strength * depth`; additive
  layers (stars, halo) fade by `1 - strength * depth` instead.
- Smoke is the second exception: it takes ambient and directional light only (see Fire and smoke), so the
  fire's own light never paints a lit disc of smoke over the sky behind it. The rule for backdrops is the
  same: sky, stars, discs and silhouettes are emissive and never take point light, and baked sprites of a far
  scene (a castle, a distant forest) set `lit: false`.
- Water is the exception: it takes diffuse light from ambient and directional lights only. Point
  lights reach it as glints and light columns (see below). v1 lit the lake with the lantern too, which
  painted a hard-edged disc of light on the water behind the dock; v2 drops that.

## Palette and output

- Every pixel is quantized to the nearest palette colour by Euclidean distance in OKLab, so every
  output pixel is an exact palette colour.
- The sky gradient is dithered (Bayer 4x4 in screen space: between the nearest two colours `a`
  and `c`, with `t` the projection between them, take `c` when `t + b * 0.5 > 0.5` and
  `b = bayer4[y % 4][x % 4] / 16 - 0.5`). Dither positions are world-stable, so static areas never
  flicker.
- `lit_dither: true` on a lit `rect`, a lit `sprite_instance` or the `water` layer dithers the lit
  result as well (default false, so a scene without it renders as before). `a` is the nearest palette
  colour and `c` the colour that brackets the lit colour best with it: among the colours whose
  projection `t` of the lit colour on the segment `a -> c` lies in `(0, 1]`, the one minimising the
  squared distance from the lit colour to that projection plus `0.25 |c - a|^2` (OKLab). The pixel is `c`
  when `t + b > 0.5`, with `b = (m / 64) + 1/128 - 0.5` and `m = 4 * bayer4[y % 4][x % 4] +
  [0, 2, 3, 1][(y / 4 % 2) * 2 + x / 4 % 2]` (Bayer 8x8, 64 levels), screen-fixed so it is world-stable.
  A light falloff or a reflected gradient then fades through the palette ramp as a dither pattern
  instead of snapping into concentric bands, and every output pixel is still an exact palette colour.
  Static regions under a steady light never change between frames; under a flickering light the pattern
  moves with the light (about 13 % of the pixels of the campfire's pool per frame, against 8 % for hard
  bands), because a pixel flips when its colour crosses its threshold.
- Palette advice for water: pick sky, water and reflection colours from one ramp (same hue family,
  steps of about 0.04 in OKLab lightness). With `lit_dither` the gradient of the reflected sky dithers
  between ramp steps and shows no hard band (the lake's rows never change mean luma by more than a
  fraction of a step); without it a reflection that mixes two ramps of different hue lands between them
  and the nearest-colour step shows as a hard band.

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
  water mirrors them still. The reflection itself is not dithered; with `lit_dither` the mixed result is
  (see Palette and output). A disc that a light column names as its source is not mirrored as a disc:
  its body is left out of the reflection (its halo stays) and the column draws it (see Light columns).
- Lit objects: a `rect` or `sprite_instance` with `reflect_base_y` (the y where the object meets the
  water, for the lake's dock its post bottoms at 336) is mirrored by the first water layer about that
  line, whatever its position in the layer order after the water. A water pixel at `(x, y)` shows the
  object pixel at `(x + n.x * 14, 2 * base - y + n.y * 8)` when that pixel is above `base` and opaque,
  lit like the object itself (lights, shadows and rim), darkened to 80 %, mixed in by
  `min(2.2 F, 0.9)` (a near object reflects more of itself than the far sky). Later layers cover earlier
  ones. Posts that end at the base continue into the water, the planks, lantern and character appear
  upside down further down, and the ripple normal shakes them like the sky.
- Reflection needs lights: in a scene without lights the lake is the flat gradient.

### Light columns

Each `reflection.columns` entry names a `disc` layer or `point` light. Below the source (a disc: from
`y0`; a point light: from its y plus its `height_px`, 12 by default, above the surface) the column adds the source
colour (times the light's flickering intensity) as per-row segments:

- Every row has a world-stable hash (of the row and column index, never of the frame) that sets the
  segment's sideways offset, its width and whether the row is lit at all, so the column breaks into
  dashes of light instead of a pole.
- The ripple normal moves a segment sideways by `n.x * distort_px` and shifts which hash a row sees by
  `n.y * 5` rows, so the dashes shimmer where ripples pass.
- With `nt` the distance below the source over the distance to `y1`: the half width is
  `halfwidth_px * (1 - 0.7 nt)` (times 0.3 to 1.0 per row), the share of lit rows falls from about
  0.7 to 0.3 and the brightness `F * 0.9 * (1 - 0.55 nt)`. Strongly tilted water lights more rows.
- A disc source (the moon) also draws its own reflection here, as glitter, not as a second disc: in the
  rows where the mirrored disc would be (`|y + n.y * 5 - (2 y0 - disc.y)| < r`), each row has its own
  hash for a sliver centred at `x_disc + (h - 0.5) * 0.6 chord + n.x * distort_px`, half as wide as
  `chord * (0.25 + 0.75 h')` where `chord = sqrt(r^2 - dy^2)`, lit with probability 0.7 (a little more in
  tilted water) at brightness `min(1.6 F, 1)` of the disc colour. The mirrored moon is therefore a
  denser, brighter patch of the same shimmering column, made of horizontal slivers that move with the
  ripples, with no solid disc.

### Splash

Every impact emits `particles` 1 px specks in `splash.color`, emissive (not lit), drawn with the
water layer:

- Angles are evenly spaced over the upper half circle: `pi * (i + 1) / (particles + 1)`.
- Speed is `lerp(speed_px_s, r_i)`, `r_i` from `mulberry32(seed + drop_index + 1)` drawn in particle
  order.
- Particles follow `y = y0 + vy * age + 0.5 * g * age^2`, `x = x0 + vx * age` and disappear after
  `life_s` or when they fall back to their spawn height.
- With a loop the same events repeat every `T`, including the part of a splash that crosses the seam.

## Particles

A `particles` layer is an emitter of 1 or 2 px specks (`kind` presets: embers, sparks, rain, snow;
every field of the layer overrides its preset; see the schema for the preset values). A particle's
state is a closed form of time, so there is no GPU state, any frame is exact and a loop repeats
exactly.

- Slots and cycle: the emitter has `N = ceil(rate * life_max)` slots (at most 2048). Slot `i` is
  reborn every `C = N / rate` seconds at the phase `o_i = mulberry32(mix(seed, i, 0xFFFFFFFF)) * C`.
  `seed` is `scene.seed ^ ((layer index + 1) * 0x9E3779B1)` and `mix` is the Murmur3 finaliser of
  `seed`, `i` and the cycle number.
- With a loop, `C` becomes `T / m` where `m = round(T / C)` clamped to `1..floor(T / life_max)`: every
  slot is reborn a whole number of times per period and the spawn stream index is the cycle number
  modulo `m`, so the state at `t + T` equals the state at `t`. The effective rate is then
  `N / C`, close to the asked one.
- At time `t`: `k = floor((t - o_i) / C)`, `age = t - o_i - k * C`. The spawn is drawn from
  `mulberry32(mix(seed, i, k))` in this order: lifetime in `life_s`, two numbers for the position
  (`line`: the first along the segment; `rect`: x then y; `point`: unused), then `vx`, `vy` in their
  ranges. A particle with `age >= life` is not shown. Before frame 0 particles already exist (a clip
  starts in steady state).
- Motion, with `kd = drag`, `g = gravity`: `x = x0 + vx (1 - e^(-kd a)) / kd`,
  `y = y0 + (vy - g/kd)(1 - e^(-kd a)) / kd + (g/kd) a` (`x0 + vx a`, `y0 + vy a + g a^2 / 2` without
  drag), plus the wind, which drag does not damp: with `A(t) = accel * (1 + gust * sin(w t + phase))`
  the displacement is the double integral of `A` from the particle's birth time (closed form), so a
  gust moves particles that were born before it. A particle at or below `ground_y` is gone.
- Drawing: the head is the pixel `floor(x), floor(y)` (2x2 from there for `size_px: 2`); a trail adds
  the pixels `head - j * v / |v|` for `j = 1..trail_px` along the velocity at that age. The colour
  is `ramp[floor(age / life * len)]`. Later slots overwrite earlier ones. The CPU rasterises all of
  it into a per-frame map of palette indices; the compose pass draws it in layer order. Emissive
  particles ignore the lights; the others take the flat-surface lighting of any lit layer.

## Fire and smoke

A `fire` layer is a Stam stable-fluids solver (velocity `u, v`, temperature `T`, smoke density `S`)
on a `grid` of `gw x gh` cells stretched over the region `x0..x1`, `y0..y1`. Units are cells and
seconds. One simulation step is `dt = 1 / (2 fps)`: two per frame, at sub-steps `0` and `substeps / 2`
of the frame's `substeps` (4 at 60 fps). Per step, in this order:

1. Fuel: in the bottom 3 rows, within `half_width` of the fuel centre, `T = max(T, f * m)` with
   `m = 1 - (dx / half_width)^2` and `f = strength * ((1 - jitter) + 2 * jitter * noise)`; the noise is
   value noise of `(0.3 x, 9 t)`. The fuel's air also wobbles sideways: `u` moves 25 % of the way (times
   `m`) toward `jitter * 10 * (2 noise' - 1)`, another noise field.
2. Curl `w = dv/dx - du/dy` (central differences), then forces: vorticity confinement
   `eps * (N_y w, -N_x w)` with `N` the normalised gradient of `|w|`, buoyancy `-buoyancy * T` on `v`
   (up is negative y), and drag: `(u, v) *= 1 - drag * dt`.
3. Semi-Lagrangian advection of `(u, v)` (bilinear back-trace, clamped).
4. If `viscosity > 0`, two Jacobi iterations of `(1 + 4a) x = b + a * sum(neighbours)` with
   `a = viscosity * dt`.
5. Projection: divergence, 16 Jacobi pressure iterations from zero pressure, subtract the gradient.
   Pressure is 0 above the top row and beyond the left and right edges (air flows in at the sides and
   out of the top) and mirrored below (the ground).
6. Advection of `T` and `S`: `lost = T * min(cooling * dt, 1)`, `T -= lost`,
   `S = S * (1 - dissipation * dt) + amount * lost` with smoke dissipation 1 per second and
   `amount` from `smoke` (0.35 when the fire has no `smoke` block: the flame never depends on whether
   smoke is drawn).

Rendering at the pixel centre, sampling the grid bilinearly:

- Smoke first: with `s = clamp(S, 0, 1)`, the colour `smoke.colors[min(floor(s * len), len - 1)]` is lit
  by the ambient and directional lights only (a flat surface under them, never a point light) and mixed
  over the layers below by `s * opacity`, faded over the outer 14 % of the region's sides and top so it
  never ends at a hard edge. With `smoke.start_px > 0` the weight is also multiplied by
  `clamp((y1 - y - start_px) / max(start_px / 2, 1), 0, 1)`: no smoke in the first `start_px` above the
  fuel base (the region's bottom edge), fading in over half that again, so the plume starts above the
  flame instead of muddying its foot. Its alpha mix is the only blending; quantization to the palette
  follows.
- Detailed smoke (`smoke.detail` above 1, opt-in): the density no longer lives on the fluid grid. It has its own
  grid `detail` times finer each way (two extra arrays `SH`, `SH2` in the shared simulation buffer, no new
  binding). After the fluid step's advection and before its commit, one kernel advects `SH` into `SH2` for
  every fine cell (fields, all optional: `detail` 1 to 4, `turbulence_px_s` 0 to 400, `turbulence_scale_px` 2 or more,
  `wind_px_s` -400 to 400, `dissipation_per_s` and `top_dissipation_per_s` 0 or more, `ragged`, `self_shadow` and
  `warm_strength` 0 to 1, `warm_color`, `warm_px` above 0, `dither`; a bad `detail` is `scene.fire.smoke.detail`,
  any other bad value `scene.fire.smoke.param`) at pixel position `p` (px from the region's top left), then `SH2` is committed:
  1. Velocity: the fluid's new `(u, v)` sampled bilinearly (cells per s, scaled to px per s by the cell size),
     plus the curl-noise turbulence `turbulence_px_s * scale * (dpsi/dy, -dpsi/dx) / (2 e) * smoothstep(0.1, 0.7, hf)`
     with `hf` the height above the fuel base as a fraction of the region, `e` 0.6 px and the stream function
     `psi = 0.65 vnoise((x, y + 35 t) / scale) + 0.35 vnoise((x + 17, y + 1.7 * 35 t) / (0.45 scale))`
     (`scale` is `turbulence_scale_px`; the pattern scrolls up with the plume, so eddies ride along and the field
     stays divergence free and deterministic: a function of position and the step clock), plus the wind
     `wind_px_s * smoothstep(0, 1, hf)` along x: nothing at the fuel, full at the top of the region.
  2. Semi-Lagrangian back-trace of `SH` (bilinear, clamped indices), then dissipation
     `SH *= 1 - min((dissipation_per_s + top_dissipation_per_s * hf^2) * dt, 1)`: the plume thins as it
     rises.
  3. Source: `SH += amount * lost * puff`, with `lost` the heat the coarse temperature loses at the cell's
     back-traced position (`T * min(cooling * dt, 1)`, the same as the fluid's own) and
     `puff = mix(1, 2 * noise(p / 3.5, rising 45 px/s), ragged)`: a unit-mean noise that breaks the smoke into
     puffs at birth.
  Rendering reads `SH` bilinearly at the pixel centre, `s`, then: `ragged` erodes it,
  `s += ragged * (0.5 - n) * 0.5 * clamp(3 s, 0, 1)` with `n` a plume-carried noise (holes and ragged edges
  where the density is low, the dense core stays), the coverage is `s * opacity` times the same edge and
  `start_px` factors as above (the start line is moved by up to a third by noise, so the plume's foot is not a
  flat edge, and fades in over 90 % of `start_px` with a smoothstep), and the colour is the
  interpolation of `smoke.colors` at `s * (len - 1)` (continuous, no bands). Shading, in linear light: ambient and
  directional lighting of a flat surface as before, times `mix(1, exp(-0.45 tau), self_shadow)` where
  `tau` is the sum of `SH` at 6 samples 2.5 px apart towards the first directional light (the density between
  the pixel and the moon: the top of a plume is lighter than its underside), then a mix towards `warm_color`
  of `warm_strength * k^2` with `k = clamp(1 - d / warm_px, 0, 1)` and `d` the distance in px to the fuel
  centre at the base (the fire's glow on the smoke; none without `warm_color`); the layer's atmosphere then
  applies. With `dither: true` the pixel's result is quantised with the Bayer-8 ramp dither of `lit_dither`
  (between the palette colours bracketing the blended colour; world-stable, so it is both the coverage and the
  shade that are dithered and the plume fades into the background without flat bands or a hard silhouette),
  and only pixels with coverage above 0.03 are touched, so background without smoke never changes. Without
  `dither` the pixel is quantised to the nearest palette colour. A fire without `detail` (or 1) renders
  exactly as before, byte for byte; the other new fields do nothing without `detail`.
- Then the flame, emissive and opaque: with `Te` the temperature read at the pixel, where
  `Te > flame_min` (default 0.08) the pixel is `ramp[floor(clamp(Te, 0, 0.9999) * len)]`. A ramp that runs
  white-yellow core, orange, red tips spreads over temperatures 0 to 1, so raising `flame_min` drops the
  coolest colours and ends the flame at a hot, sharp edge.
- Licking tongues (`lick > 0`): `Te = T + lick * (n - 0.5) * clamp(T / 0.25, 0, 1) * (1 - 0.6 * clamp(T, 0, 1))`
  with `n = 0.6 vnoise(0.28 x, 0.14 y + 9 t) + 0.4 vnoise(0.6 x + 7, 0.3 y + 16 t)` in pixel coordinates and
  `t` the simulation clock, so the noise scrolls upwards with the flame. It tears the outline of the cool
  tips into tongues, fades to nothing where there is no heat (no flame appears in empty air) and is weaker
  in the hot core. `lick = 0` (the default) draws the smooth field.

### Fire-driven light

A point light with `driven_by: "<fire id>"` has the intensity
`intensity * (1 + flicker) * heat`. Once per frame, before compose, one GPU thread sums `T` over the
lower 40 % of the fire's rows in row-major order and writes
`heat = clamp(mean T / 0.18, 0, 3)` to the shared simulation buffer; the lighting reads it in the same
frame (no readback). A default campfire sits near 1; strength 0 is 0, so the light goes dark. The heat
is calibrated for the default buoyancy, cooling and drag; a taller, faster-cooling fire has a lower mean,
so scale the light's `intensity` for the look you want.

### Campfire look

The north-star campfire uses a 120 x 128 grid over a 120 x 196 px region (cells about 1 x 1.5 px): a fuel
strip 26 px wide with `jitter` 1 and `strength` 1.3, `buoyancy` 75, `vorticity` 8, `cooling_per_s` 5.5,
`flame_min` 0.2 and `lick` 1.4 give a flame with a wide base and licking tongues; a smoke block with
`start_px` 44 lets a plume form above the flame. Its smoke is detailed (`detail` 2, 240 x 256 density cells):
`opacity` 0.6, `amount` 0.55, `turbulence_px_s` 60 at 9 px, `wind_px_s` 14, dissipation 1.2 per s plus 2.4 at the top,
`ragged` 0.8, `self_shadow` 0.6, a warm tint (`warm_color` the light orange, 60 px, 0.35) and `dither`: a thin
column that leaves the flame tips, widens and curls into wisps, drifts to the right and thins with height,
lighter on the side the moon lights, with a faint warm cast near the flame and a dithered edge. The ground sprite has
`lit_dither`, so the fire's light pool is a dithered gradient, and the knight, rock and shield use
`normals: dome`. The cool lights are weak enough (ambient 0.5, moon from the upper right, so the
fire-facing left of a body gets no moonlight) that the fire's orange wins on the side facing it, while the
far side keeps the cool blue.

## Cloth

A `cloth` layer is a grid of `cols x rows` Verlet points, `spacing_px` apart, laid flat at rest from
`(x, y)` to the right and down, each point holding a position, its previous position and a scratch
position in 3D (z toward the viewer). A tiny fixed z offset per point (`(((7 i + 13 j) mod 11) / 11 - 0.5) * 0.4`
px) lets gravity fold the sheet out of its plane. Per sub-step (`dt = 1 / (fps * substeps)`):

- Pinned points (`pin`: `top_row`, `left_column`, `top_corners`, `top_left`, `top_right`) are held at
  their rest position.
- Integrate: `p' = p + (p - prev) * (1 - damping * dt) + a dt^2` with
  `a = (wind_x, gravity, wind_z)`, `wind_x = accel * (1 + gust * sin(w t + phase))` and
  `wind_z = accel * (0.3 + 0.7 * sin(2 pi f_z t - 0.6 i + phase))`, a ripple travelling across the
  columns at `f_z = 3 * gust_hz` (0.8 Hz without a gust, snapped to `k / T` in a loop).
- 8 Jacobi relaxations (so the result is in the current buffer) of the structural (distance
  `spacing`) and shear (`spacing * sqrt 2`) constraints: a point moves by
  `stiffness / 2 * sum((rest - length) * unit)` over its constraints, each counting 0.5, or 1 when the
  other end is pinned.

Rendering is the x-y projection, quad by quad as two triangles under the pixel centre; where the
sheet folds over itself the largest z wins. The normal is the interpolated smooth normal of the
points (`cross(p[i+1] - p[i-1], p[j+1] - p[j-1])`), turned to face the viewer, and lights shade the
band colour `colors[floor(row / (rows - 1) * len)]` by it (flat when the scene has no lights or `lit`
is false).

## Bokeh

A `bokeh` layer is a set of out-of-focus lights: `count` discs drawn once from the layer's own `seed`
(mulberry32, in a fixed order per disc: x, y, radius, warm or cool pick, colour pick, brightness,
twinkle frequency, twinkle phase, drift phase). A disc picks warm when `u < warm_ratio` (an empty list
falls back to the other) and then one colour of its list. There is no blur filter. A pixel at distance
`d` of a disc of radius `r` has coverage `clamp((1 - d / r) / softness, 0, 1)`, so a disc is solid
inside `r * (1 - softness)` and fades to nothing at `r`; the pixel is lit when coverage exceeds the
Bayer 8x8 threshold of its canvas coordinates. The threshold depends only on the pixel, so the dither
never crawls while a disc is still. A lit pixel adds `colour * level` (linear light, times the haze
fade of `depth`) to what is behind, so overlapping discs add up, and is then quantised flat to the
palette (a lit disc pixel is never dithered by the sky). `level` is `brightness * (1 + amp * sin(2 pi
hz t + phase))` with the optional twinkle; the optional drift moves the centre on a circle of radius
`amp_px` with period `period_s`. In a loop `hz` snaps to `k / T` and the drift period to `T / k`.
Up to 256 discs.

## Glass

A `glass` layer is a window pane (rect `x0..x1`, `y0..y1`) with water on it, drawn over every layer
before it. Everything is a closed form of time with period `cycle` (`cycle_s`, default `T`, snapped to
`T / k` in a loop): there is no GPU state, any frame is exact, and the loop is perfect without the
prewarm doing any work. The CPU computes the beads and drops of frame `n` and rasterises them into a
per-pixel map; the shader reads it. Rendering: pixels of the pane that are not water show the scene
behind, darkened by `darken` and mixed toward `tint` by `tint_amount` in linear light.

**Lens.** Every bead or drop is a tiny lens. A pixel at `q` of a lens centred at `c` shows what is
behind the glass at `floor(c + (c - q) * refract)`: the composed layers before the glass at that
point (sky, buildings, bokeh, rain, anything), so the view is inverted and `refract` times wider than
the bead, shrunk into it. The result is multiplied by `gain` (water gathers light). On a lens with
radius of at least 2 px the outermost ring (1 px) on the side facing away from the light (outward
normal . light below -0.15) is multiplied by `rim` (the dark lower rim), and one pixel at
`c + L * 0.55 r` (two for a drop 4 px wide or more), where `L` is the unit 2D direction toward the
light, is the `highlight` colour. `light` names a point light (L points from the lens to it) or a
directional light (L is its `dir` x and y); without it L points straight up.

**Beads.** A grid of square cells `2 * radius_px[1]` wide covers the pane. Per cell, in a fixed order,
mulberry32(`seed`) draws a presence number (a bead exists when below `density`), its centre (kept
inside the cell), a radius `min + (max - min) * u^2` (skewed small), a birth time, a renew flag
(`u < 0.35`) and a refill factor. A bead's radius is `r * grow(age / grow_s) * fade`, `grow` a
smoothstep. A renewing bead starts a life at its birth time each cycle and shrinks away over the last
1.5 s before the next (`fade`); the others are permanent.

**Sliding drops.** Drop `i` of `count` starts its hang at `(i + 0.7 u) / count * cycle`. It is pinned
at its start point, round, and grows to its radius `r0` (from `radius_px`) over `hang_s`, swallowing the
beads it reaches. Its run is then simulated once, when the scene is built, with a fixed step of 1/240 s
and stored as samples, so its state at any `t` is a lookup (closed form in `t`, periodic over `cycle`,
independent of the order frames are drawn in):

- Speed: it accelerates (time constant 0.3 s) toward a terminal speed proportional to its current
  radius, so bigger drops run faster; the drop's average speed, stalls included, is drawn from
  `speed_px_s` toward its larger end for larger drops, and the run is time-scaled so it crosses the
  pane in exactly `distance / average`.
- Stalls: with `stutter > 0` it brakes (0.05 s) at dry spots 18 to 68 px apart and rests there for
  `stutter / (1 - stutter)` times the time a gap takes at speed, times 0.4 to 1.6; then it starts again
  from rest.
- Path: mostly straight down with a small sideways jog (`dx = slope * dy`, slope up to
  `0.025 * wobble_px`) whose direction flips at most stalls (80 %).
- Merging: when its head touches a live bead (centre within the head's radius plus half the bead's),
  the bead is absorbed: the head's area grows by the bead's area (up to `1.5 r0` in radius), the
  speed jumps by `2.5 * terminal * bead area / head area` and decays back, and the head is pulled
  toward the bead by its share of the combined mass. A running head sheds `0.35 * radius` px² of area
  per pixel of travel onto the trail (down to `0.8 r0`).
- Shape: the head is stretched along its motion by `s = 1 + 0.6 * smoothstep(v / v_ref)`
  (`v_ref` three quarters of its starting terminal speed): `rx = r / sqrt(s)`, `ry = r * sqrt(s)`, so
  `ry / rx` goes from 1 at rest to 1.6 at speed with the area kept. Above its centre it is a teardrop:
  it reaches `ry * (1 + 0.7 n)` up and narrows to `1 - 0.6 n` of its width toward that tip
  (`n = smoothstep(v / v_ref)`, `neck` in `glass_shapes`), the narrow neck that joins the trail. The
  lens, rim and highlight shading of beads applies to the head.

The drop disappears below the pane; validation rejects a slowest speed that cannot leave within the
cycle (`scene.glass.drops_slow`).

**Absorbing and refilling.** A bead a drop absorbs vanishes at that instant and regrows after
`refill_s * (0.3 + 0.7 u)` seconds over `grow_s`, so the drop leaves a trail free of beads that
refills with fine beads. Drops are simulated in start order, each seeing the beads earlier drops
absorbed. A bead's state at any `t` is closed form: the latest birth or regrowth start at or before `t`,
taken modulo `cycle`.

**Mist and trails.** With `mist`, the bare pane (not a lens) is lifted toward `mist.color` by
`mist.amount` in linear light wherever `density * (1 - clear)` exceeds the pixel's Bayer-8 threshold
(world stable). `clear` is 0 except on a trail: the rows a drop's centre crossed carry a strip centred on
its path, `trail_width` times the head's half width when the head passed, that is fully clear when fresh
and re-mists over `refill_s` (`clear = 1 - smoothstep(age / refill_s)`, the strip narrowing to half its
width), so a trail is a crisp clear cut through the haze that fades back, tapering toward its old end.
With `streak > 0` and a `highlight`, one pixel per trail row, `0.6` fresh half widths from the path
toward the light, is the wet sheen: mixed toward the highlight colour by `streak` where
`(1 - min(1, 2 age / refill_s))^2` exceeds the Bayer-8 threshold, so it dries into a dotted line over
the first half of the re-misting. With `residue > 0` a drop leaves residual micro-droplets behind its
head, on average `residue` per 100 px of run at irregular gaps (0.3 to 1.7 times the mean), plus one
where it leaves each stall: 0.5 to 1.5 px lenses centred on a pixel, with a highlight pixel toward the
light (or their centre pixel), drawn from their own seed so they never change the motion. They stay
until the drop hangs again, shrinking away over the last 1.5 s of its cycle. Without `mist`, `streak` and
`residue` a pane renders as before they existed.

Limits: at most 8192 bead cells, 32 drops. `zf_render::glass_shapes(scene, id, t)` returns the beads,
residual droplets (`residue`) and drops (`drop`, with `neck`) of frame time `t` for tools and tests.
Validation: `scene.glass.mist` (mist `amount` or `density` outside 0..1) and `scene.glass.trail`
(`trail_width` outside 0.2..1.5, `streak` outside 0..1, `residue` outside 0..30).

## Rain behind glass

The `rain` preset is drawn as a `particles` layer before the glass, so the glass lenses it like any
other layer. For a window, override the preset: `emissive: true` (the streaks are lights seen
outside), a dim ramp colour, `depth` for haze, `vx_px_s` for the wind slant, `life_s` long enough to
cross the pane and a small `trail_px`. A far and a near layer with different speeds, trail lengths
and ramps give depth. The `rain-window` north-star scene uses two.

## Palette design for lit sprites

A lit sprite's colours are albedo: `lit = albedo * (ambient + directional + point)`, then the nearest
palette colour. Choose the sprite albedos as neutral, mid-brightness palette entries (a steel grey, a dirt
brown, a blue surcoat) rather than night colours, tint the ambient and moon lights cool (a blue palette
colour) and the fire light warm (an orange one): the same albedo then lands on a cool dark entry in the
moonlight and on a warm bright one by the fire, so every colour needed is a palette ramp (cool 8 to 10
steps, warm 6 steps, a ramp per material only where it matters). Palette entries serve as albedo and as
light result at once, which is how the campfire-knight scene fits 47 colours. Backdrops that no point light
should reach (castle, far forest) are baked at their final colour with `lit: false`.

## Sprite DSL

A sprite is a text grid (or several layered ones, `parts`): each character of `grid` is a cell, and the sprite's `legend` says what colour each
character is. This section is enough to author a character from a text brief. `zapframe schema scene` lists
every field; `examples/scenes/test/sprite-dsl.json` is a complete small example.

### Format

```json
{
  "id": "robot",
  "materials": {
    "steel": { "ramp": [2, 3, "#b8c8f0"] },
    "gold":  { "ramp": [5, 6, 7] }
  },
  "legend": { ".": null, "d": "steel.0", "s": "steel.1", "h": "steel.2", "g": "gold.1", "e": "gold.2" },
  "mirror": "x_centre",
  "outline": { "color": "steel.0" },
  "anchors": { "head": [4, 1], "foot": [4, 7] },
  "grid": ["...ss", "..shh", ".shhh", ".sgeg", ".shhh", ".sshh", "..sss", ".dd.."]
}
```

- `id`, `legend`, `grid`, `occludes_light`: as before. Rows have equal width; every character is a legend key
  (exactly one character per key). A sprite that uses none of the fields below behaves exactly as it always did.
- A legend value (and `outline.color`) is one of: a palette index (`3`); a hex colour that exists in the scene
  palette (`"#b8c8f0"`, case-insensitive); `"<material>.<shade>"` (`"steel.1"`); or `null` for transparent.
  Outline colours cannot be `null`.
- `materials`: a name (no `.`, no whitespace) mapped to `{ "ramp": [...] }`: one or more palette colours (index or
  hex in the palette, no material references), darkest first. Shade `n` is entry `n` of the ramp, 0 = darkest.
- `anchors`: a name mapped to `[x, y]`, a cell of the composite sprite counted from the top-left `[0, 0]`, after
  `mirror` and before the outline's growth (the outline shifts anchors for you; the tools report the final
  coordinates). Anchors are names for attachment points (head, hand, foot) that rigs and instances use later; they
  do not draw anything.
- `mirror` draws only the left half; the grid is mirrored to the full width. `"x"`: the grid is exactly the left
  half, the final width is `2 * w` (even, no centre column). `"x_centre"`: the grid is the left half plus the centre
  column, whose last column is the axis and is not repeated, so the final width is `2 * w - 1` (odd). Pick by the
  width you want: a 9 px wide figure is `x_centre` with a 5 column grid, a 10 px wide one is `x` with 5. The mirrored
  width is at most 512.
- `outline: { "color": ... }` adds a 1 px outline: every transparent cell that is 4-adjacent (up, down, left,
  right) to an opaque cell takes the colour. The sprite grows by 1 px on every side (2 px wider and taller) so the
  outline is never clipped; with an instance `anchor` of `bottom_left` or `center` the drawing therefore shifts by 1
  px, so place instances by looking at the preview. Diagonal-only neighbours get no outline, which keeps corners
  round. Use the material's darkest shade (`"steel.0"`) so the outline belongs to the figure.

Expansion happens in one place (`zf-sprite`): materials, hex, mirror, parts and outline resolve to a plain
palette-index grid, which the renderer, `sprite preview` and `sprite check` all use, so what the tools show is what
renders. Lighting works on the expanded grid: `normals`, `rim`, `lit_dither` and `breath` of a `sprite_instance` apply
to it.

`breath.rows` is `[first, last]` in the rows **you wrote** (row 0 is the first row of your `grid`, or of the
composite of your `parts`), whatever the outline does: the outline's extra top row is not counted, the tools shift
the range for you. A range that starts at row 0 also moves the outline row above it, and one that ends at your last
row also moves the outline row below it, so the outline stays attached to the moving edge. (Scenes made before this
rule have no outline on a breathing sprite, so their rows are unchanged.)

### Parts and details (DSL v1.1)

A sprite is either one `grid` or a list of `parts`, never both (`scene.sprite.grid_and_parts`, and neither is
`scene.sprite.empty`). Parts are named sub-grids that share the sprite's `legend` and `materials`, so a tail drawn over
the body, a near leg over a far leg or an arm over the torso are each their own small grid:

```json
"parts": [
  { "id": "body", "at": [5, 6], "grid": ["...ooooo...", "..oooooooo."] },
  { "id": "head", "at": [8, 0], "z": 1, "grid": ["d.....d..", "ooeoooeoo"] },
  { "id": "tail", "at": [0, 13], "z": 2, "mirror": "x", "grid": ["..oo", ".ooo"] }
]
```

- `at` is the part's top-left cell in the composite (not negative); the composite is the bounding box of all parts.
  `z` (default 0) orders layers, higher on top; equal `z` keeps the order of the list, later on top. A transparent
  cell (a legend `null`) of a part never covers what is below it, so parts can be any rectangle.
- Each part may have its own `mirror` (`x` or `x_centre`, as for a grid). The sprite's top-level `mirror` cannot be
  combined with `parts` (`scene.sprite.mirror_with_parts`).
- `outline` wraps the silhouette of the whole composite, anchors count composite cells, and `sprite check` and
  `sprite preview` see the composite, so draw overlaps freely: only the outside edge gets an outline. Overlap
  edges between parts are not outlined; give a part a dark edge of its own where a limb must separate from the body.
- Parts stay named in the expanded result (cells, placement and `z` per part id), which the rig moves (see Rig and
  motion); a sprite without `bones` renders them composited. Use short stable ids: `body`, `head`, `tail`, `arm_l`, `leg_near`.
- `details`: a list of legend keys whose cells are intentional single pixels (a pupil, a highlight, a nose). The
  orphan lint of `sprite check` skips them; every other lone pixel is still reported. Each key must be a one-character
  legend key (`scene.sprite.detail_key`).

Validation codes (errors, with the path of the offending field and a hint): `scene.sprite.unknown_material`,
`scene.sprite.shade_range`, `scene.sprite.hex_not_in_palette`, `scene.sprite.legend_index`,
`scene.sprite.legend_value` (not an index, hex or `material.shade`), `scene.sprite.ramp_empty`,
`scene.sprite.ramp_entry`, `scene.sprite.material_name`, `scene.sprite.anchor_range`, `scene.sprite.mirror_width`,
plus the older `legend_key`, `unknown_char`, `row_width` and `empty`. Parts and details add
`scene.sprite.grid_and_parts`, `scene.sprite.part_duplicate_id`, `scene.sprite.part_bounds` (negative `at`, or the
composite larger than 512 cells), `scene.sprite.mirror_with_parts` and `scene.sprite.detail_key`; row and legend
errors inside a part have the same codes with the path `/parts/<i>/grid/<row>`.

### Painterly fills (DSL v1.3)

Dense, realistic pixel art (a landscape, a stone wall, a mossy rock, a dress) needs shaded forms, smooth gradients
and texture over thousands of cells: too many to place by hand, and a script that generates them hides the art from
the tools. **Fills** are those helpers inside the DSL. A sprite (with `grid` or `size`) or a part has a list of
`fills`, painted in order (later on top), and then its `grid` is drawn over them: an opaque grid cell replaces the
fill below it, a `null` cell keeps it. So a figure is a few fills for its forms plus a grid of hand-placed details on
top, and a background is fills alone.
`zapframe examples painterly` is a full-screen scene built this way: a sky of one radial dithered gradient with
textured clouds, lit polygon mountains, textured tree canopies, a grass, path and rock ground, and a rigged character
whose head, hair, torso and arms are lit fills under a small grid of eyes and mouth.

```json
{
  "id": "backdrop",
  "size": [270, 480],
  "materials": {
    "sky":   { "ramp": [2, 3, 4, 5, 6] },
    "rock":  { "ramp": [10, 11, 12, 13] },
    "grass": { "ramp": [20, 21, 22, 23] }
  },
  "legend": { ".": null },
  "fills": [
    { "type": "gradient", "material": "sky", "from": [0, 0], "to": [0, 330], "dither": "bayer8" },
    { "type": "gradient", "material": "sky", "from": [210, 70], "to": [260, 70], "radial": true,
      "shades": [4, 2], "region": [150, 10, 120, 120] },
    { "type": "polygon", "material": "rock", "points": [[0, 340], [70, 250], [120, 290], [190, 230], [270, 330], [270, 360], [0, 360]],
      "light": [1, -1], "bevel": 3, "texture": { "pattern": "foliage", "scale": 4, "seed": 2, "amount": 0.4 } },
    { "type": "ellipse", "material": "rock", "center": [200, 400], "radius": [26, 14], "light": [1, -1],
      "outline": "rock.0" },
    { "type": "noise", "material": "grass", "region": [0, 360, 270, 120], "pattern": "foliage", "scale": 5, "seed": 7 }
  ]
}
```

Every fill names a `material` and paints only its ramp, so a fill never adds a colour that is not in the palette and
never antialiases. It computes a value per cell (where the cell sits in the gradient, how much light its surface
gets, the texture), spreads it over `shades` (default: the whole ramp, `[0, len - 1]`) and quantizes it with an
**ordered dither** in sprite space (cells of the composite, so two parts of a sprite share one pattern): where the
value falls between two shades the cells alternate in a Bayer pattern, where it sits on a shade they are solid.
`dither` is `bayer4` (default), `bayer8` (finer steps for large skies and fog) or `none` (hard bands). Same input,
same cells: there is no randomness outside the seeded textures.

Coordinates are those of `at`, anchors and pivots: `[0, 0]` is the top-left **corner** of the canvas (the sprite, or
the part when the fill is on a part), the centre of cell `(x, y)` is `(x + 0.5, y + 0.5)`, and a cell is painted
when its centre is inside the shape. With `mirror`, fills paint the left half like the grid does (so the light is
mirrored too: prefer `mirror` for flat, symmetric forms).

| `type` | Fields | Paints |
|---|---|---|
| `gradient` | `from`, `to`, `radial`, `region`, `shades`, `dither`, `texture` | shade `shades[0]` at `from` to `shades[1]` at `to` along that direction (`radial`: outward from `from`, `to` on the rim); beyond the ends the end shade continues. Over `region` `[x, y, w, h]`, default the whole canvas |
| `ellipse` | `center`, `radius` `[rx, ry]`, `light`, `outline`, `shades`, `dither`, `texture` | a lit ellipsoid: the normal of a dome, lit from `light` |
| `rect` | `at`, `size`, `radius` (corners), `bevel`, `light`, `outline`, `shades`, `dither`, `texture` | a lit slab: the face turns slightly away from its centre and the edges within `bevel` cells (default 2) round off toward and away from the light |
| `polygon` | `points` (3 to 256 corners, in order), `bevel`, `light`, `outline`, `shades`, `dither`, `texture` | a lit flat shape with bevelled edges (even-odd rule) |
| `noise` | `pattern`, `scale`, `seed`, `region`, `shades`, `dither` | a texture alone over `region` (default the whole canvas) |

- **Light.** `light` is the direction toward the light on screen, y down (`[-1, -1]` top-left, the default; `[1, -0.5]`
  right and a little above). The shading is directional, never pillow: with `L = normalize(lx, ly, 1)` and the
  surface normal `n`, the value is `clamp((n . L + 0.3) / 1.3, 0, 1)`, so the side facing the light reaches the top
  shade, the flat front sits in the middle and the far side falls to `shades[0]`. Give every shape of a scene the
  same side as its key light (`sprite check` warns when one sprite mixes opposite sides, `sprite.check.fill_light`).
- **Outline.** `outline` (a colour: index, hex or `material.shade`, usually the darkest shade of the material) colours
  the shape's own cells that touch the outside of the shape, 1 px, inside the shape (the shape does not grow). Where
  the canvas cuts the shape off there is no outline. The sprite's `outline` still wraps the whole silhouette.
- **Textures.** `pattern` is `foliage` (soft clumps: leaves, grass, moss, clouds), `wood` (grain along x: planks,
  bark) or `fabric` (a woven checker of threads: cloth, a rug). `scale` (default 3) is the feature size in cells and
  `seed` (default 0) picks the pattern, so the same seed always paints the same cells. A `noise` fill paints the
  texture alone; on any other fill, `texture: { pattern, scale, seed, amount }` shifts its value by
  `amount * (texture - 0.5)` (`amount` 0 to 2, default 0.5): a shaded ellipse with `foliage` is a bush, a `rect` with
  `wood` a plank, a gradient with `foliage` a ground that is lighter at the front.
- **Size.** A sprite or a part without a `grid` gives its canvas as `size: [width, height]` (cells; the left half with
  `mirror`); with a `grid`, `size` may be left out or must match it. A sprite is at most 540x960 cells (the largest
  canvas), so one sprite can be the whole background. Top-level `fills` and `size` belong to a sprite without
  `parts`; with `parts`, each part has its own (its fills use the part's cells, and a part with `size` and `fills`
  needs no `grid`). Variants have no fills.
- **Lit sprites.** Fills bake their light into the albedo the way a pixel artist shades by hand: a fill's shades are
  the sprite's colours, and the renderer then lights them like any other cells (`lit = albedo * light`, then the
  palette). Painted cells are ordinary cells, so `normals`, `rim`, `lit_dither`, occlusion, `breath` and the rig treat
  them exactly like grid cells (a test renders a painted sprite and the same cells as a grid, lit and rigged, byte for
  byte). Point each fill's `light` at the scene's key light, keep `normals: flat` (or `bevel`) for a sprite whose fills
  already shade its forms (`dome` on top of shaded ellipses shades them twice), and give a far backdrop `lit: false`.
- **Cost.** Painting is done once when the scene loads: a 540x960 backdrop with a few fills takes well under a second.

Validation codes (errors, with the path of the fill and a hint): `scene.sprite.fill_material` (the material is not
defined; the hint lists the sprite's materials), `scene.sprite.fill_shades` (a shade outside the ramp),
`scene.sprite.fill_value` (a radius, size, `scale`, `bevel`, `amount`, `light` or `region` out of range, a gradient with
`from` equal to `to`, a polygon with fewer than 3 or more than 256 corners), the colour codes
(`unknown_material`, `shade_range`, `hex_not_in_palette`, `legend_index`, `legend_value`) for `outline`,
`scene.sprite.size_range` (`size` outside 1x1 to 540x960), `scene.sprite.size_mismatch` (`size` differs from the
grid), `scene.sprite.fills_with_parts` and `scene.sprite.size_with_parts`. `sprite check` adds the warnings
`sprite.check.fill_out_of_bounds` (a shape or region reaches outside its canvas and is cut off),
`sprite.check.fill_empty` (it paints no cell), `sprite.check.fill_hidden` (later fills or the grid cover all of it)
and `sprite.check.fill_light` (a shape lit from the opposite side of the sprite's first lit shape). Materials that only
fills paint count as used, with the shades the fills painted.

**Dense art.** For a dense, realistic look use the 540x960 canvas with a 48 to 64 colour palette of hue-shifted ramps
(5 to 8 shades per material), paint the backdrop as a few layered sprites (sky, far hills, mid ground, foreground,
each under 16 colours, so `sprite.check.many_colors` stays quiet and parallax is possible), and draw characters with
fills for their big forms (torso, head, a cloak) and a grid on top for every edge and detail that must read: eyes,
hands, the silhouette's key steps. A reference image can become a backdrop too (`sprite import --height 960`, see
Starting from a reference image).

### Rig and motion (DSL v1.2)

A character moves by a **bone rig** over its `parts`, plus procedural **motions** and optional **keyframes** on the
`sprite_instance`; parts can also swap pictures over time (**variants**, below). The rig is additive: a sprite without `bones` renders as before, and a rigged sprite with no
`motions` or `keyframes` (or with every amplitude 0) renders exactly like the same sprite without `bones`.

**Bones** (on the sprite). One bone per part that moves; parts without a bone are static, attached to the root:

```json
"bones": [
  { "part": "body", "pivot": [22, 66] },
  { "part": "head", "pivot": [31, 21], "parent": "body" },
  { "part": "tail_a", "pivot": [2.5, 66.5], "parent": "body" },
  { "part": "tail_b", "pivot": [14, 73], "parent": "tail_a" }
]
```

- A bone is named by its part id. `pivot` is `[x, y]` in the composite's coordinates (the same as `at` and `anchors`,
  before the outline's growth; may be fractional; `[0, 0]` is the top-left **corner** of the top-left cell). Put it on
  the joint: the neck for a head, the root of a tail, the shoulder for an arm. The pivot must lie inside the composite.
- `parent` is the part id of another bone. A child moves with its parent: the pose of a bone is a rotation about its
  pivot plus a translation, composed down the chain (`world = parent world . local`, pivots being rest-pose
  coordinates). Chain a tail root to tip (`tail_a` -> `tail_b` -> `tail_c`), a head to a body, an ear to a head.
- To bend a limb or tail naturally, split it into 2 or 3 parts by cutting the grid between rows or columns (move the
  cells, do not redraw them), one bone each, root to tip. Cut where the shape is narrow or the joint is.
- Positive degrees turn **clockwise** on screen (y points down).

Validation codes: `scene.sprite.rig_needs_parts` (`bones` on a sprite with a plain `grid`), `rig_unknown_part`,
`rig_duplicate_bone` (a part with two bones), `rig_unknown_parent` (the parent has no bone), `rig_cycle` and
`rig_pivot` (outside the composite).

**Motions** (on the instance, a list; the motions on one bone add up). `bone` is always a part id that has a bone.

| `type` | Fields | Effect |
|---|---|---|
| `sway` | `bone`, `amplitude_deg`, `period_s`, `phase` | rotation `amplitude_deg * sin(2 pi (t / period_s + phase))` |
| `bob` | `bone`, `amplitude_px`, `period_s`, `phase`, `axis` (`y` default, or `x`) | translation `round(amplitude_px * sin(..))` on one axis |
| `twitch` | `bone`, `amplitude_deg`, `every_s`, `duration_s`, `seed` | a half-sine flick of `amplitude_deg` lasting `duration_s`, at random times |
| `follow` | `bone`, `lag_s`, `damping` (0.5), `gain` (1) | follow-through: the bone trails its parent's rotation like a spring |
| `weight_shift` | `body`, `head`?, `amplitude_px`, `period_s`, `phase`, `counter_deg` (2) | the body bone slides sideways, the head bone leans the other way |

`phase` is a fraction of a cycle (0.25 starts at the positive peak). Details:

- `twitch`: the clip holds `round(duration / every_s)` flicks (at least one), one at a random time inside each equal
  slot of the clip, drawn from `mulberry32` seeded by `seed` and the slot number. The schedule is a function of the
  seed only, so it repeats exactly when the clip loops; use a different `seed` for each bone. `duration_s` is at most
  `every_s`; 0.15 to 0.4 s reads as a twitch. A negative `amplitude_deg` flicks the other way (left ear outward is
  negative, right ear outward positive).
- `follow`: the bone needs a `parent` bone that moves (by `sway`, `twitch`, keyframes or another `follow`). A damped
  spring with natural frequency `1 / lag_s` and damping ratio `damping` tracks the parent's local rotation `x`, and the
  bone is rotated by `gain * (spring - x)`: its direction in the world follows the parent's with a delay of about
  `2 * damping * lag_s` and, with `damping` under 0.7, overshoots a little. Chain it down a tail
  (`tail_b` follows `tail_a`, `tail_c` follows `tail_b`) and the tip whips after the root. `lag_s` is 0.02 to 10
  (0.1 snappy, 0.3 to 0.5 a heavy tail), `damping` 0.05 to 1.5 (0.3 to 0.6 springy, 1 critically damped); `gain` above
  1 exaggerates. The spring is replayed at build time over enough loops to settle, so it is deterministic and loops.
- `weight_shift`: put `body` on the root bone so everything above it moves along; the head leans by
  `-counter_deg * sin(..)` (the opposite way). Slow periods (4 to 10 s) read as a shift of weight, fast ones as a
  shuffle. Use it only for standing or walking figures: the root moves in whole sprite pixels, so on a scaled-up
  sprite each step reads as the whole body jumping sideways, and a seated or lying character does not shift weight.
- Translations are **whole pixels**: `bob`, `weight_shift` and keyframe `dx`/`dy` are rounded (so an amplitude below 0.5
  never moves; 0.6 moves 1 px only near the peak of the sine). The sub-pixel part of a motion is rotation, which is
  rasterised without blur (below); a silhouette therefore moves in clean 1 px steps, never smeared.
- With `canvas.loop`, `period_s` and `every_s` snap to the clip (`T / k`) with the usual `scene.loop.snapped` warning,
  so frame 0 follows the last frame. Without `canvas.loop` the periods are used as written.

**Keyframes** (on the instance): per-bone tracks added to the motions.

```json
"keyframes": [
  { "bone": "arm_r", "keys": [
      { "t": 0, "deg": 0 },
      { "t": 1.2, "deg": -40, "dx": 1, "ease": "ease_in_out" },
      { "t": 2.4, "deg": 0 } ] }
]
```

Each key is `{ t, deg, dx, dy, ease }` (all but `t` default to 0 / `linear`); `ease` shapes the segment that starts at the
key (`linear` or `ease_in_out`, a smoothstep). Keys are sorted by `t`, strictly increasing, within the clip. With
`canvas.loop` the track wraps from its last key back to its first (over the clip's end), so give the first key the pose
you want at frame 0; without it the pose is held before the first and after the last key.

Validation codes on the layer (`scene.layer.motion_*`): `motion_unknown_bone` (a motion or track names a part without
a bone; the hint lists the bones or says the sprite has none), `motion_period` (a period, `every_s`, `duration_s` or
`lag_s` out of range), `motion_follow_root` (`follow` on a bone without a parent), `motion_keyframes` (empty,
unsorted, or a `t` outside the clip) and `motion_value` (non-finite number, `damping` out of range).

**Variants** (frame-swap animation: blink, mouth open, tongue out, a paw swapped for a licking paw). A part can carry
alternate grids, and the instance switches between them over time:

```json
"parts": [
  { "id": "head", "at": [8, 0], "grid": ["...", "..."],
    "variants": [
      { "id": "eyes_closed", "grid": ["...", "..."] },
      { "id": "lick", "at": [0, 0], "grid": ["...", "...", ".tt"] }
    ] }
]
```
```json
"variant_tracks": [
  { "part": "head", "keys": [
      { "t": 2.0, "variant": "eyes_closed" },
      { "t": 3.5, "variant": null } ] }
]
```

- `variants` (on a part): `id` (unique within the part, not empty), `grid`, `at` (default `[0, 0]`) and `mirror`. A
  variant has the sprite's `legend`, `materials`, `details` and `outline`, and the part's `z` and bone. While it is active
  it **replaces** the part's `grid` entirely (it does not overlay it), so a variant repeats the rows that do not change.
  It may have another size than the part; `at` is the cell offset of its top-left cell **relative to the part's `at`**
  (negative allowed, as long as `part.at + at` is not negative). It does not inherit the part's `mirror`: set `mirror` on
  the variant if its rows hold only the left half. A rotation pivot stays where the bone says, in the composite.
- The composite is the bounding box of every part and every variant, so a variant that sticks out (a tongue below the
  chin) makes the composite larger; anchors, pivots and `breath` rows are counted in that composite. A variant that fits
  inside the parts changes nothing about the composite.
- `variant_tracks` (on the instance, one track per part; `keys` are `{ t, variant }`): from `t` on, the part shows
  `variant`, or its own grid when `variant` is `null`. Switching is **step-wise**, there is no interpolation: a key
  holds until the next one, and a key at `t` is already in force on the frame whose time is `t` (frame `t * fps`).
  Keys are sorted by `t`, strictly increasing, within the clip. Before the first key the part shows its own grid. With
  `canvas.loop` the last key holds across the clip's end and into the start until the first key, so the track loops:
  end a blink track with `null` (as above) so frame 0 shows the open eyes, or start it at `t: 0`. A part without a bone can
  switch variants; a part with a bone keeps its pose (rotation, translation) while it switches.
- Without a track nothing changes: a sprite whose variants no track uses renders exactly like the same sprite
  without the variants (as long as they fit inside the composite the parts already make), and a part with `variants` costs nothing in a scene that has no `variant_tracks`. The outline is
  redrawn around the active picture; `dome` and `bevel` normals work on the active cells as on any posed frame.
- `sprite check` lints the composite (the part grids) and then the composite with each variant shown (that part swapped,
  the outline redrawn): orphan pixels of the variant's own cells and more than 16 colours are reported with the
  variant's path, `/parts/<i>/variants/<j>`, and a message that starts with `variant \`<part>.<variant>\``. Variant legend
  keys count as drawn for the material lints. `sprite preview` adds a row with one dark panel per variant
  (`<part>.<variant>`, listed in `variant_panels` of its JSON), the whole sprite with that part swapped, so the author
  sees every picture before animating.

Validation codes. On the sprite: `scene.sprite.variant_duplicate_id` (empty or repeated variant id within a part),
`scene.sprite.variant_bounds` (`part.at + at` negative); the grid checks of a part (`row_width`, `unknown_char`, `empty`)
apply to variant grids with paths `/parts/<i>/variants/<j>/grid/<row>`. On the layer: `scene.layer.variant_unknown_part`
(a track names a part that does not exist; the hint lists the parts with variants), `scene.layer.variant_unknown` (a key
names a variant the part does not have; the hint lists them), `scene.layer.variant_keyframes` (no keys, unsorted or equal
times, a `t` outside the clip) and `scene.layer.variant_track_duplicate` (two tracks for one part).

Example, **blinking and licking** for a sitting cat in a 12 s loop. The head has `eyes_closed` (also used for the lick, the
cat closes its eyes while it licks) and `lick` (eyes closed, mouth open, tongue out); the near front paw is its own part
with a `raised` variant (paw at the mouth), lifted by a keyframe while the head dips:

```json
"parts": [
  { "id": "head", "at": [8, 0], "grid": ["..."],
    "variants": [
      { "id": "eyes_closed", "grid": ["..."] },
      { "id": "lick",        "grid": ["..."] } ] },
  { "id": "paw_l", "at": [14, 30], "grid": ["..."],
    "variants": [ { "id": "raised", "at": [-2, -6], "grid": ["..."] } ] }
],
"bones": [
  { "part": "body", "pivot": [22, 66] },
  { "part": "head", "pivot": [31, 21], "parent": "body" }
]
```
```json
"keyframes": [
  { "bone": "head", "keys": [
      { "t": 0, "dy": 0 }, { "t": 7.0, "dy": 0 },
      { "t": 7.4, "dy": 1, "ease": "ease_in_out" }, { "t": 10.6, "dy": 1 },
      { "t": 11.0, "dy": 0, "ease": "ease_in_out" } ] }
],
"variant_tracks": [
  { "part": "head", "keys": [
      { "t": 2.0,  "variant": "eyes_closed" }, { "t": 2.15, "variant": null },
      { "t": 7.3,  "variant": "eyes_closed" },
      { "t": 8.0,  "variant": "lick" },        { "t": 8.4,  "variant": "eyes_closed" },
      { "t": 8.8,  "variant": "lick" },        { "t": 9.2,  "variant": "eyes_closed" },
      { "t": 9.6,  "variant": "lick" },        { "t": 10.0, "variant": "eyes_closed" },
      { "t": 10.8, "variant": null } ] },
  { "part": "paw_l", "keys": [ { "t": 7.2, "variant": "raised" }, { "t": 10.9, "variant": null } ] }
]
```

A blink is 2 to 5 frames (0.1 to 0.2 s) of closed eyes every 3 to 6 s; a lick alternates the two mouth pictures every
0.3 to 0.5 s. Keep a variant's key times on frames (`t * fps` close to a whole number) or the switch lands on the next
frame. Each variant is a whole picture of the part, so author them together (copy the part's rows, change the few cells)
and check each one in `sprite preview`.

**How it renders.** Each frame the posed sprite is rasterised on the CPU into palette indices and uploaded like the
particle and glass maps, so lights, `normals` (`flat`, `bevel`, `dome`), `rim`, `lit_dither`, occlusion and
reflections all work on the posed silhouette. A part that does not rotate is copied cell by cell at a whole-pixel
offset. When any part rotates the frame is built RotSprite style: each part is enlarged 8x with the edge-aware
Scale2x filter applied three times, rotated and placed at 1/8 pixel precision with nearest neighbour, layered by `z`,
and every 8x8 block is reduced to the colour that fills most of it (transparent when under half is opaque). Straight
edges rotate without jagged noise, no new colours appear, and nothing is blurred. The outline is redrawn around the
posed silhouette. `dome` normals keep the ellipsoid of the rest pose, so the shading does not swim. `breath` still
works and composes with the rig: it shifts the rows of the posed sprite, the same rows as without a rig (counted in
the composite, see above). The sprite's canvas grows to hold every pose, and the sprite stays anchored by its rest
pose; the renderer works out the bounds from the motion, so nothing is clipped.

**Recommended amplitudes** (for a sprite 60 to 80 px tall; smaller figures take smaller values, and move less than
you think: 1 px is a large motion at this size):

| Character | Motion | Starting values |
|---|---|---|
| Cat (sitting) | tail root `sway` | 5 to 8 deg, period 4 to 6 s; `follow` on each further segment, `lag_s` 0.3, `damping` 0.45, `gain` 1.5 |
| | ear `twitch` | 12 to 18 deg (left negative, right positive), `every_s` 5 to 10, `duration_s` 0.3, different seeds |
| | head `sway` + `bob` | 1 to 2 deg over 8 to 12 s; `bob` 0.6 so it dips 1 px now and then |
| | `weight_shift` | 1 px, 8 to 12 s, `counter_deg` 1.5 |
| | `breath` | rows 0 to the last body row, 1 px, 4 to 5 s |
| Human (standing) | torso `sway` | 1 to 2 deg, 4 to 6 s; head `sway` opposite, 1 deg |
| | arms `sway` | 2 to 4 deg idle, phase offset between the two arms; forearm `follow`, `lag_s` 0.15 |
| | `weight_shift` | 1 px, 5 to 8 s, `counter_deg` 2 |
| | `breath` | 1 px, 3 to 4 s |
| Bird (perched) | head `bob` | 1 px, 2 to 3 s; `twitch` of the head 10 to 20 deg every 3 to 6 s |
| | tail `sway` | 3 to 6 deg, 3 to 5 s, `follow` on the tip |
| | wing `twitch` | 8 to 15 deg every 8 to 15 s |
| | `breath` | 1 px, 1.5 to 2.5 s (faster than a mammal) |

Authoring workflow: draw the parts at rest first (the rest pose is what `sprite preview` shows), add `bones`, then add
`motions` one at a time and look at `zapframe frame <scene> --at <s>` for several times (the extremes of each
motion), checking that joints do not open (a pivot off the joint tears the part away from its parent) and that
nothing reads as jitter. Combine two or three slow motions of different periods instead of one big one.

**Bone and part coherence** (`sprite check`). A part on the wrong bone does not show at rest, only when the rig moves:
back hair attached to `body` instead of `head` stays behind while the head turns, so the hair (and an ear drawn with
it) shows twice. `sprite check` looks for it in two ways, each a warning with the path of the field to fix and a hint:

- **At rest, from the rig** (on the sprite):
  - `sprite.check.part_off_bone`: half or more of a part's cells sit inside the bounding box of another part's bone
    `B` (1.5x larger in cells) that hangs **below** where the part is anchored: the part's parent bone is an ancestor
    of `B`, or the part has no bone (it stays still) or is a root. The part belongs to `B` but will not follow it. The
    path is the bone's `/bones/<b>/parent` (or `/parts/<i>` for a part without a bone). A part on a limb of its own
    (a far hand behind the near one, a far leg behind the near leg) is layered, not misattached, and is not flagged.
  - `sprite.check.part_bone_name`: the part id says what carries it, and its chain of bones (its own bone and every
    parent up to the root) does not include that bone. Ids are split into words at `_`, `-` and digits. Head parts
    (`hair`, `bangs`, `ponytail`, `braid`, `ear`, `eye`, `pupil`, `brow`, `lash`, `face`, `mouth`, `lip`, `tongue`,
    `teeth`, `nose`, `snout`, `muzzle`, `beak`, `jaw`, `cheek`, `beard`, `mustache`, `whisker`, `hat`, `cap`, `hood`,
    `helmet`, `crown`, `horn`, `antler` and plurals) go on the `head`/`skull` bone; hands (`hand`, `fist`, `finger`,
    `thumb`, `palm`, `glove`, `mitten`) on the forearm (`forearm`, `lowerarm`, `wrist`, else `arm`); feet (`foot`,
    `shoe`, `boot`, `hoof`, `toe`) on the lower leg (`shin`, `calf`, `lowerleg`, `ankle`, else `leg`, `thigh`). The rule
    applies only when the sprite has such a bone, and a side word (`l`, `r`, `left`, `right`, `near`, `far`) must match
    when a bone of that side exists (`hand_l` on `forearm_l`). A part is reported once, by the first rule that fires.
- **Posed, from each `sprite_instance`** (its motions, keyframes and variant tracks, sampled at every keyframe key and
  24 times over the clip; paths under the instance layer, `/layers/<i>/keyframes/<k>/keys/<j>` for the key nearest in
  time on a track of either part, else `/layers/<i>/motions`; the message starts with `instance \`<id>\``). Only pairs of
  parts on different chains (neither is the other's ancestor) count:
  - `sprite.check.part_uncovered`: a part drawn over another at rest moves away and uncovers at least 3 cells and a
    tenth of it, while the covered part never moves relative to the bone they share. This is the "shows twice" case.
  - `sprite.check.part_overlap`: two parts whose boxes are apart at rest (not touching, with the variants shown at
    that time) overlap once posed by at least 3 cells and half of the smaller part: one passes through the other (an
    arm swung through the head). Parts that touch or overlap at rest are layered with `z` on purpose and may cross
    (the near and far limbs of a side view), and a variant that reaches another part (a paw raised to the mouth) is
    a drawing, not a collision.

### Sizes

Sprites are never scaled: the renderer draws one grid cell as one internal pixel, so size is something you author,
not something you set on the instance. On the 270x480 canvas (a portrait frame):

- a character in its environment (a cat on a windowsill, a knight by a fire) is 60 to 90 px tall, about 13 to 19 % of
  the frame height: it shares the frame with a room, a sky or a landscape;
- a close-up focal subject (the character is the whole picture) is 120 to 160 px, about 25 to 35 % of the frame height;
  a hero at 30 px reads as a speck either way;
- secondary characters (a pet next to the hero, a person far back) are 30 to 50 px; props and tiny animals 12 to 30;
- a head of a focal human is 14 to 22 px across at 60 to 90 px tall; a detail you want visible (an eye) is at least
  2x2 px, and a cat of 70 px has eyes about 3 px wide.

Pick the height first (say which of the two cases applies), write the proportions below as pixel counts, and only then
start drawing. Fewer than 16 distinct palette colours per sprite. A full-screen background is the exception to the
sizes above: a sprite of up to 540x960 cells (the canvas), painted with fills or imported, best split into a few
layers of under 16 colours each.

### Hand-authoring (read this before drawing)

**Author the grid rows by hand, pixel by pixel, like a pixel artist.** Decide every cell yourself, row by row, looking
at the neighbours above and to the left. **Do not generate shapes or shading from math in a script** (ellipse
equations, distance-from-centre gradients, noise, loops that fill a region and shade it by a formula): it gives a
geometric, CG, "virtualised" look (perfect curves, smooth even gradients, regular patterns, stiff legs), which is the
failure a test agent produced, and the tools cannot lint what the script decided. Where a large area needs
gradients, lit forms or texture (a sky, a landscape, a stone wall, the base of a cloak), use **painterly fills**
(above), which stay in the DSL, then break their perfection by hand: draw the silhouette's key steps, the edges that
must read and every detail in the `grid` on top, and vary the shapes (several overlapping ellipses and polygons rather
than one perfect one). Scripts may only help with bookkeeping: mirroring a half, counting rows and columns,
checking that every row has the same width, validating that legend characters exist. They never decide which cell has
which colour. Hand-drawn means irregular in the right places: a curve is a few steps of 3, 2, 2, 1, 1 px that you chose,
not `sqrt` rounded.

### Pixel-art principles

- **Silhouette first.** The shape alone (the silhouette panel of `sprite preview`) must say what it is. Pose, ears, tail,
  haunch, neck dip; shading cannot rescue a bad silhouette.
- **Clusters, not noise.** Colours come in groups of touching same-colour pixels (2 to 10 px). Scattered single pixels
  and speckle read as dirt. `sprite check` flags orphans.
- **Hue-shifted ramps.** Shadows shift toward cool (purple, blue-violet), lights toward warm (yellow, orange); do not
  make a shadow by taking the same hue darker, and avoid pure dark greys and near-black navies. A fur ramp might run
  deep purple-brown, brown, tan, warm cream.
- **No pillow shading.** Pillow shading is light-to-dark that follows the outline evenly, as if the form were a cushion
  lit from the middle. Put the light on one side (top-left) and the shadow on the opposite one:

  ```text
  pillow (wrong)    directional (right)
  d d d d d d       h h h m m d
  d m m m m d       h h m m m d
  d m h h m d       h m m m d d
  d m h h m d       m m m d d d
  d m m m m d       m m d d d d
  d d d d d d       d d d d d d
  ```

  (`h` highlight, `m` base, `d` shadow.)
- **No banding.** Banding is parallel steps of adjacent shades, each the same length, stacked like stripes along a
  contour. Vary the length of each band and let a shade end inside the form.
- **No jaggies.** A line or curve is made of runs of consistent length: use 1-2-3 step patterns (runs of 1, then 2, then
  3 px, or the reverse) so a curve flows; avoid a random 1, 4, 1, 3 pattern.
- **Selective outline.** Do not outline in black everywhere: use a darker, slightly hue-shifted version of the local
  colour, and let lit edges be lighter or open. A solid dark outline on the shadowed side and a fur-coloured one on the
  lit side keeps the form from looking cut out.
- **Stylise, do not model.** Suggest fur with a few stripe clusters of irregular size and spacing, never a checkerboard
  or regular bands (a checkered tail is the typical failure). A few well placed marks beat full coverage.
- **Anatomy that reads at small size** (cat): paws are small rounded ovals 2 to 4 px wide with a toe hint (one darker
  pixel or a notch); a hind paw is visible tucked under the haunch; the tail tapers toward its tip and carries 2 to 3
  stripe clusters; front legs are slightly angled, a little wider at the top and not perfect columns.

### Starting from a reference image

Text-only drawing gives poor anatomy, so a character can start from a reference image the user provides (with usage
rights) and be corrected by hand. `sprite import` is the first step of that workflow, not a finished sprite.

```sh
zapframe sprite import cat.png --scene scene.json --height 60 --materials --colors 8 \
  --outline auto --facing right --out cat.sprite.json --preview cat.cmp.png
```

It writes one sprite object (`id`, `legend`, `grid`, `materials` with `--materials`, `outline`) to paste into the scene's
`sprites`, prints a short summary (size, colours, materials) and, with `--json`, the usual envelope. It is
deterministic: the same image, scene palette and options give the same file.

What it does, in order:

1. **Background.** With alpha (any pixel below 255) the alpha channel is the subject (>= 50 %). Otherwise `--bg auto`
   flood-fills from the image border over every pixel within OKLab distance 0.08 of the dominant border colour, so a
   plain white, grey or flat-colour ground goes, while a ground-coloured area inside the subject that the border cannot
   reach stays. `--bg #rrggbb` removes that colour everywhere (same 0.08 tolerance, holes included); `--bg none` keeps every
   opaque pixel. A gradient or photographic background does not flood cleanly: cut it out first or use alpha.
2. **Crop and pixelize.** The subject's bounding box is scaled to `--height` cells (1 to 960, the outline adds 2),
   keeping the aspect; the result is at most 540 cells wide (`sprite.import.width` otherwise). These are the sizes of
   the largest canvas (540x960), so a reference can become a full-screen background (see Full-screen backgrounds). Each cell is the area average of the source pixels under it in linear light, subject pixels only;
   the cell is opaque when at least half of its area is subject. No dithering anywhere.
3. **Colours.** `--colors N` first reduces the subject to at most N colours (deterministic k-means in OKLab), which gives clean
   clusters; every colour then maps to the nearest scene-palette colour in OKLab. The result can use fewer colours than N
   (two clusters may land on one palette entry). `--facing left` mirrors the result; the reference is assumed to face right.
4. **Cleanup** (conservative): a cell with no opaque 8-neighbour is removed; a transparent cell with 4 opaque neighbours
   is filled; an opaque cell whose 4 neighbours are all opaque and none of its colour takes their majority colour.
   Cells on the silhouette edge are never touched, so 1 px ears, whiskers and toes survive. It does remove a 1 px eye or
   highlight surrounded by another colour: add those back by hand as `details`.
5. **Outline.** `--outline auto` picks the palette colour that is darker than the subject's darkest colour and closest
   to it in hue (the darkest used colour when nothing is darker); `none`, `#rrggbb` (nearest palette colour) or a
   palette index also work.
6. **Materials.** With `--materials` the used colours are grouped by hue (hue gaps over 25 degrees split; near-neutrals
   form `grey`) into materials named after their hue (`brown`, `blue`, `grey`), each ramp sorted dark to light, and the legend holds
   `"material.shade"`. Without it the legend holds palette indices. Legend characters are digits then letters in
   a fixed order, `.` is transparent.

`--preview <png>` writes the cropped reference next to the result at the same height, for comparing by eye.

**Choosing a reference.** A clean side view (or the exact view the scene needs), plain background, the subject
filling the frame and fully visible (no cropped paws or tail), even lighting, no motion blur. Stylised illustrations
with flat colours import far better than photographs: for a photo, use `--colors 6` to `10`. Illustrations or photos with
a cast shadow on the ground leave the shadow in the subject; crop or paint it out first.

**Full-screen backgrounds.** A landscape reference imports at the canvas size: `--height 480` on the 270x480 canvas,
`--height 960` on 540x960, with `--bg none --outline none` (the whole picture is the subject, and a backdrop has no
outline). It writes one sprite as big as the frame (a 540x960 import takes well under a second); place it with a
`sprite_instance` at `x: 0, y: <canvas height>` (anchor `bottom_left`) and `lit: false` when it is a far backdrop.
Up to 81 colours get a legend character (digits, letters, then `!#$%&*+-:;<=>?@^_|~`), so a 64-colour palette fits;
use `--colors 16` to `32` for clean clusters. Repaint the result by hand, or draw the backdrop directly with
painterly fills (see Painterly fills), which keep it editable.

**Heights.** Use the ranges of Sizes: 60 to 90 px for a character in its environment, 120 to 160 for a close-up
focal subject, 30 to 50 for secondary characters. Import at the final height, not larger: scaling by hand later
loses the clean clusters. Below about 24 px expect to redraw most of the silhouette.

**Correction workflow after import.**

1. `sprite preview` and look at the silhouette panel: fix the shape first (ears, tail, legs, neck), editing the grid
   rows; import almost never gets paws and thin limbs right.
2. Simplify clusters: merge stray cells into their neighbours, remove noise, make bands 1 to 2 px wide.
3. Re-shade with ramps: import keeps the lighting of the photo. Re-assign cells to the shades of each material so
   highlights sit toward the scene lights and shadows away from them (see Lighting guide).
4. Split into `parts` where forms overlap (tail over body, near leg over far leg), then add `details` (eyes, nose),
   anchors, and `mirror` for symmetric forms.
5. `sprite check` until only intended warnings remain, `sprite preview` for the lit panel and `frame` to see it in the
   scene.

### Starting from a reference video

A reference can also be a video (a single-file container: mp4, mov, webm, mkv, gif, avi, ts, flv, ogg or apng; playlists are refused). It gives two things a still image
cannot: **key poses** and the **real timing** of the motion, so the animation copies cadence instead of guessing it.
`sprite reference` needs ffmpeg and ffprobe (`zapframe doctor`; `ZAPFRAME_FFMPEG` / `ZAPFRAME_FFPROBE` override the lookup).

```sh
zapframe sprite reference wave.mp4 --scene scene.json --out ref/ --fps 12 --height 60 --poses 6 --id girl
```

It writes into `--out`: `timing.json`, one sprite JSON per key pose (`girl_01.json`, `girl_02.json`, ...), `contact.png`
and `motion.png`, and prints the segments and poses (with `--json`, the usual envelope with the same data). It is
deterministic: the same video, scene palette and options give the same files.

What it does, in order:

1. **Sampling.** ffmpeg decodes `--start` to `--end` (seconds, default the whole video) at `--fps` (0.5 to 60, default 12;
   at most 360 samples per run, so a 30 s clip fits at 12 fps) at a reduced size (longest side 480 px, rotation metadata
   applied). Sample `i` is at time `start + i / fps`: times in every output are on the video's own clock.
2. **Subject.** `--bg auto` (the default) flood-fills the background from the frame borders on every sample, as in
   `sprite import`: it needs a plain background and works whatever the subject does. When the flood leaves more than
   60% of the frame as subject on average (a textured background, GIF dithering, heavy compression noise), `auto` uses
   the median plate below instead, reports `background: "median"` and warns `sprite.reference.bg_fallback`. `--bg #rrggbb` makes that colour
   background everywhere; `--bg none` keeps every pixel. `--bg median` is for a textured background: it builds a plate
   from the per-pixel median of up to 64 evenly spaced samples and calls the pixels that differ clearly from it the
   subject. That needs a **static camera** and a subject that leaves each pixel for well over half of the sampled frames;
   a subject that sits in place, or returns to where it started, ends up partly in the plate and leaves a ghost or a
   hole in the poses. No subject at all is the error `sprite.reference.no_subject`.
3. **Metrics per sample** (all in `timing.json` under `frames`): `bbox` `[x0, y0, x1, y1]` and `centroid` `[x, y]` in analysis
   pixels (the analysis size is `analysis_size`), `area` (share of the frame), `energy` (masked frame difference to the
   previous sample: the mean colour change over the subject of either frame, 0 = nothing changed, 1 = the whole footprint
   changed) and `speed` (centroid travel in frame heights per second). Sample 0 has no energy: it describes the interval
   from the previous sample.
4. **Segments.** The timeline is split into alternating `hold` and `move` segments by hysteresis on the energy: a move
   starts when it reaches `enter` (a quarter of the maximum, at least 0.04) and ends when it falls below `exit` (half of
   `enter`); both are in `thresholds`. Moves shorter than 0.1 s are noise and become holds; a hold shorter than
   0.15 s between two moves is not a hold and the moves merge. Segments tile the timeline: each has `t_start`, `t_end`,
   `duration`, `first_sample` and `last_sample` (neighbours share the boundary sample). A move also has `motion`:
   `peak_time` (the fastest part: the centre of the stretch within 5 % of the peak of `speed` when the subject travels
   at least 5 % of the frame height, otherwise of `energy`), `accel_fraction` and `decel_fraction` (the share of the
   move before and after the peak), `ease` (`linear`, `ease-in`: slow start and abrupt stop, `ease-out`: fast start
   and slow stop, or `ease-in-out`), a `description`, `mean_energy`, `peak_energy`, `from`, `to` and `distance_px`.
   Timing resolution is one sample: use a higher `--fps` for fast moves.
5. **Key poses.** The midpoint of every hold, the end frames of a video that starts or ends mid-move (`edge`), and the
   frame inside a move whose silhouette differs most from both ends of the move (`extreme`, for example the apex of a
   swing; only when it differs clearly). With more candidates than `--poses` (default 6, at most 32), the most redundant
   one goes first (silhouette distance after aligning bounding-box centres, so a pure translation counts as the same pose).
   `poses` in `timing.json` lists each with its `t`, `sample`, `role`, `segment`, `sprite` and `file`.
6. **Import.** Each pose is imported with the same pipeline as `sprite import` (`--outline`, `--materials`, `--colors`
   and `--facing` mean the same), at one common scale: the tallest pose gets `--height` cells and the others keep the
   same cells per source pixel, so a crouch is shorter than a stand. All poses share **one legend, one set of
   materials and one outline colour**: every file lists the union of the colours the poses use, with the same characters,
   so any pose can become a `variant` of the same part and `legend`/`materials` of the base sprite still apply. A
   pose that does not use a colour or material of the set therefore carries it unused: `sprite check` may warn about an unused
   material then; that is expected for a variant. `palette.colors` in `timing.json` is the shared set.

`contact.png` shows the sampled frames in a grid with their timestamps; a stripe on top of each is blue for a hold and orange
for a move, and key poses are framed in magenta and labelled `P1`, `P2`, ... in time order. `motion.png` plots the energy of
every sample as a bar, with the segments shaded (blue hold, orange move), the `enter` / `exit` thresholds as dotted lines,
the peak of each move in yellow, the key poses as magenta lines and a time axis in seconds. Look at both before using the
numbers: a wrong subject mask shows up as poses that are not the character.

**Turning `timing.json` into animation.** Frame counts come from times: `frames = duration * canvas.fps`.

- A **move** becomes a bone track. A 0.2 s raise of an arm at 60 fps is about 12 frames: keys `{ "t": 1.5, "deg": 0 }`
  and `{ "t": 1.7, "deg": -40, "ease": "ease_in_out" }` for a move whose `t_start` is 1.5 and `t_end` 1.7 (shift by the
  time the action starts in the scene). Use `ease_in_out` when `ease` is `ease-in-out`; `linear` for `linear`; for
  `ease-in` or `ease-out`, split the move into two keys at `peak_time` (a longer, gentler segment on the slow side, a short
  fast one on the other) or accept the closest of the two. Read the angle or offset from the poses at either end of the move.
- A **hold** is the time between two keys with the same value (or no key change): hold durations set the pauses.
  A reference hold is a still pose: keep procedural motion (`breath`, `sway`) small there so it does not contradict it.
- A frame-swap move (a blink, a mouth) becomes `variant_tracks` keys: a `{ "t": ..., "variant": ... }` at `t_start` and the
  next at `t_end`, since switching is step-wise.
- **Poses become part `variants`.** Import the poses of one limb or head the same way, copy the grid of each pose file into a
  `variants` entry of the part (the legend is the same), and switch with `variant_tracks` at the time of each hold.
  Poses are cropped to the subject's bounding box: place each variant with `at` so the pose lines up (`bbox` and
  `centroid` in `timing.json` give the offsets, divided by the pixels per cell: `analysis height / pose height in cells`).
- Reference timing is real motion: adapt it to the scene's clip length (`canvas.duration_s`) and keep `canvas.loop` in mind
  (end the track where it began).

**Shooting advice.** A static camera (tripod or locked-off); a plain, evenly lit background that differs from the subject in
colour; the subject fully in frame; no cuts, zooms or auto-exposure drift; with `--bg median`, a few seconds where the
subject is elsewhere or the action travels across the frame; a frame rate of 24 fps or more so fast moves are not
smeared. Compression noise on a flat background is fine; a moving camera or a busy background is not.

**Moving camera.** `sprite reference` does not stabilise video. It compares the border ring of every sample (the outer
`min(w, h) / 16` analysis pixels) with the median plate: a subject only covers part of that ring, while a pan, tilt, zoom
or shake moves almost all of it. `camera_motion` in `timing.json` (and in `--json` data) is the share of samples whose ring
differs from the plate in more than half its pixels; above 0.25 the command warns `sprite.reference.camera_motion`,
because the segments, energy and timing then describe the camera, not the subject. Use such a video as a visual guide
for poses, clothes and gestures and design the timing by hand, or film it again with the camera fixed.

Errors (`--json` gives `errors[].code`, with a hint): `export.ffmpeg_missing` / `export.ffprobe_missing` (install ffmpeg or set
`ZAPFRAME_FFMPEG` / `ZAPFRAME_FFPROBE`), `sprite.reference.unreadable` (missing file, no video stream or not decodable),
`sprite.reference.range` (empty range, `--start` past the end, fewer than 2 samples, more than 360 samples),
`sprite.reference.fps`, `sprite.reference.poses`, `sprite.reference.bg`, `sprite.reference.no_subject`,
`sprite.reference.io`, plus the `sprite.import.*` codes of the shared pipeline. `sprite.reference.static` (no motion found) and `sprite.reference.camera_motion` (the camera moves) are warnings.

### Workflow

1. **Brief to numbers.** Height in px, pose, facing, the 3 to 5 features that make it recognisable (ears, tail,
   hat, held item), and the palette ramps it needs.
2. **Silhouette first.** Draw the whole figure in one material, no shading. Run `sprite preview` and look at the
   silhouette panel (one dark colour on a light ground): the pose and the species must read from it alone. Fix the
   outline of the shape (ears, tail curve, haunch, neck dip) now; it is cheap, shading later is not.
3. **Big shapes per material.** By hand (see Hand-authoring). Fill each form with its material's base shade: fur, skin, cloth, metal. Split into
   `parts` where forms overlap (tail over body and paws, near leg over far leg, arm over torso, wing over body, head over
   neck). Put each part's own pixels in its own small grid instead of fighting one big grid.
4. **Ramps and shading.** Add the shadow and highlight shades in bands 1 to 2 px wide that follow the form: highlight on
   the top-left of every form, shadow on the bottom-right and under overhangs (chin, haunch, belly). Keep the
   light direction on every material.
5. **Details last.** Eyes, nose, stripes, buttons, a highlight dot. Single pixels go in `details` so the orphan lint
   leaves them alone. Then `sprite check` until the only warnings left are intended.
6. **Look at the lit panel** (below) before you call it done, and again after changing the palette.

### Authoring tips

- Check at 1x too: `sprite preview --scale 1` is the real size. Head, torso, limbs and the one prop that says who it is
  must be recognisable as a flat shape.
- One material per surface (skin, cloth, hair, metal, leather) and a ramp of 3 or 4 shades each: shadow, base,
  highlight (and a specular accent). Take the ramp from palette entries that are neighbours in lightness. Use the base
  shade for most of a surface, the shadow for 20 to 30 % and the highlight for the rest.
- Light comes from the top-left: highlight on top and left edges of every form, shadow on the bottom and right,
  and under overhangs (chin, hair, a cape's fold). Keep that direction on every material.
- Shade in clean bands 1 to 2 px wide that follow the form, never single pixels of noise. A lone pixel with no
  neighbour of its colour (an orphan) reads as dirt; `sprite check` finds them. Intentional single pixels (pupil,
  highlight, nose) belong in `details`.
- Outline the figure with the darkest shade of its main material or a dark palette entry; a 1 px outline keeps a
  small figure readable on any ground. Leave it off for backdrop pieces that sit in a scene's own dark ground.
- Draw symmetric forms (front-facing head, a standing figure seen from the front, a shield) with `mirror` and only the
  left half; add the asymmetric detail (a weapon in one hand) with a part or a second sprite.
- Name anchors for every point a later step attaches to: `head`, `hand_l`, `hand_r`, `foot`, `held_item`, `tail_root`.
  Put them on cells inside the sprite; `sprite preview` marks them in magenta.
- Stay inside the palette. Colours not in the palette cannot be used; if the figure needs a ramp the palette lacks,
  add the colours to `palette` (lit scenes: see the lighting guide below) rather than approximating.

### Anatomy and pose guide

Build every character from simple shapes first (ovals, triangles, columns), place them to get the pose, and only
then trim and shade. Count proportions in pixels from the height you chose. These are guides, not rules: exaggerate
what makes the character (big head, long tail) and keep the rest honest.

**Sitting cat** (side or three-quarter view, facing one way, about 60 to 80 px tall):

- Head is about 1/4 to 1/3 of the total height (a 70 px cat has a 20 px head), roughly a wide oval. The ears are
  triangles on top, set wide (the gap between them is about one ear width) and each about 1/3 of the head height;
  an inner-ear shade or a darker rim sells them.
- The neck dips: the silhouette narrows under the head, then the chest curves out below the chin. A straight cone from
  ears to base is the classic mistake; the neck dip and the chest bulge are what make it a cat.
- The haunch (hind thigh) is a large oval over the hind leg at the back-bottom, about 1/3 of the height, with its
  own highlight band and a shadow under it; it is what makes the body read as seated instead of a triangle.
- Front legs are two straight columns, 3 to 5 px wide at 70 px, running from the chest to the floor; paws are small
  flat ovals. The back is a smooth curve from the neck to the haunch.
- The tail is a separate part, `z` above the body, wrapping around the paws; draw it as a thick curved band with a
  rounded tip, and give it its own anchor (`tail_root`) for the rig.
- Eyes sit on the middle line of the head, a third of the head width from the front; give them 2 to 3 px with a
  highlight (`details`), the nose a single pixel at the muzzle.

**Standing or walking human** (heads-tall proportions at pixel scale):

- Chibi: 2 to 3 heads tall, big head, short limbs, readable at 30 to 50 px. Stylised: 4 to 5 heads tall for a
  60 to 90 px figure (head 14 to 20 px). Realistic 7 to 8 heads needs more than 90 px; avoid it.
- Landmarks for a 5-heads figure: chin at 1 head, nipple line 2, navel 3, crotch about 2.5 to 3, knee 4, foot 5; shoulders
  about 2 heads wide on a man, 1.5 on a woman; arms hang to mid-thigh.
- Stand in contrapposto: weight on one leg, that hip a little higher and the shoulders tilted the other way, the free
  knee slightly bent. A perfectly symmetric stance reads as stiff; mirror only for a front-facing statue.
- Build from parts: torso, head, upper arm and forearm, thigh and shin (near and far legs), so the near arm and near
  leg sit over the body (higher `z`) and the far limbs sit behind it in a slightly darker shade.
- Walk cycle key poses (what a rig will interpolate): **contact** (both legs extended, heel of the front foot touching),
  **down** (the body at its lowest, weight taking over on the front leg), **passing** (the back leg swings past the
  supporting leg, knee bent) and **up** (the body at its highest, pushing off). Arms swing opposite to the legs.
  Draw the standing pose first; each key pose is the same parts moved.

**Perched or flying bird** (about 30 to 50 px for a small bird):

- Body is a teardrop (rounded breast at the front, tapering to the tail), the head a circle about 1/3 of the body length,
  set on a short neck that is almost invisible when perched; the beak is a 2 to 4 px triangle.
- Perched: body tilted 30 to 45 degrees from the vertical, feet as two thin lines ending in the branch; the eye is a
  single pixel (a `details` key) with one lighter pixel of highlight.
- The wing is a part over the body (`z` above): a long rounded leaf shape folded along the side when perched, spread in
  an arc with 3 to 4 stepped feather tips when flying. Tail feathers are a second small part.

**Worked example.** `examples/scenes/test/sprite-parts.json` (19x20 px with outline, small on purpose; scale the same
construction to 60 to 80 px) builds a sitting cat from three parts; legend `o` fur base, `m` mid-light, `l` highlight,
`d` shadow, `e` eye and `n` nose (both `details`):

```text
body  at [5, 6]      head  at [8, 0], z 1    tail  at [0, 13], z 2
...ooooo...          d.....d..               ..oo...
..oooooooo.          dd...dd..               .ooo...
.ooommmooom          domoomod.               oomo...
.oommmmmooo          ooeoooeoo               ooooooo
ooommllmmoo          ooooonooo               .ddddd.
ooommllmmoo          .ooooooo.
oooommmmooo          ..ooooo..
ooooommooo.
ooooooooooo
.dddddddddd
```

The head overlaps the top of the body (`z` 1 puts it on top), the tail overlaps the paws (`z` 2), the `l`/`m` oval is the
haunch highlight, and the bottom row of `d` is the shadow under the cat. Compare it with the silhouette panel.

### Lighting guide

Read this before choosing colours for a sprite in a scene with `lights`. The renderer computes, per pixel,
`lit = albedo * (ambient + directional + point falloff)` and then snaps the result to the **nearest palette colour**.
Sprite colours are albedo, and the palette is also the table the lit result is picked from, so the palette must hold
both.

- **Albedos**: choose neutral, mid-value entries for the sprite's materials (a mid grey for fur, a mid brown for
  leather), not night colours that are already dark: a dark albedo times a dim light has nowhere to go.
- **Ramps**: add, for each material that matters, a ramp from shadow-cool to light-warm in the palette: 3 to 5 cool
  dark entries for the shadowed side under cool ambient, the albedo, and 2 to 3 warm lighter entries for where a warm
  key or a point light hits. Warm and cool lit variants of the same hue are what make the lit side look lit, not just
  brighter. The `material` ramp in the sprite is for drawing (shadow, base, highlight); the palette ramp is for light.
- **Strengths**: keep `ambient` at 0.3 to 0.5 and make the key light strong enough that the lit side lands 1 to 2 ramp
  steps above the albedo (about `ambient + key` of 1.2 to 1.5). If the lit panel looks like the dark panel with
  everything darker, the key is too weak; if the highlights clip to the lightest entry, it is too strong.
- **Check the lit panel**: `sprite preview` renders the sprite through the real renderer on a mid-grey ground
  (neither dark nor light, so dark and light ramps both show), at the same scale as the other panels, at its instance's
  position and settings. When the instance has `breath`, a second row shows the lit sprite at 0, 1/4, 1/2 and 3/4 of the
  breath period. Look for: muddy shadows (merge or lighten the shadow ramp), a lit side that matches the shadow side
  (too flat: strengthen the key), and bands where the ramp skips (add the missing entry).
- **Dark side against a dark background**: the shadowed side of a figure disappears in a dark scene. Give it a rim
  light (`rim` on the instance, a warm or light palette colour, strength 0.3 to 0.5), or put a lighter backdrop band behind
  it (a lit wall, fog, a window glow), or turn the key toward the camera side. Check with the lit panel and a real
  frame, not the flat panels.
- **`dome` darkens down-facing cells.** A `dome` normal tilts away from the centre of the sprite, so every cell in the
  lower half faces downward; with lights from above, the whole bottom half (belly, legs, paws) lands on the darkest
  palette entries. Counter it: add a **ground-bounce or fill light** from below and in front (a weak warm directional,
  for example `dir [0, 0.6, 0.8]`, strength 0.2 to 0.3), raise `ambient` to 0.45 to 0.6, or use `bevel` or `flat`
  normals for small characters (under about 100 px a dome gives more darkness than form).
- **Hue-shifted dark entries.** Put the shadow colours in the palette on purpose: a cool purple-brown and a muted
  blue-violet for the shadowed fur, not a darker version of the fur and not near-black navy. The lit result snaps to
  the nearest palette entry, so a missing dark ramp lands on whatever is nearest, usually a muddy navy.
- **Value separation from the backdrop.** The subject's value (lightness) must differ from what is behind it: a
  lighter backdrop band (wall, window glow, fog) behind a dark side, or a rim light on the edge that faces away from the
  key. A mid-value cat on a mid-value wall disappears however good the drawing; check with `zapframe frame`, because the
  lit panel of `sprite preview` sits on mid grey, not on your backdrop.
- **Starting numbers: night scene, warm lamp** (270x480, a 70 px cat about 40 px from the lamp). Derived from `lit =
  albedo * (ambient + sum directional * max(0, n.dir) + point)`; treat them as a starting point and adjust with the
  lit panel and a frame.
  - `ambient`: cool blue (`#4a5f99`), strength 0.5. This is the floor: a cell facing away from every light gets
    `albedo * 0.5`.
  - moon, `directional`: pale blue (`#9fb0d8`), `dir [-0.6, -0.5, 0.6]`, strength 0.45. A flat front (`n = (0, 0, 1)`)
    gets `0.45 * 0.61 = 0.27`; a cell facing the light directly gets about 0.45.
  - lamp, `point`: warm (`#ffd27a`), `radius 120`, `intensity 1.6`, `height_px 30`. At `d = 40` px:
    `(1 - 40/120)^2 = 0.44`; a flat front has `n.L = 30 / sqrt(40^2 + 30^2) = 0.6`, so `1.6 * 0.44 * 0.6 = 0.43`; a cell
    facing the lamp (`n.L` near 1) gets about 0.7. At `d = 80` px: `0.11 * 0.35 * 1.6 = 0.06`, so the lamp reaches the
    cat and little else; raise `radius` to 200 and `intensity` to 2 if the lamp should also wash the wall.
  - ground bounce, `directional`: warm (`#c88a5a`), `dir [0, 0.6, 0.8]`, strength 0.25: about +0.2 on the underside and
    the front, which keeps the bottom half off the darkest entries.
  - Result: the lamp side is about 1.4 to 1.6 times the albedo, a flat front about 1.2, the far side and the underside
    0.5 to 0.7. That is the 1.2 to 1.5 target of the Strengths rule with a shadow side a third as bright, readable if the
    palette has the cool dark entries above.
- The scene's `normals` mode shapes the light: `dome` for rounded forms (a cat, a person), `bevel` for blocky ones. A
  light direction of about `[-0.6, -0.5, 0.6]` (`dir` points toward the light: from the upper left, in front of the canvas) matches the "light comes from the
  top-left" shading above; paint the base shading in the sprite to agree with it so the lit result reinforces it.

### QA loop

```sh
zapframe sprite preview scene.json --sprite hero --out hero.png   # look at the PNG
zapframe sprite check scene.json --sprite hero --json             # fix warnings, then repeat
zapframe frame scene.json --at 5 --out frame.png                  # the composition, instead of a draft render
```

- `sprite preview <scene> --sprite <id> --out <png> [--scale N]` writes one PNG (`--scale` 1 to 16, default fits about
  480 px per panel; nearest neighbour) with, left to right in the first row: **silhouette** (every opaque cell in one
  dark colour on the light ground: the shape alone), **dark** and **light** (palette colours on a dark and a light
  ground, anchors marked in magenta) and, when the scene has `lights` and a GPU adapter is available, **lit** (the
  sprite through the real renderer on a mid-grey ground (with a full 64-colour palette, the palette colour closest to
  that grey), at the same scale, at its `sprite_instance`'s position and
  settings; centred with `dome` normals when the scene has no instance of it). When that instance has a `breath`, a second
  row holds four lit key frames at 0, 1/4, 1/2 and 3/4 of the breath period (the margin around every panel grows to hold
  the displacement). Without lights, or without a GPU (the lit panels are skipped with a `sprite.preview.lit_unavailable`
  warning), the sheet has the first three panels. The JSON result lists `panels` and `breath_frames`. Panels are not
  labelled; their order is fixed as above.
- `frame <scene> --at <seconds> --out <png> [--scale N] [--overlays]` renders one frame of the pixel layer (no
  encode) at time `at` (frame `round(at * fps)`) through the same renderer path as `render`: stateful simulations replay
  and a perfect loop's crossfade applies, so the still is the video's frame before compression. It is upscaled by
  nearest neighbour, by default at the scene's output scale (1080x1920); `--scale` 1 to 64 gives other sizes (1 is the
  internal resolution). Use it to check composition, backdrop contrast and the lit result in place instead of a draft
  render. `--overlays` also composes the text overlays (hooks, captions) at that frame's time, from a HyperFrames
  snapshot (`hyperframes snapshot --at`) of the same overlay project `render` renders, alpha-blended in 8-bit sRGB
  as the encoder does; it needs HyperFrames (`overlay.hyperframes_missing` with a hint otherwise; a scene without
  overlays needs nothing) and adds about a second. Use it to QA hook and caption text without rendering the MP4.
  The JSON result has `frame`, `size`, `scale` and `overlays` (the overlays composed, 0 without the flag).
- `sprite check <scene> [--sprite <id>]` expands and lints every sprite (or one). Findings are warnings (exit 0, in
  `warnings`, details in `data.sprites[]`); an invalid sprite is an error (exit 1). Thresholds:
  `sprite.check.orphan_pixels` for any opaque cell, outline and `details` cells excluded, with no 4-neighbour of the same group (same
  material, any shade, or the same palette colour); `sprite.check.single_shade` for a material with 2 or more ramp
  shades of which the grid draws only 1; `sprite.check.unused_material` for a material no legend character in the
  grid, no fill and no outline uses; `sprite.check.many_colors` for more than 16 distinct palette colours; the fill
  lints `sprite.check.fill_out_of_bounds`, `fill_empty`, `fill_hidden` and `fill_light` (see Painterly fills); the rig
  lints `sprite.check.part_off_bone`, `part_bone_name`, `part_uncovered` and `part_overlap` (see Bone and part
  coherence under Rig and motion). Orphans and colours are also checked on every part variant (path
  `/parts/<i>/variants/<j>`).
  `data.sprites[]` also has size, `opaque_cells`, `colors` (palette indices), `orphans` as `[x, y]`, material use and
  anchors in final coordinates.
- Loop: write the sprite, run `preview`, look at the PNG against the brief (silhouette, proportions, light
  direction, the prop), run `check`, fix every warning that is not intended, and repeat; two or three rounds is
  normal.

## Overlays and the draft preview

`overlays` sit above the finished pixel art in the 1080x1920 output; HyperFrames renders them (fonts and
animation in a browser), so their colours need not be in the palette. The bundled pixel font (Pixelify Sans) has a glyph for
every character of Spanish and English copy: accented letters (`á é í ó ú ñ ü` and capitals), `¿ ¡ « » — –
“ ” ‘ ’` and the ellipsis `…` (a test checks a sample sentence against the font's character map). Its
ellipsis is drawn as three dots about as wide as `...`; that is the font's design, not a fallback. Two types, both wrapped in an 840 px
column (120 px side margins), centred on `y_px`, between `start_s` and `end_s`:

- `text`: `size_px` 24 to 120, `color`, `opacity` (default 1), `shadow` (default true). Fades in and out over
  0.15 s (at most half its length).
- `hook`: the title that has to stop the scroll in the first seconds. Bold pixel font, `size_px` 48 to 160,
  `color`, a hard pixel `outline` (default `#000000`, about 6 % of the size) and a `backing` box (default
  `#000000`, `null` for none) at `backing_opacity` (default 0.6). `entrance` is one of `pop` (scales up from
  nothing with an overshoot, 0.35 s), `slam` (drops from 2.2x size in 0.18 s and lands with a 0.2 s shake),
  `typewriter` (letters appear one by one, 1/16 s apart, faster for long text so typing ends within 1.2 s)
  and `slide` (in from the left edge, 0.4 s); default `pop`. Fades out over 0.15 s.

```json
{"type": "hook", "id": "hook", "text": "¿Cuánto llevas sin parpadear?", "y_px": 560, "size_px": 96,
 "color": "#ffd166", "entrance": "slam", "start_s": 0.3, "end_s": 4.0}
```

### Safe zones

The TikTok, Instagram Reels, YouTube Shorts and Facebook Reels apps draw buttons, captions and tabs over the
video. `validate` (and every command that loads a scene) warns `scene.overlay.safe_zone` when an overlay's
text may fall under that UI, naming each network and region. The text box is an estimate (average glyph
width of the bundled font, greedy word wrap), so a warning near an edge is worth a look in the draft rather
than a certainty. **The area free on all four is x 120-780, y 288-1248**; keep titles and captions there.

Regions covered by the app UI, in 1080x1920 pixels, checked on 2026-12-06. Every network publishes these
for ads only; the organic UI has the same bars and rails, so the ad numbers are the conservative choice.

| Network | Top | Bottom | Left | Right | Rail | Source |
|---|---|---|---|---|---|---|
| TikTok | 0-240 | 1260-1920 | 0-120 | 960-1080 | x 780-1080, y 840-1260 | [TikTok Ads Help, In-Feed safe zone template](https://ads.tiktok.com/help/article/tiktok-auction-in-feed-ads) |
| Instagram Reels | 0-269 (14 %) | 1248-1920 (35 %) | 0-65 (6 %) | 960-1080 | (in the right side) | [Meta Ads Guide, Instagram Reels](https://www.facebook.com/business/ads-guide/update/image/instagram-reels) |
| YouTube Shorts | 0-288 | 1248-1920 | 0-48 | 888-1080 | (the right side) | [Google, Universal Video Ad Safe Zones](https://services.google.com/fh/files/misc/universalsafezones-youtube.pdf) |
| Facebook Reels | as Instagram | | | | | [Meta Marketing API, Reels ads](https://developers.facebook.com/documentation/ads-commerce/marketing-api/creative/reels-ads) |

Choices where sources disagree: Meta's official side margin is 6 % (65 px), but its button column is about
120 px wide, so the right side uses 120 px. YouTube's own PDF wins over smaller third-party margins. TikTok
warns that a long caption or add-ons grow the bottom block. Right-to-left locales mirror TikTok's rail to the
left.

### Draft preview

`zapframe draft <scene> [--out out] [--start S] [--end E] [--no-preview] [--port N]` is the review loop. It
renders the pixel layer of the whole clip (or the `--start`/`--end` window, snapped to frames) at 540x960 and
60 fps, without the overlay render and without the QA passes of `render`, and writes a HyperFrames project to
`<out>/<name>-draft/`: `pixel.mp4`, `contact.png` (six evenly spaced frames, 3x2), and `index.html`, which plays
the video under the live overlays (shifted into the window). The project also holds one guide track per
network (`zone-tiktok`, `zone-instagram_reels`, `zone-youtube_shorts`, `zone-facebook_reels`, tinted and
dashed in the network's colour) and `zone-common` (the shared safe area, green); hide or show each with the
track's eye in the Studio timeline. When the scene has a `hook`, `variants/hook-pop.html`,
`variants/hook-slam.html`, `variants/hook-typewriter.html` and `variants/hook-slide.html` show every hook with
that entrance; open them from the Studio's Compositions panel to compare.

Unless `--no-preview`, it then starts `hyperframes preview` on the project in the background (or reuses the
running server) and reports `preview.studio_url`. `zapframe draft <scene> --stop` stops that server.
HyperFrames runs with its telemetry and update check off (`HYPERFRAMES_NO_TELEMETRY`, `DO_NOT_TRACK`,
`HYPERFRAMES_NO_UPDATE_CHECK`). The JSON result has the paths, `start_s`/`end_s`, `frames` and
`output_frames`, `timings` (`render_encode_s`, `contact_s`, `verify_s`, `preview_s`, `total_s`), the file
checks in `verify`, `audio` (the soundtrack report, see [Audio](#audio)), `hook_variants`, `preview` (`state`,
`studio_url`, `port`, `pid`) and `t3`. `timings.audio_s` is the soundtrack build.

**Inside T3 Code** (`T3CODE_THREAD_ID` is set) the result has `"t3": true`: the agent opens
`preview.studio_url` in the side panel with T3's preview tool (zapframe cannot open the panel itself). Elsewhere
the agent gives the user the URL. A new `draft` of the same scene reuses the running server, which serves the
new files; reload the panel if it still shows the previous draft.

The full clip of a 10 s scene drafts in about 3.5 s on an Apple M4 (render+encode 2.4 s), against about 20 s
for `render --profile draft`, which also renders the overlays and runs QA. Use `render` for the deliverable.

## Audio

The optional `audio` block is the clip's soundtrack. A scene without it exports with no audio track, as
before. Every part is optional; zapframe mixes them at their `gain_db`, fits the mix to the clip and
normalizes it to **-15 LUFS integrated with true peaks at or below -1.5 dBTP** (EBU R128, look-ahead
limiter on 4x-oversampled peaks). `gain_db` therefore only sets the balance between parts. `render` and
`verify` then check the delivered file with ffmpeg's own meter: AAC-LC 48 kHz stereo (`audio`),
-16…-14 LUFS (`loudness`) and at most -1 dBTP (`true_peak`); the AAC encode can add a few tenths of a dB of
true peak, hence the 0.5 dB margin. Sparse sharp transients (fire crackle, clicks) get a second limiter pass
with a short release so they do not hold the whole mix under the target; if the mix still ends more than
0.5 LU under -15 LUFS, `audio.loudness_short` says so, with a hint to add a steadier layer or raise a gain.

```json
"audio": {
  "music": { "style": "ambient", "root": "D", "mode": "dorian", "tempo_bpm": 64, "gain_db": -10 },
  "ambience": [{ "id": "forest", "want": "night forest with crickets", "gain_db": -20 }],
  "cues": [{ "id": "thud", "want": "a heavy wooden door thud", "at_s": 3.2, "dur_s": 1 }],
  "auto": { "enabled": true, "gain_db": -9 },
  "voice": [{ "id": "line1", "file": "voice/line1.m4a", "at_s": 0.5, "preset": "deep" }]
}
```

| Part | What it does | Defaults |
|---|---|---|
| `music` | Procedural, seeded by the scene `seed`. `ambient`: a drone (root, fifth, octave) under a moving filter, soft pads on a 4- or 8-bar progression, a sparse arpeggio with echo. `chiptune`: two band-limited pulse channels (melody and arpeggio), a triangle bass and a noise drum kit. `root` is a note name (`C`, `C#`, `Db` … `B`), `mode` is `major`, `minor`, `dorian` or `lydian`. | `ambient`, `A` `minor`, 72 bpm (ambient) or 120 (chiptune), -10 dB |
| `ambience` | Beds made by earshot from the words in `want`, over `start_s..end_s`, tiled with crossfades and faded in and out (a full-clip bed in a looping scene wraps instead). | whole clip, -14 dB |
| `cues` | One-shot sounds made by earshot from `want`, started at `at_s` (earshot's detected onset lands there). `dur_s` 0.05–10. | 1 s, -6 dB |
| `auto` | Sounds the scene's own events trigger: a plop at every water drop `t_impact` (its peak on the impact, pitch varied, panned by x), crackles under `sparks` particles (about 0.4 per spark birth, at most 14 per second, procedural), a crackle bed under each `fire` layer (scaled by `source.strength`) and a rain bed under `rain` particles (scaled by `rate_per_s`). Deeper layers are quieter. `embers` and `snow` are silent. Every auto sound follows its layer's time window (see Time windows, opacity and fades): a bed plays only from `start_s` to `end_s`, with 0.3 s fades at its edges plus a ramp over the layer's `fade_s` at a bound inside the clip, sparks crackle only inside the window, and a drop on a hidden lake makes no plop. Opacity does not change the sound. | on, -9 dB |
| `voice` | The user's own recorded clips (zapframe never records or synthesizes a voice): `file` is relative to the scene file's folder, any format ffmpeg reads. `preset`: `none` (de-noise gate and an 80 Hz high-pass only), `deep`, `high`, `radio`, `monster`, `robot`. A clip running past the clip end is cut with a short fade. | `none`, 0 dB (range -40…12) |

**Music sections.** `music.sections` changes the music over time, for a clip with two moods (happy, then
lonely). The music's own fields play from 0 until the first section; each section plays from its `start_s`
until the next one (or the clip end) and changes only the fields it sets: `style`, `root`, `mode`,
`tempo_bpm` and `gain_db` (the others come from the music's fields, not from the previous section). Each
part is its own seeded piece; at every boundary the two cross over with equal-power curves for
`crossfade_s` (default 1 s, 0.1–4, centred on the boundary and never longer than the sections on either
side). In a looping scene the last section crossfades into the first part across the loop seam, so the
music still loops with the picture; sections keep their written tempo (only music without sections snaps).
Without `sections` the music is exactly what it was before sections existed.

```json
"music": {
  "style": "chiptune", "root": "C", "mode": "major", "tempo_bpm": 132,
  "crossfade_s": 1.5,
  "sections": [{ "start_s": 6, "style": "ambient", "mode": "minor", "tempo_bpm": 64, "gain_db": -12 }]
}
```

Ids of ambience, cues and voice clips are unique among themselves. The gains range from -40 to 0 dB (voice
up to 12). Validation codes: `scene.audio.duplicate_id`, `scene.audio.music.root`, `scene.audio.music.tempo`
(40–200; both also at `/audio/music/sections/<i>/…`), `scene.audio.music.section.start` (each `start_s`
after 0 and the previous section, before the clip end), `scene.audio.music.crossfade` (0.1–4),
`scene.audio.want_empty`, `scene.audio.time`, `scene.audio.cue.dur`, `scene.audio.voice.file`,
`scene.audio.gain`. At build time: `audio.voice_missing` (the clip file does not exist), `audio.decode`,
`audio.silent` (nothing audible to normalize) and the warnings `audio.earshot_missing`,
`audio.earshot_failed`, `audio.fallback`, `audio.earshot_guess`, `audio.part.empty`, `audio.part.level`,
`audio.part.dropout`, `audio.loudness_short`, `audio.listen.mismatch` and `audio.listen.failed` (see "Audio QA" below).

**Loops.** In a looping scene the music tempo snaps so a whole number of 4/4 bars fills the clip (the
report gives the snapped `tempo_bpm`; music with sections crossfades across the seam instead), drones hold whole cycles, and every sound that rings past the end is
folded back onto the start, so the audio loops with the picture.

**earshot.** Ambience, cues and the auto plop and beds come from [earshot](https://github.com/Leonxlnx/earshot)
(`zapframe doctor` installs the pinned 1.0.0 in its own venv), run as `earshot make --dur D --seed S -- "<want>"` (the `--` keeps a `want` that starts with `-` from being read as an option),
several at once. Results are cached in `<zapframe data dir>/cache/earshot/` by a hash of the earshot version,
the words, the length and the seed, so a redraft reuses them. A request fails (`audio.earshot_failed`, at the
`want` that asked for it, with the words, length, seed and the reason) when earshot exits non-zero, and also
when it exits 0 but wrote no file, a file ffmpeg cannot decode, or a silent one (peak under -60 dBFS);
nothing of a failed request is cached, and a cached sound that no longer decodes or is silent is made again.
Without earshot (or when a request fails) each sound falls back to a procedural one picked from the words
(fire, rain, water, wind or a room tone; a dark hit for thuds and knocks, a bright one otherwise). Every
fallback is reported: the part's `source` is `procedural (fallback)` and it gets an `audio.fallback` warning
at its path (`/audio/ambience/<i>/want`, `/audio/cues/<i>/want`, or `/audio/auto` for the plop and beds),
so a stand-in is never passed off as earshot's sound; `render` also names them on its `audio:` line. `ZAPFRAME_EARSHOT` points
to a specific binary, or to a missing path to force the fallback.

**Wording a `want`.** earshot reads the words against its catalogue of recorded designs (`earshot sounds
--search <word>` lists them); it has no model of meaning, so a word it does not know is dropped and the nearest
design is used (earshot then reports the words it did not understand, which zapframe passes on as the
`audio.earshot_guess` warning). Requests that work name **one physical sound**: the thing, what happens to
it, and the material or place, in plain nouns and verbs.

| Good (earshot 1.0.0's design) | Bad (what earshot 1.0.0 made of it) |
|---|---|
| `"a heavy wooden door thud"` (`door/shut`) | `"a dramatic impact"` (`boom/wide`: no object, a generic boom) |
| `"rain on a tin roof"` (`rain/tin_roof`) | `"cozy rainy mood"` (`rain/window`; "mood" not understood) |
| `"a ceramic cup set down on a saucer"` (`cup/set`) | `"breakfast"` (`thump/soft`; not understood: a scene, not a sound) |
| `"a sheet of paper torn in two"` (`paper/rip`) | `"a happy kid"` (`bed/playful`, a music bed: no sound word) |
| `"night forest with crickets"` (`jungle/night`) | `"a forest at night with an owl, a wolf and a river"` (`jungle/night`; owl and wolf dropped: one bed or cue per sound) |
| `"a child laughing"` (zapframe's `child_laughter` recipe) | `"a child laughing"` without the recipe (`laugh/person`, an adult; "child" not understood) |

Keep one sound per cue (two cues at nearby times rather than "a knock and then a creak"), give `dur_s` the
length the sound really has, and prefer words earshot's catalogue uses (`earshot sounds --search`).

**Shipped recipes.** Some everyday sounds are missing from earshot 1.0.0's catalogue: it made an adult's laugh
for a child's, pouring or a spoon for a sip, a crumpled ball for paper being handled and a busy restaurant for a
family talking. zapframe ships earshot recipes for them (layers of recorded parts, `earshot recipe --example`):
when a cue's or ambience's `want` has the words below, it is made with `earshot make --recipe
<recipe> --dur D --seed S -- "<want>"` instead (no listening models needed), cached like any other earshot sound (the
cache key adds the recipe's name and content, so a changed recipe is made again), reported with the detail
`recipe/<name>`, and it falls back to a procedural sound as before when earshot fails. The first match wins.

| Recipe | Selected by | What it layers |
|---|---|---|
| `child_laughter` | a child word (child, kid, toddler, baby, girl, boy, little) and a laugh word (laugh, giggle, chuckle) | a person's laugh raised half an octave, a higher giggle inside it, in a room |
| `sip` | sip, sips, sipping, sipped, slurp, slurps, slurping | a short slurp (the start of straw bubbles, raised and thinned), a little pour, the cup set down |
| `paper_rustle` | paper, papers, newspaper, documents, envelope, unless torn, ripped, crumpled, a ball or a card (earshot has those) | page turns and paper flicks scattered a few a second, a soft crumple under them |
| `family_murmur` | murmur, chatter, conversation, voices, or talking with people, family, friends, guests or a group, unless a restaurant, cafe, bar, pub, cheering, booing or applause (earshot has those) | a busy room's voices with the dish clinks filtered out, a soft group laugh |

So `"a child giggling"`, `"sipping hot tea"`, `"paper rustling on a desk"` and `"a family murmuring at dinner"`
get the recipes, while `"a person laughing"`, `"water poured into a glass"`, `"a sheet of paper torn in two"`
and `"a busy restaurant"` go to earshot's own designs. The recipes live in `crates/zf-audio/recipes/`.

**Audio QA.** Nobody in the pipeline listens to the mix, so the build measures every part where it sits in
it (no models needed) and reports, per part, `levels`: `onset_s` (clip time where it first comes within 20 dB
of its own peak), `peak_dbfs` and `rms_dbfs` (in the delivered mix: its `gain_db` and the loudness
normalization included, before the true-peak limiter) and `silences` (gaps of at least 0.2 s, 30 dB under the
part's own RMS or under -70 dBFS, as `[from, to]` clip seconds, at most 8). The warnings, at the part's path
(`/audio/music`, `/audio/ambience/<i>`, `/audio/cues/<i>`, `/audio/voice/<i>`, `/audio/auto`):
`audio.part.empty` (peak under -60 dBFS: silent), `audio.part.level` (peak under -35 dBFS, 20 dB under the
mix's loudness: probably inaudible; or over +3 dBFS before the limiter, which then squashes it) and
`audio.part.dropout` (the music or a bed silent for 0.5 s or more). A non-looping clip's music fades out over
its last second, so its very end can list a short silence.

When earshot's listening extra is installed (`zapframe doctor --install-listen`; `zapframe doctor` reports it
as the optional `earshot_listen` check), every sound earshot made (fresh or cached) is also heard with `earshot
match --json -- <file> "<want>"`: the part gets `listen` (`verdict`: `strong`, `plausible`, `weak` or `no match`,
the calibrated score `z`, and `heard_as`, the description it sounds most like) and a `no match` is the warning
`audio.listen.mismatch` with the score, at the `want` that asked for it. Verdicts are cached beside the sound
(`<key>.match.json`), so a redraft does not load the models again; a `match` that fails is the warning
`audio.listen.failed` and the sound is used unchecked. Procedural parts are never matched.
`ZAPFRAME_EARSHOT_LISTEN=1` or `0` overrides the detection (tests use it with a fake earshot).

`zapframe doctor --install-listen` runs `uv pip install --python <zapframe data dir>/earshot/.venv/bin/python
"earshot[listen] @ git+https://github.com/Leonxlnx/earshot@v1.0.0"`, then `earshot doctor --fetch` for the
models, and reports the venv size before and after, the size added, whether the models were fetched and the
time taken (`install` in the doctor report). It fails with `doctor.install_listen.no_earshot` (earshot is not
in zapframe's venv), `doctor.install_listen.no_uv` or `doctor.install_listen.failed`; a model download that
fails is the warning `doctor.install_listen.models` (earshot fetches them on the first listening call).

**Voice presets.** Every preset starts with a de-noise gate (threshold from the clip's own noise floor) and
an 80 Hz high-pass. Pitch moves with TD-PSOLA on YIN-tracked pitch marks (consonants pass through); formants
move independently by resampling and PSOLA back to the target pitch and length.

| Preset | Chain |
|---|---|
| `deep` | -4 semitones, formants x0.88, low shelf +3 dB, small room |
| `high` | 150 Hz high-pass, +5 semitones, formants x1.15, high shelf +2 dB |
| `radio` | 300–3400 Hz band, +5 dB at 1.8 kHz, saturation, faint hiss |
| `monster` | -9 semitones, formants x0.75, 32 Hz growl, saturation, dark 2 s reverb |
| `robot` | monotone 120 Hz, 150 Hz ring modulation, metallic comb, light bitcrush |

**Commands.** `zapframe audio <scene> [--out out]` builds the soundtrack alone into `<out>/<name>.wav` and
reports its `parts` (`id`, `kind`, `source`: `procedural`, `procedural (fallback)`, `earshot`,
`earshot_cache` or `file`, a detail such as earshot's design id, its `levels` and, with listening, `listen`), `loudness` and `tempo_bpm`. `zapframe audio --ab <clip> [--out out]`
runs one recorded clip through every preset into `<out>/<clip>-<preset>.wav`, each normalized to -15 LUFS so
they compare fairly. `render` and `draft` mux the soundtrack (AAC-LC 48 kHz stereo: 320 kbps master,
256 kbps social, 128 kbps draft); a draft carries its window's part of the full mix and, in Studio, the draft
video plays with sound (`data-has-audio`). A draft does not check loudness, since a window of the clip need
not sit at -15 LUFS.

## Simulation buffer and cost

Water, fire and cloth keep their state in one `SIM` storage buffer (`f32` words): the lake's two
height levels first, then the step clock, then each fire (12 arrays of cells: `u v T S`, the same four
as scratch, two pressures, divergence, curl, and one heat word) and each cloth (3 arrays of points).
Offsets live in the scene's word buffer. The renderer binds 8 storage buffers per shader stage (the
WebGPU default), so adapters with default limits, software ones included, run it. All simulation
kernels of a frame run in one compute pass; a kernel takes the fire or cloth number from the
workgroup's z index, so every fire and every cloth advance in the same dispatch. A 10 s, 60 fps clip with a 64x96 fire,
300 embers and a 12x12 flag renders 600 frames in under a second on an Apple M4.

## Layers

Back to front, as in v1: sky gradient (linear RGB gradient), stars (1 px, level
`min_level + (1 - min_level) * (0.5 + 0.5 * sin(2 pi f t + phi))`, added onto the sky), disc with
additive halo `strength * (1 - d / halo_r)^2`, silhouette (columns `segment_w` wide, heights from the
silhouette seed), water, then rects (posts, planks with 1 px gaps and a top edge row, lantern) and
sprites; the effect layers (`particles`, `fire`, `cloth`, `bokeh`, `glass`) are drawn in layer order like any other.
A lantern rests on the planks when its rect's bottom equals the planks' top; v1's scene left it
8 px above. A sprite with a moving rig is rasterised per frame (see Rig and motion); sprite breath shifts the authored rows in `rows` (see the Sprite DSL) up by
`round(amplitude * (0.5 - 0.5 * cos(2 pi t / period)))`, the row below the shifted block repeating the
row above it.

## Time windows, opacity and fades

A scene can cut, or dissolve, from one setting to another, each with its own lights: every layer and
every light takes an optional time window, every layer an opacity, and the scene a fade from and to a
palette colour. A scene without them renders byte for byte as before they existed.

```json
{ "type": "sky_gradient", "id": "night-sky", "end_s": 5.5, "fade_s": 1.0, ... },
{ "type": "sky_gradient", "id": "dawn-sky", "start_s": 4.5, "fade_s": 1.0, ... },
{ "type": "rect", "id": "mist", "opacity": [{"t": 0, "v": 0}, {"t": 3, "v": 0.6, "ease": "ease_in_out"}], ... },
"lights": [{ "type": "point", "id": "fire-light", "end_s": 5.5, "fade_s": 1.0, ... }],
"fade": { "color": 0, "in_s": 0.5, "out_s": 1.0 }
```

- **Window.** `start_s` (default 0) and `end_s` (default the clip end): the layer is drawn for
  `start_s <= t < end_s` and hidden outside. `fade_s` (default 0, a cut) dissolves it in after `start_s`
  and out before `end_s`; a bound at the clip's start or end (or absent) does not fade. In a loop the
  window is read modulo the duration, so the layer's state at `t - T` (the loop crossfade's prewarm) is
  its state at `t`, and a window that ends where the next begins cuts at the seam like anywhere else.
- **Opacity.** `opacity` is a number 0 to 1 or keyframes `[{t, v, ease}]` with the rig's interpolation
  (`linear` or `ease_in_out`; held before the first and after the last key, wrapping over the clip end
  with `canvas.loop`). It multiplies the window level.
- **Masks, not blending.** A layer at level `l` is not mixed with what is behind it: each pixel shows
  either the layer or what is behind, by the world-stable Bayer-8 threshold `thr` of the pixel (the
  matrix of `lit_dither`). Fading in (and plain opacity `o`) shows the pixels with `thr < o * w`; fading
  out shows `o * (1 - w) <= thr < o`, the complement. So every pixel stays an exact palette colour, a
  static picture does not crawl, and a layer fading out while another fades in over the same seconds
  dissolves into it pixel for pixel, with nothing behind showing through. A crossfade between two
  settings is therefore: the first setting's layers and lights `end_s: t1, fade_s: f`, the second's
  `start_s: t1 - f, fade_s: f`. A glass lens looks at a masked layer through the same mask at its sample
  point; the water reflects only the visible pixels of a masked backdrop or object; a hidden occluder
  casts no shadow; a fading disc dims its light column by its level.
- **Simulations keep running.** Water, fire, cloth, particles, bokeh and glass simulate the whole clip
  whether or not their layer is visible: only the drawing is masked. Every frame stays a pure function of
  `n`, the loop prewarm is unchanged, and a fire that appears at a cut is already burning instead of
  starting cold. A light `driven_by` a fire follows the fire's heat even while the fire is hidden; give
  it the fire's window.
- **Lights.** A light's window (the same three fields; no opacity) multiplies its strength (ambient,
  directional) or its intensity (point, after flicker and fire heat) by a linear ramp: 0 outside the
  window, 1 inside, rising over `fade_s` after a start inside the clip and falling before an end inside
  it. Light is linear, so lights crossfade smoothly while their settings dissolve.
- **Scene fade.** `fade` covers the whole frame with `color` (a palette index or a palette `#rrggbb`):
  the share `1 - t / in_s` of the pixels during the first `in_s` seconds and `(t - (T - out_s)) / out_s`
  during the last `out_s`, chosen by the same Bayer-8 threshold (`thr < level`). It applies after every
  layer, before the loop crossfade and quantization, as an exact palette colour, so it registers as a
  change of the picture and never as flicker. In a loop it is read modulo the duration (a fade out then
  meets the fade in at the seam).

Validation codes: `scene.window.start` (`start_s` outside `0..duration`), `scene.window.end` (`end_s`
not in `(0, duration]`), `scene.window.order` (`end_s <= start_s`), `scene.window.fade` (`fade_s`
negative or longer than half the window), `scene.opacity.range` (an opacity or a key's `v` outside
`0..1`), `scene.opacity.keys` (no keys, a key time outside the clip or not strictly increasing),
`scene.fade.duration` (`in_s` or `out_s` outside `0..duration`, or together longer than the clip), and
the colour codes for `/fade/color`. `examples/scenes/test/scene-cut.json` (`zapframe examples scene-cut`)
cuts from a campfire night to a dawn meadow with a 1 s dissolve, each with its own lights, under a fade in
from and out to black.

## Social pack and publishing

After the export, `zapframe package` writes one pack per network: TikTok (`tiktok`), Instagram
Reels (`instagram_reels`), YouTube Shorts (`youtube_shorts`) and Facebook Reels (`facebook_reels`).
zapframe has no language model (ADR 0001): the agent writes the texts in a copy file and zapframe
checks them, adds what is deterministic and writes the files.

### The copy file

`zapframe schema copy` is the exact format. Per network, `es` and `en` texts, each with a
`description` (no hashtags) and `hashtags` (`#` followed by letters, digits or `_`); YouTube also
needs a `title`. `hook` holds the hook strategist's `score` (0-10) and `rationale`; `cover_s` picks
the cover frame (default: when the hook text appears, else 0.5 s).

```json
{
  "networks": {
    "youtube_shorts": {
      "es": { "title": "Una Navidad distinta", "description": "Lo que importa no se envuelve.", "hashtags": ["#navidad", "#pixelart"] },
      "en": { "title": "A different Christmas", "description": "What matters can't be wrapped.", "hashtags": ["#christmas", "#pixelart"] }
    }
  },
  "hook": { "score": 7.5, "rationale": "Motion at 0.2 s and a 4-word question inside every safe zone." },
  "cover_s": 1.2
}
```

### Limits

Each network's limits are in a dated table (`zapframe doctor --network-rules`, stale after 90
days). Breaking a limit the network documents is an error (`package.copy.*`); breaking one only
secondary sources state (for example Instagram's 5 hashtags) is a warning. A link in a description
is a warning: captions do not make links clickable.

### The hook report

`zapframe hook-report out/<name>-social.mp4 --scene scene.json` measures the first 1.5 s of the
exported video (text overlays included): the time to the first visible change, motion, contrast,
the hook text and the networks whose interface would cover it, and the sound level in the first
second. It scores them 0-10 (change 2.5, motion 2, contrast 1.5, text 2.5, sound 1.5) and explains
every lost point in `notes`. The pack's `hook-report.md` puts that score next to the hook
strategist's, and their mean.

### The pack

`zapframe package --copy copy.json` (in the project folder) needs `out/<name>-social.mp4` and
writes `out/package/`: per network `caption.es.txt`, `caption.en.txt` (plus `title.*.txt` for
YouTube), `strategy.md` (retention, loop, shares and saves, posting window, cover, on-screen text,
trending audio, and the network's AI-label rule) and `cover.png`; at the top `hook-report.md` and
`package.json`. It only writes into an empty folder or a pack it wrote before.

### Publishing

Publishing is assisted, never automated (ADR 0004). `zapframe publish-assist` writes
`out/package/publish/<network>.html` and `index.html`: the video path and the texts with copy
buttons, the upload page and its steps, and the AI-label rule. The user signs in, picks the file,
pastes and posts. Inside T3 Code the agent opens each upload page in the side panel. Elsewhere
`--open` starts Chrome, Edge, Brave, Chromium or Firefox (or `ZAPFRAME_BROWSER`) on a temporary
profile, waits until the browser closes and deletes the profile.
