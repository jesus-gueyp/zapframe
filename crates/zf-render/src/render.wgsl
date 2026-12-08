// Scene renderer: pal_init (once), occlude -> compose -> blend -> quantize -> upscale (every frame;
// occlude only runs when a light casts shadows, blend only in the crossfade window of a loop), plus
// the wave simulation: step_a / step_b (ping-pong leapfrog) and impulse (one pipeline per drop).
//
// D   : static scene data (u32 words, floats bit-cast). Layout is written by scene_data.rs.
// DYN : per-frame data (crossfade slot and weight, breath shifts, star levels, light intensities,
//       falling drops), written by the CPU every frame.
// PIX : two blocks of one u32 per internal pixel: the palette index (IDX, words 0..w*h) and, after
//       it, the number plus 1 of the layer that occludes light at the pixel, 0 where none does (OCC).
// SIM : the shared simulation state, f32 words, written only by the sim kernels. The lake's height
//       field comes first (two levels A then B of gw * gh cells; every frame boundary has H(t) in A
//       and H(t - dt) in B), then the step clock, then every fire and cloth; their offsets are in D
//       (see fx.rs). Water, fire and cloth all live here so the scene needs 8 storage buffers.
// PRE : linear colour of the last frames of the loop prewarm, the crossfade target.
// The fire, cloth and particle code is in fx.wgsl, appended to this file.

@group(0) @binding(0) var<storage, read> D: array<u32>;
@group(0) @binding(1) var<storage, read> DYN: array<u32>;
@group(0) @binding(2) var<storage, read_write> PLAB: array<vec4<f32>>;
@group(0) @binding(3) var<storage, read_write> HDR: array<vec4<f32>>;
@group(0) @binding(4) var<storage, read_write> PIX: array<u32>;
@group(0) @binding(5) var<storage, read_write> OUT: array<u32>;
@group(0) @binding(6) var<storage, read_write> SIM: array<f32>;
@group(0) @binding(7) var<storage, read> PRE: array<vec4<f32>>;

const NONE: u32 = 0xFFFFFFFFu;
// Words per layer record (LAYER_WORDS in scene_data.rs); words 20..22 are depth, lit, occludes.
const LW: u32 = 24u;
// A point light hangs `height_px` (word 3 of its record, 12 by default) in front of the canvas: a
// flat surface (n = 0,0,1) is lit by n.L = H / sqrt(d^2 + H^2), so it dims with distance but never
// goes black next to the light.
const FLAT = vec3<f32>(0.0, 0.0, 1.0);

fn fw(i: u32) -> f32 { return bitcast<f32>(D[i]); }
fn rgb3(i: u32) -> vec3<f32> { return vec3<f32>(fw(i), fw(i + 1u), fw(i + 2u)); }
fn pal_lin(i: u32) -> vec3<f32> { return rgb3(D[6] + i * 4u); }

// ---------------------------------------------------------------- OKLab

fn cbrt(x: f32) -> f32 { return select(0.0, pow(x, 1.0 / 3.0), x > 0.0); }

fn oklab(c: vec3<f32>) -> vec3<f32> {
    let cc = clamp(c, vec3<f32>(0.0), vec3<f32>(1.0));
    let l = 0.4122214708 * cc.r + 0.5363325363 * cc.g + 0.0514459929 * cc.b;
    let m = 0.2119034982 * cc.r + 0.6806995451 * cc.g + 0.1073969566 * cc.b;
    let s = 0.0883024619 * cc.r + 0.2817188376 * cc.g + 0.6299787005 * cc.b;
    let l_ = cbrt(l);
    let m_ = cbrt(m);
    let s_ = cbrt(s);
    return vec3<f32>(
        0.2104542553 * l_ + 0.7936177850 * m_ - 0.0040720468 * s_,
        1.9779984951 * l_ - 2.4285922050 * m_ + 0.4505937099 * s_,
        0.0259040371 * l_ - 0.7827717662 * m_ + 0.8086757660 * s_);
}

fn d2(a: vec3<f32>, b: vec3<f32>) -> f32 { let d = a - b; return dot(d, d); }

fn nearest(col: vec3<f32>) -> u32 {
    let lab = oklab(col);
    var best = 0u;
    var bd = 1e9;
    for (var i = 0u; i < D[3]; i++) {
        let d = d2(lab, PLAB[i].xyz);
        if (d < bd) { bd = d; best = i; }
    }
    return best;
}

const BAYER2 = array<f32, 4>(0.0, 2.0, 3.0, 1.0);
const BAYER4 = array<f32, 16>(0.0, 8.0, 2.0, 10.0, 12.0, 4.0, 14.0, 6.0, 3.0, 11.0, 1.0, 9.0, 15.0, 7.0, 13.0, 5.0);

// Pick between the two nearest palette colours with a Bayer-4 threshold (SEMANTICS.md). `amp` is
// the share of the step between the two colours that is dithered (0.5 for the sky).
fn nearest_dither(col: vec3<f32>, x: u32, y: u32, amp: f32) -> u32 {
    let lab = oklab(col);
    var a = 0u;
    var ad = 1e9;
    var c = 0u;
    var cd = 1e9;
    for (var i = 0u; i < D[3]; i++) {
        let d = d2(lab, PLAB[i].xyz);
        if (d < ad) { c = a; cd = ad; a = i; ad = d; }
        else if (d < cd) { c = i; cd = d; }
    }
    let A = PLAB[a].xyz;
    let ac = PLAB[c].xyz - A;
    let t = dot(lab - A, ac) / max(dot(ac, ac), 1e-12);
    let b = BAYER4[(y & 3u) * 4u + (x & 3u)] / 16.0 - 0.5;
    return select(a, c, t + b * amp > 0.5);
}

// Ordered dither of a lit surface or of the water: `a` is the nearest palette colour and `c` the
// one that brackets the colour best with it, i.e. whose segment a-c passes closest to the colour
// with the colour between the two, a short segment preferred. A light falloff or a reflected
// gradient then fades from one ramp step into the next as a Bayer-4 pattern (the full range of the
// step with 64 levels, world-stable) instead of snapping, and a colour between unrelated hues does not pick a
// stray neighbour.
fn nearest_dither_ramp(col: vec3<f32>, x: u32, y: u32) -> u32 {
    let lab = oklab(col);
    var a = 0u;
    var ad = 1e9;
    for (var i = 0u; i < D[3]; i++) {
        let d = d2(lab, PLAB[i].xyz);
        if (d < ad) { ad = d; a = i; }
    }
    let A = PLAB[a].xyz;
    let v = lab - A;
    var c = a;
    var best = 1e9;
    var tc = 0.0;
    for (var i = 0u; i < D[3]; i++) {
        let e = PLAB[i].xyz - A;
        let ee = dot(e, e);
        let t = dot(v, e) / max(ee, 1e-12);
        if (i == a || t <= 0.0 || t > 1.0) { continue; }
        let cost = d2(v, e * t) + 0.25 * ee;
        if (cost < best) { best = cost; c = i; tc = t; }
    }
    // Bayer-8 (64 levels: the 4x4 matrix scaled up, plus the 2x2 matrix on its 4x4 tiles).
    let m8 = 4.0 * BAYER4[(y & 3u) * 4u + (x & 3u)] + BAYER2[((y >> 2u) & 1u) * 2u + ((x >> 2u) & 1u)];
    let b = (m8 + 0.5) / 64.0 - 0.5;
    return select(a, c, tc + b > 0.5);
}

// ---------------------------------------------------------------- shapes

fn rect_hit(b: u32, rx: f32, ry: f32) -> bool {
    return rx >= fw(b + 1u) && rx < fw(b + 3u) && ry >= fw(b + 2u) && ry < fw(b + 4u);
}

// Atlas index (row * width + column) of the sprite cell shown at (px, py) once breath has moved
// the block, or -1 outside the sprite. The cell may still be transparent (NONE).
fn sprite_src(b: u32, px: i32, py: i32) -> i32 {
    let sw = i32(D[b + 3u]);
    let sh = i32(D[b + 4u]);
    let gx = px - bitcast<i32>(D[b + 1u]);
    if (gx < 0 || gx >= sw) { return -1; }
    let p = py - bitcast<i32>(D[b + 2u]);
    let r0 = i32(D[b + 6u]);
    let r1 = i32(D[b + 7u]);
    var k = 0;
    if (D[b + 8u] == 1u) { k = bitcast<i32>(DYN[D[b + 9u]]); }
    var src = -1;
    if (k > 0 && p >= r0 - k && p <= r1 - k) {
        src = p + k;
    } else if (k > 0 && p > r1 - k && p <= r1) {
        src = r1; // the row under the lifted block repeats the block's last row
    } else if (p >= 0 && p < sh) {
        src = p;
    }
    if (src < 0 || src >= sh) { return -1; }
    return src * sw + gx;
}

// Colour of a rect layer's pixel (edge row, plank gaps), before lighting.
fn rect_color(b: u32, px: i32, py: i32) -> vec3<f32> {
    var c = rgb3(b + 5u);
    if (D[b + 8u] == 1u && f32(py) < fw(b + 2u) + 1.0) { c = rgb3(b + 9u); }
    let every = D[b + 12u];
    if (every > 0u) {
        let dx = px - i32(ceil(fw(b + 1u)));
        if (dx >= 0 && (u32(dx) + 1u) % every == 0u) { c = rgb3(b + 13u); }
    }
    return c;
}

// Palette index of atlas cell `i`. A rigged sprite (word 15) keeps its atlas and normals in DYN,
// rasterised by the CPU every frame.
fn sprite_cell(b: u32, i: i32) -> u32 {
    if (D[b + 15u] == 1u) { return DYN[D[b + 5u] + u32(i)]; }
    return D[D[b + 5u] + u32(i)];
}

fn sprite_solid(b: u32, px: i32, py: i32) -> bool {
    let i = sprite_src(b, px, py);
    return i >= 0 && sprite_cell(b, i) != NONE;
}

fn sprite_normal(b: u32, idx: i32) -> vec3<f32> {
    let off = D[b + 10u];
    if (off == 0u) { return FLAT; }
    var w = D[off + u32(idx)];
    if (D[b + 15u] == 1u) { w = DYN[off + u32(idx)]; }
    let nx = f32(bitcast<i32>(w << 16u) >> 16u) / 32767.0;
    let ny = f32(bitcast<i32>(w) >> 16u) / 32767.0;
    return vec3<f32>(nx, ny, sqrt(max(0.0, 1.0 - nx * nx - ny * ny)));
}

// ---------------------------------------------------------------- lighting and atmosphere

// Lights block (D[7], 0 when absent): 8 header words, then 12 words per light.
fn lights_on() -> bool { return D[7] != 0u && D[D[7]] > 0u; }

// Layer number plus 1 of the topmost layer that occludes light at pixel q, 0 where none does.
fn occ_at(q: vec2<i32>) -> u32 {
    if (q.x < 0 || q.y < 0 || q.x >= i32(D[0]) || q.y >= i32(D[1])) { return 0u; }
    return PIX[D[0] * D[1] + u32(q.y) * D[0] + u32(q.x)];
}

// The id `occlude` writes for layer record b (and `me` for the layer being lit, 0 for none).
fn layer_id(b: u32) -> u32 { return (b - D[5]) / LW + 1u; }

// Whether layer record b shows at pixel (x, y) this frame. Word 23 holds, from bit 8, the DYN slot
// of the layer's mask (0 when it is always drawn): the pixel shows the layer when its Bayer-8
// threshold lies in lo..hi (time window fades and opacity, see scene_data.rs). World-stable.
// One return and no early exit: FXC (DX12) fails on these helpers when they branch out early
// ("no storage type for block output"). Slot 0 reads DYN[0..2], which always exist, and is ignored.
fn layer_on(b: u32, x: i32, y: i32) -> bool {
    let s = D[b + 23u] >> 8u;
    let thr = bayer8(u32(x), u32(y));
    let inside = thr >= bitcast<f32>(DYN[s]) && thr < bitcast<f32>(DYN[s + 1u]);
    return s == 0u || inside;
}

// Share of layer record b's pixels shown this frame, 0 to 1 (1 when it is always drawn).
fn layer_level(b: u32) -> f32 {
    let s = D[b + 23u] >> 8u;
    let level = max(bitcast<f32>(DYN[s + 1u]) - bitcast<f32>(DYN[s]), 0.0);
    return select(level, 1.0, s == 0u);
}

// Level of the ambient or directional light record at o: its time window's ramp from the DYN slot
// in word 10, 1 when it has no window.
fn flat_light_level(o: u32) -> f32 {
    let s = D[o + 10u];
    return select(bitcast<f32>(DYN[s]), 1.0, s == 0u);
}

// March 1 px from p towards the light; an occluder pixel other than p's own casts a shadow, except
// one of the layer being lit (`me`): a sprite never shadows itself, its own normals shade it, so
// the side of a knight that faces the fire is lit and not eclipsed by the rest of the knight.
fn shadowed(p: vec2<f32>, ipx: vec2<i32>, dir: vec2<f32>, dist: f32, me: u32) -> bool {
    var i = 1.0;
    loop {
        if (i >= dist) { break; }
        let q = vec2<i32>(floor(p + dir * i));
        let o = occ_at(q);
        if (any(q != ipx) && o != 0u && o != me) { return true; }
        i += 1.0;
    }
    return false;
}

// Intensity of the point light record at o this frame: the CPU's `intensity * (1 + flicker)`, times
// the heat of the fire that drives it (word 11 is the SIM index of that heat plus 1, 0 when none).
fn light_level(o: u32) -> f32 {
    var l = bitcast<f32>(DYN[D[o + 10u]]);
    if (D[o + 11u] != 0u) { l = l * SIM[D[o + 11u] - 1u]; }
    return l;
}

// Light of the point light record at o reaching pixel p with surface normal n.
fn point_term(o: u32, p: vec2<f32>, ipx: vec2<i32>, n: vec3<f32>, me: u32) -> vec3<f32> {
    let r = fw(o + 7u);
    let dv = vec2<f32>(fw(o + 1u), fw(o + 2u)) - p;
    let dist = length(dv);
    if (dist >= r) { return vec3<f32>(0.0); }
    var k = 1.0 - dist / r;
    k = k * k;
    let ndl = max(0.0, dot(n, normalize(vec3<f32>(dv, fw(o + 3u)))));
    var l = rgb3(o + 4u) * (light_level(o) * k * ndl);
    if (D[o + 9u] == 1u && dist > 0.0 && shadowed(p, ipx, dv / dist, dist, me)) { l = l * fw(o + 8u); }
    return l;
}

// albedo * (ambient + sum directional * max(0, n.dir) + sum point), lights in scene order. Water
// skips the point lights (`points` false): it has no diffuse response to them, only glints and
// reflection columns, so a lantern never paints a lit disc on the lake.
fn shade_sel(albedo: vec3<f32>, n: vec3<f32>, p: vec2<f32>, ipx: vec2<i32>, points: bool, me: u32) -> vec3<f32> {
    let lb = D[7];
    var l = vec3<f32>(0.0);
    for (var k = 0u; k < D[lb]; k++) {
        let o = lb + 8u + k * 12u;
        switch D[o] {
            case 0u: { l += rgb3(o + 4u) * flat_light_level(o); }
            case 1u: { l += rgb3(o + 4u) * (max(0.0, dot(n, vec3<f32>(fw(o + 1u), fw(o + 2u), fw(o + 3u)))) * flat_light_level(o)); }
            default: { if (points) { l += point_term(o, p, ipx, n, me); } }
        }
    }
    return albedo * l;
}

fn shade(albedo: vec3<f32>, n: vec3<f32>, p: vec2<f32>, ipx: vec2<i32>, me: u32) -> vec3<f32> {
    return shade_sel(albedo, n, p, ipx, true, me);
}

// Rim of a sprite pixel: an edge pixel (an empty 4-neighbour) glows towards each point light that
// its 2D edge normal faces. rgb is already multiplied by the rim strength.
fn rim_term(b: u32, px: i32, py: i32, p: vec2<f32>) -> vec3<f32> {
    var en = vec2<f32>(0.0);
    if (!sprite_solid(b, px - 1, py)) { en += vec2<f32>(-1.0, 0.0); }
    if (!sprite_solid(b, px + 1, py)) { en += vec2<f32>(1.0, 0.0); }
    if (!sprite_solid(b, px, py - 1)) { en += vec2<f32>(0.0, -1.0); }
    if (!sprite_solid(b, px, py + 1)) { en += vec2<f32>(0.0, 1.0); }
    if (all(en == vec2<f32>(0.0))) { return vec3<f32>(0.0); }
    en = normalize(en);
    let lb = D[7];
    var rim = vec3<f32>(0.0);
    for (var k = 0u; k < D[lb]; k++) {
        let o = lb + 8u + k * 12u;
        if (D[o] != 2u) { continue; }
        let dv = vec2<f32>(fw(o + 1u), fw(o + 2u)) - p;
        let dist = length(dv);
        let r = fw(o + 7u);
        if (dist >= r || dist <= 0.0) { continue; }
        var f = 1.0 - dist / r;
        f = f * f;
        rim += rgb3(b + 12u) * (light_level(o) * max(0.0, dot(en, dv / dist)) * f);
    }
    return rim;
}

// Atmospheric perspective: mix a layer's colour towards the haze by strength * depth (linear light).
fn haze(b: u32) -> f32 {
    if (D[7] == 0u) { return 0.0; }
    return min(fw(D[7] + 1u) * fw(b + 20u), 1.0);
}

fn atmo(c: vec3<f32>, b: u32) -> vec3<f32> {
    let h = haze(b);
    if (h <= 0.0) { return c; }
    return mix(c, rgb3(D[7] + 2u), h);
}

// Additive layers (stars, halo) fade by the same factor instead of mixing.
fn fade(b: u32) -> f32 { return 1.0 - haze(b); }

// Dither flag value (HDR.w) of a layer: 2 when its lit result is dithered (flag bit 0 of word 23),
// else 0. Unlit layers and scenes without lights never dither.
fn lit_dither(b: u32) -> f32 {
    return select(0.0, 2.0, (D[b + 23u] & 1u) != 0u && D[b + 21u] == 1u && lights_on());
}

// A lit layer's colour at a pixel (sprites add their rim light); unlit layers and scenes without lights pass albedo through.
fn finish(b: u32, albedo: vec3<f32>, n: vec3<f32>, px: i32, py: i32) -> vec3<f32> {
    var c = albedo;
    if (D[b + 21u] == 1u && lights_on()) {
        let p = vec2<f32>(f32(px) + 0.5, f32(py) + 0.5);
        c = shade(albedo, n, p, vec2<i32>(px, py), layer_id(b));
        if (D[b] == 6u && D[b + 11u] == 1u) { c += rim_term(b, px, py, p); }
    }
    return atmo(c, b);
}

// ---------------------------------------------------------------- wave simulation

// Simulation block (D[8]): see scene_data.rs. Squash of the waves at lake-local y in pixels.
fn sim_squash(sb: u32, ly: f32) -> f32 { return mix(fw(sb + 8u), fw(sb + 9u), ly / fw(sb + 3u)); }

// One leapfrog step: reads H(t) at hc, H(t - dt) at ho (a cell is only read by its own thread) and
// writes H(t + dt) over it. Reflective (clamped) edges plus a damped band along the border.
fn sim_step(hc: u32, ho: u32, gid: vec3<u32>) {
    let sb = D[8];
    let gw = i32(D[sb + 1u]);
    let gh = i32(D[sb + 2u]);
    let x = i32(gid.x);
    let y = i32(gid.y);
    if (x >= gw || y >= gh) { return; }
    let gs = f32(D[sb]);
    let i = u32(y * gw + x);
    let c = SIM[hc + i];
    let xl = max(x - 1, 0);
    let xr = min(x + 1, gw - 1);
    let yu = max(y - 1, 0);
    let yd = min(y + 1, gh - 1);
    let lap_x = SIM[hc + u32(y * gw + xl)] + SIM[hc + u32(y * gw + xr)] - 2.0 * c;
    let lap_y = SIM[hc + u32(yu * gw + x)] + SIM[hc + u32(yd * gw + x)] - 2.0 * c;
    let s = sim_squash(sb, (f32(y) + 0.5) / gs);
    let cc = fw(sb + 4u);
    let dt = fw(sb + 5u);
    let lap = cc * cc * gs * gs * (lap_x + s * s * lap_y);
    let g = fw(sb + 6u) * dt;
    var nv = (2.0 * c - SIM[ho + i] * (1.0 - g) + dt * dt * lap) / (1.0 + g);
    let d = f32(min(min(x, gw - 1 - x), min(y, gh - 1 - y)));
    let band = fw(sb + 7u);
    if (d < band) {
        let k = (band - d) / band;
        nv = nv * (1.0 - fw(sb + 10u) * k * k);
    }
    SIM[ho + i] = nv;
}

@compute @workgroup_size(8, 8)
fn step_a(@builtin(global_invocation_id) gid: vec3<u32>) { sim_step(0u, D[D[8]+1u] * D[D[8]+2u], gid); }

@compute @workgroup_size(8, 8)
fn step_b(@builtin(global_invocation_id) gid: vec3<u32>) { sim_step(D[D[8]+1u] * D[D[8]+2u], 0u, gid); }

// Which drop an impulse pipeline applies (a pipeline-overridable constant).
override DROP: u32 = 0u;

// Gaussian depression of the drop's ripple, added to both time levels so the impact starts at rest.
@compute @workgroup_size(8, 8)
fn impulse(@builtin(global_invocation_id) gid: vec3<u32>) {
    let sb = D[8];
    let gw = i32(D[sb + 1u]);
    let gh = i32(D[sb + 2u]);
    let x = i32(gid.x);
    let y = i32(gid.y);
    if (x >= gw || y >= gh) { return; }
    let gs = f32(D[sb]);
    let o = sb + 14u + DROP * 4u;
    let ly = (f32(y) + 0.5) / gs;
    let dx = (f32(x) + 0.5) / gs - fw(o);
    let dy = ly + fw(sb + 11u) - fw(o + 1u);
    let s = sim_squash(sb, ly);
    let r = fw(o + 2u);
    let v = -fw(o + 3u) * exp(-(dx * dx + (dy / s) * (dy / s)) / (r * r));
    let i = u32(y * gw + x);
    SIM[i] = SIM[i] + v;
    SIM[D[sb + 1u] * D[sb + 2u] + i] = SIM[D[sb + 1u] * D[sb + 2u] + i] + v;
}

// Height at lattice cell (i, j) of level A (clamped to the grid), and bilinear height at a
// fractional lattice position.
fn hget(sb: u32, i: i32, j: i32) -> f32 {
    let gw = i32(D[sb + 1u]);
    let gh = i32(D[sb + 2u]);
    return SIM[u32(clamp(j, 0, gh - 1) * gw + clamp(i, 0, gw - 1))];
}

fn hs(sb: u32, g: vec2<f32>) -> f32 {
    let f = floor(g);
    let t = g - f;
    let i = i32(f.x);
    let j = i32(f.y);
    return mix(mix(hget(sb, i, j), hget(sb, i + 1, j), t.x),
               mix(hget(sb, i, j + 1), hget(sb, i + 1, j + 1), t.x), t.y);
}

// Surface normal of the lake at pixel centre p: the height gradient (bilinear, down-sampled from
// the finer lattice) times normal_strength.
fn water_normal(sb: u32, p: vec2<f32>) -> vec3<f32> {
    let gs = f32(D[sb]);
    let g = vec2<f32>(p.x * gs - 0.5, (p.y - fw(sb + 11u)) * gs - 0.5);
    let hx = (hs(sb, g + vec2<f32>(1.0, 0.0)) - hs(sb, g - vec2<f32>(1.0, 0.0))) * gs * 0.5;
    let hy = (hs(sb, g + vec2<f32>(0.0, 1.0)) - hs(sb, g - vec2<f32>(0.0, 1.0))) * gs * 0.5;
    let ns = fw(sb + 12u);
    return normalize(vec3<f32>(-hx * ns, -hy * ns, 1.0));
}

// Water glints: a Blinn-Phong specular of every directional and point light on the rippled surface
// (viewer straight on, so the half vector is (L + (0,0,1)) normalised). Flat water barely glints
// away from the lights; a ripple that tilts the normal toward the half vector lights up, which is
// what makes ripples readable on a dark lake.
const WATER_SHININESS: f32 = 32.0;

fn glint(n: vec3<f32>, l: vec3<f32>) -> f32 {
    return pow(max(0.0, dot(n, normalize(l + FLAT))), WATER_SHININESS);
}

fn water_glints(n: vec3<f32>, p: vec2<f32>, ipx: vec2<i32>) -> vec3<f32> {
    let lb = D[7];
    var g = vec3<f32>(0.0);
    for (var k = 0u; k < D[lb]; k++) {
        let o = lb + 8u + k * 12u;
        if (D[o] == 1u) {
            g += rgb3(o + 4u) * glint(n, vec3<f32>(fw(o + 1u), fw(o + 2u), fw(o + 3u)));
        } else if (D[o] == 2u) {
            let r = fw(o + 7u);
            let dv = vec2<f32>(fw(o + 1u), fw(o + 2u)) - p;
            let dist = length(dv);
            if (dist >= r) { continue; }
            var f = 1.0 - dist / r;
            f = f * f;
            var l = rgb3(o + 4u) * (light_level(o) * f * glint(n, vec3<f32>(dv, fw(o + 3u))));
            if (D[o + 9u] == 1u && dist > 0.0 && shadowed(p, ipx, dv / dist, dist, 0u)) { l = l * fw(o + 8u); }
            g += l;
        }
    }
    return g;
}

// ---------------------------------------------------------------- reflections

// A reflected pixel is read this far (px) sideways and vertically per unit of the ripple normal, so
// the mirror image wobbles with the ripples.
const REFLECT_DX: f32 = 14.0;
const REFLECT_DY: f32 = 8.0;
// Rows a light column's segments move per unit of the ripple normal's y.
const COLUMN_ROW_K: f32 = 5.0;
// Fresnel gain of a mirrored object over the sky's (a near object reflects more of itself).
const OBJECT_REFLECT_GAIN: f32 = 2.2;
// Share of rows lit, and brightness (times Fresnel), of a disc's glitter slivers.
const GLITTER_COVER: f32 = 0.7;
const GLITTER_GAIN: f32 = 1.6;

// Stable 32-bit integer hash (PCG family) and a value in [0, 1) from two integers. World-stable
// means the inputs are pixel rows and column indices, never the frame.
fn hash_u(x: u32) -> u32 {
    var h = x * 747796405u + 2891336453u;
    h = ((h >> ((h >> 28u) + 4u)) ^ h) * 277803737u;
    return (h >> 22u) ^ h;
}

fn rand01(a: u32, b: u32) -> f32 {
    return f32(hash_u(a * 0x9E3779B9u ^ hash_u(b)) & 0xFFFFFFu) / 16777216.0;
}

// Everything the water reflects: the layers before layer `wl` that sit above the waterline and
// need no lighting (sky, stars, disc and halo, silhouette), composed at pixel (px, py). No dither:
// a reflection is mixed into the water by the Fresnel factor.
// A disc that a light column names as its source is not mirrored as a disc: the column draws its
// reflection as glitter (see `column_light`).
fn is_column_source(wb: u32, layer: u32) -> bool {
    let cb = D[wb + 17u];
    for (var k = 0u; cb != 0u && k < D[cb]; k++) {
        if (D[cb + 1u + k * 4u] == 0u && D[cb + 2u + k * 4u] == layer) { return true; }
    }
    return false;
}

fn backdrop(wl: u32, px: i32, py: i32) -> vec3<f32> {
    let wb = D[5] + wl * LW;
    var c = vec4<f32>(0.0);
    for (var i = 0u; i < wl; i++) {
        let b = D[5] + i * LW;
        if (D[b] <= 3u && layer_on(b, px, py)) { c = bg_layer(b, px, py, c, !(D[b] == 2u && is_column_source(wb, i))); }
    }
    return c.rgb;
}

// Lit objects the water mirrors: the layers after the water that carry `reflect_base_y` (flag bit
// 1 of word 23, the base line in word 19), later layers over earlier ones. Pixel p of the water
// shows the object pixel mirrored about the object's own base line, where it meets the water, so
// posts and a dock standing in the lake continue below their base. Returns the object's lit colour
// and w = 1 on a hit, 0 when no object is there.
fn reflected_objects(wl: u32, p: vec2<f32>, n: vec3<f32>) -> vec4<f32> {
    var r = vec4<f32>(0.0);
    for (var i = wl + 1u; i < D[4]; i++) {
        let b = D[5] + i * LW;
        if ((D[b + 23u] & 2u) == 0u || (D[b] != 5u && D[b] != 6u)) { continue; }
        let base = fw(b + 19u);
        let sy = 2.0 * base - p.y + n.y * REFLECT_DY;
        if (sy >= base) { continue; }
        let sx = clamp(i32(floor(p.x + n.x * REFLECT_DX)), 0, i32(D[0]) - 1);
        let sp = vec2<i32>(sx, i32(floor(sy)));
        if (sp.y < 0 || !layer_on(b, sp.x, sp.y)) { continue; }
        if (D[b] == 5u && rect_hit(b, f32(sp.x), f32(sp.y))) {
            r = vec4<f32>(finish(b, rect_color(b, sp.x, sp.y), FLAT, sp.x, sp.y), 1.0);
        } else if (D[b] == 6u) {
            let src = sprite_src(b, sp.x, sp.y);
            if (src >= 0 && sprite_cell(b, src) != NONE) {
                let v = sprite_cell(b, src);
                r = vec4<f32>(finish(b, pal_lin(v), sprite_normal(b, src), sp.x, sp.y), 1.0);
            }
        }
    }
    return r;
}

// Light columns (the moon, the lantern): per-row segments of the light's colour below its source.
// Each row has its own hash for the segment's offset, width and whether it lights at all, so the
// column breaks into dashes; the ripple normal moves a dash sideways and shifts which hash a row
// sees. The column narrows, dims and thins out with distance below the source.
fn column_light(b: u32, p: vec2<f32>, n: vec3<f32>, f: f32) -> vec3<f32> {
    let cb = D[b + 17u];
    if (cb == 0u) { return vec3<f32>(0.0); }
    let y1 = fw(b + 2u);
    let tilt = length(n.xy);
    var add = vec3<f32>(0.0);
    for (var k = 0u; k < D[cb]; k++) {
        let o = cb + 1u + k * 4u;
        var sx = 0.0;
        var top = fw(b + 1u);
        var tint = vec3<f32>(0.0);
        var level = 1.0;
        if (D[o] == 0u) {
            let lb = D[5] + D[o + 1u] * LW;
            sx = fw(lb + 1u);
            // A disc fading in or out dims its column with it.
            tint = rgb3(lb + 4u) * layer_level(lb);
        } else {
            let lo = D[7] + 8u + D[o + 1u] * 12u;
            sx = fw(lo + 1u);
            // A light hangs its height above the surface, so its column starts that far below it.
            top = fw(lo + 2u) + fw(lo + 3u);
            tint = rgb3(lo + 4u);
            level = light_level(lo);
        }
        if (p.y <= top) { continue; }
        let hw = fw(o + 2u);
        let nt = clamp((p.y - top) / max(y1 - top, 1.0), 0.0, 1.0);
        let row = u32(max(i32(floor(p.y + n.y * COLUMN_ROW_K)), 0));
        let h_off = rand01(row, k * 3u);
        let h_wid = rand01(row, k * 3u + 1u);
        let h_on = rand01(row, k * 3u + 2u);
        let cover = 0.7 - 0.4 * nt + min(tilt * 6.0, 0.3);
        let half = hw * (1.0 - 0.7 * nt) * (0.3 + 0.7 * h_wid);
        let cx = sx + (h_off - 0.5) * hw * 1.2 + n.x * fw(o + 3u);
        if (h_on < cover && abs(p.x - cx) < half) {
            add += tint * (level * f * 0.9 * (1.0 - 0.55 * nt));
        }
        // A disc's own reflection is part of its column: where the mirrored disc would be, rows
        // widen to its chord and light up as slivers, hash-broken like the rest of the column.
        if (D[o] == 0u) {
            let lb = D[5] + D[o + 1u] * LW;
            let r = fw(lb + 3u);
            let dy = p.y + n.y * COLUMN_ROW_K - (2.0 * fw(b + 1u) - fw(lb + 2u));
            if (abs(dy) < r) {
                let chord = sqrt(r * r - dy * dy);
                let s_off = rand01(row, k * 3u + 100u);
                let s_wid = rand01(row, k * 3u + 101u);
                let s_on = rand01(row, k * 3u + 102u);
                let sc = sx + (s_off - 0.5) * chord * 0.6 + n.x * fw(o + 3u);
                if (s_on < GLITTER_COVER + min(tilt * 6.0, 0.2) && abs(p.x - sc) < chord * (0.25 + 0.75 * s_wid)) {
                    add += tint * min(f * GLITTER_GAIN, 1.0);
                }
            }
        }
    }
    return add;
}

// A water pixel: diffuse light (ambient and directional) plus glints, mixed toward the mirrored scene by Fresnel, plus the
// light columns. Without lights the plain albedo (flat water does not reflect).
fn finish_water(b: u32, wl: u32, albedo: vec3<f32>, n: vec3<f32>, px: i32, py: i32) -> vec3<f32> {
    if (!lights_on()) { return atmo(albedo, b); }
    let p = vec2<f32>(f32(px) + 0.5, f32(py) + 0.5);
    let ipx = vec2<i32>(px, py);
    let lit = atmo(shade_sel(albedo, n, p, ipx, false, 0u) + water_glints(n, p, ipx), b);
    let y0 = fw(b + 1u);
    let t = clamp((p.y - y0) / max(fw(b + 2u) - y0, 1e-6), 0.0, 1.0);
    let f = mix(fw(b + 15u), fw(b + 16u), t);
    let ym = 2.0 * y0 - p.y + n.y * REFLECT_DY;
    let my = clamp(i32(floor(ym)), 0, max(i32(floor(y0)) - 1, 0));
    let mx = clamp(i32(floor(p.x + n.x * REFLECT_DX)), 0, i32(D[0]) - 1);
    // Lit objects (dock, posts, lantern, character) reflect more clearly than the far sky, and
    // the reflection is darkened by the same Fresnel factor.
    let ro = reflected_objects(wl, p, n);
    var refl = backdrop(wl, mx, my);
    var fr = f;
    if (ro.w > 0.5) {
        refl = ro.rgb * 0.8;
        fr = min(f * OBJECT_REFLECT_GAIN, 0.9);
    }
    return mix(lit, refl, fr) + column_light(b, p, n, f);
}

// ---------------------------------------------------------------- passes

@compute @workgroup_size(64)
fn pal_init(@builtin(global_invocation_id) gid: vec3<u32>) {
    if (gid.x >= D[3]) { return; }
    PLAB[gid.x] = vec4<f32>(oklab(pal_lin(gid.x)), 0.0);
}

fn sky_color(b: u32, fy: f32) -> vec3<f32> {
    let so = D[b + 3u];
    let n = D[b + 4u];
    if (n == 0u) { return vec3<f32>(0.0); }
    if (fy <= fw(so)) { return rgb3(so + 1u); }
    for (var k = 1u; k < n; k++) {
        let yk = fw(so + k * 4u);
        if (fy <= yk) {
            let yp = fw(so + (k - 1u) * 4u);
            let t = clamp((fy - yp) / max(yk - yp, 1e-6), 0.0, 1.0);
            return mix(rgb3(so + (k - 1u) * 4u + 1u), rgb3(so + k * 4u + 1u), t);
        }
    }
    return rgb3(so + (n - 1u) * 4u + 1u);
}

@compute @workgroup_size(8, 8)
fn occlude(@builtin(global_invocation_id) gid: vec3<u32>) {
    let w = D[0];
    if (gid.x >= w || gid.y >= D[1]) { return; }
    let px = i32(gid.x);
    let py = i32(gid.y);
    var hit = 0u;
    for (var i = 0u; i < D[4]; i++) {
        let b = D[5] + i * LW;
        if (D[b + 22u] != 1u || !layer_on(b, px, py)) { continue; }
        if (D[b] == 5u && rect_hit(b, f32(px), f32(py))) { hit = layer_id(b); }
        if (D[b] == 6u && sprite_solid(b, px, py)) { hit = layer_id(b); }
    }
    PIX[w * D[1] + gid.y * w + gid.x] = hit;
}

// One backdrop layer (kinds 0..3: sky, stars, disc + halo, silhouette) applied at pixel (px, py)
// over `c` (rgb linear colour, w the dither flag). Shared by `compose` and the water reflection.
// `body` false skips the solid disc of a disc layer (its halo stays).
fn bg_layer(b: u32, px: i32, py: i32, c0: vec4<f32>, body: bool) -> vec4<f32> {
    let fx = f32(px) + 0.5;
    let fy = f32(py) + 0.5;
    let ry = f32(py);
    var col = c0.rgb;
    var dith = c0.w;
    // An if chain, not a switch: as a switch inlined into the one of `apply_layer`, FXC (the DX12
    // compiler) fails on `compose` with "internal error: no storage type for block output".
    let kind = D[b];
    if (kind == 0u) { // sky_gradient
        if (ry >= fw(b + 1u) && ry < fw(b + 2u)) {
            col = atmo(sky_color(b, fy), b);
            dith = select(0.0, 1.0, D[b + 5u] == 1u);
        }
    } else if (kind == 1u) { // stars (additive, 1 px)
        let cnt = D[b + 1u];
        let so = D[b + 2u];
        for (var j = 0u; j < cnt; j++) {
            if (D[so + j * 4u] == u32(px) && D[so + j * 4u + 1u] == u32(py)) {
                col += rgb3(b + 3u) * bitcast<f32>(DYN[D[b + 6u] + j]) * fade(b);
                dith = 0.0; // only the sky is dithered
            }
        }
    } else if (kind == 2u) { // disc + additive halo
        let d = length(vec2<f32>(fx - fw(b + 1u), fy - fw(b + 2u)));
        let hr = fw(b + 7u);
        if (hr > 0.0 && d < hr) {
            let k = 1.0 - d / hr;
            col += rgb3(b + 8u) * (fw(b + 11u) * k * k) * fade(b);
            if (fw(b + 11u) > 0.0) { dith = 0.0; } // only the sky is dithered
        }
        if (body && d <= fw(b + 3u)) { col = atmo(rgb3(b + 4u), b); dith = 0.0; }
    } else { // silhouette
        let ci = u32(px) / D[b + 2u];
        if (ci < D[b + 4u]) {
            let hh = f32(D[D[b + 3u] + ci]);
            let base = fw(b + 1u);
            if (ry >= base - hh && ry < base) { col = atmo(rgb3(b + 5u), b); dith = 0.0; }
        }
    }
    return vec4<f32>(col, dith);
}

// One level of the Bayer recursion: the 2x2 matrix (0 2 / 3 1) at bit 0 of x and y.
fn bayer2_bit(x: u32, y: u32) -> u32 {
    return 2u * ((x ^ y) & 1u) + (y & 1u);
}

// Bayer 8x8 threshold in (0, 1) at a pixel: world-stable, the same matrix the lit dither uses.
// Built from bits instead of the BAYER4/BAYER2 tables: FXC's optimiser fails ("no storage type
// for block output") when those constant arrays are indexed inside the reflection loop.
fn bayer8(x: u32, y: u32) -> f32 {
    let m8 = 16u * bayer2_bit(x, y) + 4u * bayer2_bit(x >> 1u, y >> 1u) + bayer2_bit(x >> 2u, y >> 2u);
    return (f32(m8) + 0.5) / 64.0;
}

// Bokeh layer (record b): out-of-focus discs, additive. A disc is solid in its core and fades to
// its edge by ordered dithering (coverage compared with the Bayer 8 threshold), then adds its
// colour times its level; overlapping discs add up. Disc j: body words (radius, rgb) at D[b + 2],
// per-frame (x, y, level) at DYN[D[b + 3]].
fn bokeh_apply(b: u32, px: i32, py: i32, c0: vec4<f32>) -> vec4<f32> {
    var col = c0.rgb;
    var dith = c0.w;
    let p = vec2<f32>(f32(px) + 0.5, f32(py) + 0.5);
    let thr = bayer8(u32(px), u32(py));
    let soft = max(fw(b + 4u), 1e-3);
    for (var j = 0u; j < min(D[b + 1u], 256u); j++) {
        let o = D[b + 2u] + j * 4u;
        let r = fw(o);
        let e = D[b + 3u] + j * 3u;
        let c = vec2<f32>(bitcast<f32>(DYN[e]), bitcast<f32>(DYN[e + 1u]));
        let d = length(p - c);
        if (d >= r) { continue; }
        let cover = clamp((1.0 - d / r) / soft, 0.0, 1.0);
        if (cover > thr) {
            col += rgb3(o + 1u) * (bitcast<f32>(DYN[e + 2u]) * fade(b));
            dith = 0.0;
        }
    }
    return vec4<f32>(col, dith);
}

// Layer kinds the scene has, bit k for kind k (`compose` is built per scene; every other pipeline
// keeps all bits). The kind cases of `apply_layer` and the glass branch of `compose` sit behind it,
// so the DX12 compilers drop the code of absent kinds: with every kind compiled in by FXC, WARP (the
// DX12 software adapter) silently skipped the whole `compose` dispatch (a blank frame) or never
// finished it, depending on the scene.
override KINDS: u32 = 0xFFFFFFFFu;
fn kind_on(k: u32) -> bool { return (KINDS & (1u << k)) != 0u; }

// One layer (record b, layer number i) applied at pixel (px, py) over c0 (rgb linear colour, w the
// dither flag). Every kind but glass; shared by `compose` and by glass lenses, which look at the
// layers behind the pane.
fn apply_layer(b: u32, i: u32, px: i32, py: i32, c0: vec4<f32>) -> vec4<f32> {
    let fx = f32(px) + 0.5;
    let fy = f32(py) + 0.5;
    let rx = f32(px);
    let ry = f32(py);
    var col = c0.rgb;
    var dith = c0.w;
    switch D[b] {
        case 0u, 1u, 2u, 3u: { // sky, stars, disc + halo, silhouette
            let c = bg_layer(b, px, py, vec4<f32>(col, dith), true);
            col = c.rgb;
            dith = c.w;
        }
        case 4u: { // water: vertical gradient, lit by the height normal when simulated
            if (kind_on(4u)) {
                let y0 = fw(b + 1u);
                let y1 = fw(b + 2u);
                if (ry >= y0 && ry < y1) {
                    let t = clamp((fy - y0) / max(y1 - y0, 1e-6), 0.0, 1.0);
                    var wn = FLAT;
                    if (D[b + 9u] != 0u) { wn = water_normal(D[b + 9u], vec2<f32>(fx, fy)); }
                    col = finish_water(b, i, mix(rgb3(b + 3u), rgb3(b + 6u), t), wn, px, py);
                    dith = lit_dither(b);
                }
                // Falling drops: 1x2 px specks of the drop colour, anywhere on the canvas.
                for (var j = 0u; j < D[b + 11u]; j++) {
                    let dy = bitcast<i32>(DYN[D[b + 10u] + j * 2u + 1u]);
                    if (dy != bitcast<i32>(0x80000000u) && px == bitcast<i32>(DYN[D[b + 10u] + j * 2u]) && (py == dy || py == dy + 1)) {
                        col = rgb3(b + 12u);
                        dith = 0.0;
                    }
                }
                // Splash particles: 1 px of the splash colour, emissive (computed per frame on the CPU).
                let sr = D[b + 18u];
                for (var j = 0u; sr != 0u && j < D[sr + 1u]; j++) {
                    let sy = bitcast<i32>(DYN[D[sr] + j * 2u + 1u]);
                    if (sy != bitcast<i32>(0x80000000u) && px == bitcast<i32>(DYN[D[sr] + j * 2u]) && py == sy) {
                        col = rgb3(sr + 2u);
                        dith = 0.0;
                    }
                }
            }
        }
        case 5u: { // rect
            if (kind_on(5u)) {
                if (rect_hit(b, rx, ry)) {
                    col = finish(b, rect_color(b, px, py), FLAT, px, py);
                    dith = lit_dither(b);
                }
            }
        }
        case 6u: { // sprite_instance with breath
            if (kind_on(6u)) {
                let src = sprite_src(b, px, py);
                if (src >= 0) {
                    let v = sprite_cell(b, src);
                    if (v != NONE) {
                        col = finish(b, pal_lin(v), sprite_normal(b, src), px, py);
                        dith = lit_dither(b);
                    }
                }
            }
        }
        case 7u: { // particles: the CPU rasterised them into a map of palette indices
            if (kind_on(7u)) {
                let v = DYN[D[b + 1u] + u32(py) * D[0] + u32(px)];
                if (v != NONE) {
                    col = finish(b, pal_lin(v), FLAT, px, py);
                    dith = 0.0;
                }
            }
        }
        case 8u: { // fire and smoke
            if (kind_on(8u)) {
                let r = fire_pixel(b, px, py, col);
                col = r.rgb;
                if (r.w > 2.5) { dith = 2.0; } else if (r.w > 0.5) { dith = 0.0; }
            }
        }
        case 9u: { // cloth
            if (kind_on(9u)) {
                let r = cloth_pixel(b, px, py, col);
                col = r.rgb;
                if (r.w > 0.5) { dith = 0.0; }
            }
        }
        case 10u: { // bokeh
            if (kind_on(10u)) {
                let r = bokeh_apply(b, px, py, vec4<f32>(col, dith));
                col = r.rgb;
                dith = r.w;
            }
        }
        default: {}
    }
    return vec4<f32>(col, dith);
}

// Glass layer (record b): the sample point (sx, sy) of the lens (bead or drop) at pixel (px, py),
// or (-1, -1) where the pixel is not a lens pixel (outside the pane, bare pane or streak).
fn glass_lens(b: u32, px: i32, py: i32) -> vec2<i32> {
    if (!(f32(px) >= fw(b + 1u) && f32(px) < fw(b + 3u) && f32(py) >= fw(b + 2u) && f32(py) < fw(b + 4u))) { return vec2<i32>(-1); }
    let v = DYN[D[b + 5u] + u32(py) * D[0] + u32(px)];
    let kind = (v >> 20u) & 15u;
    if (kind < 1u || kind > 3u) { return vec2<i32>(-1); }
    return vec2<i32>(min(i32(v & 1023u), i32(D[0]) - 1), min(i32((v >> 10u) & 1023u), i32(D[1]) - 1));
}

// Glass layer (record b): over `src`, the clear pane darkens and tints it; a pixel of a bead or
// drop (the CPU map, see glass.rs) shows the scene behind the pane at the lens' mirrored sample
// point (`compose` passes it as `src`), with a dark rim or a highlight pixel on top. With a mist and
// streak record (word 17), the bare pane is lifted toward the mist colour where a world-stable
// Bayer-8 pattern says so (density times how misted the pixel still is: 1 minus the trail's
// clearness, map bits 24..31), and a streak pixel (kind 4) turns toward the highlight colour with
// its strength dithered.
fn glass_apply(b: u32, px: i32, py: i32, src: vec4<f32>) -> vec4<f32> {
    if (!(f32(px) >= fw(b + 1u) && f32(px) < fw(b + 3u) && f32(py) >= fw(b + 2u) && f32(py) < fw(b + 4u))) { return src; }
    let v = DYN[D[b + 5u] + u32(py) * D[0] + u32(px)];
    let kind = (v >> 20u) & 15u;
    let lens = kind >= 1u && kind <= 3u;
    var col = src.rgb * (1.0 - fw(b + 7u));
    col = mix(col, rgb3(b + 9u), fw(b + 6u));
    var dith = src.w;
    if (lens) { col = col * fw(b + 16u); }
    if (kind == 2u) { col = col * fw(b + 8u); }
    if (kind == 3u && D[b + 12u] == 1u) {
        col = rgb3(b + 13u);
        dith = 0.0;
    }
    let ex = D[b + 17u];
    if (ex != 0u && !lens) {
        let aux = f32(v >> 24u) / 255.0;
        let thr = bayer8(u32(px), u32(py));
        if (kind == 0u && fw(ex + 4u) * (1.0 - aux) > thr) {
            col = mix(col, rgb3(ex), fw(ex + 3u));
        }
        if (kind == 4u && aux > thr) {
            col = mix(col, rgb3(b + 13u), fw(ex + 5u));
            dith = 0.0;
        }
    }
    return vec4<f32>(col, dith);
}

// Every layer in order at the pixel. A lens pixel of glass layer g needs what lies behind the pane
// at the lens' sample point: compose then starts over from layer 0 at that point, skipping glass
// layers (a pane does not look through another), and on reaching g again finishes the glass pixel
// over that colour and goes on at the pixel itself. One loop with a single `apply_layer` call keeps
// the shader small enough for FXC (the DX12 compiler) to compile in reasonable time.
@compute @workgroup_size(8, 8)
fn compose(@builtin(global_invocation_id) gid: vec3<u32>) {
    let w = D[0];
    let h = D[1];
    if (gid.x >= w || gid.y >= h) { return; }
    let px = i32(gid.x);
    let py = i32(gid.y);
    var c = vec4<f32>(0.0);
    var at = vec2<i32>(px, py); // the point being composed: the pixel, or a lens' sample point
    var g = NONE; // the glass layer whose lens is being looked through, NONE when none is
    var i = 0u;
    loop {
        if (i >= D[4]) { break; }
        let b = D[5] + i * LW;
        if (i == g) {
            c = glass_apply(b, px, py, c);
            at = vec2<i32>(px, py);
            g = NONE;
        } else if (kind_on(11u) && D[b] == 11u) {
            if (g == NONE && layer_on(b, px, py)) {
                let s = glass_lens(b, px, py);
                if (s.x >= 0) {
                    g = i;
                    at = s;
                    c = vec4<f32>(0.0);
                    i = 0u;
                    continue;
                }
                c = glass_apply(b, px, py, c);
            }
        } else {
            // Branch-free on purpose: wrapping `apply_layer` in a condition makes FXC (DX12) fail
            // with "no storage type for block output". A hidden layer is applied and discarded.
            let shown = apply_layer(b, i, at.x, at.y, c);
            c = select(c, shown, layer_on(b, at.x, at.y));
        }
        i++;
    }
    // The scene fade (header word 10: its DYN slot, 0 when none): the pixel takes the fade colour
    // where its Bayer-8 threshold is below the level, as an exact palette colour with no dither, so
    // it changes the linear colour too (QA sees the fade as a change, not as flicker).
    let fs = D[10];
    if (fs != 0u && bayer8(gid.x, gid.y) < bitcast<f32>(DYN[fs])) {
        c = vec4<f32>(pal_lin(DYN[fs + 1u]), 0.0);
    }
    HDR[gid.y * w + gid.x] = c;
}

// Loop crossfade: the pre-quantize linear colour moves toward the prewarm frame one period back.
// The dither flag stays the current frame's, so dithering remains world-stable.
@compute @workgroup_size(8, 8)
fn blend(@builtin(global_invocation_id) gid: vec3<u32>) {
    let w = D[0];
    let h = D[1];
    if (gid.x >= w || gid.y >= h || DYN[1] == NONE) { return; }
    let i = gid.y * w + gid.x;
    let a = HDR[i];
    let b = PRE[DYN[1] * w * h + i];
    HDR[i] = vec4<f32>(mix(a.rgb, b.rgb, bitcast<f32>(DYN[2])), a.w);
}

@compute @workgroup_size(8, 8)
fn quantize(@builtin(global_invocation_id) gid: vec3<u32>) {
    let w = D[0];
    if (gid.x >= w || gid.y >= D[1]) { return; }
    let i = gid.y * w + gid.x;
    let c = HDR[i];
    if (c.w > 1.5) {
        PIX[i] = nearest_dither_ramp(c.rgb, gid.x, gid.y);
    } else if (c.w > 0.5) {
        PIX[i] = nearest_dither(c.rgb, gid.x, gid.y, 0.5);
    } else {
        PIX[i] = nearest(c.rgb);
    }
}

@compute @workgroup_size(8, 8)
fn upscale(@builtin(global_invocation_id) gid: vec3<u32>) {
    let s = D[2];
    let ow = D[0] * s;
    if (gid.x >= ow || gid.y >= D[1] * s) { return; }
    let idx = PIX[(gid.y / s) * D[0] + gid.x / s];
    OUT[gid.y * ow + gid.x] = D[D[6] + idx * 4u + 3u];
}
