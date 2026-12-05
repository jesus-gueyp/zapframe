//! Headless GPU renderer (wgpu): turns a scene into 1080x1920 RGBA8 frames.
//!
//! Layers render flat unless the scene has lights: then lit rects and sprites are shaded per pixel
//! (ambient, directional and point lights with flicker, cast shadows, bevel normals, rim light) and
//! `atmosphere` fades deep layers, all in linear light before palette quantization; water is still
//! a plain gradient. The CPU precomputes the RNG-driven data (stars, silhouette heights, sprite
//! atlas and normals, light records); the GPU runs `occlude` (only with shadow casters), `compose`
//! (layers per internal pixel), `quantize` (nearest palette colour in OKLab, Bayer-4 dither on the
//! sky) and `upscale` (nearest neighbour to the output size). Readback is pipelined over several staging
//! buffers. The same scene and frame give identical bytes on the same machine.

mod scene_data;

use scene_data::SceneData;
use serde::Serialize;
use std::collections::VecDeque;
use std::sync::mpsc;
use wgpu::util::DeviceExt;
use zf_core::Issue;
use zf_scene::Scene;

/// Output frame size in pixels.
pub const OUT_W: u32 = 1080;
pub const OUT_H: u32 = 1920;
/// Bytes of one RGBA8 output frame.
pub const FRAME_BYTES: usize = (OUT_W as usize) * (OUT_H as usize) * 4;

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

type MapResult = Result<(), wgpu::BufferAsyncError>;

struct Pending {
    slot: usize,
    n: u32,
    rx: mpsc::Receiver<MapResult>,
    submission: Option<wgpu::SubmissionIndex>,
}

pub struct Renderer {
    data: SceneData,
    adapter: AdapterReport,
    device: wgpu::Device,
    queue: wgpu::Queue,
    occlude: wgpu::ComputePipeline,
    compose: wgpu::ComputePipeline,
    quantize: wgpu::ComputePipeline,
    upscale: wgpu::ComputePipeline,
    bind_group: wgpu::BindGroup,
    dyn_buf: wgpu::Buffer,
    out_buf: wgpu::Buffer,
    staging: Vec<wgpu::Buffer>,
    dyn_words: Vec<u32>,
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
        let (adapter, report) = pick_adapter()?;
        let (device, queue) = pollster::block_on(adapter.request_device(&wgpu::DeviceDescriptor {
            label: Some("zapframe"),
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
        let Gpu {
            occlude,
            compose,
            quantize,
            upscale,
            bind_group,
            dyn_buf,
            out_buf,
            staging,
        } = built;

        let r = Self {
            data,
            adapter: report,
            device,
            queue,
            occlude,
            compose,
            quantize,
            upscale,
            bind_group,
            dyn_buf,
            out_buf,
            staging,
            dyn_words: Vec::new(),
        };
        r.init_palette()?;
        Ok(r)
    }

    pub fn adapter(&self) -> AdapterReport {
        self.adapter.clone()
    }

    /// Number of frames: `round(duration_s * fps)`.
    pub fn frame_count(&self) -> u32 {
        self.data.frames
    }

    /// Render every frame in order; each frame is RGBA8 1080x1920. Readback is pipelined: the
    /// sink receives frame `n` while the GPU already works on the following ones.
    pub fn render_all(&mut self, sink: &mut FrameSink<'_>) -> Result<(), Vec<Issue>> {
        let mut pending: VecDeque<Pending> = VecDeque::new();
        for n in 0..self.data.frames {
            let p = self.submit(n, n as usize % STAGING);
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
        let p = self.submit(n, 0);
        self.finish(p, &mut |_, bytes| {
            out.copy_from_slice(bytes);
            Ok(())
        })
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
            pass.set_bind_group(0, &self.bind_group, &[]);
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

    /// Encode and submit frame `n` into staging slot `slot`, and start mapping that slot.
    fn submit(&mut self, n: u32, slot: usize) -> Pending {
        self.data.fill_dyn(n, &mut self.dyn_words);
        self.queue
            .write_buffer(&self.dyn_buf, 0, bytemuck::cast_slice(&self.dyn_words));
        let (w, h, s) = (self.data.width, self.data.height, self.data.scale);
        let mut enc = self.device.create_command_encoder(&Default::default());
        let passes = [
            // Occluders are only read by shadow casting lights.
            (
                &self.occlude,
                w.div_ceil(8),
                h.div_ceil(8),
                self.data.has_shadows,
            ),
            (&self.compose, w.div_ceil(8), h.div_ceil(8), true),
            (&self.quantize, w.div_ceil(8), h.div_ceil(8), true),
            (
                &self.upscale,
                (w * s).div_ceil(8),
                (h * s).div_ceil(8),
                true,
            ),
        ];
        for (pipeline, gx, gy, _) in passes.into_iter().filter(|p| p.3) {
            let mut pass = enc.begin_compute_pass(&Default::default());
            pass.set_pipeline(pipeline);
            pass.set_bind_group(0, &self.bind_group, &[]);
            pass.dispatch_workgroups(gx, gy, 1);
        }
        enc.copy_buffer_to_buffer(&self.out_buf, 0, &self.staging[slot], 0, FRAME_BYTES as u64);
        let submission = self.queue.submit([enc.finish()]);
        let (tx, rx) = mpsc::channel();
        self.staging[slot]
            .slice(..)
            .map_async(wgpu::MapMode::Read, move |r| {
                let _ = tx.send(r);
            });
        Pending {
            slot,
            n,
            rx,
            submission,
        }
    }

    /// Wait for a submitted frame, hand its bytes to `sink` and release the slot.
    fn finish(&self, p: Pending, sink: &mut FrameSink<'_>) -> Result<(), Issue> {
        let buf = &self.staging[p.slot];
        let waited = self.wait(&p);
        let result = waited.and_then(|()| {
            let view = buf.slice(..).get_mapped_range().map_err(|e| {
                readback_issue(format!("cannot read frame {} from the GPU: {e}", p.n))
            })?;
            sink(p.n, &view)
        });
        // Unmap only a mapped buffer: a failed map leaves it unmapped.
        if result.is_ok() || buf.slice(..).get_mapped_range().is_ok() {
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
                self.staging[p.slot].unmap();
            }
        }
    }
}

// ---------------------------------------------------------------- GPU setup

struct Gpu {
    occlude: wgpu::ComputePipeline,
    compose: wgpu::ComputePipeline,
    quantize: wgpu::ComputePipeline,
    upscale: wgpu::ComputePipeline,
    bind_group: wgpu::BindGroup,
    dyn_buf: wgpu::Buffer,
    out_buf: wgpu::Buffer,
    staging: Vec<wgpu::Buffer>,
}

fn shader_module(device: &wgpu::Device) -> wgpu::ShaderModule {
    device.create_shader_module(wgpu::ShaderModuleDescriptor {
        label: Some("zf-render"),
        source: wgpu::ShaderSource::Wgsl(include_str!("render.wgsl").into()),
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
    device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
        label: Some("zf-render layout"),
        entries: &[
            bind_entry(0, true),
            bind_entry(1, true),
            bind_entry(2, false),
            bind_entry(3, false),
            bind_entry(4, false),
            bind_entry(5, false),
            bind_entry(6, false),
        ],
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
    let pipeline = |entry: &str| {
        device.create_compute_pipeline(&wgpu::ComputePipelineDescriptor {
            label: Some(entry),
            layout: Some(&layout),
            module: &module,
            entry_point: Some(entry),
            compilation_options: Default::default(),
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
    let hdr_buf = storage("linear colour", w * h * 16, wgpu::BufferUsages::empty());
    let idx_buf = storage("palette index", w * h * 4, wgpu::BufferUsages::empty());
    let occ_buf = storage("occluders", w * h * 4, wgpu::BufferUsages::empty());
    let out_buf = storage("output", FRAME_BYTES as u64, wgpu::BufferUsages::COPY_SRC);
    let staging = (0..STAGING)
        .map(|_| {
            device.create_buffer(&wgpu::BufferDescriptor {
                label: Some("staging"),
                size: FRAME_BYTES as u64,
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
            entry(4, &idx_buf),
            entry(5, &out_buf),
            entry(6, &occ_buf),
        ],
    });
    Gpu {
        occlude: pipeline("occlude"),
        compose: pipeline("compose"),
        quantize: pipeline("quantize"),
        upscale: pipeline("upscale"),
        bind_group,
        dyn_buf,
        out_buf,
        staging,
    }
}

// ---------------------------------------------------------------- adapter and errors

/// Prefer a hardware adapter; fall back to a software one (lavapipe, WARP, SwiftShader).
fn pick_adapter() -> Result<(wgpu::Adapter, AdapterReport), Vec<Issue>> {
    let instance = wgpu::Instance::new(wgpu::InstanceDescriptor::new_without_display_handle());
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
