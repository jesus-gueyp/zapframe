// Shading + palette quantization + x4 nearest upscale + RGB24 packing.
// The generated header defines NV, the O_* block offsets, the S_* scalar slots and
// the canvas / grid dimensions (single source of truth lives in main.rs).

@group(0) @binding(0) var<uniform> G: array<vec4<f32>, NV>;
@group(0) @binding(1) var<storage, read> H: array<f32>;
@group(0) @binding(2) var<storage, read_write> OUT: array<u32>;

fn S(i: u32) -> vec4<f32> { return G[O_S + i]; }

// ---------------------------------------------------------------- colour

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

fn pal_lab(i: u32) -> vec3<f32> { return G[O_PAL_LAB + i].xyz; }
fn pal_lin(i: u32) -> vec3<f32> { return G[O_PAL_LIN + i].xyz; }

fn d2(a: vec3<f32>, b: vec3<f32>) -> f32 { let d = a - b; return dot(d, d); }

fn nearest(col: vec3<f32>) -> u32 {
    let lab = oklab(col);
    var best = 0u;
    var bd = 1e9;
    for (var i = 0u; i < 32u; i++) {
        let d = d2(lab, pal_lab(i));
        if (d < bd) { bd = d; best = i; }
    }
    return best;
}

const BAYER4 = array<f32, 16>(0.0, 8.0, 2.0, 10.0, 12.0, 4.0, 14.0, 6.0, 3.0, 11.0, 1.0, 9.0, 15.0, 7.0, 13.0, 5.0);

fn nearest_dither(col: vec3<f32>, x: i32, y: i32) -> u32 {
    let lab = oklab(col);
    var a = 0u;
    var ad = 1e9;
    var c = 0u;
    var cd = 1e9;
    for (var i = 0u; i < 32u; i++) {
        let d = d2(lab, pal_lab(i));
        if (d < ad) { c = a; cd = ad; a = i; ad = d; }
        else if (d < cd) { c = i; cd = d; }
    }
    let A = pal_lab(a);
    let ac = pal_lab(c) - A;
    let t = dot(lab - A, ac) / max(dot(ac, ac), 1e-12);
    let b = BAYER4[u32(y & 3) * 4u + u32(x & 3)] / 16.0 - 0.5;
    return select(a, c, t + b * 0.5 > 0.5);
}

// ---------------------------------------------------------------- scene lookups

fn sky_grad(y: f32) -> vec3<f32> {
    let a = S(S_SK0);
    let b = S(S_SK1);
    let c = S(S_SK2);
    if (y <= b.w) {
        return mix(a.rgb, b.rgb, clamp((y - a.w) / (b.w - a.w), 0.0, 1.0));
    }
    return mix(b.rgb, c.rgb, clamp((y - b.w) / (c.w - b.w), 0.0, 1.0));
}

fn stars_at(ix: i32, iy: i32) -> vec3<f32> {
    var acc = vec3<f32>(0.0);
    for (var i = 0u; i < STAR_N; i++) {
        let s = G[O_STARS + i];
        if (i32(s.x) == ix && i32(s.y) == iy) { acc += S(S_STARC).rgb * s.z; }
    }
    return acc;
}

fn tree_at(ix: i32, iy: i32) -> bool {
    let base_y = i32(S(S_TREEC).w);
    if (iy >= base_y || ix < 0 || ix >= CW) { return false; }
    let col = u32(ix / i32(S(S_TREEP).x));
    let h = i32(G[O_TREE + col / 4u][col % 4u]);
    return iy >= base_y - h;
}

fn in_planks(ix: i32, iy: i32) -> bool {
    let p = S(S_PLANK);
    return ix >= i32(p.x) && ix < i32(p.y) && iy >= i32(p.z) && iy < i32(p.w);
}

fn post_at(ix: i32, iy: i32) -> bool {
    if (iy >= i32(S(S_POSTC).w) || in_planks(ix, iy)) { return false; }
    if (iy < i32(S(S_PLANK).z)) { return false; }
    for (var k = 0u; k < 3u; k++) {
        let p = S(S_POST0 + k);
        if (ix >= i32(p.x) && ix < i32(p.x) + i32(p.y)) { return true; }
    }
    return false;
}

fn chr_cell(i: i32) -> i32 {
    let v = G[O_CHR + u32(i) / 4u];
    return i32(v[u32(i) % 4u]);
}

// Palette index of the character pixel at (ix, iy), or -1.
fn char_pal(ix: i32, iy: i32) -> i32 {
    let c = S(S_CHAR);
    let cols = i32(c.z);
    let rows = i32(c.w);
    let cx = ix - i32(c.x);
    if (cx < 0 || cx >= cols) { return -1; }
    let q = iy - (i32(c.y) - rows);
    let lo = i32(S(S_BREATH).x);
    let hi = i32(S(S_BREATH).y);
    let sh = i32(S(S_FRAME).z);
    var r = q;
    if (sh > 0) {
        if (q >= lo - sh && q <= hi - sh) { r = q + sh; }
        else if (q > hi - sh && q <= hi) { r = hi; }   // fill the hole under the shifted block
    }
    if (r < 0 || r >= rows) { return -1; }
    return chr_cell(r * cols + cx);
}

fn occluder(ix: i32, iy: i32) -> bool {
    return post_at(ix, iy) || char_pal(ix, iy) >= 0;
}

// ---------------------------------------------------------------- lighting

fn lantern_term(p: vec2<f32>, ipx: vec2<i32>) -> vec3<f32> {
    let c = S(S_LCEN).xy;
    let r = S(S_LLIGHT).w;
    let dv = c - p;
    let dist = length(dv);
    if (dist >= r) { return vec3<f32>(0.0); }
    var k = 1.0 - dist / r;
    k = k * k;
    var l = S(S_LLIGHT).rgb * S(S_FRAME).y * k;
    if (S(S_LCEN).z > 0.5 && dist > 0.0) {
        let dir = dv / dist;
        var i = 1.0;
        loop {
            if (i >= dist) { break; }
            let q = vec2<i32>(floor(p + dir * i));
            if (any(q != ipx) && occluder(q.x, q.y)) { l = l * 0.15; break; }
            i += 1.0;
        }
    }
    return l;
}

fn lit(albedo: vec3<f32>, n: vec3<f32>, p: vec2<f32>, ipx: vec2<i32>) -> vec3<f32> {
    let l = S(S_AMB).rgb + S(S_MLC).rgb * max(0.0, dot(n, S(S_MLDIR).xyz)) + lantern_term(p, ipx);
    return albedo * l;
}

// ---------------------------------------------------------------- lake

fn hget(i: i32, j: i32) -> f32 {
    return H[clamp(j, 0, GH - 1) * GW + clamp(i, 0, GW - 1)];
}

fn hs(g: vec2<f32>) -> f32 {
    let f = floor(g);
    let t = g - f;
    let i = i32(f.x);
    let j = i32(f.y);
    return mix(mix(hget(i, j), hget(i + 1, j), t.x), mix(hget(i, j + 1), hget(i + 1, j + 1), t.x), t.y);
}

fn lake_color(ipx: vec2<i32>, p: vec2<f32>) -> vec3<f32> {
    let y0 = S(S_LAKE_FAR).w;
    let y1 = S(S_LAKE_NEAR).w;
    let lp = S(S_LAKE_P);
    let gs = lp.w;
    let depth = (p.y - y0) / (y1 - y0);
    let g = vec2<f32>(p.x * gs - 0.5, (p.y - y0) * gs - 0.5);
    let hx = (hs(g + vec2<f32>(1.0, 0.0)) - hs(g - vec2<f32>(1.0, 0.0))) * gs * 0.5;
    let hy = (hs(g + vec2<f32>(0.0, 1.0)) - hs(g - vec2<f32>(0.0, 1.0))) * gs * 0.5;
    let n = normalize(vec3<f32>(-hx * lp.z, -hy * lp.z, 1.0));
    let base = mix(S(S_LAKE_FAR).rgb, S(S_LAKE_NEAR).rgb, depth);
    let fr = S(S_FRES);
    let F = mix(fr.x, fr.y, depth);

    // Sky reflection (gradient + stars + treeline silhouette) at the mirrored y.
    let ym = clamp(2.0 * y0 - p.y + n.y * 4.0, 0.0, y0 - 0.001);
    let iym = i32(floor(ym));
    var sky = sky_grad(ym) + stars_at(ipx.x, iym);
    if (tree_at(ipx.x, iym)) { sky = S(S_TREEC).rgb; }

    var col = mix(lit(base, n, p, ipx), sky, F);

    // Moon and lantern columns, narrowing linearly to 0 at the near edge.
    let narrow = 1.0 - depth;
    let moon = S(S_MOON);
    if (abs(p.x - (moon.x + n.x * fr.w)) < fr.z * narrow) {
        col += S(S_MOONC).rgb * F * 0.9;
    }
    let lc = S(S_LCOL);
    let lan = S(S_LANT);
    if (abs(p.x - (lan.x + n.x * lc.y)) < lc.x * narrow) {
        col += S(S_LLIGHT).rgb * S(S_FRAME).y * F * 0.9;
    }
    return col;
}

// ---------------------------------------------------------------- main

@compute @workgroup_size(8, 8)
fn shade(@builtin(global_invocation_id) gid: vec3<u32>) {
    if (gid.x >= u32(CW) || gid.y >= u32(CH)) { return; }
    let x = i32(gid.x);
    let y = i32(gid.y);
    let ipx = vec2<i32>(x, y);
    let p = vec2<f32>(f32(x) + 0.5, f32(y) + 0.5);
    let flat_n = vec3<f32>(0.0, 0.0, 1.0);

    var col = vec3<f32>(0.0);
    var dith = false;

    if (p.y < S(S_LAKE_FAR).w) {
        // Sky, stars, moon halo (dithered), then moon disc and treeline (flat).
        col = sky_grad(p.y) + stars_at(x, y);
        dith = true;
        let moon = S(S_MOON);
        let md = length(p - moon.xy);
        if (md < moon.w) {
            let k = 1.0 - md / moon.w;
            col += S(S_HALOC).rgb * S(S_MOONC).w * k * k;
        }
        if (md <= moon.z) { col = S(S_MOONC).rgb; dith = false; }
        if (tree_at(x, y)) { col = S(S_TREEC).rgb; dith = false; }
    } else {
        col = lake_color(ipx, p);
    }

    // Falling drops and splash particles (flat colour, above lake, below dock).
    for (var d = 0u; d < DROP_N; d++) {
        let dr = G[O_DROP + d];
        if (dr.z > 0.5 && x == i32(dr.x) && (y == i32(dr.y) || y == i32(dr.y) + 1)) {
            col = S(S_DROPC).rgb; dith = false;
        }
    }
    for (var i = 0u; i < PART_N; i++) {
        let pr = G[O_PART + i];
        if (pr.z > 0.5 && x == i32(pr.x) && y == i32(pr.y)) {
            col = S(S_SPLASHC).rgb; dith = false;
        }
    }

    // Dock: posts then planks.
    if (post_at(x, y)) {
        col = lit(S(S_POSTC).rgb, flat_n, p, ipx); dith = false;
    }
    if (in_planks(x, y)) {
        let pl = S(S_PLANK);
        let ge = i32(S(S_PLANKC).w);
        var alb = S(S_PLANKC).rgb;
        if (y == i32(pl.z)) { alb = S(S_EDGEC).rgb; }
        if ((x - i32(pl.x)) % ge == ge - 1) { alb = S(S_GAPC).rgb; }
        col = lit(alb, flat_n, p, ipx); dith = false;
    }

    // Lantern: lit body with an emissive 2x3 glass.
    let lan = S(S_LANT);
    let bx0 = i32(lan.x - lan.z * 0.5);
    let by0 = i32(lan.y - lan.w);
    if (x >= bx0 && x < bx0 + i32(lan.z) && y >= by0 && y < i32(lan.y)) {
        let gx0 = bx0 + (i32(lan.z) - 2) / 2;
        let gy0 = by0 + (i32(lan.w) - 3) / 2;
        if (x >= gx0 && x < gx0 + 2 && y >= gy0 && y < gy0 + 3) {
            col = S(S_LGLASS).rgb;
        } else {
            col = lit(S(S_LBODY).rgb, flat_n, p, ipx);
        }
        dith = false;
    }

    // Character (occludes light, lit like the dock).
    let cp = char_pal(x, y);
    if (cp >= 0) {
        col = lit(pal_lin(u32(cp)), flat_n, p, ipx); dith = false;
    }

    var idx = 0u;
    if (dith) { idx = nearest_dither(col, x, y); } else { idx = nearest(col); }

    let rgb = G[O_PAL_RGB + idx];
    let r = u32(rgb.x);
    let gg = u32(rgb.y);
    let b = u32(rgb.z);
    let w0 = r | (gg << 8u) | (b << 16u) | (r << 24u);
    let w1 = gg | (b << 8u) | (r << 16u) | (gg << 24u);
    let w2 = b | (r << 8u) | (gg << 16u) | (b << 24u);
    for (var k = 0; k < 4; k++) {
        let row = y * 4 + k;
        let o = u32(row) * u32(CW * 3) + gid.x * 3u;   // row stride = 270*4*3 bytes = 810 words
        OUT[o] = w0;
        OUT[o + 1u] = w1;
        OUT[o + 2u] = w2;
    }
}
