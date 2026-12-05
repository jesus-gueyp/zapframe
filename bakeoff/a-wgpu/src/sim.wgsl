// Wave-equation leapfrog + drop impulse. Bindings are distinct per entry point
// because naga rejects two globals sharing one (group, binding) in a module.

@group(0) @binding(0) var<uniform> P: array<vec4<f32>, 3>;   // sim params
@group(0) @binding(1) var<storage, read> hc: array<f32>;      // H at t
@group(0) @binding(2) var<storage, read_write> ho: array<f32>; // H at t-dt in, H at t+dt out
@group(0) @binding(3) var<uniform> IMP: vec4<f32>;           // x, y, radius_px, strength
@group(0) @binding(4) var<storage, read_write> h0: array<f32>;
@group(0) @binding(5) var<storage, read_write> h1: array<f32>;

// P[0] = (gw, gh, grid_scale, lake_height_px)
// P[1] = (c, dt, damping_per_s, edge_cells)
// P[2] = (squash_far, squash_near, edge_k, lake_y0)

fn squash(y_local_px: f32) -> f32 {
    let depth = y_local_px / P[0].w;
    return mix(P[2].x, P[2].y, depth);
}

@compute @workgroup_size(8, 8)
fn step(@builtin(global_invocation_id) gid: vec3<u32>) {
    let gw = i32(P[0].x);
    let gh = i32(P[0].y);
    let x = i32(gid.x);
    let y = i32(gid.y);
    if (x >= gw || y >= gh) { return; }
    let gs = P[0].z;
    let i = y * gw + x;
    let c = hc[i];
    // Neumann (clamped) neighbours: reflective boundary.
    let xl = max(x - 1, 0);
    let xr = min(x + 1, gw - 1);
    let yu = max(y - 1, 0);
    let yd = min(y + 1, gh - 1);
    let lap_x = hc[y * gw + xl] + hc[y * gw + xr] - 2.0 * c;
    let lap_y = hc[yu * gw + x] + hc[yd * gw + x] - 2.0 * c;
    let s = squash((f32(y) + 0.5) / gs);
    let cc = P[1].x;
    let dt = P[1].y;
    let lap = cc * cc * gs * gs * (lap_x + s * s * lap_y);
    let g = P[1].z * dt;
    var nv = (2.0 * c - ho[i] * (1.0 - g) + dt * dt * lap) / (1.0 + g);
    // Extra damping in a thin band along the border (boundary is reflective AND damped).
    let d = f32(min(min(x, gw - 1 - x), min(y, gh - 1 - y)));
    if (d < P[1].w) {
        let k = (P[1].w - d) / P[1].w;
        nv = nv * (1.0 - P[2].z * k * k);
    }
    ho[i] = nv;
}

@compute @workgroup_size(8, 8)
fn impulse(@builtin(global_invocation_id) gid: vec3<u32>) {
    let gw = i32(P[0].x);
    let gh = i32(P[0].y);
    let x = i32(gid.x);
    let y = i32(gid.y);
    if (x >= gw || y >= gh) { return; }
    let gs = P[0].z;
    let ly = (f32(y) + 0.5) / gs;            // lake-local y in px
    let dx = (f32(x) + 0.5) / gs - IMP.x;
    let dy = ly + P[2].w - IMP.y;
    let s = squash(ly);
    let r = IMP.z;
    let v = -IMP.w * exp(-(dx * dx + (dy / s) * (dy / s)) / (r * r));
    let i = y * gw + x;
    // Added to both time levels so the impact starts at rest (zero velocity).
    h0[i] = h0[i] + v;
    h1[i] = h1[i] + v;
}
