// Fire (stable fluids), cloth (Verlet) and their rendering. Appended to render.wgsl, which defines
// the bindings (D, DYN, SIM, ...) and helpers (fw, rgb3, finish, rand01, ...). Block layouts are
// documented in fx.rs. Every indexed read is clamped, loops run to bounds that validation caps
// (fire grid <= 128, cloth side <= 16), and every kernel writes only its own cell or point.
//
// Kernels take the fire or cloth index from gid.z, so one dispatch advances every fire (or every
// cloth) of the scene; a thread outside its own grid returns first.

// ---------------------------------------------------------------- step clock

// Steps taken since the last reset, kept in SIM as an exact f32; the first step of the reset has
// index D[g + 1]. Time of the step about to run, in seconds.
fn sim_clock() -> f32 { return SIM[D[D[9]]]; }

fn sim_time() -> f32 {
    let g = D[9];
    return (SIM[D[g]] + f32(bitcast<i32>(D[g + 1u]))) * fw(g + 2u);
}

// Run once after every sub-step.
@compute @workgroup_size(1)
fn tick() {
    let g = D[9];
    SIM[D[g]] = SIM[D[g]] + 1.0;
}

// ---------------------------------------------------------------- fire

const FL_U: u32 = 0u;
const FL_V: u32 = 1u;
const FL_T: u32 = 2u;
const FL_S: u32 = 3u;
const FL_U2: u32 = 4u;
const FL_V2: u32 = 5u;
const FL_T2: u32 = 6u;
const FL_S2: u32 = 7u;
const FL_P0: u32 = 8u;
const FL_P1: u32 = 9u;
const FL_DIV: u32 = 10u;
const FL_CURL: u32 = 11u;

fn fl_get(fb: u32, k: u32, x: i32, y: i32) -> f32 {
    let gw = i32(D[fb]);
    let gh = i32(D[fb + 1u]);
    let cx = clamp(x, 0, gw - 1);
    let cy = clamp(y, 0, gh - 1);
    return SIM[D[fb + 2u] + k * u32(gw * gh) + u32(cy * gw + cx)];
}

fn fl_set(fb: u32, k: u32, x: i32, y: i32, v: f32) {
    let gw = i32(D[fb]);
    SIM[D[fb + 2u] + k * u32(gw * i32(D[fb + 1u])) + u32(y * gw + x)] = v;
}

// Bilinear sample at p in cell index space (cell (i, j) sits at (i, j)); clamped at the edges.
fn fl_bilin(fb: u32, k: u32, p: vec2<f32>) -> f32 {
    let f = floor(p);
    let t = p - f;
    let i = i32(clamp(f.x, -4.0, 4096.0));
    let j = i32(clamp(f.y, -4.0, 4096.0));
    return mix(mix(fl_get(fb, k, i, j), fl_get(fb, k, i + 1, j), t.x),
               mix(fl_get(fb, k, i, j + 1), fl_get(fb, k, i + 1, j + 1), t.x), t.y);
}

// Pressure outside the grid: open (0) above the top row and beyond the sides, so air flows in from
// the sides to feed the plume and out of the top; mirrored (zero gradient) below, the ground.
fn fl_pres(fb: u32, k: u32, x: i32, y: i32) -> f32 {
    if (y < 0 || x < 0 || x >= i32(D[fb])) { return 0.0; }
    return fl_get(fb, k, x, y);
}

// Value noise in [0, 1) from a lattice hash, smoothly interpolated.
fn vnoise(p: vec2<f32>, seed: u32) -> f32 {
    let f = floor(p);
    let t = p - f;
    let u = t * t * (3.0 - 2.0 * t);
    let ix = u32(i32(clamp(f.x, -500.0, 100000.0)) + 500) + seed * 131u;
    let iy = u32(i32(clamp(f.y, -5000.0, 100000.0)) + 5000);
    return mix(mix(rand01(ix, iy), rand01(ix + 1u, iy), u.x),
               mix(rand01(ix, iy + 1u), rand01(ix + 1u, iy + 1u), u.x), u.y);
}

// The thread's fire block, or 0 when the thread is outside its fire's grid (or fire index).
fn fl_block(gid: vec3<u32>) -> u32 {
    let g = D[9];
    if (gid.z >= D[g + 3u]) { return 0u; }
    let fb = D[g + 8u + gid.z];
    if (gid.x >= D[fb] || gid.y >= D[fb + 1u]) { return 0u; }
    return fb;
}

// Fuel at the base: the temperature rises to the fuel's, shaped across the strip and by noise that
// is a function of the step clock only.
@compute @workgroup_size(8, 8)
fn fl_source(@builtin(global_invocation_id) gid: vec3<u32>) {
    let fb = fl_block(gid);
    if (fb == 0u) { return; }
    let x = i32(gid.x);
    let y = i32(gid.y);
    let gh = i32(D[fb + 1u]);
    if (y < gh - i32(D[fb + 18u])) { return; }
    let dxn = abs(f32(x) + 0.5 - fw(fb + 9u)) / max(fw(fb + 10u), 1e-3);
    if (dxn >= 1.0) { return; }
    let m = 1.0 - dxn * dxn;
    let n = vnoise(vec2<f32>(f32(x) * 0.3, sim_time() * 9.0), D[fb + 16u]);
    let jit = fw(fb + 12u);
    let f = fw(fb + 11u) * ((1.0 - jit) + jit * 2.0 * n);
    let t = fl_get(fb, FL_T, x, y);
    fl_set(fb, FL_T, x, y, max(t, f * m));
    // Sideways wobble of the fuel's air: licks of flame that lean one way then the other.
    let wob = (vnoise(vec2<f32>(f32(x) * 0.15 + 40.0, sim_time() * 6.0), D[fb + 16u]) - 0.5) * 2.0;
    let u = fl_get(fb, FL_U, x, y);
    fl_set(fb, FL_U, x, y, mix(u, wob * jit * 10.0, 0.25 * m));
}

@compute @workgroup_size(8, 8)
fn fl_curl(@builtin(global_invocation_id) gid: vec3<u32>) {
    let fb = fl_block(gid);
    if (fb == 0u) { return; }
    let x = i32(gid.x);
    let y = i32(gid.y);
    let c = 0.5 * ((fl_get(fb, FL_V, x + 1, y) - fl_get(fb, FL_V, x - 1, y))
                 - (fl_get(fb, FL_U, x, y + 1) - fl_get(fb, FL_U, x, y - 1)));
    fl_set(fb, FL_CURL, x, y, c);
}

// Buoyancy (y grows downwards), vorticity confinement and drag.
@compute @workgroup_size(8, 8)
fn fl_force(@builtin(global_invocation_id) gid: vec3<u32>) {
    let fb = fl_block(gid);
    if (fb == 0u) { return; }
    let x = i32(gid.x);
    let y = i32(gid.y);
    let dt = fw(fb + 3u);
    let w = fl_get(fb, FL_CURL, x, y);
    let ex = 0.5 * (abs(fl_get(fb, FL_CURL, x + 1, y)) - abs(fl_get(fb, FL_CURL, x - 1, y)));
    let ey = 0.5 * (abs(fl_get(fb, FL_CURL, x, y + 1)) - abs(fl_get(fb, FL_CURL, x, y - 1)));
    let len = sqrt(ex * ex + ey * ey);
    var fx = 0.0;
    var fy = 0.0;
    if (len > 1e-5) {
        fx = fw(fb + 5u) * (ey / len) * w;
        fy = -fw(fb + 5u) * (ex / len) * w;
    }
    let lift = fw(fb + 4u) * (fl_get(fb, FL_T, x, y));
    let keep = max(1.0 - fw(fb + 20u) * dt, 0.0);
    fl_set(fb, FL_U, x, y, (fl_get(fb, FL_U, x, y) + dt * fx) * keep);
    fl_set(fb, FL_V, x, y, (fl_get(fb, FL_V, x, y) + dt * (fy - lift)) * keep);
}

// Semi-Lagrangian advection of the velocity by itself: U, V into U2, V2.
@compute @workgroup_size(8, 8)
fn fl_adv_vel(@builtin(global_invocation_id) gid: vec3<u32>) {
    let fb = fl_block(gid);
    if (fb == 0u) { return; }
    let x = i32(gid.x);
    let y = i32(gid.y);
    let dt = fw(fb + 3u);
    let u = fl_get(fb, FL_U, x, y);
    let v = fl_get(fb, FL_V, x, y);
    let p = vec2<f32>(f32(x) - dt * u, f32(y) - dt * v);
    fl_set(fb, FL_U2, x, y, fl_bilin(fb, FL_U, p));
    fl_set(fb, FL_V2, x, y, fl_bilin(fb, FL_V, p));
}

// Two Jacobi iterations of the implicit diffusion, b = the advected velocity (U2, V2): the first
// reads b as the guess and writes U, V; the second reads U, V and writes the result over U2, V2.
@compute @workgroup_size(8, 8)
fn fl_diff1(@builtin(global_invocation_id) gid: vec3<u32>) {
    let fb = fl_block(gid);
    if (fb == 0u) { return; }
    let x = i32(gid.x);
    let y = i32(gid.y);
    let a = fw(fb + 8u);
    let su = fl_get(fb, FL_U2, x - 1, y) + fl_get(fb, FL_U2, x + 1, y) + fl_get(fb, FL_U2, x, y - 1) + fl_get(fb, FL_U2, x, y + 1);
    let sv = fl_get(fb, FL_V2, x - 1, y) + fl_get(fb, FL_V2, x + 1, y) + fl_get(fb, FL_V2, x, y - 1) + fl_get(fb, FL_V2, x, y + 1);
    fl_set(fb, FL_U, x, y, (fl_get(fb, FL_U2, x, y) + a * su) / (1.0 + 4.0 * a));
    fl_set(fb, FL_V, x, y, (fl_get(fb, FL_V2, x, y) + a * sv) / (1.0 + 4.0 * a));
}

@compute @workgroup_size(8, 8)
fn fl_diff2(@builtin(global_invocation_id) gid: vec3<u32>) {
    let fb = fl_block(gid);
    if (fb == 0u) { return; }
    let x = i32(gid.x);
    let y = i32(gid.y);
    let a = fw(fb + 8u);
    let su = fl_get(fb, FL_U, x - 1, y) + fl_get(fb, FL_U, x + 1, y) + fl_get(fb, FL_U, x, y - 1) + fl_get(fb, FL_U, x, y + 1);
    let sv = fl_get(fb, FL_V, x - 1, y) + fl_get(fb, FL_V, x + 1, y) + fl_get(fb, FL_V, x, y - 1) + fl_get(fb, FL_V, x, y + 1);
    fl_set(fb, FL_U2, x, y, (fl_get(fb, FL_U2, x, y) + a * su) / (1.0 + 4.0 * a));
    fl_set(fb, FL_V2, x, y, (fl_get(fb, FL_V2, x, y) + a * sv) / (1.0 + 4.0 * a));
}

// Divergence of (U2, V2), and pressure back to zero.
@compute @workgroup_size(8, 8)
fn fl_div(@builtin(global_invocation_id) gid: vec3<u32>) {
    let fb = fl_block(gid);
    if (fb == 0u) { return; }
    let x = i32(gid.x);
    let y = i32(gid.y);
    let d = -0.5 * ((fl_get(fb, FL_U2, x + 1, y) - fl_get(fb, FL_U2, x - 1, y))
                  + (fl_get(fb, FL_V2, x, y + 1) - fl_get(fb, FL_V2, x, y - 1)));
    fl_set(fb, FL_DIV, x, y, d);
    fl_set(fb, FL_P0, x, y, 0.0);
}

// One Jacobi pressure iteration: P0 into P1 (jac_a) and P1 into P0 (jac_b).
@compute @workgroup_size(8, 8)
fn fl_jac_a(@builtin(global_invocation_id) gid: vec3<u32>) {
    let fb = fl_block(gid);
    if (fb == 0u) { return; }
    let x = i32(gid.x);
    let y = i32(gid.y);
    let s = fl_pres(fb, FL_P0, x - 1, y) + fl_pres(fb, FL_P0, x + 1, y) + fl_pres(fb, FL_P0, x, y - 1) + fl_pres(fb, FL_P0, x, y + 1);
    fl_set(fb, FL_P1, x, y, (s + fl_get(fb, FL_DIV, x, y)) * 0.25);
}

@compute @workgroup_size(8, 8)
fn fl_jac_b(@builtin(global_invocation_id) gid: vec3<u32>) {
    let fb = fl_block(gid);
    if (fb == 0u) { return; }
    let x = i32(gid.x);
    let y = i32(gid.y);
    let s = fl_pres(fb, FL_P1, x - 1, y) + fl_pres(fb, FL_P1, x + 1, y) + fl_pres(fb, FL_P1, x, y - 1) + fl_pres(fb, FL_P1, x, y + 1);
    fl_set(fb, FL_P0, x, y, (s + fl_get(fb, FL_DIV, x, y)) * 0.25);
}

// Subtract the pressure gradient: (U2, V2) becomes divergence free.
@compute @workgroup_size(8, 8)
fn fl_sub(@builtin(global_invocation_id) gid: vec3<u32>) {
    let fb = fl_block(gid);
    if (fb == 0u) { return; }
    let x = i32(gid.x);
    let y = i32(gid.y);
    let gx = 0.5 * (fl_pres(fb, FL_P0, x + 1, y) - fl_pres(fb, FL_P0, x - 1, y));
    let gy = 0.5 * (fl_pres(fb, FL_P0, x, y + 1) - fl_pres(fb, FL_P0, x, y - 1));
    fl_set(fb, FL_U2, x, y, fl_get(fb, FL_U2, x, y) - gx);
    fl_set(fb, FL_V2, x, y, fl_get(fb, FL_V2, x, y) - gy);
}

// Advect temperature and smoke along (U2, V2) into T2, S2; the flame cools and the heat it loses
// becomes smoke.
@compute @workgroup_size(8, 8)
fn fl_adv_sc(@builtin(global_invocation_id) gid: vec3<u32>) {
    let fb = fl_block(gid);
    if (fb == 0u) { return; }
    let x = i32(gid.x);
    let y = i32(gid.y);
    let dt = fw(fb + 3u);
    let u = fl_get(fb, FL_U2, x, y);
    let v = fl_get(fb, FL_V2, x, y);
    let p = vec2<f32>(f32(x) - dt * u, f32(y) - dt * v);
    let t = fl_bilin(fb, FL_T, p);
    let s = fl_bilin(fb, FL_S, p);
    let cool = min(fw(fb + 6u) * dt, 1.0);
    let lost = t * cool;
    fl_set(fb, FL_T2, x, y, max(t - lost, 0.0));
    fl_set(fb, FL_S2, x, y, max(s * (1.0 - min(fw(fb + 7u) * dt, 1.0)) + fw(fb + 13u) * lost, 0.0));
}

// ---- detailed smoke: density on a grid `detail` times finer than the fluid's (block words 24..42)

fn fh_idx(fb: u32, k: u32, x: i32, y: i32) -> u32 {
    let gw = i32(D[fb + 25u]);
    let gh = i32(D[fb + 26u]);
    let cx = clamp(x, 0, gw - 1);
    let cy = clamp(y, 0, gh - 1);
    return D[fb + 27u] + k * u32(gw * gh) + u32(cy * gw + cx);
}

fn fh_bilin(fb: u32, k: u32, p: vec2<f32>) -> f32 {
    let f = floor(p);
    let t = p - f;
    let i = i32(clamp(f.x, -4.0, 4096.0));
    let j = i32(clamp(f.y, -4.0, 4096.0));
    return mix(mix(SIM[fh_idx(fb, k, i, j)], SIM[fh_idx(fb, k, i + 1, j)], t.x),
               mix(SIM[fh_idx(fb, k, i, j + 1)], SIM[fh_idx(fb, k, i + 1, j + 1)], t.x), t.y);
}

// Smooth noise in [0, 1) of a point in pixels scrolling up at `rise` px/s with the clock: a
// pattern that is carried along with the plume, not fixed on the screen.
fn smoke_noise(pp: vec2<f32>, scale: f32, rise: f32, t: f32, seed: u32) -> f32 {
    return 0.65 * vnoise(vec2<f32>(pp.x, pp.y + rise * t) / scale, seed)
         + 0.35 * vnoise(vec2<f32>(pp.x + 17.0, pp.y + 1.7 * rise * t) / (scale * 0.45), seed + 3u);
}

// The thread's fire block when it has detailed smoke and the thread is inside its grid, else 0.
fn fh_block(gid: vec3<u32>) -> u32 {
    let g = D[9];
    if (gid.z >= D[g + 3u]) { return 0u; }
    let fb = D[g + 8u + gid.z];
    if (D[fb + 24u] < 2u || gid.x >= D[fb + 25u] || gid.y >= D[fb + 26u]) { return 0u; }
    return fb;
}

// Advect the smoke density along the fluid velocity (the new U2, V2) plus a deterministic
// curl-noise turbulence (it grows with height above the fuel, so the plume starts smooth and
// curls into wisps as it rises) and a wind drift, dissipate it over time and height, and add the
// smoke that the heat lost this step makes, broken into puffs by noise: SH into SH2.
@compute @workgroup_size(8, 8)
fn fl_smoke(@builtin(global_invocation_id) gid: vec3<u32>) {
    let fb = fh_block(gid);
    if (fb == 0u) { return; }
    let hw = f32(D[fb + 25u]);
    let hh = f32(D[fb + 26u]);
    let cw = fw(fb + 28u);
    let ch = fw(fb + 29u);
    let rw = cw * f32(D[fb]);
    let rh = ch * f32(D[fb + 1u]);
    let spx = vec2<f32>(rw / hw, rh / hh);
    let pp = (vec2<f32>(f32(gid.x), f32(gid.y)) + 0.5) * spx;
    let gp = vec2<f32>(pp.x / cw - 0.5, pp.y / ch - 0.5);
    let dt = fw(fb + 3u);
    let tt = sim_time();
    let seed = D[fb + 16u] + 11u;
    let hf = clamp(1.0 - pp.y / rh, 0.0, 1.0);
    let u = fl_bilin(fb, FL_U2, gp);
    let v = fl_bilin(fb, FL_V2, gp);
    var vel = vec2<f32>(u * cw, v * ch);
    let turb = fw(fb + 30u);
    if (turb > 0.0) {
        let sc = fw(fb + 31u);
        let e = 0.6;
        // Stream function: velocity is its rotated gradient, so the flow is divergence free.
        let dpx = smoke_noise(pp + vec2<f32>(e, 0.0), sc, 35.0, tt, seed) - smoke_noise(pp - vec2<f32>(e, 0.0), sc, 35.0, tt, seed);
        let dpy = smoke_noise(pp + vec2<f32>(0.0, e), sc, 35.0, tt, seed) - smoke_noise(pp - vec2<f32>(0.0, e), sc, 35.0, tt, seed);
        let gain = turb * sc / (2.0 * e) * smoothstep(0.1, 0.7, hf);
        vel += gain * vec2<f32>(dpy, -dpx);
    }
    vel.x += fw(fb + 32u) * smoothstep(0.0, 1.0, hf);
    let src = vec2<f32>(f32(gid.x), f32(gid.y)) - dt * vel / spx;
    var s = fh_bilin(fb, 0u, src);
    let rate = fw(fb + 33u) + fw(fb + 34u) * hf * hf;
    s = s * (1.0 - min(rate * dt, 1.0));
    // The heat lost at the point this air came from (the coarse temperature, before it cools).
    let tc = fl_bilin(fb, FL_T, gp - dt * vec2<f32>(u, v));
    let lost = tc * min(fw(fb + 6u) * dt, 1.0);
    let rg = fw(fb + 35u);
    let puff = mix(1.0, 2.0 * smoke_noise(pp, 3.5, 45.0, tt, seed + 5u), rg);
    s = s + fw(fb + 13u) * lost * puff;
    SIM[fh_idx(fb, 1u, i32(gid.x), i32(gid.y))] = max(s, 0.0);
}

@compute @workgroup_size(8, 8)
fn fl_smoke_commit(@builtin(global_invocation_id) gid: vec3<u32>) {
    let fb = fh_block(gid);
    if (fb == 0u) { return; }
    let x = i32(gid.x);
    let y = i32(gid.y);
    SIM[fh_idx(fb, 0u, x, y)] = SIM[fh_idx(fb, 1u, x, y)];
}

// The step's result becomes the state.
@compute @workgroup_size(8, 8)
fn fl_commit(@builtin(global_invocation_id) gid: vec3<u32>) {
    let fb = fl_block(gid);
    if (fb == 0u) { return; }
    let x = i32(gid.x);
    let y = i32(gid.y);
    fl_set(fb, FL_U, x, y, fl_get(fb, FL_U2, x, y));
    fl_set(fb, FL_V, x, y, fl_get(fb, FL_V2, x, y));
    fl_set(fb, FL_T, x, y, fl_get(fb, FL_T2, x, y));
    fl_set(fb, FL_S, x, y, fl_get(fb, FL_S2, x, y));
}

// Normalised heat of the lower rows of every fire, summed in a fixed order by one thread each:
// mean temperature over the fire's reference heat (block word 19). Run before compose; lights driven by the fire read it.
@compute @workgroup_size(1)
fn fl_heat(@builtin(global_invocation_id) gid: vec3<u32>) {
    let g = D[9];
    if (gid.z >= D[g + 3u]) { return; }
    let fb = D[g + 8u + gid.z];
    let gw = min(D[fb], 128u);
    let gh = min(D[fb + 1u], 128u);
    let rows = min(D[fb + 15u], gh);
    var sum = 0.0;
    for (var j = 0u; j < rows; j++) {
        for (var i = 0u; i < gw; i++) {
            sum += fl_get(fb, FL_T, i32(i), i32(gh - 1u - j));
        }
    }
    let mean = sum / f32(max(gw * rows, 1u));
    SIM[D[fb + 14u]] = clamp(mean / fw(fb + 19u), 0.0, 3.0);
}

// ---------------------------------------------------------------- fire rendering

// Direction (screen x, y; y grows downwards) towards the first directional light, `(0, -1)` (from
// above) without one.
fn light_dir2() -> vec2<f32> {
    if (!lights_on()) { return vec2<f32>(0.0, -1.0); }
    let lb = D[7];
    for (var k = 0u; k < D[lb]; k++) {
        let o = lb + 8u + k * 12u;
        if (D[o] == 1u) {
            let d = vec2<f32>(fw(o + 1u), fw(o + 2u));
            if (length(d) > 1e-3) { return normalize(d); }
        }
    }
    return vec2<f32>(0.0, -1.0);
}

// Detailed smoke at (fx, fy) over c0 (see `fire_pixel`): the density of the fine grid, eroded by a
// plume-carried noise (`ragged`), the colour interpolated along `colors` by density (the palette
// pass, dithered, turns that into palette colours without bands), lit by ambient and moon, darkened
// by the density between the pixel and the moon (`self_shadow`) and tinted warm near the fuel.
// w is 3 where it painted with dithering, 1 where it painted without, 0 where there is no smoke.
fn smoke_detail(b: u32, fb: u32, fx: f32, fy: f32, x0: f32, y0: f32, x1: f32, y1: f32, c0: vec3<f32>) -> vec4<f32> {
    let hp = vec2<f32>((fx - x0) / (x1 - x0) * f32(D[fb + 25u]) - 0.5, (fy - y0) / (y1 - y0) * f32(D[fb + 26u]) - 0.5);
    var s = fh_bilin(fb, 0u, hp);
    let rg = fw(fb + 35u);
    let tt = sim_time();
    let seed = D[fb + 16u] + 11u;
    let pl = vec2<f32>(fx - x0, fy - y0);
    if (rg > 0.0) {
        let n = smoke_noise(pl, 5.0, 38.0, tt, seed + 9u);
        s = s + rg * (0.5 - n) * 0.5 * clamp(s * 3.0, 0.0, 1.0);
    }
    s = clamp(s, 0.0, 1.0);
    let u = (fx - x0) / (x1 - x0);
    let v = (fy - y0) / (y1 - y0);
    let edge = clamp(min(min(u, 1.0 - u), v) / 0.14, 0.0, 1.0);
    var a = s * fw(b + 10u) * edge;
    // The smoke starts above `start_px`, over a ragged line: the noise moves the start by up to a
    // third of it, so the plume's foot never ends in a flat edge.
    let start = fw(fb + 23u);
    if (start > 0.0) {
        let sn0 = smoke_noise(pl, 7.0, 38.0, tt, seed + 13u);
        let st = start * (0.8 + 0.4 * sn0);
        a = a * smoothstep(0.0, 1.0, clamp((y1 - fy - st) / max(start * 0.9, 1.0), 0.0, 1.0));
    }
    let dith = D[fb + 42u] != 0u;
    if (a <= select(0.01, 0.03, dith)) { return vec4<f32>(c0, 0.0); }
    let sn = D[b + 9u];
    let pos = s * f32(sn - 1u);
    let i0 = min(u32(pos), sn - 1u);
    let i1 = min(i0 + 1u, sn - 1u);
    var lit = mix(rgb3(D[b + 8u] + i0 * 3u), rgb3(D[b + 8u] + i1 * 3u), pos - f32(i0));
    if (D[b + 21u] == 1u && lights_on()) {
        lit = shade_sel(lit, FLAT, vec2<f32>(fx, fy), vec2<i32>(i32(fx), i32(fy)), false, 0u);
        let ss = fw(fb + 36u);
        if (ss > 0.0) {
            // Density towards the light, 6 samples 2.5 px apart: optical depth of the smoke above.
            let ld = light_dir2() * 2.5;
            let hs = vec2<f32>(f32(D[fb + 25u]) / (x1 - x0), f32(D[fb + 26u]) / (y1 - y0));
            var tau = 0.0;
            for (var k = 1; k <= 6; k++) {
                tau += fh_bilin(fb, 0u, hp + f32(k) * ld * hs);
            }
            lit = lit * mix(1.0, exp(-tau * 0.45), ss);
        }
    }
    let wst = fw(fb + 37u);
    if (wst > 0.0) {
        let cwid = fw(fb + 28u);
        let sxp = fw(fb + 9u) * cwid;
        let d = length(vec2<f32>(pl.x - sxp, pl.y - fw(fb + 29u) * f32(D[fb + 1u])));
        let k = clamp(1.0 - d / fw(fb + 38u), 0.0, 1.0);
        lit = mix(lit, rgb3(fb + 39u), wst * k * k);
    }
    return vec4<f32>(mix(c0, atmo(lit, b), a), select(1.0, 3.0, dith));
}

// Fire layer at pixel (px, py) over colour c0: smoke (alpha over the background; it takes ambient
// and directional light only, like water, so the fire's own light never paints a disc on the sky
// behind it) then the flame (emissive: the ramp colour of the temperature, no blending; it shows
// above the fire's `flame_min` temperature, and `lick` tears its outline with scrolling noise). The grid is sampled
// bilinearly at the pixel centre; the palette pass quantises the result. w is 1 where the layer
// painted.
fn fire_pixel(b: u32, px: i32, py: i32, c0: vec3<f32>) -> vec4<f32> {
    let fx = f32(px) + 0.5;
    let fy = f32(py) + 0.5;
    let x0 = fw(b + 1u);
    let y0 = fw(b + 2u);
    let x1 = fw(b + 3u);
    let y1 = fw(b + 4u);
    if (fx < x0 || fx >= x1 || fy < y0 || fy >= y1) { return vec4<f32>(c0, 0.0); }
    let fb = D[b + 5u];
    let gp = vec2<f32>((fx - x0) / (x1 - x0) * f32(D[fb]) - 0.5, (fy - y0) / (y1 - y0) * f32(D[fb + 1u]) - 0.5);
    let t = fl_bilin(fb, FL_T, gp);
    var col = c0;
    var painted = 0.0;
    let sn = D[b + 9u];
    if (sn > 0u && D[fb + 24u] > 1u) {
        let r = smoke_detail(b, fb, fx, fy, x0, y0, x1, y1, col);
        col = r.rgb;
        painted = r.w;
    } else if (sn > 0u) {
        let s = clamp(fl_bilin(fb, FL_S, gp), 0.0, 1.0);
        // Smoke fades out over the last 14% of the region's sides and top, so it never ends in a
        // hard edge where the grid does.
        let u = (fx - x0) / (x1 - x0);
        let v = (fy - y0) / (y1 - y0);
        let edge = clamp(min(min(u, 1.0 - u), v) / 0.14, 0.0, 1.0);
        var a = s * fw(b + 10u) * edge;
        // No smoke in the first `start_px` above the fuel base, fading in over half that again.
        let start = fw(fb + 23u);
        if (start > 0.0) { a = a * clamp((y1 - fy - start) / max(start * 0.5, 1.0), 0.0, 1.0); }
        if (a > 0.01) {
            let idx = min(u32(s * f32(sn)), sn - 1u);
            var lit = rgb3(D[b + 8u] + idx * 3u);
            if (D[b + 21u] == 1u && lights_on()) {
                lit = shade_sel(lit, FLAT, vec2<f32>(fx, fy), vec2<i32>(px, py), false, 0u);
            }
            col = mix(col, atmo(lit, b), a);
            painted = 1.0;
        }
    }
    let rn = D[b + 7u];
    // Licking tongues: scrolling noise (it moves up with the flame) moves the temperature this
    // pixel reads, by up to lick / 2, fading out where there is no heat and weaker in the hot core.
    var te = t;
    let lk = fw(fb + 22u);
    if (lk > 0.0) {
        let tt = sim_time();
        let n = 0.6 * vnoise(vec2<f32>(fx * 0.28, fy * 0.14 + tt * 9.0), D[fb + 16u])
              + 0.4 * vnoise(vec2<f32>(fx * 0.6 + 7.0, fy * 0.3 + tt * 16.0), D[fb + 16u] + 1u);
        te = t + lk * (n - 0.5) * clamp(t / 0.25, 0.0, 1.0) * (1.0 - 0.6 * clamp(t, 0.0, 1.0));
    }
    let fmin = fw(fb + 21u);
    if (te > fmin && rn > 0u) {
        let idx = min(u32(clamp(te, 0.0, 0.9999) * f32(rn)), rn - 1u);
        col = atmo(rgb3(D[b + 6u] + idx * 3u), b);
        painted = 1.0;
    }
    return vec4<f32>(col, painted);
}

// ---------------------------------------------------------------- cloth

fn cl_at(cb: u32, arr: u32, i: i32, j: i32) -> u32 {
    let cols = i32(D[cb]);
    let rows = i32(D[cb + 1u]);
    let ci = clamp(i, 0, cols - 1);
    let cj = clamp(j, 0, rows - 1);
    return D[cb + 2u] + (arr * u32(cols * rows) + u32(cj * cols + ci)) * 3u;
}

fn cl_pos(cb: u32, arr: u32, i: i32, j: i32) -> vec3<f32> {
    let k = cl_at(cb, arr, i, j);
    return vec3<f32>(SIM[k], SIM[k + 1u], SIM[k + 2u]);
}

fn cl_put(cb: u32, arr: u32, i: i32, j: i32, p: vec3<f32>) {
    let k = cl_at(cb, arr, i, j);
    SIM[k] = p.x;
    SIM[k + 1u] = p.y;
    SIM[k + 2u] = p.z;
}

fn cl_pinned(cb: u32, i: i32, j: i32) -> bool {
    let last = i32(D[cb]) - 1;
    switch D[cb + 8u] {
        case 0u: { return j == 0; }
        case 1u: { return i == 0; }
        case 2u: { return j == 0 && (i == 0 || i == last); }
        case 3u: { return j == 0 && i == 0; }
        default: { return j == 0 && i == last; }
    }
}

fn cl_anchor(cb: u32, i: i32, j: i32) -> vec3<f32> {
    let sp = fw(cb + 4u);
    return vec3<f32>(fw(cb + 13u) + f32(i) * sp, fw(cb + 14u) + f32(j) * sp, 0.0);
}

// The thread's cloth block, or 0 outside its cloth's points.
fn cl_block(gid: vec3<u32>) -> u32 {
    let g = D[9];
    if (gid.z >= D[g + 4u]) { return 0u; }
    let cb = D[g + 8u + D[g + 3u] + gid.z];
    if (gid.x >= D[cb] || gid.y >= D[cb + 1u]) { return 0u; }
    return cb;
}

// Verlet step with damping, gravity and wind: along x the gust-modulated wind, along z a ripple
// travelling across the columns (the flag billows towards and away from the viewer).
@compute @workgroup_size(8, 8)
fn cl_integrate(@builtin(global_invocation_id) gid: vec3<u32>) {
    let cb = cl_block(gid);
    if (cb == 0u) { return; }
    let i = i32(gid.x);
    let j = i32(gid.y);
    if (cl_pinned(cb, i, j)) {
        let a = cl_anchor(cb, i, j);
        cl_put(cb, 0u, i, j, a);
        cl_put(cb, 1u, i, j, a);
        return;
    }
    let dt = fw(cb + 3u);
    let t = sim_time();
    let a0 = fw(cb + 9u);
    let w = 6.2831853 * fw(cb + 11u);
    let wx = a0 * (1.0 + fw(cb + 10u) * sin(w * t + fw(cb + 12u)));
    let wz = a0 * (0.3 + 0.7 * sin(6.2831853 * fw(cb + 15u) * t - 0.6 * f32(i) + fw(cb + 12u)));
    let acc = vec3<f32>(wx, fw(cb + 5u), wz);
    let p = cl_pos(cb, 0u, i, j);
    let q = cl_pos(cb, 1u, i, j);
    cl_put(cb, 1u, i, j, p);
    cl_put(cb, 0u, i, j, p + (p - q) * fw(cb + 6u) + acc * dt * dt);
}

// One Jacobi relaxation of the structural and shear constraints: a point moves by the average of
// the corrections of its 8 constraints, a pinned neighbour counting double (it never moves). Reads
// `src`, writes `dst` (cur to scratch, scratch to cur).
fn cl_relax(gid: vec3<u32>, src: u32, dst: u32) {
    let cb = cl_block(gid);
    if (cb == 0u) { return; }
    let i = i32(gid.x);
    let j = i32(gid.y);
    if (cl_pinned(cb, i, j)) {
        cl_put(cb, dst, i, j, cl_anchor(cb, i, j));
        return;
    }
    let cols = i32(D[cb]);
    let rows = i32(D[cb + 1u]);
    let sp = fw(cb + 4u);
    let p = cl_pos(cb, src, i, j);
    var corr = vec3<f32>(0.0);
    for (var dj = -1; dj <= 1; dj++) {
        for (var di = -1; di <= 1; di++) {
            let ni = i + di;
            let nj = j + dj;
            if ((di == 0 && dj == 0) || ni < 0 || nj < 0 || ni >= cols || nj >= rows) { continue; }
            let rest = select(sp * 1.41421356, sp, di == 0 || dj == 0);
            let d = p - cl_pos(cb, src, ni, nj);
            let len = length(d);
            if (len > 1e-5) {
                let wgt = select(0.5, 1.0, cl_pinned(cb, ni, nj));
                corr += d / len * ((rest - len) * wgt);
            }
        }
    }
    cl_put(cb, dst, i, j, p + corr * (fw(cb + 7u) * 0.5));
}

@compute @workgroup_size(8, 8)
fn cl_relax_a(@builtin(global_invocation_id) gid: vec3<u32>) { cl_relax(gid, 0u, 2u); }

@compute @workgroup_size(8, 8)
fn cl_relax_b(@builtin(global_invocation_id) gid: vec3<u32>) { cl_relax(gid, 2u, 0u); }

// ---------------------------------------------------------------- cloth rendering

fn barycentric(p: vec2<f32>, a: vec2<f32>, b: vec2<f32>, c: vec2<f32>) -> vec3<f32> {
    let v0 = b - a;
    let v1 = c - a;
    let v2 = p - a;
    let den = v0.x * v1.y - v1.x * v0.y;
    if (abs(den) < 1e-6) { return vec3<f32>(-1.0); }
    let v = (v2.x * v1.y - v1.x * v2.y) / den;
    let w = (v0.x * v2.y - v2.x * v0.y) / den;
    return vec3<f32>(1.0 - v - w, v, w);
}

// Smooth normal of cloth point (i, j) from its neighbours' 3D positions; z points to the viewer on
// the side the grid faced at rest.
fn cl_normal(cb: u32, i: i32, j: i32) -> vec3<f32> {
    let tx = cl_pos(cb, 0u, i + 1, j) - cl_pos(cb, 0u, i - 1, j);
    let ty = cl_pos(cb, 0u, i, j + 1) - cl_pos(cb, 0u, i, j - 1);
    let n = cross(tx, ty);
    let l = length(n);
    if (l < 1e-6) { return FLAT; }
    return n / l;
}

// Cloth layer at pixel (px, py): the nearest (largest z) of the surface's triangles under the
// pixel centre, shaded with the interpolated normal turned to face the viewer. w is 1 where the
// cloth covers.
fn cloth_pixel(b: u32, px: i32, py: i32, c0: vec3<f32>) -> vec4<f32> {
    let fx = f32(px) + 0.5;
    let fy = f32(py) + 0.5;
    if (fx < fw(b + 4u) || fx >= fw(b + 6u) || fy < fw(b + 5u) || fy >= fw(b + 7u)) { return vec4<f32>(c0, 0.0); }
    let cb = D[b + 1u];
    let cols = i32(D[cb]);
    let rows = i32(D[cb + 1u]);
    let pt = vec2<f32>(fx, fy);
    var best = -1.0e9;
    var vi = vec3<i32>(0);
    var vj = vec3<i32>(0);
    var bw = vec3<f32>(0.0);
    var row = 0;
    for (var j = 0; j < rows - 1; j++) {
        for (var i = 0; i < cols - 1; i++) {
            let p00 = cl_pos(cb, 0u, i, j);
            let p10 = cl_pos(cb, 0u, i + 1, j);
            let p01 = cl_pos(cb, 0u, i, j + 1);
            let p11 = cl_pos(cb, 0u, i + 1, j + 1);
            let lo = min(min(p00.xy, p10.xy), min(p01.xy, p11.xy));
            let hi = max(max(p00.xy, p10.xy), max(p01.xy, p11.xy));
            if (pt.x < lo.x - 0.01 || pt.x > hi.x + 0.01 || pt.y < lo.y - 0.01 || pt.y > hi.y + 0.01) { continue; }
            let ba = barycentric(pt, p00.xy, p10.xy, p01.xy);
            if (all(ba >= vec3<f32>(-0.0001))) {
                let z = ba.x * p00.z + ba.y * p10.z + ba.z * p01.z;
                if (z >= best) { best = z; vi = vec3<i32>(i, i + 1, i); vj = vec3<i32>(j, j, j + 1); bw = ba; row = j; }
            }
            let bb = barycentric(pt, p10.xy, p11.xy, p01.xy);
            if (all(bb >= vec3<f32>(-0.0001))) {
                let z = bb.x * p10.z + bb.y * p11.z + bb.z * p01.z;
                if (z >= best) { best = z; vi = vec3<i32>(i + 1, i + 1, i); vj = vec3<i32>(j, j + 1, j + 1); bw = bb; row = j; }
            }
        }
    }
    if (best < -1.0e8) { return vec4<f32>(c0, 0.0); }
    var n = bw.x * cl_normal(cb, vi.x, vj.x) + bw.y * cl_normal(cb, vi.y, vj.y) + bw.z * cl_normal(cb, vi.z, vj.z);
    let nl = length(n);
    n = select(FLAT, n / nl, nl > 1e-6);
    if (n.z < 0.0) { n = -n; }
    let cn = D[b + 3u];
    let idx = min(u32(row) * cn / u32(max(rows - 1, 1)), cn - 1u);
    return vec4<f32>(finish(b, rgb3(D[b + 2u] + idx * 3u), n, px, py), 1.0);
}
