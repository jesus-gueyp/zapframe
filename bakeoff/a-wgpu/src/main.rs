//! Candidate A: Rust + wgpu (Metal, headless) renderer for the lake-drop scene.
//! Simulation and shading run in WGSL compute shaders; the CPU only does RNG setup
//! and per-frame scalars (star levels, flicker, breath, drop/particle positions).

use serde_json::Value;
use sha2::{Digest, Sha256};
use std::f64::consts::PI;
use std::fs;
use std::io::{BufWriter, Write};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::mpsc;
use std::time::Instant;
use wgpu::util::DeviceExt;

const CW: usize = 270;
const CH: usize = 480;
const SCALE: usize = 4;
const OW: usize = CW * SCALE;
const OH: usize = CH * SCALE;
const FRAME_BYTES: usize = OW * OH * 3;
const FRAMES: usize = 360;
const FPS: f64 = 60.0;
const SUBSTEPS: usize = 4;
const DT: f64 = 1.0 / 240.0;
const SAMPLE_FRAMES: [usize; 7] = [0, 60, 61, 156, 250, 300, 359];

// ------------------------------------------------------------------ uniform layout (vec4 slots)

const O_PAL_LAB: usize = 0;
const O_PAL_RGB: usize = 32;
const O_PAL_LIN: usize = 64;
const O_STARS: usize = 96;
const STAR_N: usize = 60;
const O_TREE: usize = O_STARS + STAR_N; // 156, 23 slots for 90 columns (4 per slot)
const O_CHR: usize = O_TREE + 23; // 179, 38 slots for 150 cells
const O_DROP: usize = O_CHR + 38; // 217
const DROP_N: usize = 3;
const O_PART: usize = O_DROP + DROP_N; // 220
const PART_N: usize = 21;
const O_S: usize = O_PART + PART_N; // 241

// Scalar slots, relative to O_S. Keep in sync with SLOT_NAMES below.
const SLOT_NAMES: [&str; 37] = [
    "FRAME", "SK0", "SK1", "SK2", "MOON", "MOONC", "HALOC", "STARC", "TREEC", "LAKE_FAR",
    "LAKE_NEAR", "LAKE_P", "FRES", "LCOL", "SPLASHC", "DROPC", "PLANK", "PLANKC", "EDGEC",
    "GAPC", "POSTC", "POST0", "POST1", "POST2", "LANT", "LBODY", "LGLASS", "LLIGHT", "LCEN",
    "MLDIR", "MLC", "AMB", "CHAR", "BREATH", "TREEP", "PAD0", "PAD1",
];
const NV: usize = O_S + SLOT_NAMES.len();

fn slot(name: &str) -> usize {
    O_S + SLOT_NAMES.iter().position(|n| *n == name).unwrap_or_else(|| panic!("slot {name}"))
}

fn shader_header(gw: usize, gh: usize, tree_cols: usize) -> String {
    let mut s = String::new();
    let mut c = |n: &str, v: usize| s.push_str(&format!("const {n}: u32 = {v}u;\n"));
    c("NV", NV);
    c("O_PAL_LAB", O_PAL_LAB);
    c("O_PAL_RGB", O_PAL_RGB);
    c("O_PAL_LIN", O_PAL_LIN);
    c("O_STARS", O_STARS);
    c("O_TREE", O_TREE);
    c("O_CHR", O_CHR);
    c("O_DROP", O_DROP);
    c("O_PART", O_PART);
    c("O_S", O_S);
    c("STAR_N", STAR_N);
    c("DROP_N", DROP_N);
    c("PART_N", PART_N);
    for (i, n) in SLOT_NAMES.iter().enumerate() {
        c(&format!("S_{n}"), i);
    }
    s.push_str(&format!("const CW: i32 = {CW};\nconst CH: i32 = {CH};\n"));
    s.push_str(&format!("const GW: i32 = {gw};\nconst GH: i32 = {gh};\n"));
    let _ = tree_cols;
    s
}

// ------------------------------------------------------------------ colour helpers (f64, CPU)

fn hex(s: &str) -> [u8; 3] {
    let s = s.trim_start_matches('#');
    [0, 2, 4].map(|i| u8::from_str_radix(&s[i..i + 2], 16).expect("hex colour"))
}

fn srgb_to_lin(v: u8) -> f64 {
    let c = v as f64 / 255.0;
    if c <= 0.04045 {
        c / 12.92
    } else {
        ((c + 0.055) / 1.055).powf(2.4)
    }
}

fn lin(s: &str) -> [f32; 3] {
    let h = hex(s);
    [srgb_to_lin(h[0]) as f32, srgb_to_lin(h[1]) as f32, srgb_to_lin(h[2]) as f32]
}

fn oklab(c: [f64; 3]) -> [f64; 3] {
    let l = 0.4122214708 * c[0] + 0.5363325363 * c[1] + 0.0514459929 * c[2];
    let m = 0.2119034982 * c[0] + 0.6806995451 * c[1] + 0.1073969566 * c[2];
    let s = 0.0883024619 * c[0] + 0.2817188376 * c[1] + 0.6299787005 * c[2];
    let (l, m, s) = (l.cbrt(), m.cbrt(), s.cbrt());
    [
        0.2104542553 * l + 0.7936177850 * m - 0.0040720468 * s,
        1.9779984951 * l - 2.4285922050 * m + 0.4505937099 * s,
        0.0259040371 * l - 0.7827717662 * m + 0.8086757660 * s,
    ]
}

// ------------------------------------------------------------------ RNG

struct Mulberry32(u32);

impl Mulberry32 {
    fn next(&mut self) -> f64 {
        self.0 = self.0.wrapping_add(0x6D2B79F5);
        let a = self.0;
        let mut t = (a ^ (a >> 15)).wrapping_mul(1 | a);
        t ^= t.wrapping_add((t ^ (t >> 7)).wrapping_mul(61 | t));
        ((t ^ (t >> 14)) as f64) / 4294967296.0
    }
}

// ------------------------------------------------------------------ scene

struct Star {
    x: f64,
    y: f64,
    f: f64,
    phi: f64,
}

struct Drop {
    x: f64,
    y: f64,
    t_impact: f64,
    fall_from: f64,
    fall_time: f64,
    radius: f64,
    strength: f64,
    impact_step: usize,
}

struct Scene {
    j: Value,
    u: Vec<[f32; 4]>, // uniform contents, dynamic slots rewritten each frame
    stars: Vec<Star>,
    drops: Vec<Drop>,
    particle_dirs: Vec<Vec<(f64, f64)>>, // per drop: (vx, vy) per particle
    lake_h_px: f64,
    gw: usize,
    gh: usize,
}

fn f(v: &Value) -> f64 {
    v.as_f64().expect("number")
}

fn v4(c: [f32; 3], w: f32) -> [f32; 4] {
    [c[0], c[1], c[2], w]
}

fn step_index(t: f64) -> usize {
    let x = t * 240.0;
    let r = x.round();
    if (x - r).abs() < 1e-6 { r as usize } else { x.ceil() as usize }
}

impl Scene {
    fn load(path: &Path) -> Scene {
        let j: Value = serde_json::from_str(&fs::read_to_string(path).expect("read scene")).expect("parse scene");
        let mut u = vec![[0f32; 4]; NV];
        let seed = f(&j["seed"]) as u32;

        // Palette.
        let pal: Vec<String> = j["palette"].as_array().unwrap().iter().map(|v| v.as_str().unwrap().to_string()).collect();
        assert_eq!(pal.len(), 32);
        for (i, p) in pal.iter().enumerate() {
            let h = hex(p);
            let l = [srgb_to_lin(h[0]), srgb_to_lin(h[1]), srgb_to_lin(h[2])];
            let lab = oklab(l);
            u[O_PAL_LAB + i] = [lab[0] as f32, lab[1] as f32, lab[2] as f32, 0.0];
            u[O_PAL_RGB + i] = [h[0] as f32, h[1] as f32, h[2] as f32, 0.0];
            u[O_PAL_LIN + i] = [l[0] as f32, l[1] as f32, l[2] as f32, 0.0];
        }

        // Stars first, then the treeline with its own RNG.
        let st = &j["stars"];
        let n_stars = f(&st["count"]) as usize;
        assert_eq!(n_stars, STAR_N);
        let (xr, yr) = (f(&st["x_range"][1]), f(&st["y_range"][1]));
        let (f0, f1) = (f(&st["twinkle_hz_range"][0]), f(&st["twinkle_hz_range"][1]));
        let mut rng = Mulberry32(seed);
        let mut stars = Vec::new();
        for _ in 0..n_stars {
            let x = (rng.next() * xr).floor();
            let y = (rng.next() * yr).floor();
            let fr = f0 + (f1 - f0) * rng.next();
            let phi = rng.next() * 2.0 * PI;
            stars.push(Star { x, y, f: fr, phi });
        }
        let tr = &j["treeline"];
        let seg_w = f(&tr["segment_w"]) as usize;
        let (min_h, max_h) = (f(&tr["min_h"]) as usize, f(&tr["max_h"]) as usize);
        let mut trng = Mulberry32(f(&tr["height_profile_seed"]) as u32);
        let cols = CW.div_ceil(seg_w);
        assert!(cols <= 23 * 4);
        for c in 0..cols {
            let h = min_h + (trng.next() * (max_h - min_h + 1) as f64).floor() as usize;
            u[O_TREE + c / 4][c % 4] = h as f32;
        }

        // Character grid.
        let ch = &j["character"];
        let rows: Vec<&str> = ch["grid"].as_array().unwrap().iter().map(|v| v.as_str().unwrap()).collect();
        let ncols = rows[0].len();
        assert_eq!(rows.len() * ncols, 150);
        for (r, row) in rows.iter().enumerate() {
            for (c, k) in row.chars().enumerate() {
                let v = &ch["legend"][k.to_string()];
                let val = if v.is_null() { -1.0 } else { f(v) as f32 };
                let i = r * ncols + c;
                u[O_CHR + i / 4][i % 4] = val;
            }
        }
        for i in 150..38 * 4 {
            u[O_CHR + i / 4][i % 4] = -1.0;
        }

        // Scalars.
        let sky = &j["sky"]["gradient"];
        for (k, name) in ["SK0", "SK1", "SK2"].iter().enumerate() {
            u[slot(name)] = v4(lin(sky[k]["color"].as_str().unwrap()), f(&sky[k]["y"]) as f32);
        }
        let m = &j["moon"];
        u[slot("MOON")] = [f(&m["x"]) as f32, f(&m["y"]) as f32, f(&m["r"]) as f32, f(&m["halo_r"]) as f32];
        u[slot("MOONC")] = v4(lin(m["color"].as_str().unwrap()), f(&m["halo_strength"]) as f32);
        u[slot("HALOC")] = v4(lin(m["halo_color"].as_str().unwrap()), 0.0);
        u[slot("STARC")] = v4(lin("#e8ecf5"), 0.0);
        u[slot("TREEC")] = v4(lin(tr["color"].as_str().unwrap()), f(&tr["base_y"]) as f32);
        u[slot("TREEP")] = [seg_w as f32, 0.0, 0.0, 0.0];

        let lk = &j["lake"];
        let (y0, y1) = (f(&lk["y0"]), f(&lk["y1"]));
        let sim = &lk["sim"];
        let gs = f(&sim["grid_scale"]);
        u[slot("LAKE_FAR")] = v4(lin(lk["color_far"].as_str().unwrap()), y0 as f32);
        u[slot("LAKE_NEAR")] = v4(lin(lk["color_near"].as_str().unwrap()), y1 as f32);
        u[slot("LAKE_P")] = [f(&sim["squash_far"]) as f32, f(&sim["squash_near"]) as f32, f(&sim["normal_strength"]) as f32, gs as f32];
        let rf = &lk["reflection"];
        u[slot("FRES")] = [
            f(&rf["fresnel_far"]) as f32,
            f(&rf["fresnel_near"]) as f32,
            f(&rf["moon_column_halfwidth_px"]) as f32,
            f(&rf["moon_column_distort_px"]) as f32,
        ];
        u[slot("LCOL")] = [f(&rf["lantern_column_halfwidth_px"]) as f32, f(&rf["lantern_column_distort_px"]) as f32, 0.0, 0.0];
        u[slot("SPLASHC")] = v4(lin(lk["splash"]["color"].as_str().unwrap()), 0.0);
        u[slot("DROPC")] = v4(lin(lk["drop_color"].as_str().unwrap()), 0.0);

        let dk = &j["dock"];
        let pl = &dk["planks"];
        u[slot("PLANK")] = [f(&pl["x0"]) as f32, f(&pl["x1"]) as f32, f(&pl["y0"]) as f32, f(&pl["y1"]) as f32];
        u[slot("PLANKC")] = v4(lin(pl["color"].as_str().unwrap()), f(&pl["gap_every_px"]) as f32);
        u[slot("EDGEC")] = v4(lin(pl["edge_color"].as_str().unwrap()), 0.0);
        u[slot("GAPC")] = v4(lin(pl["gap_color"].as_str().unwrap()), 0.0);
        u[slot("POSTC")] = v4(lin(dk["post_color"].as_str().unwrap()), f(&dk["post_bottom_y"]) as f32);
        for (k, name) in ["POST0", "POST1", "POST2"].iter().enumerate() {
            let p = &dk["posts"][k];
            u[slot(name)] = [f(&p["x"]) as f32, f(&p["w"]) as f32, 0.0, 0.0];
        }

        let ln = &j["lantern"];
        let (lx, ly) = (f(&ln["x"]), f(&ln["y"]));
        let (bw, bh) = (f(&ln["body"]["w"]), f(&ln["body"]["h"]));
        u[slot("LANT")] = [lx as f32, ly as f32, bw as f32, bh as f32];
        u[slot("LBODY")] = v4(lin(ln["body"]["color"].as_str().unwrap()), 0.0);
        u[slot("LGLASS")] = v4(lin(ln["body"]["glass_color"].as_str().unwrap()), 0.0);
        u[slot("LLIGHT")] = v4(lin(ln["light"]["color"].as_str().unwrap()), f(&ln["light"]["radius_px"]) as f32);
        // Glass: inner 2x3 block centred in the body, body bottom edge at y.
        let bx0 = (lx - bw / 2.0).floor();
        let by0 = ly - bh;
        let gcx = bx0 + ((bw as i64 - 2) / 2) as f64 + 1.0;
        let gcy = by0 + ((bh as i64 - 3) / 2) as f64 + 1.5;
        let casts = if ln["casts_shadows"].as_bool().unwrap_or(false) { 1.0 } else { 0.0 };
        u[slot("LCEN")] = [gcx as f32, gcy as f32, casts, 0.0];

        let ml = &j["moonlight"];
        let d = &ml["dir"];
        let (dx, dy, dz) = (f(&d[0]), f(&d[1]), f(&d[2]));
        let dl = (dx * dx + dy * dy + dz * dz).sqrt();
        u[slot("MLDIR")] = [(dx / dl) as f32, (dy / dl) as f32, (dz / dl) as f32, 0.0];
        let s = f(&ml["strength"]) as f32;
        let c = lin(ml["color"].as_str().unwrap());
        u[slot("MLC")] = [c[0] * s, c[1] * s, c[2] * s, 0.0];
        let s = f(&j["ambient"]["strength"]) as f32;
        let c = lin(j["ambient"]["color"].as_str().unwrap());
        u[slot("AMB")] = [c[0] * s, c[1] * s, c[2] * s, 0.0];

        let an = &ch["anchor"];
        u[slot("CHAR")] = [f(&an["x"]) as f32, f(&an["y"]) as f32, ncols as f32, rows.len() as f32];
        let ra = &ch["breath"]["rows_affected"];
        u[slot("BREATH")] = [f(&ra[0]) as f32, f(&ra[1]) as f32, 0.0, 0.0];

        // Stars' static x, y.
        for (i, s) in stars.iter().enumerate() {
            u[O_STARS + i] = [s.x as f32, s.y as f32, 0.0, 0.0];
        }

        // Drops and their splash directions (angles evenly spaced on the upper half circle).
        let sp = &lk["splash"];
        let np = f(&sp["particles"]) as usize;
        assert_eq!(np * DROP_N, PART_N);
        let (s0, s1) = (f(&sp["speed_px_s"][0]), f(&sp["speed_px_s"][1]));
        let mut drops = Vec::new();
        let mut particle_dirs = Vec::new();
        for (di, d) in lk["drops"].as_array().unwrap().iter().enumerate() {
            let t_impact = f(&d["t_impact"]);
            drops.push(Drop {
                x: f(&d["x"]),
                y: f(&d["y"]),
                t_impact,
                fall_from: f(&d["fall_from_y"]),
                fall_time: f(&d["fall_time_s"]),
                radius: f(&d["radius_px"]),
                strength: f(&d["strength"]),
                impact_step: step_index(t_impact),
            });
            let mut r = Mulberry32(seed.wrapping_add(di as u32 + 1));
            let mut dirs = Vec::new();
            for i in 0..np {
                let ang = PI * (i as f64 + 1.0) / (np as f64 + 1.0);
                let speed = s0 + (s1 - s0) * r.next();
                dirs.push((ang.cos() * speed, -ang.sin() * speed));
            }
            particle_dirs.push(dirs);
        }
        assert_eq!(drops.len(), DROP_N);

        Scene { j, u, stars, drops, particle_dirs, lake_h_px: y1 - y0, gw: (CW as f64 * gs) as usize, gh: ((y1 - y0) * gs) as usize }
    }

    /// Fill the per-frame (dynamic) slots for frame n. All scalar maths in f64.
    fn set_frame(&mut self, n: usize) {
        let t = n as f64 / FPS;
        let st = &self.j["stars"];
        let min_level = f(&st["min_level"]);
        for (i, s) in self.stars.iter().enumerate() {
            let l = min_level + (1.0 - min_level) * (0.5 + 0.5 * (2.0 * PI * s.f * t + s.phi).sin());
            self.u[O_STARS + i][2] = l as f32;
        }

        let fl = &self.j["lantern"]["light"];
        let mut k = 1.0;
        for e in fl["flicker"].as_array().unwrap() {
            k += f(&e["amp"]) * (2.0 * PI * f(&e["hz"]) * t + f(&e["phase"])).sin();
        }
        let intensity = f(&fl["intensity"]) * k;

        let br = &self.j["character"]["breath"];
        let shift = (f(&br["amplitude_px"]) * (0.5 - 0.5 * (2.0 * PI * t / f(&br["period_s"])).cos()) + 0.5).floor();
        self.u[slot("FRAME")] = [t as f32, intensity as f32, shift as f32, n as f32];

        let sp = &self.j["lake"]["splash"];
        let (g, life) = (f(&sp["gravity_px_s2"]), f(&sp["life_s"]));
        let np = self.particle_dirs[0].len();
        for (di, d) in self.drops.iter().enumerate() {
            let mut dr = [0f32; 4];
            let t0 = d.t_impact - d.fall_time;
            if t >= t0 && t < d.t_impact {
                let q = (t - t0) / d.fall_time;
                let y = d.fall_from + (d.y - d.fall_from) * q * q;
                dr = [d.x.floor() as f32, y.floor() as f32, 1.0, 0.0];
            }
            self.u[O_DROP + di] = dr;
            for (pi, (vx, vy)) in self.particle_dirs[di].iter().enumerate() {
                let mut p = [0f32; 4];
                let age = t - d.t_impact;
                if age >= 0.0 && age <= life {
                    let y = d.y + vy * age + 0.5 * g * age * age;
                    if y <= d.y {
                        let x = d.x + vx * age;
                        p = [x.floor() as f32, y.floor() as f32, 1.0, 0.0];
                    }
                }
                self.u[O_PART + di * np + pi] = p;
            }
        }
    }
}

// ------------------------------------------------------------------ GPU

fn e(binding: u32, b: &wgpu::Buffer) -> wgpu::BindGroupEntry<'_> {
    wgpu::BindGroupEntry { binding, resource: b.as_entire_binding() }
}

struct Gpu {
    device: wgpu::Device,
    queue: wgpu::Queue,
    step_pl: wgpu::ComputePipeline,
    imp_pl: wgpu::ComputePipeline,
    shade_pl: wgpu::ComputePipeline,
    sim_params: wgpu::Buffer,
    imp_bufs: Vec<wgpu::Buffer>,
    gw: usize,
    gh: usize,
}

impl Gpu {
    fn new(scene: &Scene) -> Gpu {
        let instance = wgpu::Instance::new(wgpu::InstanceDescriptor::new_without_display_handle());
        let adapter = pollster::block_on(instance.request_adapter(&wgpu::RequestAdapterOptions {
            power_preference: wgpu::PowerPreference::HighPerformance,
            ..Default::default()
        }))
        .expect("no adapter");
        eprintln!("adapter: {:?}", adapter.get_info());
        let (device, queue) = pollster::block_on(adapter.request_device(&wgpu::DeviceDescriptor {
            label: Some("a-wgpu"),
            ..Default::default()
        }))
        .expect("device");

        let sim_src = include_str!("sim.wgsl");
        let shade_src = format!("{}\n{}", shader_header(scene.gw, scene.gh, 90), include_str!("shade.wgsl"));
        let sim_mod = device.create_shader_module(wgpu::ShaderModuleDescriptor {
            label: Some("sim"),
            source: wgpu::ShaderSource::Wgsl(sim_src.into()),
        });
        let shade_mod = device.create_shader_module(wgpu::ShaderModuleDescriptor {
            label: Some("shade"),
            source: wgpu::ShaderSource::Wgsl(shade_src.into()),
        });
        let mk = |m: &wgpu::ShaderModule, entry: &str| {
            device.create_compute_pipeline(&wgpu::ComputePipelineDescriptor {
                label: Some(entry),
                layout: None,
                module: m,
                entry_point: Some(entry),
                compilation_options: Default::default(),
                cache: None,
            })
        };
        let step_pl = mk(&sim_mod, "step");
        let imp_pl = mk(&sim_mod, "impulse");
        let shade_pl = mk(&shade_mod, "shade");

        let sim = &scene.j["lake"]["sim"];
        let lk = &scene.j["lake"];
        let gs = f(&sim["grid_scale"]) as f32;
        let p: [f32; 12] = [
            scene.gw as f32, scene.gh as f32, gs, scene.lake_h_px as f32,
            f(&sim["wave_speed_px_s"]) as f32, DT as f32, f(&sim["damping_per_s"]) as f32, 8.0,
            f(&sim["squash_far"]) as f32, f(&sim["squash_near"]) as f32, 0.04, f(&lk["y0"]) as f32,
        ];
        let sim_params = device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
            label: Some("sim params"),
            contents: bytemuck::cast_slice(&p),
            usage: wgpu::BufferUsages::UNIFORM,
        });
        let imp_bufs = scene
            .drops
            .iter()
            .map(|d| {
                let v = [d.x as f32, d.y as f32, d.radius as f32, d.strength as f32];
                device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
                    label: Some("impulse"),
                    contents: bytemuck::cast_slice(&v),
                    usage: wgpu::BufferUsages::UNIFORM,
                })
            })
            .collect();
        Gpu { device, queue, step_pl, imp_pl, shade_pl, sim_params, imp_bufs, gw: scene.gw, gh: scene.gh }
    }
}

/// Where finished raw frames go.
struct Sink {
    hasher: Sha256,
    ffmpeg_in: Option<std::process::ChildStdin>,
    samples: Vec<(usize, Vec<u8>)>,
    keep_samples: bool,
}

impl Sink {
    fn accept(&mut self, n: usize, data: &[u8]) {
        self.hasher.update(data);
        if let Some(w) = self.ffmpeg_in.as_mut() {
            w.write_all(data).expect("write to ffmpeg");
        }
        if self.keep_samples && SAMPLE_FRAMES.contains(&n) {
            self.samples.push((n, data.to_vec()));
        }
    }
}

fn hexs(b: &[u8]) -> String {
    b.iter().map(|x| format!("{x:02x}")).collect()
}

/// Render all 360 frames, streaming each raw RGB24 frame into `sink`.
fn run_pass(gpu: &Gpu, scene: &mut Scene, sink: &mut Sink) {
    let dev = &gpu.device;
    let (gw, gh) = (gpu.gw, gpu.gh);
    let hbytes = (gw * gh * 4) as u64;
    let mk_h = |l: &str| {
        dev.create_buffer(&wgpu::BufferDescriptor {
            label: Some(l),
            size: hbytes,
            usage: wgpu::BufferUsages::STORAGE | wgpu::BufferUsages::COPY_DST,
            mapped_at_creation: false,
        })
    };
    let hb = [mk_h("H0"), mk_h("H1")];
    let zeros = vec![0u8; hbytes as usize];
    gpu.queue.write_buffer(&hb[0], 0, &zeros);
    gpu.queue.write_buffer(&hb[1], 0, &zeros);

    let ubuf = dev.create_buffer(&wgpu::BufferDescriptor {
        label: Some("scene uniform"),
        size: (NV * 16) as u64,
        usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
        mapped_at_creation: false,
    });
    let out = dev.create_buffer(&wgpu::BufferDescriptor {
        label: Some("out"),
        size: FRAME_BYTES as u64,
        usage: wgpu::BufferUsages::STORAGE | wgpu::BufferUsages::COPY_SRC,
        mapped_at_creation: false,
    });
    let staging: Vec<wgpu::Buffer> = (0..2)
        .map(|_| {
            dev.create_buffer(&wgpu::BufferDescriptor {
                label: Some("staging"),
                size: FRAME_BYTES as u64,
                usage: wgpu::BufferUsages::MAP_READ | wgpu::BufferUsages::COPY_DST,
                mapped_at_creation: false,
            })
        })
        .collect();

    let step_l = gpu.step_pl.get_bind_group_layout(0);
    let imp_l = gpu.imp_pl.get_bind_group_layout(0);
    let shade_l = gpu.shade_pl.get_bind_group_layout(0);
    // step_bg[k]: reads hb[k] (H at t), updates hb[1-k] (H at t-dt -> t+dt).
    let step_bg: Vec<wgpu::BindGroup> = (0..2)
        .map(|k| {
            dev.create_bind_group(&wgpu::BindGroupDescriptor {
                label: Some("step"),
                layout: &step_l,
                entries: &[e(0, &gpu.sim_params), e(1, &hb[k]), e(2, &hb[1 - k])],
            })
        })
        .collect();
    let imp_bg: Vec<wgpu::BindGroup> = gpu
        .imp_bufs
        .iter()
        .map(|b| {
            dev.create_bind_group(&wgpu::BindGroupDescriptor {
                label: Some("impulse"),
                layout: &imp_l,
                entries: &[e(0, &gpu.sim_params), e(3, b), e(4, &hb[0]), e(5, &hb[1])],
            })
        })
        .collect();
    let shade_bg: Vec<wgpu::BindGroup> = (0..2)
        .map(|k| {
            dev.create_bind_group(&wgpu::BindGroupDescriptor {
                label: Some("shade"),
                layout: &shade_l,
                entries: &[e(0, &ubuf), e(1, &hb[k]), e(2, &out)],
            })
        })
        .collect();

    let (gx, gy) = (gw.div_ceil(8) as u32, gh.div_ceil(8) as u32);
    let mut cur = 0usize;
    let mut pending: Vec<Option<(mpsc::Receiver<()>, wgpu::SubmissionIndex)>> = vec![None, None];

    let consume = |n: usize, pending: &mut Vec<Option<(mpsc::Receiver<()>, wgpu::SubmissionIndex)>>, sink: &mut Sink| {
        let (rx, idx) = pending[n % 2].take().expect("pending frame");
        gpu.device
            .poll(wgpu::PollType::Wait { submission_index: Some(idx), timeout: None })
            .expect("poll");
        rx.recv().expect("map callback");
        {
            let view = staging[n % 2].slice(..).get_mapped_range().expect("mapped range");
            sink.accept(n, &view);
        }
        staging[n % 2].unmap();
    };

    for n in 0..FRAMES {
        scene.set_frame(n);
        gpu.queue.write_buffer(&ubuf, 0, bytemuck::cast_slice(&scene.u));
        let mut enc = dev.create_command_encoder(&Default::default());

        // Impacts landing exactly on this frame's state, then render it.
        for (di, d) in scene.drops.iter().enumerate() {
            if d.impact_step == n * SUBSTEPS {
                let mut pass = enc.begin_compute_pass(&Default::default());
                pass.set_pipeline(&gpu.imp_pl);
                pass.set_bind_group(0, &imp_bg[di], &[]);
                pass.dispatch_workgroups(gx, gy, 1);
            }
        }
        {
            let mut pass = enc.begin_compute_pass(&Default::default());
            pass.set_pipeline(&gpu.shade_pl);
            pass.set_bind_group(0, &shade_bg[cur], &[]);
            pass.dispatch_workgroups((CW as u32).div_ceil(8), (CH as u32).div_ceil(8), 1);
        }
        enc.copy_buffer_to_buffer(&out, 0, &staging[n % 2], 0, FRAME_BYTES as u64);

        // Advance 4 leapfrog substeps (impacts between substeps are applied in order).
        if n + 1 < FRAMES {
            for k in 0..SUBSTEPS {
                if k > 0 {
                    for (di, d) in scene.drops.iter().enumerate() {
                        if d.impact_step == n * SUBSTEPS + k {
                            let mut pass = enc.begin_compute_pass(&Default::default());
                            pass.set_pipeline(&gpu.imp_pl);
                            pass.set_bind_group(0, &imp_bg[di], &[]);
                            pass.dispatch_workgroups(gx, gy, 1);
                        }
                    }
                }
                let mut pass = enc.begin_compute_pass(&Default::default());
                pass.set_pipeline(&gpu.step_pl);
                pass.set_bind_group(0, &step_bg[cur], &[]);
                pass.dispatch_workgroups(gx, gy, 1);
                drop(pass);
                cur = 1 - cur;
            }
        }
        let idx = gpu.queue.submit([enc.finish()]);
        let (tx, rx) = mpsc::channel();
        staging[n % 2].slice(..).map_async(wgpu::MapMode::Read, move |r| {
            r.expect("map");
            tx.send(()).unwrap();
        });
        pending[n % 2] = Some((rx, idx));
        // Consume the previous frame while the GPU works on this one.
        if n > 0 {
            consume(n - 1, &mut pending, sink);
        }
    }
    consume(FRAMES - 1, &mut pending, sink);
}

// ------------------------------------------------------------------ main

fn write_png(path: &Path, data: &[u8]) {
    let file = fs::File::create(path).expect("create png");
    let mut enc = png::Encoder::new(BufWriter::new(file), OW as u32, OH as u32);
    enc.set_color(png::ColorType::Rgb);
    enc.set_depth(png::BitDepth::Eight);
    // No row filter keeps the file simple to verify; deflate handles the 4x runs.
    enc.set_filter(png::Filter::NoFilter);
    enc.write_header().expect("png header").write_image_data(data).expect("png data");
}

fn max_rss_mb() -> f64 {
    // macOS reports ru_maxrss in bytes. Sum of this process and its children's largest
    // peak: an upper bound of the concurrent peak of the whole run.
    let get = |who| unsafe {
        let mut ru: libc::rusage = std::mem::zeroed();
        libc::getrusage(who, &mut ru);
        ru.ru_maxrss as f64
    };
    (get(libc::RUSAGE_SELF) + get(libc::RUSAGE_CHILDREN)) / (1024.0 * 1024.0)
}

fn main() {
    let args: Vec<String> = std::env::args().collect();
    let scene_path = PathBuf::from(args.get(1).map(String::as_str).unwrap_or("../scene/lake-drop.json"));
    let out_dir = PathBuf::from(args.get(2).map(String::as_str).unwrap_or("../out/a-wgpu"));
    fs::create_dir_all(out_dir.join("frames")).expect("mkdir out");

    let t_all = Instant::now();
    let mut scene = Scene::load(&scene_path);
    let gpu = Gpu::new(&scene);

    // Pass 1: the real export, raw frames piped into ffmpeg.
    let clip = out_dir.join("clip.mp4");
    let t_enc = Instant::now();
    let mut ff = Command::new("ffmpeg")
        .args(["-y", "-loglevel", "error", "-f", "rawvideo", "-pix_fmt", "rgb24", "-s", "1080x1920", "-r", "60", "-i", "-"])
        .args(["-vf", "scale=out_color_matrix=bt709:out_range=tv:flags=accurate_rnd+full_chroma_int"])
        .args(["-c:v", "libx264", "-profile:v", "high", "-pix_fmt", "yuv420p", "-crf", "14", "-preset", "slow"])
        .args(["-colorspace", "bt709", "-color_primaries", "bt709", "-color_trc", "bt709", "-color_range", "tv"])
        .args(["-movflags", "+faststart", "-an"])
        .arg(&clip)
        .stdin(Stdio::piped())
        .spawn()
        .expect("spawn ffmpeg");
    let mut sink = Sink { hasher: Sha256::new(), ffmpeg_in: ff.stdin.take(), samples: Vec::new(), keep_samples: true };
    run_pass(&gpu, &mut scene, &mut sink);
    drop(sink.ffmpeg_in.take());
    let status = ff.wait().expect("ffmpeg wait");
    assert!(status.success(), "ffmpeg failed");
    let encode_s = t_enc.elapsed().as_secs_f64();
    let total_s = t_all.elapsed().as_secs_f64();
    let hash = hexs(&sink.hasher.finalize_reset());

    for (n, data) in &sink.samples {
        write_png(&out_dir.join("frames").join(format!("f{n}.png")), data);
    }
    fs::write(out_dir.join("frames.sha256"), format!("{hash}\n")).expect("write sha");

    // Pass 2: render-only (no ffmpeg), measures raw frame production time and
    // cross-checks determinism inside the process.
    let t_render = Instant::now();
    let mut sink2 = Sink { hasher: Sha256::new(), ffmpeg_in: None, samples: Vec::new(), keep_samples: false };
    run_pass(&gpu, &mut scene, &mut sink2);
    let render_s = t_render.elapsed().as_secs_f64();
    let hash2 = hexs(&sink2.hasher.finalize());
    assert_eq!(hash, hash2, "in-process determinism check failed");

    let timing = format!(
        "{{\"render_s\": {render_s:.3}, \"encode_s\": {encode_s:.3}, \"total_s\": {total_s:.3}, \"max_rss_mb\": {:.1}}}\n",
        max_rss_mb()
    );
    fs::write(out_dir.join("timing.json"), &timing).expect("write timing");
    println!("frames.sha256 {hash}");
    print!("timing.json {timing}");
}
