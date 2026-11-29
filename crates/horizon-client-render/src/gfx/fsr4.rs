//! PC-only AMD FidelityFX Super Resolution 4 bridge (`fsr4_prep.wgsl` + `horizon_hdr::fsr4`).
//!
//! Uses user-downloaded FidelityFX SDK v2.4.0 DLLs in `<game_home>/fsr4/`. Never crashes when DLLs
//! are missing or GPU/driver lacks FSR 4 support — instead records a clear error string so
//! `world_post` turns AA off with a message (`graphics::antialiasing_failed`).

use super::arm_asr::Camera;
use super::smaa::caught;
use super::world_post::UpscaleFrame;
use horizon_hdr::fsr4::{DispatchParams, Fsr4Context};
use std::sync::Mutex;
use std::time::Instant;

const COLOR_FORMAT: wgpu::TextureFormat = wgpu::TextureFormat::Rgba16Float;
const MV_FORMAT: wgpu::TextureFormat = wgpu::TextureFormat::Rg16Float;

#[repr(C)]
#[derive(Clone, Copy, bytemuck::Pod, bytemuck::Zeroable)]
struct Params {
    clip_to_prev_clip: [[f32; 4]; 4],
    render_size: [f32; 2],
    display_size: [f32; 2],
    jitter: [f32; 2],
    pad: [f32; 2],
}

struct Fsr4Runtime {
    ctx: Option<Fsr4Context>,
    last_frame: Instant,
}

const INIT_WGSL: &str = "
@group(0) @binding(0) var out_upscaled_init: texture_storage_2d<rgba16float, write>;
@compute @workgroup_size(1, 1) fn cs_init() {
    textureStore(out_upscaled_init, vec2(0, 0), vec4(0.0));
}
";

pub(super) struct Fsr4 {
    prep_layout: wgpu::BindGroupLayout,
    init_layout: wgpu::BindGroupLayout,
    finish_layout: wgpu::BindGroupLayout,
    empty_group: wgpu::BindGroup,
    init_out: wgpu::ComputePipeline,
    prep: wgpu::RenderPipeline,
    finish: wgpu::RenderPipeline,
    uniform: wgpu::Buffer,
    targets: Option<Targets>,
    runtime: Mutex<Fsr4Runtime>,
    sharpness: f32,
}

struct Targets {
    render: [u32; 2],
    output: [u32; 2],
    linear_color_tex: wgpu::Texture,
    mv_tex: wgpu::Texture,
    fsr4_out_tex: wgpu::Texture,
    depth_tex: wgpu::Texture,
    linear_color_view: wgpu::TextureView,
    mv_view: wgpu::TextureView,
    shown: wgpu::TextureView,
    prep_group: wgpu::BindGroup,
    init_group: wgpu::BindGroup,
    finish_group: wgpu::BindGroup,
    show: wgpu::BindGroup,
}

impl Fsr4 {
    /// Checks DLL presence, hardware/driver FSR 4 support, and builds prep/finish pipelines.
    pub(super) fn new(device: &wgpu::Device) -> Result<Self, String> {
        let dir = crate::fsr4_download::install_dir();
        if !crate::fsr4_download::is_installed() {
            return match crate::fsr4_download::status() {
                crate::fsr4_download::DownloadStatus::Unsupported(why) => Err(why),
                _ => Err(
                    "FSR 4 components are not downloaded yet (use the button in Graphics Settings)"
                        .to_owned(),
                ),
            };
        }
        // Validate that the loaded driver + SDK actually provides an FSR 4 context.
        let probe = Fsr4Context::new(device, &dir, [1920, 1080], [1920, 1080])?;
        log::info!("Horizon: FSR {} initialized", probe.version_name);
        drop(probe);

        caught(device, || Self::build(device))
    }

    fn build(device: &wgpu::Device) -> Self {
        let entry = |binding, visibility, ty| wgpu::BindGroupLayoutEntry {
            binding,
            visibility,
            ty,
            count: None,
        };
        let tex_ro = |binding, visibility| {
            entry(
                binding,
                visibility,
                wgpu::BindingType::Texture {
                    sample_type: wgpu::TextureSampleType::Float { filterable: false },
                    view_dimension: wgpu::TextureViewDimension::D2,
                    multisampled: false,
                },
            )
        };
        let tex_storage = |binding, format| {
            entry(
                binding,
                wgpu::ShaderStages::COMPUTE,
                wgpu::BindingType::StorageTexture {
                    access: wgpu::StorageTextureAccess::WriteOnly,
                    format,
                    view_dimension: wgpu::TextureViewDimension::D2,
                },
            )
        };
        let prep_layout = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("FSR 4 prep"),
            entries: &[
                entry(
                    0,
                    wgpu::ShaderStages::FRAGMENT,
                    wgpu::BindingType::Buffer {
                        ty: wgpu::BufferBindingType::Uniform,
                        has_dynamic_offset: false,
                        min_binding_size: None,
                    },
                ),
                tex_ro(1, wgpu::ShaderStages::FRAGMENT),
                tex_ro(2, wgpu::ShaderStages::FRAGMENT),
            ],
        });
        let init_layout = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("FSR 4 init"),
            entries: &[tex_storage(0, COLOR_FORMAT)],
        });
        let finish_layout = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("FSR 4 finish"),
            entries: &[
                tex_ro(0, wgpu::ShaderStages::FRAGMENT),
                tex_ro(1, wgpu::ShaderStages::FRAGMENT),
            ],
        });
        let module = device.create_shader_module(wgpu::ShaderModuleDescriptor {
            label: Some("Horizon FSR 4 prep"),
            source: wgpu::ShaderSource::Wgsl(include_str!("fsr4_prep.wgsl").into()),
        });
        let init_module = device.create_shader_module(wgpu::ShaderModuleDescriptor {
            label: Some("Horizon FSR 4 init"),
            source: wgpu::ShaderSource::Wgsl(INIT_WGSL.into()),
        });
        let empty_layout = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("FSR 4 empty"),
            entries: &[],
        });
        let empty_group = device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("FSR 4 empty"),
            layout: &empty_layout,
            entries: &[],
        });
        let init_pl = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
            label: Some("FSR 4 init"),
            bind_group_layouts: &[Some(&init_layout)],
            ..Default::default()
        });
        let prep_pl = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
            label: Some("FSR 4 prep"),
            bind_group_layouts: &[Some(&prep_layout)],
            ..Default::default()
        });
        let finish_pl = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
            label: Some("FSR 4 finish"),
            bind_group_layouts: &[Some(&empty_layout), Some(&finish_layout)],
            ..Default::default()
        });
        let init_out = device.create_compute_pipeline(&wgpu::ComputePipelineDescriptor {
            label: Some("FSR 4 init"),
            layout: Some(&init_pl),
            module: &init_module,
            entry_point: Some("cs_init"),
            compilation_options: Default::default(),
            cache: None,
        });
        let prep = device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
            label: Some("FSR 4 prep"),
            layout: Some(&prep_pl),
            vertex: wgpu::VertexState {
                module: &module,
                entry_point: Some("vs_full"),
                compilation_options: Default::default(),
                buffers: &[],
            },
            primitive: Default::default(),
            depth_stencil: None,
            multisample: Default::default(),
            fragment: Some(wgpu::FragmentState {
                module: &module,
                entry_point: Some("fs_prep"),
                compilation_options: Default::default(),
                targets: &[
                    Some(wgpu::ColorTargetState {
                        format: COLOR_FORMAT,
                        blend: None,
                        write_mask: wgpu::ColorWrites::ALL,
                    }),
                    Some(wgpu::ColorTargetState {
                        format: MV_FORMAT,
                        blend: None,
                        write_mask: wgpu::ColorWrites::ALL,
                    }),
                ],
            }),
            multiview_mask: None,
            cache: None,
        });
        let finish = device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
            label: Some("FSR 4 finish"),
            layout: Some(&finish_pl),
            vertex: wgpu::VertexState {
                module: &module,
                entry_point: Some("vs_full"),
                compilation_options: Default::default(),
                buffers: &[],
            },
            primitive: Default::default(),
            depth_stencil: None,
            multisample: Default::default(),
            fragment: Some(wgpu::FragmentState {
                module: &module,
                entry_point: Some("fs_finish"),
                compilation_options: Default::default(),
                targets: &[Some(wgpu::ColorTargetState {
                    format: COLOR_FORMAT,
                    blend: None,
                    write_mask: wgpu::ColorWrites::ALL,
                })],
            }),
            multiview_mask: None,
            cache: None,
        });
        let uniform = device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("FSR 4 prep"),
            size: std::mem::size_of::<Params>() as u64,
            usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
            mapped_at_creation: false,
        });
        Self {
            prep_layout,
            init_layout,
            finish_layout,
            empty_group,
            init_out,
            prep,
            finish,
            uniform,
            targets: None,
            runtime: Mutex::new(Fsr4Runtime {
                ctx: None,
                last_frame: Instant::now(),
            }),
            sharpness: 0.85,
        }
    }

    pub(super) fn set_sharpness(&mut self, sharpness: f32) {
        self.sharpness = sharpness.clamp(0.0, 1.0);
    }

    pub(super) fn forget(&mut self) {
        self.targets = None;
    }

    pub(super) fn fit(
        &mut self,
        device: &wgpu::Device,
        (color, depth): (&wgpu::TextureView, &wgpu::TextureView),
        (render, output): ([u32; 2], [u32; 2]),
        bind: impl Fn(&wgpu::TextureView) -> wgpu::BindGroup,
    ) -> Result<bool, String> {
        if self
            .targets
            .as_ref()
            .is_some_and(|t| t.render == render && t.output == output)
        {
            return Ok(false);
        }
        self.targets = None;
        let dir = crate::fsr4_download::install_dir();
        {
            let mut rt = self.runtime.lock().unwrap_or_else(|e| e.into_inner());
            rt.ctx = None;
            rt.ctx = Some(Fsr4Context::new(device, &dir, render, output)?);
        }

        let targets = caught(device, || {
            self.targets_for(device, (color, depth), (render, output), &bind)
        })?;
        self.targets = Some(targets);
        Ok(true)
    }

    fn targets_for(
        &self,
        device: &wgpu::Device,
        (color, depth): (&wgpu::TextureView, &wgpu::TextureView),
        (render, output): ([u32; 2], [u32; 2]),
        bind: &impl Fn(&wgpu::TextureView) -> wgpu::BindGroup,
    ) -> Targets {
        let render_tex = |label, size: [u32; 2], format| {
            device.create_texture(&wgpu::TextureDescriptor {
                label: Some(label),
                size: wgpu::Extent3d {
                    width: size[0],
                    height: size[1],
                    depth_or_array_layers: 1,
                },
                mip_level_count: 1,
                sample_count: 1,
                dimension: wgpu::TextureDimension::D2,
                format,
                usage: wgpu::TextureUsages::RENDER_ATTACHMENT
                    | wgpu::TextureUsages::TEXTURE_BINDING
                    | wgpu::TextureUsages::COPY_SRC,
                view_formats: &[],
            })
        };
        let storage_tex = |label, size: [u32; 2], format| {
            device.create_texture(&wgpu::TextureDescriptor {
                label: Some(label),
                size: wgpu::Extent3d {
                    width: size[0],
                    height: size[1],
                    depth_or_array_layers: 1,
                },
                mip_level_count: 1,
                sample_count: 1,
                dimension: wgpu::TextureDimension::D2,
                format,
                usage: wgpu::TextureUsages::TEXTURE_BINDING
                    | wgpu::TextureUsages::STORAGE_BINDING
                    | wgpu::TextureUsages::COPY_SRC,
                view_formats: &[],
            })
        };
        let linear_color_tex = render_tex("FSR 4 linear color", render, COLOR_FORMAT);
        let mv_tex = render_tex("FSR 4 motion vectors", render, MV_FORMAT);
        let fsr4_out_tex = storage_tex("FSR 4 raw output", output, COLOR_FORMAT);
        let shown_tex = render_tex("FSR 4 output", output, COLOR_FORMAT);

        let linear_color_view = linear_color_tex.create_view(&Default::default());
        let mv_view = mv_tex.create_view(&Default::default());
        let fsr4_out_view = fsr4_out_tex.create_view(&Default::default());
        let shown = shown_tex.create_view(&Default::default());

        let prep_group = device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("FSR 4 prep"),
            layout: &self.prep_layout,
            entries: &[
                wgpu::BindGroupEntry {
                    binding: 0,
                    resource: self.uniform.as_entire_binding(),
                },
                wgpu::BindGroupEntry {
                    binding: 1,
                    resource: wgpu::BindingResource::TextureView(color),
                },
                wgpu::BindGroupEntry {
                    binding: 2,
                    resource: wgpu::BindingResource::TextureView(depth),
                },
            ],
        });
        let init_group = device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("FSR 4 init"),
            layout: &self.init_layout,
            entries: &[wgpu::BindGroupEntry {
                binding: 0,
                resource: wgpu::BindingResource::TextureView(&fsr4_out_view),
            }],
        });
        let finish_group = device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("FSR 4 finish"),
            layout: &self.finish_layout,
            entries: &[
                wgpu::BindGroupEntry {
                    binding: 0,
                    resource: wgpu::BindingResource::TextureView(&fsr4_out_view),
                },
                wgpu::BindGroupEntry {
                    binding: 1,
                    resource: wgpu::BindingResource::TextureView(color),
                },
            ],
        });
        let show = bind(&shown);

        Targets {
            render,
            output,
            linear_color_tex,
            mv_tex,
            fsr4_out_tex,
            depth_tex: depth.texture().clone(),
            linear_color_view,
            mv_view,
            shown,
            prep_group,
            init_group,
            finish_group,
            show,
        }
    }

    pub(super) fn output(&self) -> Option<&wgpu::TextureView> {
        Some(&self.targets.as_ref()?.shown)
    }

    pub(super) fn resolve<'t>(
        &'t self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        encoder: &mut wgpu::CommandEncoder,
        extra_commands: &mut Vec<wgpu::CommandBuffer>,
        frame: &UpscaleFrame<'_>,
        camera: Camera,
        timing: Option<&mut super::pack_timing::PassTiming>,
    ) -> Result<Option<&'t wgpu::BindGroup>, String> {
        let Some(t) = &self.targets else {
            return Ok(None);
        };
        let mut rt = self.runtime.lock().unwrap_or_else(|e| e.into_inner());
        let now = Instant::now();
        let frame_time_ms = (now - rt.last_frame).as_secs_f32() * 1000.0;
        rt.last_frame = now;
        let Some(ctx) = &mut rt.ctx else {
            return Ok(None);
        };

        let params = Params {
            clip_to_prev_clip: frame.reproject,
            render_size: frame.render_size.map(|v| v as f32),
            display_size: frame.output_size.map(|v| v as f32),
            jitter: frame.jitter_pixels,
            pad: [0.0; 2],
        };
        queue.write_buffer(&self.uniform, 0, bytemuck::bytes_of(&params));
        {
            let mut pass = encoder.begin_compute_pass(&wgpu::ComputePassDescriptor {
                label: Some("FSR 4 init"),
                timestamp_writes: None,
            });
            pass.set_pipeline(&self.init_out);
            pass.set_bind_group(0, &t.init_group, &[]);
            pass.dispatch_workgroups(1, 1, 1);
        }
        {
            let prep_attachments = [
                Some(wgpu::RenderPassColorAttachment {
                    view: &t.linear_color_view,
                    resolve_target: None,
                    depth_slice: None,
                    ops: wgpu::Operations {
                        load: wgpu::LoadOp::Clear(wgpu::Color::TRANSPARENT),
                        store: wgpu::StoreOp::Store,
                    },
                }),
                Some(wgpu::RenderPassColorAttachment {
                    view: &t.mv_view,
                    resolve_target: None,
                    depth_slice: None,
                    ops: wgpu::Operations {
                        load: wgpu::LoadOp::Clear(wgpu::Color::TRANSPARENT),
                        store: wgpu::StoreOp::Store,
                    },
                }),
            ];
            let mut pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
                label: Some("FSR 4 prep"),
                timestamp_writes: None,
                color_attachments: &prep_attachments,
                ..Default::default()
            });
            pass.set_pipeline(&self.prep);
            pass.set_bind_group(0, &t.prep_group, &[]);
            pass.draw(0..3, 0..1);
        }

        let mut raw_encoder = device.create_command_encoder(&wgpu::CommandEncoderDescriptor {
            label: Some("FSR 4 raw dispatch"),
        });
        let dispatch_res = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            ctx.dispatch(
                device,
                &mut raw_encoder,
                &DispatchParams {
                    color: &t.linear_color_tex,
                    depth: &t.depth_tex,
                    motion_vectors: &t.mv_tex,
                    output: &t.fsr4_out_tex,
                    render_size: frame.render_size,
                    upscale_size: frame.output_size,
                    jitter_offset: frame.jitter_pixels,
                    sharpness: self.sharpness,
                    frame_time_ms,
                    reset: frame.reset,
                    camera_near: camera.near,
                    camera_far: camera.far,
                    camera_fov_y: camera.fov_y,
                },
            )
        }))
        .unwrap_or_else(|payload| {
            let msg = payload
                .downcast_ref::<&str>()
                .copied()
                .or_else(|| payload.downcast_ref::<String>().map(String::as_str))
                .unwrap_or("FSR 4 dispatch panicked");
            Err(msg.to_owned())
        });
        drop(rt);
        dispatch_res?;

        // `raw_encoder` used `as_hal_mut` (`EncodingApi::Raw`). Finish the prior `wgpu` encoder
        // and the raw encoder separately, then continue on a fresh `wgpu` encoder so `wgpu-core`
        // never mixes `Wgpu` and `Raw` encoding APIs on the same `CommandEncoder`.
        let prev_encoder = std::mem::replace(
            encoder,
            device.create_command_encoder(&wgpu::CommandEncoderDescriptor {
                label: Some("Horizon frame post-FSR4"),
            }),
        );
        extra_commands.push(prev_encoder.finish());
        extra_commands.push(raw_encoder.finish());

        let attachments = [Some(wgpu::RenderPassColorAttachment {
            view: &t.shown,
            resolve_target: None,
            depth_slice: None,
            ops: wgpu::Operations {
                load: wgpu::LoadOp::Clear(wgpu::Color::TRANSPARENT),
                store: wgpu::StoreOp::Store,
            },
        })];
        let mut pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
            label: Some("FSR 4 finish"),
            timestamp_writes: timing.and_then(|t| t.writes("FSR 4")),
            color_attachments: &attachments,
            ..Default::default()
        });
        pass.set_pipeline(&self.finish);
        pass.set_bind_group(0, &self.empty_group, &[]);
        pass.set_bind_group(1, &t.finish_group, &[]);
        pass.draw(0..3, 0..1);
        drop(pass);

        Ok(Some(&t.show))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::gfx::smaa::tests::{device, float_texture, read};

    #[test]
    fn fsr4_prep_and_finish_pipelines_build_and_validate() {
        let _gpu = crate::gfx::test_gpu::lock();
        let Some((device, queue, _)) = device() else {
            eprintln!("FSR 4 GPU test skipped: no device");
            return;
        };
        const RENDER: [u32; 2] = [16, 16];
        const OUTPUT: [u32; 2] = [32, 32];
        let fsr4 = caught(&device, || Fsr4::build(&device))
            .expect("Fsr4::build pipelines must validate cleanly");
        let color = float_texture(&device, &queue, RENDER, |x, _| {
            let c = if x < RENDER[0] / 2 { 1.5 } else { 0.25 };
            [c, c, c, 0.25]
        });
        let depth = device.create_texture(&wgpu::TextureDescriptor {
            label: None,
            size: wgpu::Extent3d {
                width: RENDER[0],
                height: RENDER[1],
                depth_or_array_layers: 1,
            },
            mip_level_count: 1,
            sample_count: 1,
            dimension: wgpu::TextureDimension::D2,
            format: wgpu::TextureFormat::R32Float,
            usage: wgpu::TextureUsages::TEXTURE_BINDING | wgpu::TextureUsages::COPY_DST,
            view_formats: &[],
        });
        queue.write_texture(
            depth.as_image_copy(),
            bytemuck::cast_slice(&vec![0.01f32; (RENDER[0] * RENDER[1]) as usize]),
            wgpu::TexelCopyBufferLayout {
                offset: 0,
                bytes_per_row: Some(RENDER[0] * 4),
                rows_per_image: None,
            },
            depth.size(),
        );
        let (color_view, depth_view) = (
            color.create_view(&Default::default()),
            depth.create_view(&Default::default()),
        );
        let post = crate::gfx::world_post::Post::new(&device, COLOR_FORMAT, false);
        let bind = |view: &wgpu::TextureView| post.bind(&device, view);
        let targets = caught(&device, || {
            fsr4.targets_for(&device, (&color_view, &depth_view), (RENDER, OUTPUT), &bind)
        })
        .expect("Fsr4::targets_for must succeed");

        let params = Params {
            clip_to_prev_clip: [
                [1.0, 0.0, 0.0, 0.0],
                [0.0, 1.0, 0.0, 0.0],
                [0.0, 0.0, 1.0, 0.0],
                [0.0, 0.0, 0.0, 1.0],
            ],
            render_size: RENDER.map(|v| v as f32),
            display_size: OUTPUT.map(|v| v as f32),
            jitter: [0.0, 0.0],
            pad: [0.0; 2],
        };
        queue.write_buffer(&fsr4.uniform, 0, bytemuck::bytes_of(&params));

        let shown_tex = targets.shown.texture().clone();
        caught(&device, || {
            let mut encoder = device.create_command_encoder(&Default::default());
            {
                let mut pass = encoder.begin_compute_pass(&wgpu::ComputePassDescriptor {
                    label: Some("FSR 4 init test"),
                    timestamp_writes: None,
                });
                pass.set_pipeline(&fsr4.init_out);
                pass.set_bind_group(0, &targets.init_group, &[]);
                pass.dispatch_workgroups(1, 1, 1);
            }
            let prep_attachments = [
                Some(wgpu::RenderPassColorAttachment {
                    view: &targets.linear_color_view,
                    resolve_target: None,
                    depth_slice: None,
                    ops: wgpu::Operations {
                        load: wgpu::LoadOp::Clear(wgpu::Color::TRANSPARENT),
                        store: wgpu::StoreOp::Store,
                    },
                }),
                Some(wgpu::RenderPassColorAttachment {
                    view: &targets.mv_view,
                    resolve_target: None,
                    depth_slice: None,
                    ops: wgpu::Operations {
                        load: wgpu::LoadOp::Clear(wgpu::Color::TRANSPARENT),
                        store: wgpu::StoreOp::Store,
                    },
                }),
            ];
            {
                let mut pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
                    label: Some("FSR 4 prep test"),
                    timestamp_writes: None,
                    color_attachments: &prep_attachments,
                    ..Default::default()
                });
                pass.set_pipeline(&fsr4.prep);
                pass.set_bind_group(0, &targets.prep_group, &[]);
                pass.draw(0..3, 0..1);
            }
            let attachments = [Some(wgpu::RenderPassColorAttachment {
                view: &targets.shown,
                resolve_target: None,
                depth_slice: None,
                ops: wgpu::Operations {
                    load: wgpu::LoadOp::Clear(wgpu::Color::TRANSPARENT),
                    store: wgpu::StoreOp::Store,
                },
            })];
            {
                let mut pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
                    label: Some("FSR 4 finish test"),
                    timestamp_writes: None,
                    color_attachments: &attachments,
                    ..Default::default()
                });
                pass.set_pipeline(&fsr4.finish);
                pass.set_bind_group(0, &fsr4.empty_group, &[]);
                pass.set_bind_group(1, &targets.finish_group, &[]);
                pass.draw(0..3, 0..1);
            }
            queue.submit([encoder.finish()]);
        })
        .expect("cs_prep + fs_finish dispatch must validate cleanly");

        let encoder = device.create_command_encoder(&Default::default());
        let pixels = read(&device, &queue, encoder, &shown_tex);
        for p in &pixels {
            assert!(p.iter().all(|c| c.is_finite()), "{p:?}");
            assert!((p[3] - 0.25).abs() < 1e-3, "alpha preserved: {p:?}");
        }
    }

    #[test]
    fn fsr4_live_dispatch_with_split_encoders_does_not_mix_apis() {
        let _gpu = crate::gfx::test_gpu::lock();
        let Some((device, queue, _)) = device() else {
            eprintln!("FSR 4 live dispatch test skipped: no device");
            return;
        };
        const RENDER: [u32; 2] = [32, 32];
        const OUTPUT: [u32; 2] = [64, 64];

        let mut fsr4 = caught(&device, || Fsr4::build(&device)).expect("Fsr4::build");
        let color = float_texture(&device, &queue, RENDER, |x, _| {
            let c = if x < RENDER[0] / 2 { 1.5 } else { 0.25 };
            [c, c, c, 0.25]
        });
        let depth = device.create_texture(&wgpu::TextureDescriptor {
            label: Some("FSR 4 test depth"),
            size: wgpu::Extent3d {
                width: RENDER[0],
                height: RENDER[1],
                depth_or_array_layers: 1,
            },
            mip_level_count: 1,
            sample_count: 1,
            dimension: wgpu::TextureDimension::D2,
            format: wgpu::TextureFormat::Depth32Float,
            usage: wgpu::TextureUsages::RENDER_ATTACHMENT | wgpu::TextureUsages::TEXTURE_BINDING,
            view_formats: &[],
        });
        let (color_view, depth_view) = (
            color.create_view(&Default::default()),
            depth.create_view(&Default::default()),
        );
        let post = crate::gfx::world_post::Post::new(&device, COLOR_FORMAT, false);
        let bind = |view: &wgpu::TextureView| post.bind(&device, view);

        // Find downloaded FSR 4 DLLs (game_home/fsr4 or %APPDATA%/magnetite/game/fsr4).
        let dll_dir = [
            Some(crate::fsr4_download::install_dir()),
            std::env::var_os("APPDATA")
                .map(|a| std::path::PathBuf::from(a).join("magnetite/game/fsr4")),
        ]
        .into_iter()
        .flatten()
        .find(|d| {
            d.join("amd_fidelityfx_loader_vk.dll").is_file()
                && d.join("amd_fidelityfx_upscaler_vk.dll").is_file()
        });

        let Some(dll_dir) = dll_dir else {
            eprintln!("FSR 4 live dispatch test skipped (FSR 4 DLLs not downloaded)");
            return;
        };

        let ctx = match Fsr4Context::new(&device, &dll_dir, RENDER, OUTPUT) {
            Ok(ctx) => ctx,
            Err(why) => {
                eprintln!("FSR 4 live dispatch test skipped on test device: {why}");
                return;
            }
        };
        {
            let mut rt = fsr4.runtime.lock().unwrap_or_else(|e| e.into_inner());
            rt.ctx = Some(ctx);
        }
        fsr4.targets = Some(
            caught(&device, || {
                fsr4.targets_for(&device, (&color_view, &depth_view), (RENDER, OUTPUT), &bind)
            })
            .expect("targets_for"),
        );

        let frame = UpscaleFrame {
            color: &color_view,
            depth: &depth_view,
            render_size: RENDER,
            output_size: OUTPUT,
            jitter_clip: [0.0, 0.0],
            jitter_pixels: [0.0, 0.0],
            reproject: [
                [1.0, 0.0, 0.0, 0.0],
                [0.0, 1.0, 0.0, 0.0],
                [0.0, 0.0, 1.0, 0.0],
                [0.0, 0.0, 0.0, 1.0],
            ],
            reset: true,
            index: 0,
        };
        let camera = Camera {
            fov_y: 1.2,
            aspect: 1.0,
            near: 0.05,
            far: 512.0,
        };

        let mut encoder = device.create_command_encoder(&Default::default());
        // Record a prior wgpu pass on `encoder` (same scenario that crashed in-game).
        {
            let _pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
                label: Some("prior world depth clear"),
                depth_stencil_attachment: Some(wgpu::RenderPassDepthStencilAttachment {
                    view: &depth_view,
                    depth_ops: Some(wgpu::Operations {
                        load: wgpu::LoadOp::Clear(0.01),
                        store: wgpu::StoreOp::Store,
                    }),
                    stencil_ops: None,
                }),
                ..Default::default()
            });
        }
        let mut extra = Vec::new();
        let bg = fsr4
            .resolve(
                &device,
                &queue,
                &mut encoder,
                &mut extra,
                &frame,
                camera,
                None,
            )
            .expect("live FSR 4 resolve must not error or panic");
        assert!(bg.is_some());
        assert_eq!(
            extra.len(),
            2,
            "must split into prev_encoder and raw_encoder"
        );
        extra.push(encoder.finish());
        queue.submit(extra);

        let shown_tex = fsr4.targets.as_ref().unwrap().shown.texture().clone();
        let read_enc = device.create_command_encoder(&Default::default());
        let pixels = read(&device, &queue, read_enc, &shown_tex);
        for p in &pixels {
            assert!(p.iter().all(|c| c.is_finite()), "{p:?}");
            assert!((p[3] - 0.25).abs() < 1e-3, "alpha preserved: {p:?}");
        }
    }
}
