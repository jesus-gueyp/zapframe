// Flat scene renderer: pal_init (once), compose -> quantize -> upscale (every frame).
//
// D   : static scene data (u32 words, floats bit-cast). Layout is written by scene_data.rs.
// DYN : per-frame data (breath shifts, star levels), written by the CPU every frame.

@group(0) @binding(0) var<storage, read> D: array<u32>;
@group(0) @binding(1) var<storage, read> DYN: array<u32>;
@group(0) @binding(2) var<storage, read_write> PLAB: array<vec4<f32>>;
@group(0) @binding(3) var<storage, read_write> HDR: array<vec4<f32>>;
@group(0) @binding(4) var<storage, read_write> IDX: array<u32>;
@group(0) @binding(5) var<storage, read_write> OUT: array<u32>;

const NONE: u32 = 0xFFFFFFFFu;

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

const BAYER4 = array<f32, 16>(0.0, 8.0, 2.0, 10.0, 12.0, 4.0, 14.0, 6.0, 3.0, 11.0, 1.0, 9.0, 15.0, 7.0, 13.0, 5.0);

// Pick between the two nearest palette colours with a Bayer-4 threshold (SEMANTICS.md).
fn nearest_dither(col: vec3<f32>, x: u32, y: u32) -> u32 {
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
    return select(a, c, t + b * 0.5 > 0.5);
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
fn compose(@builtin(global_invocation_id) gid: vec3<u32>) {
    let w = D[0];
    let h = D[1];
    if (gid.x >= w || gid.y >= h) { return; }
    let px = i32(gid.x);
    let py = i32(gid.y);
    let fx = f32(px) + 0.5;
    let fy = f32(py) + 0.5;
    let rx = f32(px);
    let ry = f32(py);
    var col = vec3<f32>(0.0);
    var dith = 0.0;
    for (var i = 0u; i < D[4]; i++) {
        let b = D[5] + i * 16u;
        switch D[b] {
            case 0u: { // sky_gradient
                if (ry >= fw(b + 1u) && ry < fw(b + 2u)) {
                    col = sky_color(b, fy);
                    dith = select(0.0, 1.0, D[b + 5u] == 1u);
                }
            }
            case 1u: { // stars (additive, 1 px)
                let cnt = D[b + 1u];
                let so = D[b + 2u];
                for (var j = 0u; j < cnt; j++) {
                    if (D[so + j * 4u] == gid.x && D[so + j * 4u + 1u] == gid.y) {
                        col += rgb3(b + 3u) * bitcast<f32>(DYN[D[b + 6u] + j]);
                        dith = 0.0; // only the sky is dithered
                    }
                }
            }
            case 2u: { // disc + additive halo
                let d = length(vec2<f32>(fx - fw(b + 1u), fy - fw(b + 2u)));
                let hr = fw(b + 7u);
                if (hr > 0.0 && d < hr) {
                    let k = 1.0 - d / hr;
                    col += rgb3(b + 8u) * (fw(b + 11u) * k * k);
                    if (fw(b + 11u) > 0.0) { dith = 0.0; } // only the sky is dithered
                }
                if (d <= fw(b + 3u)) { col = rgb3(b + 4u); dith = 0.0; }
            }
            case 3u: { // silhouette
                let ci = u32(px) / D[b + 2u];
                if (ci < D[b + 4u]) {
                    let hh = f32(D[D[b + 3u] + ci]);
                    let base = fw(b + 1u);
                    if (ry >= base - hh && ry < base) { col = rgb3(b + 5u); dith = 0.0; }
                }
            }
            case 4u: { // water, flat vertical gradient
                let y0 = fw(b + 1u);
                let y1 = fw(b + 2u);
                if (ry >= y0 && ry < y1) {
                    let t = clamp((fy - y0) / max(y1 - y0, 1e-6), 0.0, 1.0);
                    col = mix(rgb3(b + 3u), rgb3(b + 6u), t);
                    dith = 0.0;
                }
            }
            case 5u: { // rect
                let x0 = fw(b + 1u);
                let y0 = fw(b + 2u);
                if (rx >= x0 && rx < fw(b + 3u) && ry >= y0 && ry < fw(b + 4u)) {
                    var c = rgb3(b + 5u);
                    if (D[b + 8u] == 1u && ry < y0 + 1.0) { c = rgb3(b + 9u); }
                    let every = D[b + 12u];
                    if (every > 0u) {
                        let dx = px - i32(ceil(x0));
                        if (dx >= 0 && (u32(dx) + 1u) % every == 0u) { c = rgb3(b + 13u); }
                    }
                    col = c;
                    dith = 0.0;
                }
            }
            case 6u: { // sprite_instance with breath
                let sw = i32(D[b + 3u]);
                let sh = i32(D[b + 4u]);
                let gx = px - bitcast<i32>(D[b + 1u]);
                if (gx >= 0 && gx < sw) {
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
                    if (src >= 0 && src < sh) {
                        let v = D[D[b + 5u] + u32(src * sw + gx)];
                        if (v != NONE) { col = pal_lin(v); dith = 0.0; }
                    }
                }
            }
            default: {}
        }
    }
    HDR[gid.y * w + gid.x] = vec4<f32>(col, dith);
}

@compute @workgroup_size(8, 8)
fn quantize(@builtin(global_invocation_id) gid: vec3<u32>) {
    let w = D[0];
    if (gid.x >= w || gid.y >= D[1]) { return; }
    let i = gid.y * w + gid.x;
    let c = HDR[i];
    if (c.w > 0.5) {
        IDX[i] = nearest_dither(c.rgb, gid.x, gid.y);
    } else {
        IDX[i] = nearest(c.rgb);
    }
}

@compute @workgroup_size(8, 8)
fn upscale(@builtin(global_invocation_id) gid: vec3<u32>) {
    let s = D[2];
    let ow = D[0] * s;
    if (gid.x >= ow || gid.y >= D[1] * s) { return; }
    let idx = IDX[(gid.y / s) * D[0] + gid.x / s];
    OUT[gid.y * ow + gid.x] = D[D[6] + idx * 4u + 3u];
}
