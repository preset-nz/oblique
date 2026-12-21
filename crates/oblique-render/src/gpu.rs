//! The compositor on `wgpu` (Metal). It composites what `compositeScene` does, pass for pass:
//!
//! - the background, then each span bottom-up;
//! - a node is one quad drawn inside its transform at its raster rect, with opacity and blend;
//! - a normal blend uses the fixed-function blender; any other reads a snapshot of the box
//!   it draws over;
//! - a masked span is composited into a scratch seeded from the backdrop, then stamped back
//!   through the mask: `backdrop * (1 - M) + blended * M`.
//!
//! Layers live in GPU textures, uploaded once and kept until their bitmap is replaced.

use std::collections::HashMap;

use crate::affine::Aff;
use crate::layers::Picked;
use crate::plan::{Background, NodeKind, Output, PlanNode};
use crate::{Bitmap, Blend, Layers, Level, Plan, Rect, RenderError, Rgba8};

const SHADER: &str = include_str!("shader.wgsl");
const FORMAT: wgpu::TextureFormat = wgpu::TextureFormat::Rgba8Unorm;
/// Dynamic uniform offsets are a multiple of this on every backend we target.
const STRIDE: u64 = 256;

#[repr(C)]
#[derive(Clone, Copy, bytemuck::Pod, bytemuck::Zeroable)]
struct Uniforms {
    r0: [f32; 4],
    r1: [f32; 4],
    p: [f32; 4],
    bb: [f32; 4],
    tgt: [f32; 4],
    q: [f32; 4],
}

/// What one composite is drawing: which level each node asks `Layers` for, how much the document
/// is scaled into the frame, and whether layers drawn smaller than their bitmap are area
/// averaged (a mip chain) rather than sampled bilinear.
#[derive(Clone, Copy)]
struct Target {
    /// Passed to [`request_level`]: the level a node walks down from.
    pick: Level,
    /// Frame pixels per document pixel.
    scale: f64,
    minify: bool,
}

/// The textures a composite draws through.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Slot {
    Target,
    Scratch,
    Plane,
    Snap,
    Out,
}

struct Tex {
    tex: wgpu::Texture,
    view: wgpu::TextureView,
}

/// Everything sized by the buffer: kept while the size stays.
struct Work {
    size: (u32, u32),
    texs: [Tex; 5],
    bg_snap: wgpu::BindGroup,
    bg_stamp: wgpu::BindGroup,
    bg_straight: wgpu::BindGroup,
    staging: wgpu::Buffer,
    padded_row: u32,
}

/// A layer's bitmap on the GPU.
struct GpuLayer {
    generation: u64,
    size: (u32, u32),
    tex: wgpu::Texture,
    /// Whether `tex` carries a mip chain ([`Renderer::ensure_mips`]); only `composite_at` asks.
    mipped: bool,
    linear: wgpu::BindGroup,
    nearest: wgpu::BindGroup,
    /// Trilinear, for a draw that samples between mip levels.
    trilinear: wgpu::BindGroup,
}

pub struct Renderer {
    device: wgpu::Device,
    queue: wgpu::Queue,
    adapter_name: String,
    max_texture: u32,
    bgl_u: wgpu::BindGroupLayout,
    bgl_tex: wgpu::BindGroupLayout,
    bgl_1: wgpu::BindGroupLayout,
    bgl_3: wgpu::BindGroupLayout,
    p_normal: wgpu::RenderPipeline,
    p_blend: wgpu::RenderPipeline,
    p_stripes: wgpu::RenderPipeline,
    p_stamp: wgpu::RenderPipeline,
    p_straight: wgpu::RenderPipeline,
    p_mip: wgpu::RenderPipeline,
    s_linear: wgpu::Sampler,
    s_nearest: wgpu::Sampler,
    s_trilinear: wgpu::Sampler,
    ubuf: wgpu::Buffer,
    ubuf_slots: u64,
    bg_u: wgpu::BindGroup,
    work: Option<Work>,
    textures: HashMap<(String, Level), GpuLayer>,
    background: Option<GpuLayer>,
}

fn premultiply(rgba: &[u8]) -> Vec<u8> {
    let mut out = vec![0u8; rgba.len()];
    for (o, i) in out.chunks_exact_mut(4).zip(rgba.chunks_exact(4)) {
        let a = i[3] as u32;
        o[0] = ((i[0] as u32 * a + 127) / 255) as u8;
        o[1] = ((i[1] as u32 * a + 127) / 255) as u8;
        o[2] = ((i[2] as u32 * a + 127) / 255) as u8;
        o[3] = i[3];
    }
    out
}

/// A CSS colour as `fillStyle` takes it, premultiplied: `#rgb`, `#rrggbb` or `#rrggbbaa`.
/// Anything else is no colour.
fn parse_colour(css: &str) -> Option<[f64; 4]> {
    let hex = css.trim().strip_prefix('#')?;
    let nibble = |c: char| c.to_digit(16).map(|v| v as f64);
    let chars: Vec<char> = hex.chars().collect();
    let (r, g, b, a) = match chars.len() {
        3 | 4 => {
            let v = |i: usize| nibble(chars[i]).map(|n| (n * 17.0) / 255.0);
            (
                v(0)?,
                v(1)?,
                v(2)?,
                if chars.len() == 4 { v(3)? } else { 1.0 },
            )
        }
        6 | 8 => {
            let v = |i: usize| Some((nibble(chars[i])? * 16.0 + nibble(chars[i + 1])?) / 255.0);
            (
                v(0)?,
                v(2)?,
                v(4)?,
                if chars.len() == 8 { v(6)? } else { 1.0 },
            )
        }
        _ => return None,
    };
    Some([r * a, g * a, b * a, a])
}

fn tex_desc(w: u32, h: u32, usage: wgpu::TextureUsages) -> wgpu::TextureDescriptor<'static> {
    wgpu::TextureDescriptor {
        label: None,
        size: wgpu::Extent3d {
            width: w,
            height: h,
            depth_or_array_layers: 1,
        },
        mip_level_count: 1,
        sample_count: 1,
        dimension: wgpu::TextureDimension::D2,
        format: FORMAT,
        usage,
        view_formats: &[],
    }
}

impl Renderer {
    /// A headless renderer on the best adapter: no window, no surface. The error says why there
    /// is none (this build has the Metal backend only, so anything but macOS finds no adapter).
    pub fn new() -> Result<Renderer, RenderError> {
        // wgpu panics in `Instance::new` when no compiled backend runs on this platform (Metal on
        // Linux CI), so ask first and turn that into the same "no adapter" as a missing GPU.
        if wgpu::Instance::enabled_backend_features().is_empty() {
            return Err(RenderError::NoAdapter(
                "no wgpu backend for this platform (the render crate is built with the Metal \
                 backend only)"
                    .into(),
            ));
        }
        let instance = wgpu::Instance::new(&wgpu::InstanceDescriptor {
            backends: wgpu::Backends::all(),
            ..Default::default()
        });
        let adapter = pollster::block_on(instance.request_adapter(&wgpu::RequestAdapterOptions {
            power_preference: wgpu::PowerPreference::HighPerformance,
            ..Default::default()
        }))
        .map_err(|e| {
            RenderError::NoAdapter(format!(
                "{e} (the render crate is built with the Metal backend only)"
            ))
        })?;
        let info = adapter.get_info();
        let limits = adapter.limits();
        let (device, queue) = pollster::block_on(adapter.request_device(&wgpu::DeviceDescriptor {
            label: None,
            required_features: wgpu::Features::empty(),
            required_limits: limits.clone(),
            ..Default::default()
        }))
        .map_err(|e| RenderError::Device(e.to_string()))?;

        let shader = device.create_shader_module(wgpu::ShaderModuleDescriptor {
            label: Some("oblique-render"),
            source: wgpu::ShaderSource::Wgsl(SHADER.into()),
        });
        let frag = wgpu::ShaderStages::FRAGMENT;
        let bgl_u = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: None,
            entries: &[wgpu::BindGroupLayoutEntry {
                binding: 0,
                visibility: wgpu::ShaderStages::VERTEX | frag,
                ty: wgpu::BindingType::Buffer {
                    ty: wgpu::BufferBindingType::Uniform,
                    has_dynamic_offset: true,
                    min_binding_size: wgpu::BufferSize::new(std::mem::size_of::<Uniforms>() as u64),
                },
                count: None,
            }],
        });
        let tex_entry = |binding: u32, filterable: bool| wgpu::BindGroupLayoutEntry {
            binding,
            visibility: frag,
            ty: wgpu::BindingType::Texture {
                sample_type: wgpu::TextureSampleType::Float { filterable },
                view_dimension: wgpu::TextureViewDimension::D2,
                multisampled: false,
            },
            count: None,
        };
        let bgl_tex = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: None,
            entries: &[
                tex_entry(0, true),
                wgpu::BindGroupLayoutEntry {
                    binding: 1,
                    visibility: frag,
                    ty: wgpu::BindingType::Sampler(wgpu::SamplerBindingType::Filtering),
                    count: None,
                },
            ],
        });
        let bgl_1 = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: None,
            entries: &[tex_entry(0, false)],
        });
        let bgl_3 = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: None,
            entries: &[
                tex_entry(0, false),
                tex_entry(1, false),
                tex_entry(2, false),
            ],
        });
        let layout = |bgls: &[&wgpu::BindGroupLayout]| {
            device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
                label: None,
                bind_group_layouts: bgls,
                push_constant_ranges: &[],
            })
        };
        let over = wgpu::BlendComponent {
            src_factor: wgpu::BlendFactor::One,
            dst_factor: wgpu::BlendFactor::OneMinusSrcAlpha,
            operation: wgpu::BlendOperation::Add,
        };
        let over = Some(wgpu::BlendState {
            color: over,
            alpha: over,
        });
        let pipe = |l: &wgpu::PipelineLayout, vs: &str, fs: &str, blend| {
            device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
                label: Some(fs),
                layout: Some(l),
                vertex: wgpu::VertexState {
                    module: &shader,
                    entry_point: Some(vs),
                    compilation_options: Default::default(),
                    buffers: &[],
                },
                fragment: Some(wgpu::FragmentState {
                    module: &shader,
                    entry_point: Some(fs),
                    compilation_options: Default::default(),
                    targets: &[Some(wgpu::ColorTargetState {
                        format: FORMAT,
                        blend,
                        write_mask: wgpu::ColorWrites::ALL,
                    })],
                }),
                primitive: wgpu::PrimitiveState::default(),
                depth_stencil: None,
                multisample: wgpu::MultisampleState::default(),
                multiview: None,
                cache: None,
            })
        };
        let l_normal = layout(&[&bgl_u, &bgl_tex]);
        let l_blend = layout(&[&bgl_u, &bgl_tex, &bgl_1]);
        let l_stripes = layout(&[&bgl_u]);
        let l_stamp = layout(&[&bgl_3]);
        let l_straight = layout(&[&bgl_1]);
        let p_normal = pipe(&l_normal, "vs", "fs_normal", over);
        let p_blend = pipe(&l_blend, "vs", "fs_blend", None);
        let p_stripes = pipe(&l_stripes, "vs", "fs_stripes", over);
        let p_stamp = pipe(&l_stamp, "vs_full", "fs_stamp", None);
        let p_straight = pipe(&l_straight, "vs_full", "fs_straight", None);
        let p_mip = pipe(&l_straight, "vs_full", "fs_mip", None);

        let sampler = |mode| {
            device.create_sampler(&wgpu::SamplerDescriptor {
                mag_filter: mode,
                min_filter: mode,
                ..Default::default()
            })
        };
        let s_linear = sampler(wgpu::FilterMode::Linear);
        let s_nearest = sampler(wgpu::FilterMode::Nearest);
        let s_trilinear = device.create_sampler(&wgpu::SamplerDescriptor {
            mag_filter: wgpu::FilterMode::Linear,
            min_filter: wgpu::FilterMode::Linear,
            mipmap_filter: wgpu::FilterMode::Linear,
            ..Default::default()
        });

        let (ubuf, ubuf_slots, bg_u) = Self::uniform_buffer(&device, &bgl_u, 16);
        Ok(Renderer {
            adapter_name: format!("{} ({:?})", info.name, info.backend),
            max_texture: limits.max_texture_dimension_2d,
            device,
            queue,
            bgl_u,
            bgl_tex,
            bgl_1,
            bgl_3,
            p_normal,
            p_blend,
            p_stripes,
            p_stamp,
            p_straight,
            p_mip,
            s_linear,
            s_nearest,
            s_trilinear,
            ubuf,
            ubuf_slots,
            bg_u,
            work: None,
            textures: HashMap::new(),
            background: None,
        })
    }

    fn work(&self) -> &Work {
        self.work.as_ref().expect("work")
    }

    fn view(&self, s: Slot) -> &wgpu::TextureView {
        &self.work().texs[s as usize].view
    }

    /// The adapter's name and backend, for logs.
    pub fn adapter(&self) -> &str {
        &self.adapter_name
    }

    fn uniform_buffer(
        device: &wgpu::Device,
        bgl_u: &wgpu::BindGroupLayout,
        slots: u64,
    ) -> (wgpu::Buffer, u64, wgpu::BindGroup) {
        let buf = device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("uniforms"),
            size: slots * STRIDE,
            usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
            mapped_at_creation: false,
        });
        let bg = device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: None,
            layout: bgl_u,
            entries: &[wgpu::BindGroupEntry {
                binding: 0,
                resource: wgpu::BindingResource::Buffer(wgpu::BufferBinding {
                    buffer: &buf,
                    offset: 0,
                    size: wgpu::BufferSize::new(std::mem::size_of::<Uniforms>() as u64),
                }),
            }],
        });
        (buf, slots, bg)
    }

    fn tex_bind_group(&self, view: &wgpu::TextureView, sampler: &wgpu::Sampler) -> wgpu::BindGroup {
        self.device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: None,
            layout: &self.bgl_tex,
            entries: &[
                wgpu::BindGroupEntry {
                    binding: 0,
                    resource: wgpu::BindingResource::TextureView(view),
                },
                wgpu::BindGroupEntry {
                    binding: 1,
                    resource: wgpu::BindingResource::Sampler(sampler),
                },
            ],
        })
    }

    /// Premultiplies and uploads a bitmap: once per write.
    fn upload(&self, bitmap: &Bitmap, generation: u64) -> Result<GpuLayer, RenderError> {
        let (w, h) = (bitmap.width, bitmap.height);
        if w > self.max_texture || h > self.max_texture {
            return Err(RenderError::Bitmap(format!(
                "{w} x {h} is past this GPU's {} px texture limit",
                self.max_texture
            )));
        }
        let tex = self.device.create_texture(&tex_desc(
            w,
            h,
            wgpu::TextureUsages::TEXTURE_BINDING
                | wgpu::TextureUsages::COPY_DST
                | wgpu::TextureUsages::COPY_SRC,
        ));
        self.queue.write_texture(
            wgpu::TexelCopyTextureInfo {
                texture: &tex,
                mip_level: 0,
                origin: wgpu::Origin3d::ZERO,
                aspect: wgpu::TextureAspect::All,
            },
            &premultiply(&bitmap.rgba),
            wgpu::TexelCopyBufferLayout {
                offset: 0,
                bytes_per_row: Some(w * 4),
                rows_per_image: Some(h),
            },
            wgpu::Extent3d {
                width: w,
                height: h,
                depth_or_array_layers: 1,
            },
        );
        Ok(self.gpu_layer(tex, generation, (w, h), false))
    }

    fn gpu_layer(
        &self,
        tex: wgpu::Texture,
        generation: u64,
        size: (u32, u32),
        mipped: bool,
    ) -> GpuLayer {
        let view = tex.create_view(&Default::default());
        GpuLayer {
            generation,
            size,
            linear: self.tex_bind_group(&view, &self.s_linear),
            nearest: self.tex_bind_group(&view, &self.s_nearest),
            trilinear: self.tex_bind_group(&view, &self.s_trilinear),
            mipped,
            tex,
        }
    }

    /// Gives `gl` a mip chain, if it hasn't one: each level the area average of the one above
    /// (`fs_mip`, on the premultiplied texels the layer shaders sample). Made once per bitmap
    /// generation, the first time a `composite_at` draws it smaller than it is.
    fn ensure_mips(&self, gl: &mut GpuLayer) {
        let (w, h) = gl.size;
        let levels = 32 - w.max(h).leading_zeros();
        if gl.mipped || levels < 2 {
            return;
        }
        let mut desc = tex_desc(
            w,
            h,
            wgpu::TextureUsages::TEXTURE_BINDING
                | wgpu::TextureUsages::COPY_DST
                | wgpu::TextureUsages::COPY_SRC
                | wgpu::TextureUsages::RENDER_ATTACHMENT,
        );
        desc.mip_level_count = levels;
        let tex = self.device.create_texture(&desc);
        let mut enc = self.device.create_command_encoder(&Default::default());
        fn level0(t: &wgpu::Texture) -> wgpu::TexelCopyTextureInfo<'_> {
            wgpu::TexelCopyTextureInfo {
                texture: t,
                mip_level: 0,
                origin: wgpu::Origin3d::ZERO,
                aspect: wgpu::TextureAspect::All,
            }
        }
        enc.copy_texture_to_texture(
            level0(&gl.tex),
            level0(&tex),
            wgpu::Extent3d {
                width: w,
                height: h,
                depth_or_array_layers: 1,
            },
        );
        let level_view = |level: u32| {
            tex.create_view(&wgpu::TextureViewDescriptor {
                base_mip_level: level,
                mip_level_count: Some(1),
                ..Default::default()
            })
        };
        for k in 1..levels {
            let (src, dst) = (level_view(k - 1), level_view(k));
            let bind = self.device.create_bind_group(&wgpu::BindGroupDescriptor {
                label: None,
                layout: &self.bgl_1,
                entries: &[wgpu::BindGroupEntry {
                    binding: 0,
                    resource: wgpu::BindingResource::TextureView(&src),
                }],
            });
            let mut p = begin_pass(&mut enc, &dst, Some(wgpu::Color::TRANSPARENT));
            p.set_pipeline(&self.p_mip);
            p.set_bind_group(0, &bind, &[]);
            p.draw(0..3, 0..1);
        }
        self.queue.submit([enc.finish()]);
        *gl = self.gpu_layer(tex, gl.generation, gl.size, true);
    }

    /// Uploads what the composite will draw and isn't on the GPU yet, and drops textures whose
    /// bitmap was replaced or removed.
    fn sync(&mut self, plan: &Plan, layers: &Layers, target: Target) -> Result<(), RenderError> {
        self.textures.retain(|(id, lvl), g| {
            layers
                .nodes
                .get(id)
                .and_then(|l| l.get(lvl))
                .is_some_and(|e| e.generation == g.generation)
        });
        for node in &plan.nodes {
            if node.output != Output::Image && node.output != Output::Mask {
                continue;
            }
            let Some(p) = layers.pick_best(&node.id, request_level(node, target.pick)) else {
                continue;
            };
            let key = (node.id.clone(), p.level);
            if !self.textures.contains_key(&key) {
                let layer = self.upload(&p.entry.bitmap, p.entry.generation)?;
                self.textures.insert(key.clone(), layer);
            }
            if target.minify && node.visible {
                let dest = plan.dest_size_at(node, target.scale);
                let node_m = node_aff(node, target.scale, dest);
                let size = (p.entry.bitmap.width, p.entry.bitmap.height);
                let m = image_aff(plan, node, &node_m, p.entry.rect, target.scale, size);
                if minification(&m) > 1.0 {
                    if let Some(mut gl) = self.textures.remove(&key) {
                        self.ensure_mips(&mut gl);
                        self.textures.insert(key, gl);
                    }
                }
            }
        }
        match (&layers.background, &self.background) {
            (Some((_, g)), Some(have)) if have.generation == *g => {}
            (Some((bitmap, g)), _) => self.background = Some(self.upload(bitmap, *g)?),
            (None, _) => self.background = None,
        }
        if target.minify {
            if let (Some(Background::Image { source_size, .. }), Some(mut bg)) =
                (&plan.background, self.background.take())
            {
                let m = background_aff(source_size, target.scale, bg.size);
                if minification(&m) > 1.0 {
                    self.ensure_mips(&mut bg);
                }
                self.background = Some(bg);
            }
        }
        Ok(())
    }

    fn work_for(&mut self, size: (u32, u32)) -> Result<(), RenderError> {
        if self.work.as_ref().is_some_and(|w| w.size == size) {
            return Ok(());
        }
        if size.0 > self.max_texture || size.1 > self.max_texture {
            return Err(RenderError::Bitmap(format!(
                "a {} x {} buffer is past this GPU's {} px texture limit",
                size.0, size.1, self.max_texture
            )));
        }
        let usage = wgpu::TextureUsages::RENDER_ATTACHMENT
            | wgpu::TextureUsages::TEXTURE_BINDING
            | wgpu::TextureUsages::COPY_SRC
            | wgpu::TextureUsages::COPY_DST;
        let make = || {
            let tex = self.device.create_texture(&tex_desc(size.0, size.1, usage));
            let view = tex.create_view(&Default::default());
            Tex { tex, view }
        };
        // Slot order: Target, Scratch, Plane, Snap, Out
        let texs = [make(), make(), make(), make(), make()];
        let bg1 = |v: &wgpu::TextureView| {
            self.device.create_bind_group(&wgpu::BindGroupDescriptor {
                label: None,
                layout: &self.bgl_1,
                entries: &[wgpu::BindGroupEntry {
                    binding: 0,
                    resource: wgpu::BindingResource::TextureView(v),
                }],
            })
        };
        let bg_stamp = self.device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: None,
            layout: &self.bgl_3,
            entries: &[
                wgpu::BindGroupEntry {
                    binding: 0,
                    resource: wgpu::BindingResource::TextureView(&texs[Slot::Snap as usize].view),
                },
                wgpu::BindGroupEntry {
                    binding: 1,
                    resource: wgpu::BindingResource::TextureView(
                        &texs[Slot::Scratch as usize].view,
                    ),
                },
                wgpu::BindGroupEntry {
                    binding: 2,
                    resource: wgpu::BindingResource::TextureView(&texs[Slot::Plane as usize].view),
                },
            ],
        });
        let padded_row = (size.0 * 4).div_ceil(256) * 256;
        let staging = self.device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("readback"),
            size: padded_row as u64 * size.1 as u64,
            usage: wgpu::BufferUsages::MAP_READ | wgpu::BufferUsages::COPY_DST,
            mapped_at_creation: false,
        });
        self.work = Some(Work {
            size,
            bg_snap: bg1(&texs[Slot::Snap as usize].view),
            bg_stamp,
            bg_straight: bg1(&texs[Slot::Target as usize].view),
            texs,
            staging,
            padded_row,
        });
        Ok(())
    }

    /// Composites `plan` over `layers` at `level` and reads the frame back as straight-alpha
    /// RGBA8: `buffer_size(plan.document_size, level)` pixels, the bytes `getImageData` gives on
    /// today's buffer. Layers upload on first use and stay.
    pub fn composite(
        &mut self,
        plan: &Plan,
        layers: &Layers,
        level: Level,
    ) -> Result<Rgba8, RenderError> {
        let size = crate::buffer_size(plan.document_size, level);
        let target = Target {
            pick: level,
            scale: level.factor(),
            // the bytes export, `oblique render` and the parity baselines pin: bilinear, as ever
            minify: false,
        };
        self.guarded(plan, layers, target, size)
    }

    /// Composites `plan` over `layers` into a frame of `size` pixels (the document's aspect; the
    /// caller works it out) and reads it back as straight-alpha RGBA8. Each layer contributes the
    /// best fresh bitmap it holds (`Level::BEST_FIRST`: baked, else working, else draft),
    /// whatever the frame's size, and one drawn smaller than its bitmap is area averaged from a
    /// mip chain (built once per bitmap, on first need) so fine marks keep their tone instead of
    /// aliasing. At one bitmap pixel per frame pixel or more it draws as [`Renderer::composite`].
    pub fn composite_at(
        &mut self,
        plan: &Plan,
        layers: &Layers,
        size: (u32, u32),
    ) -> Result<Rgba8, RenderError> {
        self.composite_at_sampling(plan, layers, size, true)
    }

    fn composite_at_sampling(
        &mut self,
        plan: &Plan,
        layers: &Layers,
        size: (u32, u32),
        minify: bool,
    ) -> Result<Rgba8, RenderError> {
        let [doc_w, _] = plan.document_size;
        let target = Target {
            pick: Level::Baked,
            scale: if doc_w > 0.0 {
                size.0 as f64 / doc_w
            } else {
                1.0
            },
            minify,
        };
        self.guarded(plan, layers, target, size)
    }

    fn guarded(
        &mut self,
        plan: &Plan,
        layers: &Layers,
        target: Target,
        size: (u32, u32),
    ) -> Result<Rgba8, RenderError> {
        self.device.push_error_scope(wgpu::ErrorFilter::Validation);
        let result = self.composite_inner(plan, layers, target, size);
        let failed = pollster::block_on(self.device.pop_error_scope());
        if let Some(e) = failed {
            return Err(RenderError::Device(e.to_string()));
        }
        result
    }

    fn composite_inner(
        &mut self,
        plan: &Plan,
        layers: &Layers,
        target: Target,
        size: (u32, u32),
    ) -> Result<Rgba8, RenderError> {
        self.sync(plan, layers, target)?;
        self.work_for(size)?;
        let slots_needed = plan.nodes.len() as u64 + 3;
        if slots_needed > self.ubuf_slots {
            let (buf, slots, bg) =
                Self::uniform_buffer(&self.device, &self.bgl_u, slots_needed.next_power_of_two());
            self.ubuf = buf;
            self.ubuf_slots = slots;
            self.bg_u = bg;
        }

        let [doc_w, doc_h] = plan.document_size;
        let mut enc = self.device.create_command_encoder(&Default::default());
        let mut frame = Frame {
            r: self,
            enc: &mut enc,
            plan,
            layers,
            target,
            next_slot: 0,
        };
        if doc_w > 0.0 && doc_h > 0.0 {
            frame.draw_scene();
        } else {
            frame.clear(Slot::Target, wgpu::Color::TRANSPARENT);
        }
        frame.finish();
        let work = self.work.as_ref().expect("work");
        self.queue.submit([enc.finish()]);

        // read back
        let slice = work.staging.slice(..);
        let (tx, rx) = std::sync::mpsc::channel();
        slice.map_async(wgpu::MapMode::Read, move |r| {
            let _ = tx.send(r);
        });
        self.device
            .poll(wgpu::PollType::Wait)
            .map_err(|e| RenderError::Device(format!("{e:?}")))?;
        rx.recv()
            .map_err(|e| RenderError::Device(e.to_string()))?
            .map_err(|e| RenderError::Device(e.to_string()))?;
        let row = size.0 as usize * 4;
        let mut data = vec![0u8; row * size.1 as usize];
        {
            let mapped = slice.get_mapped_range();
            for y in 0..size.1 as usize {
                let from = y * work.padded_row as usize;
                data[y * row..(y + 1) * row].copy_from_slice(&mapped[from..from + row]);
            }
        }
        work.staging.unmap();
        Ok(Rgba8 {
            width: size.0,
            height: size.1,
            data,
        })
    }
}

/// Locked nodes ask for their baked cook whatever the composite's level; the draw is still
/// sized to the composite's level so a locked node never mismatches its siblings.
fn request_level(node: &PlanNode, level: Level) -> Level {
    if node.locked {
        Level::Baked
    } else {
        level
    }
}

/// The node's own space to the frame (`withNodeTransform`): translate by the scaled `(x, y)`,
/// then rotate and scale about the node's frame centre. `dest` is the frame the node occupies,
/// scaled.
fn node_aff(node: &PlanNode, scale: f64, dest: [f64; 2]) -> Aff {
    let Some(t) = node.transform else {
        return Aff::IDENTITY;
    };
    let (cx, cy) = (dest[0] / 2.0, dest[1] / 2.0);
    Aff::translate(t.x * scale, t.y * scale)
        .mul(Aff::translate(cx, cy))
        .mul(Aff::rotate(t.rotation))
        .mul(Aff::scale(t.scale_x, t.scale_y))
        .mul(Aff::translate(-cx, -cy))
}

/// `drawAtRect`: a node's bitmap (`size` pixels) to the frame, given where it sits in the node's
/// space: the raster rect it was cooked over, or the logical frame at the origin.
fn image_aff(
    plan: &Plan,
    node: &PlanNode,
    node_m: &Aff,
    rect: Option<Rect>,
    scale: f64,
    size: (u32, u32),
) -> Aff {
    let rect = rect.unwrap_or_else(|| {
        let [w, h] = plan.logical_frame(node);
        Rect {
            x: 0.0,
            y: 0.0,
            w,
            h,
        }
    });
    node_m
        .mul(Aff::translate(rect.x * scale, rect.y * scale))
        .mul(Aff::scale(
            rect.w * scale / size.0 as f64,
            rect.h * scale / size.1 as f64,
        ))
}

/// An image background: native size, top left, scaled like every other draw.
fn background_aff(source_size: &[f64; 2], scale: f64, size: (u32, u32)) -> Aff {
    Aff::scale(
        source_size[0] * scale / size.0 as f64,
        source_size[1] * scale / size.1 as f64,
    )
}

/// Bitmap pixels under one frame pixel, along the worse axis: above 1 the draw is a
/// minification, the footprint a mip level is picked for.
fn minification(m: &Aff) -> f64 {
    let Some(inv) = m.invert() else {
        return 1.0;
    };
    let [a, b, c, d, _, _] = inv.0;
    let rho = a.hypot(b).max(c.hypot(d));
    // a rotated 1:1 draw is 1 plus rounding, not a minification
    if rho > 1.0 + 1e-3 {
        rho
    } else {
        1.0
    }
}

fn begin_pass<'e>(
    enc: &'e mut wgpu::CommandEncoder,
    view: &wgpu::TextureView,
    clear: Option<wgpu::Color>,
) -> wgpu::RenderPass<'e> {
    enc.begin_render_pass(&wgpu::RenderPassDescriptor {
        label: None,
        color_attachments: &[Some(wgpu::RenderPassColorAttachment {
            view,
            resolve_target: None,
            depth_slice: None,
            ops: wgpu::Operations {
                load: match clear {
                    Some(c) => wgpu::LoadOp::Clear(c),
                    None => wgpu::LoadOp::Load,
                },
                store: wgpu::StoreOp::Store,
            },
        })],
        depth_stencil_attachment: None,
        timestamp_writes: None,
        occlusion_query_set: None,
    })
}

/// One composite in flight: the encoder and what it is drawing.
struct Frame<'a> {
    r: &'a Renderer,
    enc: &'a mut wgpu::CommandEncoder,
    plan: &'a Plan,
    layers: &'a Layers,
    target: Target,
    next_slot: u64,
}

impl Frame<'_> {
    fn work(&self) -> &Work {
        self.r.work()
    }

    fn factor(&self) -> f64 {
        self.target.scale
    }

    fn clear(&mut self, dst: Slot, colour: wgpu::Color) {
        let r = self.r;
        drop(begin_pass(self.enc, r.view(dst), Some(colour)));
    }

    fn copy(&mut self, src: Slot, dst: Slot, region: Option<[u32; 4]>) {
        let (w, h) = self.work().size;
        let [x0, y0, x1, y1] = region.unwrap_or([0, 0, w, h]);
        let info = |s: Slot| wgpu::TexelCopyTextureInfo {
            texture: &self.r.work.as_ref().expect("work").texs[s as usize].tex,
            mip_level: 0,
            origin: wgpu::Origin3d { x: x0, y: y0, z: 0 },
            aspect: wgpu::TextureAspect::All,
        };
        self.enc.copy_texture_to_texture(
            info(src),
            info(dst),
            wgpu::Extent3d {
                width: x1 - x0,
                height: y1 - y0,
                depth_or_array_layers: 1,
            },
        );
    }

    // ---- the walk (compositeScene) ----

    fn draw_scene(&mut self) {
        let colour = match &self.plan.background {
            Some(Background::Colour(css)) => parse_colour(css),
            _ => None,
        };
        let [r, g, b, a] = colour.unwrap_or([0.0; 4]);
        self.clear(Slot::Target, wgpu::Color { r, g, b, a });

        // Native size, top left, level-scaled like every other draw. Drawn only once its
        // picture is decoded: never stale content.
        if let Some(Background::Image { source_size, .. }) = &self.plan.background {
            if let Some(bg) = &self.r.background {
                let m = background_aff(source_size, self.factor(), bg.size);
                self.draw_image(Slot::Target, bg, &m, 1.0, Blend::Normal);
            }
        }

        for span in self.plan.spans() {
            match span.mask {
                Some(mask) => self.draw_masked_span(&span.content, mask),
                None => self.draw_content(Slot::Target, &span.content),
            }
        }
    }

    /// `drawSpanContent`: a plain run of nodes straight onto `dst`.
    fn draw_content(&mut self, dst: Slot, content: &[usize]) {
        let plan = self.plan;
        for &i in content {
            let node = &plan.nodes[i];
            if !node.visible || node.output != Output::Image {
                continue;
            }
            let [dest_w, dest_h] = plan.dest_size_at(node, self.factor());
            let node_m = self.node_matrix(node, dest_w, dest_h);

            if node.kind == NodeKind::Pixel && self.layers.is_source_missing(&node.id) {
                // Diagnostic chrome, not scene content: always plain source-over, full alpha.
                self.draw_stripes(dst, &node_m, dest_w, dest_h);
                continue;
            }
            let Some(picked) = self
                .layers
                .pick_best(&node.id, request_level(node, self.target.pick))
            else {
                continue; // still cooking (or not yet imported): draws nothing
            };
            self.draw_node_image(dst, node, &picked, &node_m, node.opacity, node.blend);
        }
    }

    /// `drawMaskedSpan`: the content composited into a scratch seeded from the backdrop, then
    /// stamped back through the mask node's own raster. The mask node is never drawn as content:
    /// its blend and opacity are ignored and its raster only supplies the clip's alpha.
    fn draw_masked_span(&mut self, content: &[usize], mask: usize) {
        if content.is_empty() {
            return; // mask at the stack bottom: nothing to clip
        }
        let plan = self.plan;
        let mask_node = &plan.nodes[mask];
        if !mask_node.visible {
            // a hidden mask stops clipping: its span draws unclipped
            self.draw_content(Slot::Target, content);
            return;
        }
        let Some(picked) = self
            .layers
            .pick_best(&mask_node.id, request_level(mask_node, self.target.pick))
        else {
            return; // the mask is still cooking: draw nothing rather than show it unclipped
        };

        self.copy(Slot::Target, Slot::Scratch, None);
        self.draw_content(Slot::Scratch, content);

        // The mask's coverage M, drawn alone, so outside its own rect M is 0 (as Canvas clears
        // outside the image a destination-in draws).
        self.clear(Slot::Plane, wgpu::Color::TRANSPARENT);
        let [mw, mh] = plan.dest_size_at(mask_node, self.factor());
        let node_m = self.node_matrix(mask_node, mw, mh);
        self.draw_node_image(Slot::Plane, mask_node, &picked, &node_m, 1.0, Blend::Normal);

        // backdrop * (1 - M) + blended * M
        self.copy(Slot::Target, Slot::Snap, None);
        let r = self.r;
        let mut p = begin_pass(self.enc, r.view(Slot::Target), None);
        p.set_pipeline(&r.p_stamp);
        p.set_bind_group(0, &r.work().bg_stamp, &[]);
        p.draw(0..3, 0..1);
    }

    /// The node's own space to the buffer (`withNodeTransform`): translate by the level-scaled
    /// `(x, y)`, then rotate and scale about the node's frame centre.
    fn node_matrix(&self, node: &PlanNode, dest_w: f64, dest_h: f64) -> Aff {
        node_aff(node, self.factor(), [dest_w, dest_h])
    }

    /// `drawAtRect`: the bitmap where it sits in the node's space, at the raster rect it was
    /// cooked over scaled by the composite's factor; no rect = the logical frame at the origin.
    fn draw_node_image(
        &mut self,
        dst: Slot,
        node: &PlanNode,
        picked: &Picked<'_>,
        node_m: &Aff,
        opacity: f64,
        blend: Blend,
    ) {
        let Some(gl) = self.r.textures.get(&(node.id.clone(), picked.level)) else {
            return;
        };
        let size = (picked.entry.bitmap.width, picked.entry.bitmap.height);
        debug_assert_eq!(size, gl.size);
        let m = image_aff(
            self.plan,
            node,
            node_m,
            picked.entry.rect,
            self.factor(),
            size,
        );
        self.draw_image(dst, gl, &m, opacity, blend);
    }

    // ---- quads ----

    fn take_slot(&mut self) -> u32 {
        let s = self.next_slot;
        self.next_slot += 1;
        debug_assert!(s < self.r.ubuf_slots);
        s as u32
    }

    /// The box a local rectangle covers in the buffer, a pixel wider each side for the
    /// antialiased edge, or `None` if nothing of it is on the buffer.
    fn bounds(&self, m: &Aff, local: (f32, f32)) -> Option<[u32; 4]> {
        let (bw, bh) = self.work().size;
        let pts = [
            (0.0, 0.0),
            (local.0 as f64, 0.0),
            (0.0, local.1 as f64),
            (local.0 as f64, local.1 as f64),
        ]
        .map(|(x, y)| m.apply(x, y));
        let lo = |f: fn(&(f64, f64)) -> f64| pts.iter().map(f).fold(f64::MAX, f64::min);
        let hi = |f: fn(&(f64, f64)) -> f64| pts.iter().map(f).fold(f64::MIN, f64::max);
        let x0 = (lo(|p| p.0).floor() - 1.0).max(0.0);
        let y0 = (lo(|p| p.1).floor() - 1.0).max(0.0);
        let x1 = (hi(|p| p.0).ceil() + 1.0).min(bw as f64);
        let y1 = (hi(|p| p.1).ceil() + 1.0).min(bh as f64);
        if !(x1 > x0 && y1 > y0) {
            return None;
        }
        Some([x0 as u32, y0 as u32, x1 as u32, y1 as u32])
    }

    /// Writes one draw's uniforms. `None` if the draw covers nothing.
    fn uniforms(
        &mut self,
        m: &Aff,
        local: (f32, f32),
        opacity: f32,
        blend: u32,
        stripe: f32,
        lod: f32,
    ) -> Option<(u32, [u32; 4])> {
        let inv = m.invert()?;
        let bb = self.bounds(m, local)?;
        let [a, b, c, d, e, f] = inv.0;
        let (bw, bh) = self.work().size;
        let u = Uniforms {
            r0: [a as f32, c as f32, e as f32, (a * a + c * c).sqrt() as f32],
            r1: [b as f32, d as f32, f as f32, (b * b + d * d).sqrt() as f32],
            p: [local.0, local.1, opacity, blend as f32],
            bb: [bb[0] as f32, bb[1] as f32, bb[2] as f32, bb[3] as f32],
            tgt: [bw as f32, bh as f32, 0.0, 0.0],
            q: [stripe, lod, 0.0, 0.0],
        };
        let slot = self.take_slot();
        self.r
            .queue
            .write_buffer(&self.r.ubuf, slot as u64 * STRIDE, bytemuck::bytes_of(&u));
        Some((slot, bb))
    }

    /// A bitmap onto `dst`; `m` maps the bitmap's pixels to the buffer.
    fn draw_image(&mut self, dst: Slot, gl: &GpuLayer, m: &Aff, opacity: f64, blend: Blend) {
        let local = (gl.size.0 as f32, gl.size.1 as f32);
        let id = blend.shader_id();
        // a layer drawn smaller than its bitmap samples the mip level its footprint matches
        let rho = minification(m);
        let lod = if self.target.minify && gl.mipped && rho > 1.0 {
            rho.log2() as f32
        } else {
            0.0
        };
        let Some((slot, bb)) = self.uniforms(m, local, opacity as f32, id, 0.0, lod) else {
            return;
        };
        if id != 0 {
            self.copy(dst, Slot::Snap, Some(bb));
        }
        let bind = if lod > 0.0 {
            &gl.trilinear
        } else if m.is_pixel_aligned() {
            &gl.nearest
        } else {
            &gl.linear
        };
        let r = self.r;
        let bg_snap = &r.work().bg_snap;
        let mut p = begin_pass(self.enc, r.view(dst), None);
        p.set_pipeline(if id == 0 { &r.p_normal } else { &r.p_blend });
        p.set_bind_group(0, &r.bg_u, &[(slot as u64 * STRIDE) as u32]);
        p.set_bind_group(1, bind, &[]);
        if id != 0 {
            p.set_bind_group(2, bg_snap, &[]);
        }
        p.draw(0..6, 0..1);
    }

    /// `drawStripedPlaceholder`: in the node's frame `w` x `h`, stripes `max(8, round(min / 40))` wide.
    fn draw_stripes(&mut self, dst: Slot, node_m: &Aff, w: f64, h: f64) {
        let stripe = (w.min(h) / 40.0).round().max(8.0);
        let Some((slot, _)) =
            self.uniforms(node_m, (w as f32, h as f32), 1.0, 0, stripe as f32, 0.0)
        else {
            return;
        };
        let r = self.r;
        let mut p = begin_pass(self.enc, r.view(dst), None);
        p.set_pipeline(&r.p_stripes);
        p.set_bind_group(0, &r.bg_u, &[(slot as u64 * STRIDE) as u32]);
        p.draw(0..6, 0..1);
    }

    /// Premultiplied to straight alpha into `Out`, then the copy into the readback buffer.
    fn finish(&mut self) {
        let r = self.r;
        {
            let bg = &r.work().bg_straight;
            let mut p = begin_pass(self.enc, r.view(Slot::Out), None);
            p.set_pipeline(&r.p_straight);
            p.set_bind_group(0, bg, &[]);
            p.draw(0..3, 0..1);
        }
        let (w, h) = self.work().size;
        let work = r.work();
        self.enc.copy_texture_to_buffer(
            wgpu::TexelCopyTextureInfo {
                texture: &work.texs[Slot::Out as usize].tex,
                mip_level: 0,
                origin: wgpu::Origin3d::ZERO,
                aspect: wgpu::TextureAspect::All,
            },
            wgpu::TexelCopyBufferInfo {
                buffer: &work.staging,
                layout: wgpu::TexelCopyBufferLayout {
                    offset: 0,
                    bytes_per_row: Some(work.padded_row),
                    rows_per_image: Some(h),
                },
            },
            wgpu::Extent3d {
                width: w,
                height: h,
                depth_or_array_layers: 1,
            },
        );
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn colours_parse_as_css_hex_and_come_out_premultiplied() {
        let near = |a: [f64; 4], b: [f64; 4]| a.iter().zip(b).all(|(x, y)| (x - y).abs() < 1e-9);
        assert!(near(parse_colour("#ff0000").unwrap(), [1.0, 0.0, 0.0, 1.0]));
        assert!(near(parse_colour("#f00").unwrap(), [1.0, 0.0, 0.0, 1.0]));
        assert!(near(
            parse_colour("#262a33").unwrap(),
            [38.0 / 255.0, 42.0 / 255.0, 51.0 / 255.0, 1.0]
        ));
        let half = 128.0 / 255.0;
        assert!(near(
            parse_colour("#ffffff80").unwrap(),
            [half, half, half, half]
        ));
        assert!(parse_colour("rebeccapurple").is_none());
        assert!(parse_colour("#12").is_none());
    }

    #[test]
    fn premultiplying_rounds_to_nearest() {
        assert_eq!(premultiply(&[255, 128, 0, 255]), [255, 128, 0, 255]);
        assert_eq!(premultiply(&[255, 255, 255, 128]), [128, 128, 128, 128]);
        assert_eq!(premultiply(&[200, 100, 50, 0]), [0, 0, 0, 0]);
    }
}
