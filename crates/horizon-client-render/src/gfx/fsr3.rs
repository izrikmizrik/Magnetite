//! AMD FidelityFX Super Resolution 3.1.6 Upscaler (`fsr3.wgsl`; MIT, THIRD_PARTY_NOTICES.md)
//! for PC builds: 12-tap Lanczos2 temporal upscaler with 4-frame luma instability tracking,
//! 3x3 YCoCg variance clipping, and smooth disocclusion accumulation. Built under error scopes
//! so any device error records a failure (`graphics::antialiasing_failed`) and disables AA cleanly.

use super::arm_asr::Camera;
use super::smaa::caught;
use super::world_post::UpscaleFrame;

const HISTORY_FORMAT: wgpu::TextureFormat = wgpu::TextureFormat::Rgba16Float;
const LOCK_FORMAT: wgpu::TextureFormat = wgpu::TextureFormat::Rg16Float;
const MOTION_FORMAT: wgpu::TextureFormat = wgpu::TextureFormat::Rg16Float;
const DEPTH_FORMAT: wgpu::TextureFormat = wgpu::TextureFormat::R32Float;
const LUMA_FORMAT: wgpu::TextureFormat = wgpu::TextureFormat::R16Float;
const MASKS_FORMAT: wgpu::TextureFormat = wgpu::TextureFormat::Rgba16Float;
const LUMA_HISTORY_FORMAT: wgpu::TextureFormat = wgpu::TextureFormat::Rgba16Float;

#[repr(C)]
#[derive(Clone, Copy, bytemuck::Pod, bytemuck::Zeroable)]
struct Params {
    clip_to_prev_clip: [[f32; 4]; 4],
    device_to_view_depth: [f32; 4],
    render_size: [f32; 2],
    display_size: [f32; 2],
    jitter: [f32; 2],
    downscale_factor: [f32; 2],
    jitter_sequence_length: f32,
    reset: f32,
    pad: [f32; 2],
}

pub(super) struct Fsr3 {
    layouts: [wgpu::BindGroupLayout; 4],
    reconstruct: wgpu::RenderPipeline,
    luma_instability: wgpu::RenderPipeline,
    lock: wgpu::ComputePipeline,
    accumulate: wgpu::RenderPipeline,
    uniform: wgpu::Buffer,
    linear: wgpu::Sampler,
    targets: Option<Targets>,
}

struct Targets {
    render: [u32; 2],
    output: [u32; 2],
    dilated_depth: wgpu::TextureView,
    dilated_motion: [wgpu::TextureView; 2],
    lock_luma: wgpu::TextureView,
    masks: wgpu::TextureView,
    luma_history: [wgpu::TextureView; 2],
    history: [wgpu::TextureView; 2],
    lock_status: [wgpu::TextureView; 2],
    color: wgpu::TextureView,
    reconstruct: wgpu::BindGroup,
    luma_instability_group: [wgpu::BindGroup; 2],
    lock: wgpu::BindGroup,
    accumulate: [wgpu::BindGroup; 2],
    show: wgpu::BindGroup,
}

impl Fsr3 {
    /// Builds pipelines under error scopes, returning an error string instead of panicking.
    pub(super) fn new(device: &wgpu::Device) -> Result<Self, String> {
        caught(device, || Self::build(device))
    }

    fn build(device: &wgpu::Device) -> Self {
        let stages = wgpu::ShaderStages::FRAGMENT | wgpu::ShaderStages::COMPUTE;
        let entry = |binding, ty| wgpu::BindGroupLayoutEntry {
            binding,
            visibility: stages,
            ty,
            count: None,
        };
        let texture = |binding, filterable| {
            entry(
                binding,
                wgpu::BindingType::Texture {
                    sample_type: wgpu::TextureSampleType::Float { filterable },
                    view_dimension: wgpu::TextureViewDimension::D2,
                    multisampled: false,
                },
            )
        };
        let storage = |binding| {
            entry(
                binding,
                wgpu::BindingType::Buffer {
                    ty: wgpu::BufferBindingType::Storage { read_only: false },
                    has_dynamic_offset: false,
                    min_binding_size: None,
                },
            )
        };
        let uniform = entry(
            0,
            wgpu::BindingType::Buffer {
                ty: wgpu::BufferBindingType::Uniform,
                has_dynamic_offset: false,
                min_binding_size: None,
            },
        );
        let sampler = entry(
            3,
            wgpu::BindingType::Sampler(wgpu::SamplerBindingType::Filtering),
        );
        let layout = |label, entries: &[wgpu::BindGroupLayoutEntry]| {
            device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
                label: Some(label),
                entries,
            })
        };
        let layouts = [
            layout(
                "FSR 3 reconstruct",
                &[uniform, texture(1, true), texture(2, false), storage(4)],
            ),
            layout(
                "FSR 3 luma instability",
                &[
                    uniform,
                    texture(2, false),
                    sampler,
                    storage(4),
                    texture(5, false),
                    texture(6, false),
                    texture(7, true),
                    texture(8, false),
                    texture(13, true),
                ],
            ),
            layout(
                "FSR 3 lock",
                &[uniform, storage(4), texture(8, false), storage(9)],
            ),
            layout(
                "FSR 3 accumulate",
                &[
                    uniform,
                    texture(1, true),
                    sampler,
                    texture(6, false),
                    texture(8, false),
                    storage(9),
                    texture(10, true),
                    texture(11, true),
                    texture(12, true),
                ],
            ),
        ];
        let module = device.create_shader_module(wgpu::ShaderModuleDescriptor {
            label: Some("Horizon FSR 3"),
            source: wgpu::ShaderSource::Wgsl(include_str!("fsr3.wgsl").into()),
        });
        let pipeline_layout = |layout: &wgpu::BindGroupLayout| {
            device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
                label: Some("FSR 3"),
                bind_group_layouts: &[Some(layout)],
                ..Default::default()
            })
        };
        let render = |label, layout, entry, formats: &[wgpu::TextureFormat]| {
            let targets: Vec<_> = formats
                .iter()
                .map(|&format| {
                    Some(wgpu::ColorTargetState {
                        format,
                        blend: None,
                        write_mask: wgpu::ColorWrites::ALL,
                    })
                })
                .collect();
            device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
                label: Some(label),
                layout: Some(&pipeline_layout(layout)),
                vertex: wgpu::VertexState {
                    module: &module,
                    entry_point: Some("vs_fsr3"),
                    compilation_options: Default::default(),
                    buffers: &[],
                },
                primitive: Default::default(),
                depth_stencil: None,
                multisample: Default::default(),
                fragment: Some(wgpu::FragmentState {
                    module: &module,
                    entry_point: Some(entry),
                    compilation_options: Default::default(),
                    targets: &targets,
                }),
                multiview_mask: None,
                cache: None,
            })
        };
        let reconstruct = render(
            "FSR 3 reconstruct",
            &layouts[0],
            "fs_reconstruct",
            &[DEPTH_FORMAT, MOTION_FORMAT, LUMA_FORMAT],
        );
        let luma_instability = render(
            "FSR 3 luma instability",
            &layouts[1],
            "fs_luma_instability",
            &[MASKS_FORMAT, LUMA_HISTORY_FORMAT],
        );
        let accumulate = render(
            "FSR 3 accumulate",
            &layouts[3],
            "fs_accumulate",
            &[HISTORY_FORMAT, LOCK_FORMAT, HISTORY_FORMAT],
        );
        let lock = device.create_compute_pipeline(&wgpu::ComputePipelineDescriptor {
            label: Some("FSR 3 lock"),
            layout: Some(&pipeline_layout(&layouts[2])),
            module: &module,
            entry_point: Some("cs_lock"),
            compilation_options: Default::default(),
            cache: None,
        });
        let uniform = device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("FSR 3"),
            size: std::mem::size_of::<Params>() as u64,
            usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
            mapped_at_creation: false,
        });
        let linear = device.create_sampler(&wgpu::SamplerDescriptor {
            label: Some("FSR 3"),
            mag_filter: wgpu::FilterMode::Linear,
            min_filter: wgpu::FilterMode::Linear,
            ..Default::default()
        });
        Self {
            layouts,
            reconstruct,
            luma_instability,
            lock,
            accumulate,
            uniform,
            linear,
            targets: None,
        }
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
        let targets = caught(device, || {
            self.targets_for(device, (color, depth), (render, output), &bind)
        })?;
        self.targets = Some(targets);
        Ok(true)
    }

    pub(super) fn forget(&mut self) {
        self.targets = None;
    }

    fn targets_for(
        &self,
        device: &wgpu::Device,
        (color, depth): (&wgpu::TextureView, &wgpu::TextureView),
        (render, output): ([u32; 2], [u32; 2]),
        bind: &impl Fn(&wgpu::TextureView) -> wgpu::BindGroup,
    ) -> Targets {
        let texture = |label, size: [u32; 2], format| {
            device
                .create_texture(&wgpu::TextureDescriptor {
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
                .create_view(&Default::default())
        };
        let buffer = |label, size: [u32; 2]| {
            device.create_buffer(&wgpu::BufferDescriptor {
                label: Some(label),
                size: u64::from(size[0]) * u64::from(size[1]) * 4,
                usage: wgpu::BufferUsages::STORAGE,
                mapped_at_creation: false,
            })
        };
        let dilated_depth = texture("FSR 3 dilated depth", render, DEPTH_FORMAT);
        let dilated_motion = [0, 1].map(|_| texture("FSR 3 dilated motion", render, MOTION_FORMAT));
        let lock_luma = texture("FSR 3 lock luma", render, LUMA_FORMAT);
        let masks = texture("FSR 3 masks", render, MASKS_FORMAT);
        let luma_history =
            [0, 1].map(|_| texture("FSR 3 luma history", render, LUMA_HISTORY_FORMAT));
        let history = [0, 1].map(|_| texture("FSR 3 history", output, HISTORY_FORMAT));
        let lock_status = [0, 1].map(|_| texture("FSR 3 lock status", output, LOCK_FORMAT));
        let shown = texture("FSR 3 output", output, HISTORY_FORMAT);
        let reconstructed = buffer("FSR 3 reconstructed depth", render);
        let new_locks = buffer("FSR 3 new locks", output);
        let view = |binding, view| wgpu::BindGroupEntry {
            binding,
            resource: wgpu::BindingResource::TextureView(view),
        };
        let uniform = wgpu::BindGroupEntry {
            binding: 0,
            resource: self.uniform.as_entire_binding(),
        };
        let sampler = wgpu::BindGroupEntry {
            binding: 3,
            resource: wgpu::BindingResource::Sampler(&self.linear),
        };
        let reconstructed_entry = wgpu::BindGroupEntry {
            binding: 4,
            resource: reconstructed.as_entire_binding(),
        };
        let locks_entry = wgpu::BindGroupEntry {
            binding: 9,
            resource: new_locks.as_entire_binding(),
        };
        let group = |label, layout, entries: &[wgpu::BindGroupEntry]| {
            device.create_bind_group(&wgpu::BindGroupDescriptor {
                label: Some(label),
                layout,
                entries,
            })
        };
        let reconstruct = group(
            "FSR 3 reconstruct",
            &self.layouts[0],
            &[
                uniform.clone(),
                view(1, color),
                view(2, depth),
                reconstructed_entry.clone(),
            ],
        );
        let luma_instability_group = [0, 1].map(|i| {
            group(
                "FSR 3 luma instability",
                &self.layouts[1],
                &[
                    uniform.clone(),
                    view(2, depth),
                    sampler.clone(),
                    reconstructed_entry.clone(),
                    view(5, &dilated_depth),
                    view(6, &dilated_motion[i]),
                    view(7, &dilated_motion[1 - i]),
                    view(8, &lock_luma),
                    view(13, &luma_history[1 - i]),
                ],
            )
        });
        let lock = group(
            "FSR 3 lock",
            &self.layouts[2],
            &[
                uniform.clone(),
                reconstructed_entry,
                view(8, &lock_luma),
                locks_entry.clone(),
            ],
        );
        let accumulate = [0, 1].map(|i| {
            group(
                "FSR 3 accumulate",
                &self.layouts[3],
                &[
                    uniform.clone(),
                    view(1, color),
                    sampler.clone(),
                    view(6, &dilated_motion[i]),
                    view(8, &lock_luma),
                    locks_entry.clone(),
                    view(10, &masks),
                    view(11, &history[1 - i]),
                    view(12, &lock_status[1 - i]),
                ],
            )
        });
        let show = bind(&shown);
        Targets {
            render,
            output,
            dilated_depth,
            dilated_motion,
            lock_luma,
            masks,
            luma_history,
            history,
            lock_status,
            color: shown,
            reconstruct,
            luma_instability_group,
            lock,
            accumulate,
            show,
        }
    }

    pub(super) fn output(&self) -> Option<&wgpu::TextureView> {
        Some(&self.targets.as_ref()?.color)
    }

    pub(super) fn resolve(
        &self,
        queue: &wgpu::Queue,
        encoder: &mut wgpu::CommandEncoder,
        frame: &UpscaleFrame<'_>,
        (camera, phases): (Camera, u32),
        mut timing: Option<&mut super::pack_timing::PassTiming>,
    ) -> Option<&wgpu::BindGroup> {
        let t = self.targets.as_ref()?;
        let [rw, rh] = frame.render_size.map(|v| v as f32);
        let [ow, oh] = frame.output_size.map(|v| v as f32);
        let params = Params {
            clip_to_prev_clip: frame.reproject,
            device_to_view_depth: camera.device_to_view_depth(),
            render_size: [rw, rh],
            display_size: [ow, oh],
            jitter: frame.jitter_pixels,
            downscale_factor: [rw / ow, rh / oh],
            jitter_sequence_length: phases.max(1) as f32,
            reset: if frame.reset { 1.0 } else { 0.0 },
            pad: [0.0; 2],
        };
        queue.write_buffer(&self.uniform, 0, bytemuck::bytes_of(&params));
        let i = (frame.index % 2) as usize;
        draw(
            encoder,
            "FSR 3 reconstruct",
            &[&t.dilated_depth, &t.dilated_motion[i], &t.lock_luma],
            (&self.reconstruct, &t.reconstruct),
            None,
        );
        draw(
            encoder,
            "FSR 3 luma instability",
            &[&t.masks, &t.luma_history[i]],
            (&self.luma_instability, &t.luma_instability_group[i]),
            None,
        );
        {
            let mut pass = encoder.begin_compute_pass(&wgpu::ComputePassDescriptor {
                label: Some("FSR 3 lock"),
                timestamp_writes: None,
            });
            pass.set_pipeline(&self.lock);
            pass.set_bind_group(0, &t.lock, &[]);
            pass.dispatch_workgroups(t.render[0].div_ceil(8), t.render[1].div_ceil(8), 1);
        }
        draw(
            encoder,
            "FSR 3 accumulate",
            &[&t.history[i], &t.lock_status[i], &t.color],
            (&self.accumulate, &t.accumulate[i]),
            timing.as_deref_mut().and_then(|t| t.writes("FSR 3")),
        );
        Some(&t.show)
    }
}

fn draw(
    encoder: &mut wgpu::CommandEncoder,
    label: &str,
    views: &[&wgpu::TextureView],
    (pipeline, group): (&wgpu::RenderPipeline, &wgpu::BindGroup),
    timestamp_writes: Option<wgpu::RenderPassTimestampWrites<'_>>,
) {
    debug_assert!(views.len() <= 3);
    let mut attachments: [Option<wgpu::RenderPassColorAttachment<'_>>; 3] = [None, None, None];
    for (slot, &view) in attachments.iter_mut().zip(views.iter()) {
        *slot = Some(wgpu::RenderPassColorAttachment {
            view,
            resolve_target: None,
            depth_slice: None,
            ops: wgpu::Operations {
                load: wgpu::LoadOp::Clear(wgpu::Color::TRANSPARENT),
                store: wgpu::StoreOp::Store,
            },
        });
    }
    let mut pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
        label: Some(label),
        timestamp_writes,
        color_attachments: &attachments[..views.len()],
        ..Default::default()
    });
    pass.set_pipeline(pipeline);
    pass.set_bind_group(0, group, &[]);
    pass.draw(0..3, 0..1);
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::gfx::smaa::tests::{device, float_texture, read};

    #[test]
    fn fsr3_settles_on_a_still_picture_at_native_and_upscaled() {
        let _gpu = crate::gfx::test_gpu::lock();
        let Some((device, queue, _)) = device() else {
            eprintln!("FSR 3 GPU test skipped: no device");
            return;
        };
        const N: u32 = 24;
        let (bright, dark) = (3.0, half::f16::from_f32(0.2).to_f32());
        let color = float_texture(&device, &queue, [N, N], |x, _| {
            let c = if x < N / 2 { bright } else { dark };
            [c, c, c, 0.25]
        });
        let depth = device.create_texture(&wgpu::TextureDescriptor {
            label: None,
            size: wgpu::Extent3d {
                width: N,
                height: N,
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
            bytemuck::cast_slice(&vec![0.01f32; (N * N) as usize]),
            wgpu::TexelCopyBufferLayout {
                offset: 0,
                bytes_per_row: Some(N * 4),
                rows_per_image: None,
            },
            depth.size(),
        );
        let (color_view, depth_view) = (
            color.create_view(&Default::default()),
            depth.create_view(&Default::default()),
        );
        let camera = Camera {
            fov_y: 1.2,
            aspect: 1.0,
            near: 0.05,
            far: 512.0,
        };
        for scale in [1, 2] {
            let output = [N * scale; 2];
            let post = super::super::world_post::Post::new(&device, HISTORY_FORMAT, false);
            let mut fsr3 = Fsr3::new(&device).unwrap_or_else(|e| panic!("FSR 3: {e}"));
            let bind = |view: &wgpu::TextureView| post.bind(&device, view);
            fsr3.fit(&device, (&color_view, &depth_view), ([N, N], output), bind)
                .unwrap();
            let phases = 8 * scale * scale;
            for index in 0..32u32 {
                let i = index % phases + 1;
                let jitter = [halton(i, 2) - 0.5, halton(i, 3) - 0.5];
                let frame = UpscaleFrame {
                    color: &color_view,
                    depth: &depth_view,
                    render_size: [N, N],
                    output_size: output,
                    jitter_clip: [jitter[0] * 2.0 / N as f32, -jitter[1] * 2.0 / N as f32],
                    jitter_pixels: jitter,
                    reproject: glam::Mat4::IDENTITY.to_cols_array_2d(),
                    reset: index == 0,
                    index,
                };
                let mut encoder = device.create_command_encoder(&Default::default());
                assert!(
                    fsr3.resolve(&queue, &mut encoder, &frame, (camera, phases), None)
                        .is_some()
                );
                queue.submit([encoder.finish()]);
            }
            let shown = fsr3.output().unwrap().texture().clone();
            let encoder = device.create_command_encoder(&Default::default());
            let pixels = read(&device, &queue, encoder, &shown);
            let width = output[0] as usize;
            let at = |x: usize, y: usize| pixels[y * width + x];
            let what = format!("scale {scale}");
            for p in &pixels {
                assert!(p.iter().all(|c| c.is_finite()), "{what}: {p:?}");
                assert!(
                    (dark - 0.02..=bright + 0.02).contains(&p[0]),
                    "{what}: {p:?}"
                );
                assert_eq!(p[3], 0.25, "{what}: the alpha is the pixel's own");
            }
            let near = |a: f32, b: f32| (a - b).abs() <= 0.02 * b.max(1.0);
            assert!(
                near(at(2, width / 2)[0], bright),
                "{what}: {:?}",
                at(2, width / 2)
            );
            assert!(
                near(at(width - 3, width / 2)[0], dark),
                "{what}: {:?}",
                at(width - 3, width / 2)
            );
        }
    }

    fn halton(mut i: u32, base: u32) -> f32 {
        let (mut f, mut r) = (1.0, 0.0);
        while i > 0 {
            f /= base as f32;
            r += f * (i % base) as f32;
            i /= base;
        }
        r
    }
}
