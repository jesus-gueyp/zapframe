//! Headless GPU renderer (wgpu): turns a scene into 1080x1920 RGBA8 frames.
//!
//! Layers render flat unless the scene has lights: then lit rects, sprites and water are shaded per
//! pixel (ambient, directional and point lights with flicker, cast shadows, bevel normals, rim
//! light) and `atmosphere` fades deep layers, all in linear light before palette quantization. The
//! water of a lit scene runs a damped 2D wave simulation on a grid finer than the pixels; its height
//! gradient is the surface normal. The lake mirrors the sky, stars, moon and treeline by Fresnel (read
//! at the ripple-displaced mirrored pixel), adds broken light columns for the moon and the lantern and
//! draws ballistic splash particles; see `docs/scene-semantics.md`. The CPU precomputes the RNG-driven data (stars, silhouette
//! heights, sprite atlas and normals, light records); the GPU runs `occlude` (only with shadow
//! casters), `compose` (layers per internal pixel), `blend` (only in the crossfade window of a
//! looping clip), `quantize` (nearest palette colour in OKLab, Bayer-4 dither on the sky) and
//! `upscale` (nearest neighbour to the output size). Readback is pipelined over several staging
//! buffers.
//!
//! Particles (embers, sparks, rain, snow) are closed forms of time rasterised on the CPU each frame;
//! fire and smoke (stable fluids, optionally driving a point light's intensity through the heat of
//! the flame's lower region, read on the GPU the same frame) and cloth (3D Verlet) are GPU
//! simulations. Water, fire and cloth share one `SIM` storage buffer, so the whole renderer needs
//! 8 storage buffers per shader stage, the WebGPU default; see `fx.rs` and `fx.wgsl`.
//!
//! Frames are stateful: the simulations carry their state from frame to frame. `render_all`
//! steps forward; `render_frame(n)` steps ahead when `n` is in front of the simulation and replays
//! from the start (prewarm included) when it is behind. With `canvas.loop` the simulation prewarms
//! over one period before frame 0 and the last frames crossfade toward the prewarm frames. The same
//! scene and frame give identical bytes on the same machine, whatever the call order.
//!
//! QA (`render_all_qa`, `render_range_hdr`): the linear colour each frame was quantised from is
//! copied into the same staging buffer after the frame and read back with it, so `QaMeter` can
//! measure flicker in static regions and the loop seam on the CPU (see `qa.rs`). No extra storage
//! binding is used.

mod fx;
mod glass;
mod qa;
mod scene_data;

pub use glass::GlassShape;
pub use qa::{
    FLICKER_MAX, FLICKER_STATIC_TOLERANCE, FlickerQa, LOOP_SEAM_MAX, LoopSeamQa, Qa, QaMeter,
};
use scene_data::SceneData;
use scene_data::SimPlan;
use serde::Serialize;
use std::collections::VecDeque;
use std::ops::Range;
use std::sync::mpsc;
use wgpu::util::DeviceExt;
use zf_core::Issue;
use zf_scene::Scene;

/// Output frame size in pixels.
pub const OUT_W: u32 = 1080;
pub const OUT_H: u32 = 1920;
/// Bytes of one RGBA8 output frame.
pub const FRAME_BYTES: usize = (OUT_W as usize) * (OUT_H as usize) * 4;

/// The water beads and sliding drops of the `glass` layer `id` at time `t` seconds, in internal
/// pixels, beads first: what the renderer lenses at that instant (see `GlassShape`). `None` when the
/// scene has no such layer. The scene must have passed `zf_scene::validate`.
pub fn glass_shapes(scene: &Scene, id: &str, t: f64) -> Option<Vec<GlassShape>> {
    SceneData::build(scene).glass_shapes(id, t)
}

/// Mean absolute RGB difference between two RGBA8 frames, from 0 (identical) to 1. It samples every
/// 4th pixel in x and y: frames are nearest-upscaled by at least 2, so this keeps the cost of a
/// full-clip analysis low without hiding any change a viewer could see.
pub fn frame_change(a: &[u8], b: &[u8]) -> f32 {
    let (w, h) = (OUT_W as usize, OUT_H as usize);
    assert!(
        a.len() == FRAME_BYTES && b.len() == FRAME_BYTES,
        "frames are 1080x1920 RGBA8"
    );
    let (mut sum, mut count) = (0u64, 0u64);
    for y in (0..h).step_by(4) {
        for x in (0..w).step_by(4) {
            let i = (y * w + x) * 4;
            for c in 0..3 {
                sum += u64::from(a[i + c].abs_diff(b[i + c]));
            }
            count += 3;
        }
    }
    sum as f32 / (count as f32 * 255.0)
}

/// How hard a clip's loop point jumps compared with the step just before it: the change from
/// `last` to `first` divided by the change from `prev_of_last` to `last`. A seamless loop is about
/// 1 or less; a hard cut is much larger. Two identical frames before the seam count as a step of
/// 1e-9 so a jump after a still gives a huge ratio instead of NaN.
pub fn loop_seam(first: &[u8], last: &[u8], prev_of_last: &[u8]) -> f32 {
    frame_change(last, first) / frame_change(prev_of_last, last).max(1e-9)
}

/// Whether each binding of the shared bind group (see `render.wgsl`) is read-only. Every binding is
/// a storage buffer; the WebGPU default allows 8 per shader stage, which is what this uses.
const BINDINGS: [bool; 8] = [true, true, false, false, false, false, false, true];
/// Storage buffers per shader stage the renderer needs.
pub const STORAGE_BUFFERS: u32 = BINDINGS.len() as u32;
/// Jacobi pressure iterations of a fire step, and Jacobi constraint relaxations per cloth
/// sub-step; both even, so the result ends in the buffer the next kernel reads.
const PRESSURE_ITERATIONS: u32 = 16;
const CLOTH_RELAXATIONS: u32 = 8;
/// Stack of the thread that sets the GPU up (see `Renderer::new`).
const GPU_SETUP_STACK: usize = 64 << 20;
/// Simulation passes of consecutive frames recorded into one command buffer while stepping ahead.
const ADVANCE_CHUNK: i64 = 32;

/// Staging buffers used to pipeline readback; at most `STAGING - 1` frames are in flight.
const STAGING: usize = 3;

/// Which GPU adapter rendered the frames.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct AdapterReport {
    pub name: String,
    pub backend: String,
    pub software: bool,
}

/// Receiver of rendered frames: frame number and RGBA8 bytes.
type FrameSink<'a> = dyn FnMut(u32, &[u8]) -> Result<(), Issue> + 'a;
/// Receiver of rendered frames with their pre-quantisation linear colour: frame number, RGBA8
/// bytes and 4 floats (RGB, then the dither flag) per internal pixel, row by row.
pub type HdrSink<'a> = dyn FnMut(u32, &[u8], &[f32]) -> Result<(), Issue> + 'a;

type MapResult = Result<(), wgpu::BufferAsyncError>;

struct Pending {
    slot: usize,
    n: u32,
    /// Bytes mapped: the frame, plus the linear colour when it was read back too.
    len: u64,
    rx: mpsc::Receiver<MapResult>,
    submission: Option<wgpu::SubmissionIndex>,
}

pub struct Renderer {
    data: SceneData,
    adapter: AdapterReport,
    device: wgpu::Device,
    queue: wgpu::Queue,
    gpu: Gpu,
    dyn_words: Vec<u32>,
    /// Whether the simulation has been reset and prewarmed since the last replay was needed.
    started: bool,
    /// Next frame the simulation is positioned for: frames before it have been stepped past.
    next: u32,
}

impl Renderer {
    /// Validate the scene, pick an adapter and build every GPU resource.
    pub fn new(scene: &Scene) -> Result<Self, Vec<Issue>> {
        // Clips shorter than the CLI's 5 s minimum render fine, so that one rule is not enforced here.
        if let Err(issues) = zf_scene::validate(scene) {
            let issues: Vec<Issue> = issues
                .into_iter()
                .filter(|i| i.code != "scene.canvas.duration_s")
                .collect();
            if !issues.is_empty() {
                return Err(issues);
            }
        }
        let data = SceneData::build(scene);
        if data.width * data.scale != OUT_W || data.height * data.scale != OUT_H {
            return Err(vec![Issue::new(
                "render.canvas",
                "/canvas",
                "internal size times scale is not 1080x1920",
                "Use internal 270x480 with scale 4, 360x640 with scale 3 or 540x960 with scale 2.",
            )]);
        }
        // Software adapters (lavapipe) compile shaders with LLVM on the calling thread, and the
        // renderer's kernels are big: do the GPU setup on a thread with a roomy stack so test and
        // application threads with the default 2 MiB never overflow it.
        // Opening devices and compiling pipelines concurrently crashed lavapipe (SIGSEGV inside
        // libvulkan_lvp on CI), so GPU setup is serialised process-wide. Rendering stays parallel.
        static GPU_SETUP: std::sync::Mutex<()> = std::sync::Mutex::new(());
        let _setup = GPU_SETUP
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        std::thread::scope(|s| {
            std::thread::Builder::new()
                .name("zf-gpu-setup".into())
                .stack_size(GPU_SETUP_STACK)
                .spawn_scoped(s, move || Self::open(data))
                .map_err(|e| {
                    vec![device_issue(format!(
                        "cannot start the GPU setup thread: {e}"
                    ))]
                })?
                .join()
                .map_err(|_| vec![device_issue("GPU setup panicked".into())])?
        })
    }

    /// Pick an adapter, open the device and build every GPU resource for `data`.
    fn open(data: SceneData) -> Result<Self, Vec<Issue>> {
        let (adapter, report) = pick_adapter()?;
        let required_limits = device_limits(&adapter, &report, &data)?;
        let (device, queue) = pollster::block_on(adapter.request_device(&wgpu::DeviceDescriptor {
            label: Some("zapframe"),
            required_limits,
            ..Default::default()
        }))
        .map_err(|e| {
            vec![device_issue(format!(
                "cannot open the GPU device on {}: {e}",
                report.name
            ))]
        })?;

        let scope = device.push_error_scope(wgpu::ErrorFilter::Validation);
        let built = build_gpu(&device, &data);
        if let Some(err) = pollster::block_on(scope.pop()) {
            return Err(vec![device_issue(format!(
                "GPU setup failed on {}: {err}",
                report.name
            ))]);
        }

        let r = Self {
            data,
            adapter: report,
            device,
            queue,
            gpu: built,
            dyn_words: Vec::new(),
            started: false,
            next: 0,
        };
        r.init_palette()?;
        Ok(r)
    }

    pub fn adapter(&self) -> AdapterReport {
        self.adapter.clone()
    }

    /// Storage buffers per shader stage the GPU device was created to allow: never more than the
    /// WebGPU default of 8, so software adapters (lavapipe, WARP) work.
    pub fn storage_buffers_required(&self) -> u32 {
        self.device.limits().max_storage_buffers_per_shader_stage
    }

    /// Number of frames: `round(duration_s * fps)`.
    pub fn frame_count(&self) -> u32 {
        self.data.frames
    }

    /// Render every frame in order; each frame is RGBA8 1080x1920. Readback is pipelined: the
    /// sink receives frame `n` while the GPU already works on the following ones.
    pub fn render_all(&mut self, sink: &mut FrameSink<'_>) -> Result<(), Vec<Issue>> {
        self.render_range(0..self.data.frames, false, &mut |n, rgba, _| sink(n, rgba))
    }

    /// Like `render_all`, also measuring the render's QA (flicker, and the loop seam when the scene
    /// loops) from every frame's pre-quantisation colour; see `QaMeter`.
    pub fn render_all_qa(&mut self, sink: &mut FrameSink<'_>) -> Result<Qa, Vec<Issue>> {
        let mut meter = self.qa_meter();
        self.render_range(0..self.data.frames, true, &mut |n, rgba, hdr| {
            meter.push(rgba, hdr);
            sink(n, rgba)
        })?;
        Ok(meter.finish(self.data.looped))
    }

    /// Render frames `frames` in order, handing each one to `sink` with its pre-quantisation
    /// linear colour (read back from the GPU only on this path).
    pub fn render_range_hdr(
        &mut self,
        frames: Range<u32>,
        sink: &mut HdrSink<'_>,
    ) -> Result<(), Vec<Issue>> {
        if frames.start > frames.end || frames.end > self.data.frames {
            return Err(vec![Issue::new(
                "render.frame_range",
                "",
                format!(
                    "frames {}..{} are out of range 0..{}",
                    frames.start, frames.end, self.data.frames
                ),
                "Ask for frames below the scene's frame count.",
            )]);
        }
        self.render_range(frames, true, sink)
    }

    /// Render frames `frames` in order (RGBA8 1080x1920, pipelined readback, no QA), positioning
    /// the simulation at `frames.start` first. Used by drafts of a time window.
    pub fn render_frames(
        &mut self,
        frames: Range<u32>,
        sink: &mut FrameSink<'_>,
    ) -> Result<(), Vec<Issue>> {
        if frames.is_empty() || frames.end > self.data.frames {
            return Err(vec![Issue::new(
                "render.frame_range",
                "",
                format!(
                    "frames {}..{} are not a non-empty range in 0..{}",
                    frames.start, frames.end, self.data.frames
                ),
                "Ask for frames below the scene's frame count.",
            )]);
        }
        self.render_range(frames, false, &mut |n, rgba, _| sink(n, rgba))
    }

    /// A QA meter sized for this scene's frames.
    pub fn qa_meter(&self) -> QaMeter {
        QaMeter::new(self.data.width, self.data.height, self.data.scale)
    }

    /// Whether the scene loops (`canvas.loop`).
    pub fn looped(&self) -> bool {
        self.data.looped
    }

    /// Internal render throughput over `frames` in frames per second: every frame composed,
    /// quantised, upscaled and read back, with no sink work and no encode. The simulation is
    /// positioned (prewarm included) before the clock starts.
    pub fn internal_fps(&mut self, frames: Range<u32>) -> Result<f64, Vec<Issue>> {
        if frames.is_empty() || frames.end > self.data.frames {
            return Err(vec![Issue::new(
                "render.frame_range",
                "",
                format!(
                    "frames {}..{} are not a non-empty range in 0..{}",
                    frames.start, frames.end, self.data.frames
                ),
                "Ask for frames below the scene's frame count.",
            )]);
        }
        let count = frames.len();
        self.seek(frames.start);
        self.device
            .poll(wgpu::PollType::Wait {
                submission_index: None,
                timeout: None,
            })
            .map_err(|e| vec![readback_issue(format!("GPU wait failed: {e}"))])?;
        let start = std::time::Instant::now();
        self.render_range(frames, false, &mut |_, _, _| Ok(()))?;
        Ok(count as f64 / start.elapsed().as_secs_f64().max(1e-9))
    }

    /// Render `frames` in order with pipelined readback, optionally reading back the linear colour.
    fn render_range(
        &mut self,
        frames: Range<u32>,
        hdr: bool,
        sink: &mut HdrSink<'_>,
    ) -> Result<(), Vec<Issue>> {
        self.seek(frames.start);
        let mut pending: VecDeque<Pending> = VecDeque::new();
        for n in frames {
            let p = self.submit(n, n as usize % STAGING, hdr);
            pending.push_back(p);
            // Keep a staging slot free for the next frame.
            while pending.len() > STAGING - 1 {
                let p = pending.pop_front().expect("non-empty");
                if let Err(e) = self.finish(p, sink) {
                    self.drain(pending);
                    return Err(vec![e]);
                }
            }
        }
        while let Some(p) = pending.pop_front() {
            if let Err(e) = self.finish(p, sink) {
                self.drain(pending);
                return Err(vec![e]);
            }
        }
        Ok(())
    }

    /// Render frame `n` into `out`, which must hold exactly `FRAME_BYTES` bytes.
    pub fn render_frame(&mut self, n: u32, out: &mut [u8]) -> Result<(), Issue> {
        if n >= self.data.frames {
            return Err(Issue::new(
                "render.frame_range",
                "",
                format!("frame {n} is out of range 0..{}", self.data.frames),
                "Ask for a frame below the scene's frame count.",
            ));
        }
        if out.len() != FRAME_BYTES {
            return Err(Issue::new(
                "render.frame_size",
                "",
                format!(
                    "output buffer is {} bytes, expected {FRAME_BYTES}",
                    out.len()
                ),
                "Pass a buffer of 1080*1920*4 bytes.",
            ));
        }
        self.seek(n);
        let p = self.submit(n, 0, false);
        self.finish(p, &mut |_, bytes, _| {
            out.copy_from_slice(bytes);
            Ok(())
        })
    }

    /// Position the simulation for frame `n`: replay from the start (prewarm included) when it is
    /// behind the simulation, then step ahead without rendering.
    fn seek(&mut self, n: u32) {
        let stateful = self.data.sim.is_some();
        if !self.started || (stateful && n < self.next) {
            self.reset();
        }
        if !stateful {
            self.next = n;
            return;
        }
        let mut f = i64::from(self.next);
        while f < i64::from(n) {
            let end = (f + ADVANCE_CHUNK).min(i64::from(n));
            let mut enc = self.device.create_command_encoder(&Default::default());
            for g in f..end {
                self.encode_impulses(&mut enc, g * self.substeps());
                self.encode_steps(&mut enc, g);
            }
            self.queue.submit([enc.finish()]);
            f = end;
        }
        self.next = n;
    }

    /// Zero the simulations and run them for `warmup_frames` (a loop's period, or a fire and cloth's
    /// warm-up) before frame 0; for a loop keep the last `blend_frames` composed frames as the
    /// crossfade target.
    fn reset(&mut self) {
        let mut enc = self.device.create_command_encoder(&Default::default());
        enc.clear_buffer(&self.gpu.sim_buf, 0, None);
        self.queue.submit([enc.finish()]);
        if let Some(sim) = &self.data.sim {
            for (at, words) in &sim.inits {
                self.queue.write_buffer(
                    &self.gpu.sim_buf,
                    *at as u64 * 4,
                    bytemuck::cast_slice(words),
                );
            }
        }
        self.started = true;
        self.next = 0;
        let warmup = i64::from(self.data.warmup_frames);
        if warmup == 0 {
            return;
        }
        // Only a loop composes (and keeps) its last frames; a plain warm-up just steps.
        let warm = i64::from(self.data.blend_frames);
        let mut f = -warmup;
        while f < 0 {
            // Frames before the crossfade window only advance the simulation.
            let end = if f < -warm {
                (f + ADVANCE_CHUNK).min(-warm)
            } else {
                f + 1
            };
            let mut enc = self.device.create_command_encoder(&Default::default());
            for g in f..end {
                self.encode_impulses(&mut enc, g * self.substeps());
                if g >= -warm {
                    self.data.fill_dyn(g, &mut self.dyn_words);
                    self.queue.write_buffer(
                        &self.gpu.dyn_buf,
                        0,
                        bytemuck::cast_slice(&self.dyn_words),
                    );
                    self.encode_compose(&mut enc);
                    let (w, h) = (u64::from(self.data.width), u64::from(self.data.height));
                    enc.copy_buffer_to_buffer(
                        &self.gpu.hdr_buf,
                        0,
                        &self.gpu.pre_buf,
                        (g + warm) as u64 * w * h * 16,
                        w * h * 16,
                    );
                }
                self.encode_steps(&mut enc, g);
            }
            self.queue.submit([enc.finish()]);
            f = end;
        }
    }

    fn substeps(&self) -> i64 {
        self.data.sim.as_ref().map_or(1, |s| i64::from(s.substeps))
    }

    /// Apply the drops that hit the lake just before simulation step `step`.
    fn encode_impulses(&self, enc: &mut wgpu::CommandEncoder, step: i64) {
        let Some(sim) = &self.data.sim else { return };
        if sim.impacts_at(step).next().is_none() {
            return;
        }
        let mut pass = enc.begin_compute_pass(&Default::default());
        pass.set_bind_group(0, &self.gpu.bind_group, &[]);
        self.impulses_in(&mut pass, step);
    }

    fn impulses_in(&self, pass: &mut wgpu::ComputePass<'_>, step: i64) {
        let Some(sim) = &self.data.sim else { return };
        for drop in sim.impacts_at(step) {
            let pipeline = &self.gpu.impulses[drop as usize];
            run(pass, pipeline, (sim.gw.div_ceil(8), sim.gh.div_ceil(8), 1));
        }
    }

    /// Advance every simulation by the sub-steps between frame `f` and frame `f + 1`, in one
    /// compute pass (dispatches of a pass run in order, each seeing the previous one's writes).
    /// Drops that hit on a frame boundary are applied by the next frame's `encode_impulses`. Per
    /// sub-step: the lake's leapfrog step, the cloths' Verlet step and relaxation, every
    /// `fire_every`-th sub-step a fluid step, then the step clock ticks.
    fn encode_steps(&self, enc: &mut wgpu::CommandEncoder, f: i64) {
        let Some(sim) = &self.data.sim else { return };
        let sub = i64::from(sim.substeps);
        let mut pass = enc.begin_compute_pass(&Default::default());
        pass.set_bind_group(0, &self.gpu.bind_group, &[]);
        for k in 0..sub {
            let step = f * sub + k;
            if k > 0 {
                self.impulses_in(&mut pass, step);
            }
            if sim.gw > 0 {
                // Even steps read level A and write B, odd steps the other way round.
                let pipeline = &self.gpu.step[step.rem_euclid(2) as usize];
                run(
                    &mut pass,
                    pipeline,
                    (sim.gw.div_ceil(8), sim.gh.div_ceil(8), 1),
                );
            }
            let Some(fx) = &self.gpu.fx else { continue };
            if sim.cloths > 0 {
                let dims = (
                    sim.cloth_grid.0.div_ceil(8),
                    sim.cloth_grid.1.div_ceil(8),
                    sim.cloths,
                );
                run(&mut pass, &fx.cl_integrate, dims);
                for _ in 0..CLOTH_RELAXATIONS / 2 {
                    run(&mut pass, &fx.cl_relax_a, dims);
                    run(&mut pass, &fx.cl_relax_b, dims);
                }
            }
            if sim.fires > 0 && k % i64::from(sim.fire_every) == 0 {
                self.fluid_step(&mut pass, fx, sim);
            }
            pass.set_pipeline(&fx.tick);
            pass.dispatch_workgroups(1, 1, 1);
        }
    }

    /// One stable-fluids step of every fire (see `fx.wgsl`).
    fn fluid_step(&self, pass: &mut wgpu::ComputePass<'_>, fx: &FxPipes, sim: &SimPlan) {
        let dims = (
            sim.fire_grid.0.div_ceil(8),
            sim.fire_grid.1.div_ceil(8),
            sim.fires,
        );
        for p in [&fx.fl_source, &fx.fl_curl, &fx.fl_force, &fx.fl_adv_vel] {
            run(pass, p, dims);
        }
        if fx.diffuse {
            run(pass, &fx.fl_diff1, dims);
            run(pass, &fx.fl_diff2, dims);
        }
        run(pass, &fx.fl_div, dims);
        for _ in 0..PRESSURE_ITERATIONS / 2 {
            run(pass, &fx.fl_jac_a, dims);
            run(pass, &fx.fl_jac_b, dims);
        }
        for p in [&fx.fl_sub, &fx.fl_adv_sc] {
            run(pass, p, dims);
        }
        // The detailed smoke density, on its own finer grid: advected by the new velocity, then
        // committed (it reads the temperature before `fl_commit` cools it).
        if sim.smoke_grid.0 > 0 {
            let hi = (
                sim.smoke_grid.0.div_ceil(8),
                sim.smoke_grid.1.div_ceil(8),
                sim.fires,
            );
            run(pass, &fx.fl_smoke, hi);
            run(pass, &fx.fl_smoke_commit, hi);
        }
        run(pass, &fx.fl_commit, dims);
    }

    fn dispatch(
        &self,
        enc: &mut wgpu::CommandEncoder,
        p: &wgpu::ComputePipeline,
        gx: u32,
        gy: u32,
    ) {
        let mut pass = enc.begin_compute_pass(&Default::default());
        pass.set_bind_group(0, &self.gpu.bind_group, &[]);
        run(&mut pass, p, (gx, gy, 1));
    }

    /// Occluders (only with shadow casters) and layer composition into the linear colour buffer.
    fn encode_compose(&self, enc: &mut wgpu::CommandEncoder) {
        let (gx, gy) = (self.data.width.div_ceil(8), self.data.height.div_ceil(8));
        // The heat that drives lights, from the fire state this frame shows.
        if let (Some(fx), Some(sim)) = (&self.gpu.fx, &self.data.sim)
            && sim.fires > 0
        {
            let mut pass = enc.begin_compute_pass(&Default::default());
            pass.set_bind_group(0, &self.gpu.bind_group, &[]);
            run(&mut pass, &fx.fl_heat, (1, 1, sim.fires));
        }
        if self.data.has_shadows {
            self.dispatch(enc, &self.gpu.occlude, gx, gy);
        }
        self.dispatch(enc, &self.gpu.compose, gx, gy);
    }

    /// Fill the OKLab palette table once; every later pass reads it.
    fn init_palette(&self) -> Result<(), Vec<Issue>> {
        let pipeline = self
            .device
            .create_compute_pipeline(&wgpu::ComputePipelineDescriptor {
                label: Some("pal_init"),
                layout: Some(&self.pipeline_layout()),
                module: &self.shader(),
                entry_point: Some("pal_init"),
                compilation_options: Default::default(),
                cache: None,
            });
        let mut enc = self.device.create_command_encoder(&Default::default());
        {
            let mut pass = enc.begin_compute_pass(&Default::default());
            pass.set_pipeline(&pipeline);
            pass.set_bind_group(0, &self.gpu.bind_group, &[]);
            pass.dispatch_workgroups(self.data.pal_len.div_ceil(64), 1, 1);
        }
        let idx = self.queue.submit([enc.finish()]);
        self.device
            .poll(wgpu::PollType::Wait {
                submission_index: idx,
                timeout: None,
            })
            .map_err(|e| vec![device_issue(format!("palette setup did not finish: {e}"))])?;
        Ok(())
    }

    fn shader(&self) -> wgpu::ShaderModule {
        shader_module(&self.device)
    }

    fn pipeline_layout(&self) -> wgpu::PipelineLayout {
        pipeline_layout(&self.device)
    }

    /// Encode and submit frame `n` into staging slot `slot` (after it, with `hdr`, the linear colour
    /// the frame was quantised from), and start mapping that slot. The simulation must be
    /// positioned for frame `n` (`seek`); afterwards it is positioned for `n + 1`.
    fn submit(&mut self, n: u32, slot: usize, hdr: bool) -> Pending {
        self.data.fill_dyn(i64::from(n), &mut self.dyn_words);
        self.queue
            .write_buffer(&self.gpu.dyn_buf, 0, bytemuck::cast_slice(&self.dyn_words));
        let (w, h, s) = (self.data.width, self.data.height, self.data.scale);
        let mut enc = self.device.create_command_encoder(&Default::default());
        self.encode_impulses(&mut enc, i64::from(n) * self.substeps());
        self.encode_compose(&mut enc);
        let (gx, gy) = (w.div_ceil(8), h.div_ceil(8));
        if self.dyn_words[1] != u32::MAX {
            self.dispatch(&mut enc, &self.gpu.blend, gx, gy);
        }
        self.dispatch(&mut enc, &self.gpu.quantize, gx, gy);
        self.dispatch(
            &mut enc,
            &self.gpu.upscale,
            (w * s).div_ceil(8),
            (h * s).div_ceil(8),
        );
        enc.copy_buffer_to_buffer(
            &self.gpu.out_buf,
            0,
            &self.gpu.staging[slot],
            0,
            FRAME_BYTES as u64,
        );
        let hdr_bytes = u64::from(w) * u64::from(h) * 16;
        let len = if hdr {
            // After `blend`: exactly what `quantize` read.
            enc.copy_buffer_to_buffer(
                &self.gpu.hdr_buf,
                0,
                &self.gpu.staging[slot],
                FRAME_BYTES as u64,
                hdr_bytes,
            );
            FRAME_BYTES as u64 + hdr_bytes
        } else {
            FRAME_BYTES as u64
        };
        if n + 1 < self.data.frames {
            self.encode_steps(&mut enc, i64::from(n));
        }
        self.next = n + 1;
        let submission = self.queue.submit([enc.finish()]);
        let (tx, rx) = mpsc::channel();
        self.gpu.staging[slot]
            .slice(..len)
            .map_async(wgpu::MapMode::Read, move |r| {
                let _ = tx.send(r);
            });
        Pending {
            slot,
            n,
            len,
            rx,
            submission,
        }
    }

    /// Wait for a submitted frame, hand its bytes to `sink` and release the slot.
    fn finish(&self, p: Pending, sink: &mut HdrSink<'_>) -> Result<(), Issue> {
        let buf = &self.gpu.staging[p.slot];
        let waited = self.wait(&p);
        let result = waited.and_then(|()| {
            let view = buf.slice(..p.len).get_mapped_range().map_err(|e| {
                readback_issue(format!("cannot read frame {} from the GPU: {e}", p.n))
            })?;
            let (frame, hdr) = view.split_at(FRAME_BYTES);
            match bytemuck::try_cast_slice::<u8, f32>(hdr) {
                Ok(floats) => sink(p.n, frame, floats),
                Err(_) => sink(p.n, frame, &bytemuck::pod_collect_to_vec::<u8, f32>(hdr)),
            }
        });
        // Unmap only a mapped buffer: a failed map leaves it unmapped.
        if result.is_ok() || buf.slice(..p.len).get_mapped_range().is_ok() {
            buf.unmap();
        }
        result
    }

    fn wait(&self, p: &Pending) -> Result<(), Issue> {
        self.device
            .poll(wgpu::PollType::Wait {
                submission_index: p.submission.clone(),
                timeout: None,
            })
            .map_err(|e| readback_issue(format!("GPU wait failed on frame {}: {e}", p.n)))?;
        p.rx.recv()
            .map_err(|_| readback_issue(format!("GPU readback of frame {} never completed", p.n)))?
            .map_err(|e| readback_issue(format!("GPU readback of frame {} failed: {e}", p.n)))
    }

    /// Release in-flight staging slots after an error so the renderer can be reused.
    fn drain(&self, pending: VecDeque<Pending>) {
        for p in pending {
            if self.wait(&p).is_ok() {
                self.gpu.staging[p.slot].unmap();
            }
        }
    }
}

// ---------------------------------------------------------------- GPU setup

struct Gpu {
    occlude: wgpu::ComputePipeline,
    compose: wgpu::ComputePipeline,
    blend: wgpu::ComputePipeline,
    quantize: wgpu::ComputePipeline,
    upscale: wgpu::ComputePipeline,
    /// Leapfrog step reading level A (writing B) and the other way round; empty without a simulation.
    step: Vec<wgpu::ComputePipeline>,
    /// One impulse pipeline per drop, each with its drop index baked in.
    impulses: Vec<wgpu::ComputePipeline>,
    /// Fire and cloth kernels; only in scenes with a fire or a cloth.
    fx: Option<FxPipes>,
    bind_group: wgpu::BindGroup,
    dyn_buf: wgpu::Buffer,
    hdr_buf: wgpu::Buffer,
    pre_buf: wgpu::Buffer,
    sim_buf: wgpu::Buffer,
    out_buf: wgpu::Buffer,
    staging: Vec<wgpu::Buffer>,
}

/// Kernels of the fire (stable fluids) and cloth (Verlet) simulations and the step clock.
struct FxPipes {
    tick: wgpu::ComputePipeline,
    cl_integrate: wgpu::ComputePipeline,
    cl_relax_a: wgpu::ComputePipeline,
    cl_relax_b: wgpu::ComputePipeline,
    fl_source: wgpu::ComputePipeline,
    fl_curl: wgpu::ComputePipeline,
    fl_force: wgpu::ComputePipeline,
    fl_adv_vel: wgpu::ComputePipeline,
    fl_diff1: wgpu::ComputePipeline,
    fl_diff2: wgpu::ComputePipeline,
    fl_div: wgpu::ComputePipeline,
    fl_jac_a: wgpu::ComputePipeline,
    fl_jac_b: wgpu::ComputePipeline,
    fl_sub: wgpu::ComputePipeline,
    fl_adv_sc: wgpu::ComputePipeline,
    fl_commit: wgpu::ComputePipeline,
    fl_smoke: wgpu::ComputePipeline,
    fl_smoke_commit: wgpu::ComputePipeline,
    fl_heat: wgpu::ComputePipeline,
    /// Whether the fires diffuse their velocity (any with viscosity above 0).
    diffuse: bool,
}

/// Dispatch `p` over `(x, y, z)` workgroups inside a pass whose bind group is already set.
fn run(pass: &mut wgpu::ComputePass<'_>, p: &wgpu::ComputePipeline, (x, y, z): (u32, u32, u32)) {
    pass.set_pipeline(p);
    pass.dispatch_workgroups(x, y, z);
}

fn shader_module(device: &wgpu::Device) -> wgpu::ShaderModule {
    device.create_shader_module(wgpu::ShaderModuleDescriptor {
        label: Some("zf-render"),
        source: wgpu::ShaderSource::Wgsl(
            concat!(include_str!("render.wgsl"), "\n", include_str!("fx.wgsl")).into(),
        ),
    })
}

fn bind_entry(binding: u32, read_only: bool) -> wgpu::BindGroupLayoutEntry {
    wgpu::BindGroupLayoutEntry {
        binding,
        visibility: wgpu::ShaderStages::COMPUTE,
        ty: wgpu::BindingType::Buffer {
            ty: wgpu::BufferBindingType::Storage { read_only },
            has_dynamic_offset: false,
            min_binding_size: None,
        },
        count: None,
    }
}

fn bind_layout(device: &wgpu::Device) -> wgpu::BindGroupLayout {
    let entries: Vec<_> = BINDINGS
        .iter()
        .enumerate()
        .map(|(i, read_only)| bind_entry(i as u32, *read_only))
        .collect();
    device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
        label: Some("zf-render layout"),
        entries: &entries,
    })
}

fn pipeline_layout(device: &wgpu::Device) -> wgpu::PipelineLayout {
    device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
        label: Some("zf-render pipeline layout"),
        bind_group_layouts: &[Some(&bind_layout(device))],
        immediate_size: 0,
    })
}

fn build_gpu(device: &wgpu::Device, data: &SceneData) -> Gpu {
    let module = shader_module(device);
    let layout = pipeline_layout(device);
    let pipeline = |entry: &str, constants: &[(&str, f64)]| {
        device.create_compute_pipeline(&wgpu::ComputePipelineDescriptor {
            label: Some(entry),
            layout: Some(&layout),
            module: &module,
            entry_point: Some(entry),
            compilation_options: wgpu::PipelineCompilationOptions {
                constants,
                ..Default::default()
            },
            cache: None,
        })
    };
    let storage = |label: &str, size: u64, extra: wgpu::BufferUsages| {
        device.create_buffer(&wgpu::BufferDescriptor {
            label: Some(label),
            size: size.max(16),
            usage: wgpu::BufferUsages::STORAGE | extra,
            mapped_at_creation: false,
        })
    };
    let (w, h) = (u64::from(data.width), u64::from(data.height));
    let d_buf = device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
        label: Some("scene data"),
        contents: bytemuck::cast_slice(&data.words),
        usage: wgpu::BufferUsages::STORAGE,
    });
    let dyn_buf = storage(
        "frame data",
        data.dyn_len as u64 * 4,
        wgpu::BufferUsages::COPY_DST,
    );
    let pal_buf = storage(
        "palette lab",
        u64::from(data.pal_len) * 16,
        wgpu::BufferUsages::empty(),
    );
    let hdr_buf = storage("linear colour", w * h * 16, wgpu::BufferUsages::COPY_SRC);
    // Crossfade target: the last `blend_frames` linear frames of the prewarm.
    let pre_buf = storage(
        "loop prewarm",
        w * h * 16 * u64::from(data.blend_frames),
        wgpu::BufferUsages::COPY_DST,
    );
    let sim_buf = storage(
        "wave height",
        data.sim.as_ref().map_or(0, SimPlan::bytes),
        wgpu::BufferUsages::COPY_DST | wgpu::BufferUsages::COPY_SRC,
    );
    // Palette indices, then the occluder flags: one u32 per internal pixel each.
    let pix_buf = storage("pixel scratch", w * h * 8, wgpu::BufferUsages::empty());
    let out_buf = storage("output", FRAME_BYTES as u64, wgpu::BufferUsages::COPY_SRC);
    // Each staging buffer has room for a frame and, for QA, the linear colour it came from.
    let staging = (0..STAGING)
        .map(|_| {
            device.create_buffer(&wgpu::BufferDescriptor {
                label: Some("staging"),
                size: FRAME_BYTES as u64 + w * h * 16,
                usage: wgpu::BufferUsages::MAP_READ | wgpu::BufferUsages::COPY_DST,
                mapped_at_creation: false,
            })
        })
        .collect();
    fn entry(binding: u32, b: &wgpu::Buffer) -> wgpu::BindGroupEntry<'_> {
        wgpu::BindGroupEntry {
            binding,
            resource: b.as_entire_binding(),
        }
    }
    let bind_group = device.create_bind_group(&wgpu::BindGroupDescriptor {
        label: Some("zf-render bindings"),
        layout: &bind_layout(device),
        entries: &[
            entry(0, &d_buf),
            entry(1, &dyn_buf),
            entry(2, &pal_buf),
            entry(3, &hdr_buf),
            entry(4, &pix_buf),
            entry(5, &out_buf),
            entry(6, &sim_buf),
            entry(7, &pre_buf),
        ],
    });
    let (step, impulses) = match &data.sim {
        Some(sim) if sim.gw > 0 => (
            vec![pipeline("step_a", &[]), pipeline("step_b", &[])],
            (0..sim.drops())
                .map(|i| pipeline("impulse", &[("DROP", i as f64)]))
                .collect(),
        ),
        _ => (Vec::new(), Vec::new()),
    };
    let fx = data.sim.as_ref().filter(|s| s.has_fx()).map(|_| FxPipes {
        tick: pipeline("tick", &[]),
        cl_integrate: pipeline("cl_integrate", &[]),
        cl_relax_a: pipeline("cl_relax_a", &[]),
        cl_relax_b: pipeline("cl_relax_b", &[]),
        fl_source: pipeline("fl_source", &[]),
        fl_curl: pipeline("fl_curl", &[]),
        fl_force: pipeline("fl_force", &[]),
        fl_adv_vel: pipeline("fl_adv_vel", &[]),
        fl_diff1: pipeline("fl_diff1", &[]),
        fl_diff2: pipeline("fl_diff2", &[]),
        fl_div: pipeline("fl_div", &[]),
        fl_jac_a: pipeline("fl_jac_a", &[]),
        fl_jac_b: pipeline("fl_jac_b", &[]),
        fl_sub: pipeline("fl_sub", &[]),
        fl_adv_sc: pipeline("fl_adv_sc", &[]),
        fl_commit: pipeline("fl_commit", &[]),
        fl_smoke: pipeline("fl_smoke", &[]),
        fl_smoke_commit: pipeline("fl_smoke_commit", &[]),
        fl_heat: pipeline("fl_heat", &[]),
        diffuse: data.diffuse,
    });
    Gpu {
        occlude: pipeline("occlude", &[]),
        compose: pipeline("compose", &[("KINDS", f64::from(data.layer_kinds()))]),
        blend: pipeline("blend", &[]),
        quantize: pipeline("quantize", &[]),
        upscale: pipeline("upscale", &[]),
        step,
        impulses,
        fx,
        bind_group,
        dyn_buf,
        hdr_buf,
        pre_buf,
        sim_buf,
        out_buf,
        staging,
    }
}

// ---------------------------------------------------------------- adapter and errors

/// Device limits the scene needs beyond the WebGPU defaults (8 storage buffers per stage is enough):
/// bindings big enough for the crossfade and simulation buffers. Fails with `render.limits`
/// when the adapter cannot provide them.
fn device_limits(
    adapter: &wgpu::Adapter,
    report: &AdapterReport,
    data: &SceneData,
) -> Result<wgpu::Limits, Vec<Issue>> {
    let (w, h) = (u64::from(data.width), u64::from(data.height));
    let biggest = [
        FRAME_BYTES as u64,
        w * h * 16,
        w * h * 16 * u64::from(data.blend_frames),
        data.sim.as_ref().map_or(0, SimPlan::bytes),
    ]
    .into_iter()
    .max()
    .unwrap_or(0);
    let default = wgpu::Limits::default();
    let required = wgpu::Limits {
        max_storage_buffers_per_shader_stage: STORAGE_BUFFERS
            .max(default.max_storage_buffers_per_shader_stage),
        max_storage_buffer_binding_size: biggest.max(default.max_storage_buffer_binding_size),
        max_buffer_size: biggest.max(default.max_buffer_size),
        ..default
    };
    let have = adapter.limits();
    let mut short = Vec::new();
    let mut check = |name: &str, need: u64, got: u64| {
        if need > got {
            short.push(format!("{name}: needs {need}, adapter offers {got}"));
        }
    };
    check(
        "max_storage_buffers_per_shader_stage",
        u64::from(required.max_storage_buffers_per_shader_stage),
        u64::from(have.max_storage_buffers_per_shader_stage),
    );
    check(
        "max_storage_buffer_binding_size",
        required.max_storage_buffer_binding_size,
        have.max_storage_buffer_binding_size,
    );
    check(
        "max_buffer_size",
        required.max_buffer_size,
        have.max_buffer_size,
    );
    if short.is_empty() {
        return Ok(required);
    }
    Err(vec![Issue::new(
        "render.limits",
        "",
        format!(
            "{} cannot run this scene: {}",
            report.name,
            short.join("; ")
        ),
        "Use a GPU or driver with larger limits (run `zapframe doctor` to list adapters), or lower \
         `canvas.loop_crossfade_s`, the water `grid_scale` or the internal resolution.",
    )])
}

/// Prefer a hardware adapter; fall back to a software one (lavapipe, WARP, SwiftShader).
fn pick_adapter() -> Result<(wgpu::Adapter, AdapterReport), Vec<Issue>> {
    // One instance for the whole process: dropping an instance unloads the Vulkan ICD (dlclose),
    // and doing that while another renderer is still using it crashed lavapipe on CI.
    static INSTANCE: std::sync::OnceLock<wgpu::Instance> = std::sync::OnceLock::new();
    let instance = INSTANCE.get_or_init(|| {
        wgpu::Instance::new(wgpu::InstanceDescriptor::new_without_display_handle())
    });
    let request = |force_fallback_adapter| {
        pollster::block_on(instance.request_adapter(&wgpu::RequestAdapterOptions {
            power_preference: wgpu::PowerPreference::HighPerformance,
            force_fallback_adapter,
            ..Default::default()
        }))
        .ok()
    };
    let adapter = request(false).or_else(|| request(true)).or_else(|| {
        let mut all = pollster::block_on(instance.enumerate_adapters(wgpu::Backends::all()));
        all.sort_by_key(|a| a.get_info().device_type == wgpu::DeviceType::Cpu);
        all.into_iter().next()
    });
    let Some(adapter) = adapter else {
        return Err(vec![no_adapter_issue()]);
    };
    let info = adapter.get_info();
    let report = AdapterReport {
        name: info.name,
        backend: format!("{:?}", info.backend),
        software: info.device_type == wgpu::DeviceType::Cpu,
    };
    Ok((adapter, report))
}

fn no_adapter_issue() -> Issue {
    let hint = if cfg!(target_os = "linux") {
        "Install a Vulkan driver: for a software adapter run `sudo apt install mesa-vulkan-drivers` \
         (Debian/Ubuntu) or `sudo dnf install mesa-vulkan-drivers` (Fedora), then run `zapframe doctor`."
    } else if cfg!(target_os = "windows") {
        "Install the latest graphics driver from your GPU vendor, or enable the Microsoft Basic \
         Render Driver (WARP) by updating Windows, then run `zapframe doctor`."
    } else if cfg!(target_os = "macos") {
        "zapframe needs Metal, which every supported Mac provides: update macOS and run \
         `zapframe doctor`. In a VM, enable GPU passthrough or run on the host."
    } else {
        "Install a Vulkan-capable graphics driver or a software one such as Mesa lavapipe, then run `zapframe doctor`."
    };
    Issue::new(
        "render.no_adapter",
        "",
        "no GPU adapter (hardware or software) is available",
        hint,
    )
}

fn device_issue(message: String) -> Issue {
    Issue::new(
        "render.device",
        "",
        message,
        "Update the graphics driver and retry; run `zapframe doctor` to list adapters.",
    )
}

fn readback_issue(message: String) -> Issue {
    Issue::new(
        "render.readback",
        "",
        message,
        "Retry; if it persists the GPU may be out of memory or lost, so close other GPU apps or update the driver.",
    )
}
