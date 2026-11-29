//! PC-only native bridge to AMD FidelityFX FSR 4 runtime DLLs (`ffxCreateContext`, `ffxQuery`,
//! `ffxDispatch`, `ffxDestroyContext`) using `wgpu::hal::api::Vulkan`.
//!
//! ABI matches AMD FidelityFX SDK v2.4.0 (`ffx_api.h`, `ffx_api_types.h`, `ffx_api_vk.h`,
//! `ffx_upscale.h`).

#[cfg(all(target_os = "windows", target_arch = "x86_64"))]
mod win64 {
    use ash::vk::{self, Handle as _};
    use std::ffi::{CStr, c_char, c_void};
    use std::path::Path;
    use wgpu::hal::api::Vulkan;

    const FFX_API_RETURN_OK: u32 = 0;

    const FFX_API_EFFECT_ID_UPSCALE: u64 = 0x0001_0000;
    const FFX_API_QUERY_DESC_TYPE_GET_VERSIONS: u64 = 4;
    const FFX_API_DESC_TYPE_OVERRIDE_VERSION: u64 = 5;

    const FFX_API_CREATE_CONTEXT_DESC_TYPE_BACKEND_VK: u64 = 0x0100_0003;
    const FFX_API_CREATE_CONTEXT_DESC_TYPE_UPSCALE: u64 = FFX_API_EFFECT_ID_UPSCALE;
    const FFX_API_DISPATCH_DESC_TYPE_UPSCALE: u64 = FFX_API_EFFECT_ID_UPSCALE | 0x01;
    const FFX_API_CREATE_CONTEXT_DESC_TYPE_UPSCALE_VERSION: u64 = FFX_API_EFFECT_ID_UPSCALE | 0x0b;

    const FFX_UPSCALER_VERSION: u32 = (4 << 22) | (1 << 12) | 2;

    const FFX_API_SURFACE_FORMAT_R16G16B16A16_FLOAT: u32 = 4;
    const FFX_API_SURFACE_FORMAT_R16G16_FLOAT: u32 = 18;
    const FFX_API_SURFACE_FORMAT_R32_FLOAT: u32 = 28;

    const FFX_API_RESOURCE_TYPE_TEXTURE2D: u32 = 2;

    const FFX_API_RESOURCE_USAGE_UAV: u32 = 1 << 1;
    const FFX_API_RESOURCE_USAGE_DEPTHTARGET: u32 = 1 << 2;

    const FFX_API_RESOURCE_STATE_COMMON: u32 = 1 << 0;
    const FFX_API_RESOURCE_STATE_UNORDERED_ACCESS: u32 = 1 << 1;
    const FFX_API_RESOURCE_STATE_COMPUTE_READ: u32 = 1 << 2;
    const FFX_API_RESOURCE_STATE_PIXEL_READ: u32 = 1 << 3;
    const FFX_API_RESOURCE_STATE_PIXEL_COMPUTE_READ: u32 =
        FFX_API_RESOURCE_STATE_PIXEL_READ | FFX_API_RESOURCE_STATE_COMPUTE_READ;

    const FFX_UPSCALE_ENABLE_HIGH_DYNAMIC_RANGE: u32 = 1 << 0;
    const FFX_UPSCALE_ENABLE_DEPTH_INVERTED: u32 = 1 << 3;
    const FFX_UPSCALE_ENABLE_AUTO_EXPOSURE: u32 = 1 << 5;

    #[repr(C)]
    #[derive(Clone, Copy)]
    struct FfxApiHeader {
        r#type: u64,
        p_next: *mut FfxApiHeader,
    }

    #[repr(C)]
    struct FfxApiDimensions2D {
        width: u32,
        height: u32,
    }

    #[repr(C)]
    struct FfxApiFloatCoords2D {
        x: f32,
        y: f32,
    }

    #[repr(C)]
    #[derive(Clone, Copy)]
    struct FfxApiResourceDescription {
        r#type: u32,
        format: u32,
        width: u32,
        height: u32,
        depth: u32,
        mip_count: u32,
        flags: u32,
        usage: u32,
    }

    #[repr(C)]
    #[derive(Clone, Copy)]
    struct FfxApiResource {
        resource: *mut c_void,
        description: FfxApiResourceDescription,
        state: u32,
    }

    #[repr(C)]
    struct VkDeviceContext {
        vk_device: *mut c_void,
        vk_physical_device: *mut c_void,
        vk_device_proc_addr: *const c_void,
    }

    #[repr(C)]
    struct FfxCreateBackendVkDesc {
        header: FfxApiHeader,
        device_context: VkDeviceContext,
    }

    #[repr(C)]
    struct FfxQueryDescGetVersions {
        header: FfxApiHeader,
        create_desc_type: u64,
        device: *mut c_void,
        output_count: *mut u64,
        version_ids: *mut u64,
        version_names: *mut *const c_char,
    }

    #[repr(C)]
    struct FfxOverrideVersion {
        header: FfxApiHeader,
        version_id: u64,
    }

    #[repr(C)]
    struct FfxCreateContextDescUpscaleVersion {
        header: FfxApiHeader,
        version: u32,
    }

    #[repr(C)]
    struct FfxCreateContextDescUpscale {
        header: FfxApiHeader,
        flags: u32,
        max_render_size: FfxApiDimensions2D,
        max_upscale_size: FfxApiDimensions2D,
        fp_message: *const c_void,
    }

    #[repr(C)]
    struct FfxDispatchDescUpscale {
        header: FfxApiHeader,
        command_list: *mut c_void,
        color: FfxApiResource,
        depth: FfxApiResource,
        motion_vectors: FfxApiResource,
        exposure: FfxApiResource,
        reactive: FfxApiResource,
        transparency_and_composition: FfxApiResource,
        output: FfxApiResource,
        jitter_offset: FfxApiFloatCoords2D,
        motion_vector_scale: FfxApiFloatCoords2D,
        render_size: FfxApiDimensions2D,
        upscale_size: FfxApiDimensions2D,
        enable_sharpening: bool,
        sharpness: f32,
        frame_time_delta: f32,
        pre_exposure: f32,
        reset: bool,
        camera_near: f32,
        camera_far: f32,
        camera_fov_angle_vertical: f32,
        view_space_to_meters_factor: f32,
        flags: u32,
    }

    type FfxContext = *mut c_void;
    type PfnFfxCreateContext =
        unsafe extern "C" fn(*mut FfxContext, *mut FfxApiHeader, *const c_void) -> u32;
    type PfnFfxDestroyContext = unsafe extern "C" fn(*mut FfxContext, *const c_void) -> u32;
    type PfnFfxQuery = unsafe extern "C" fn(*mut FfxContext, *mut FfxApiHeader) -> u32;
    type PfnFfxDispatch = unsafe extern "C" fn(*mut FfxContext, *const FfxApiHeader) -> u32;

    /// Dispatch parameters for [`Fsr4Context::dispatch`].
    pub struct DispatchParams<'a> {
        pub color: &'a wgpu::Texture,
        pub depth: &'a wgpu::Texture,
        pub motion_vectors: &'a wgpu::Texture,
        pub output: &'a wgpu::Texture,
        pub render_size: [u32; 2],
        pub upscale_size: [u32; 2],
        pub jitter_offset: [f32; 2],
        pub sharpness: f32,
        pub frame_time_ms: f32,
        pub reset: bool,
        pub camera_near: f32,
        pub camera_far: f32,
        pub camera_fov_y: f32,
    }

    pub struct Fsr4Context {
        context: FfxContext,
        destroy_fn: PfnFfxDestroyContext,
        dispatch_fn: PfnFfxDispatch,
        // Keep the loader DLL alive strictly longer than `context`.
        _loader: libloading::Library,
        pub version_name: String,
    }

    // Safety: FFX context & loaded DLL pointers belong to the GPU device and are only used under
    // `&mut` or queue submission synchronization from the render owner.
    unsafe impl Send for Fsr4Context {}
    unsafe impl Sync for Fsr4Context {}

    impl Drop for Fsr4Context {
        fn drop(&mut self) {
            if !self.context.is_null() {
                unsafe {
                    (self.destroy_fn)(&mut self.context, std::ptr::null());
                }
                self.context = std::ptr::null_mut();
            }
        }
    }

    fn empty_resource() -> FfxApiResource {
        FfxApiResource {
            resource: std::ptr::null_mut(),
            description: FfxApiResourceDescription {
                r#type: 0,
                format: 0,
                width: 0,
                height: 0,
                depth: 0,
                mip_count: 0,
                flags: 0,
                usage: 0,
            },
            state: FFX_API_RESOURCE_STATE_COMMON,
        }
    }

    fn tex2d_resource(
        image: vk::Image,
        size: [u32; 2],
        format: u32,
        usage: u32,
        state: u32,
    ) -> FfxApiResource {
        FfxApiResource {
            resource: image.as_raw() as usize as *mut c_void,
            description: FfxApiResourceDescription {
                r#type: FFX_API_RESOURCE_TYPE_TEXTURE2D,
                format,
                width: size[0],
                height: size[1],
                depth: 1,
                mip_count: 1,
                flags: 0,
                usage,
            },
            state,
        }
    }

    fn parse_version_tuple(name: &str) -> (u32, u32, u32) {
        let mut nums = name
            .trim()
            .split(|c: char| !c.is_ascii_digit())
            .filter(|s| !s.is_empty())
            .filter_map(|s| s.parse::<u32>().ok());
        (
            nums.next().unwrap_or(0),
            nums.next().unwrap_or(0),
            nums.next().unwrap_or(0),
        )
    }

    impl Fsr4Context {
        /// Loads `amd_fidelityfx_loader_vk.dll` from `dll_dir`, queries providers, selects the
        /// highest FSR 4.x provider available, and creates the FidelityFX Upscale context.
        pub fn new(
            device: &wgpu::Device,
            dll_dir: &Path,
            max_render_size: [u32; 2],
            max_upscale_size: [u32; 2],
        ) -> Result<Self, String> {
            let loader_path = dll_dir.join("amd_fidelityfx_loader_vk.dll");
            let upscaler_path = dll_dir.join("amd_fidelityfx_upscaler_vk.dll");
            if !loader_path.is_file() || !upscaler_path.is_file() {
                return Err(format!(
                    "FSR 4 runtime DLLs are not downloaded in {}",
                    dll_dir.display()
                ));
            }

            let hal_device = unsafe { device.as_hal::<Vulkan>() }
                .ok_or_else(|| "FSR 4 requires the Vulkan graphics backend".to_owned())?;
            let get_device_proc_addr = hal_device
                .shared_instance()
                .raw_instance()
                .fp_v1_0()
                .get_device_proc_addr;

            let mut vk_ctx = VkDeviceContext {
                vk_device: hal_device.raw_device().handle().as_raw() as usize as *mut c_void,
                vk_physical_device: hal_device.raw_physical_device().as_raw() as usize
                    as *mut c_void,
                vk_device_proc_addr: get_device_proc_addr as *const c_void,
            };

            let loader = unsafe { libloading::Library::new(&loader_path) }
                .map_err(|e| format!("could not load {}: {e}", loader_path.display()))?;

            let create_fn: PfnFfxCreateContext = unsafe {
                *loader
                    .get::<PfnFfxCreateContext>(b"ffxCreateContext\0")
                    .map_err(|e| format!("missing ffxCreateContext: {e}"))?
            };
            let destroy_fn: PfnFfxDestroyContext = unsafe {
                *loader
                    .get::<PfnFfxDestroyContext>(b"ffxDestroyContext\0")
                    .map_err(|e| format!("missing ffxDestroyContext: {e}"))?
            };
            let query_fn: PfnFfxQuery = unsafe {
                *loader
                    .get::<PfnFfxQuery>(b"ffxQuery\0")
                    .map_err(|e| format!("missing ffxQuery: {e}"))?
            };
            let dispatch_fn: PfnFfxDispatch = unsafe {
                *loader
                    .get::<PfnFfxDispatch>(b"ffxDispatch\0")
                    .map_err(|e| format!("missing ffxDispatch: {e}"))?
            };

            // Enumerate available upscaler providers (4.1.x, 3.1.x, driver overrides).
            let mut count = 0u64;
            let mut query_count = FfxQueryDescGetVersions {
                header: FfxApiHeader {
                    r#type: FFX_API_QUERY_DESC_TYPE_GET_VERSIONS,
                    p_next: std::ptr::null_mut(),
                },
                create_desc_type: FFX_API_CREATE_CONTEXT_DESC_TYPE_UPSCALE,
                device: (&mut vk_ctx as *mut VkDeviceContext).cast(),
                output_count: &mut count,
                version_ids: std::ptr::null_mut(),
                version_names: std::ptr::null_mut(),
            };
            let rc = unsafe { query_fn(std::ptr::null_mut(), &mut query_count.header) };
            if rc != FFX_API_RETURN_OK || count == 0 {
                return Err(format!(
                    "FidelityFX could not query upscaler versions (code {rc}, count {count})"
                ));
            }

            let cap = count as usize;
            let mut ids = vec![0u64; cap];
            let mut name_ptrs: Vec<*const c_char> = vec![std::ptr::null(); cap];
            let mut query_list = FfxQueryDescGetVersions {
                header: FfxApiHeader {
                    r#type: FFX_API_QUERY_DESC_TYPE_GET_VERSIONS,
                    p_next: std::ptr::null_mut(),
                },
                create_desc_type: FFX_API_CREATE_CONTEXT_DESC_TYPE_UPSCALE,
                device: (&mut vk_ctx as *mut VkDeviceContext).cast(),
                output_count: &mut count,
                version_ids: ids.as_mut_ptr(),
                version_names: name_ptrs.as_mut_ptr(),
            };
            let rc = unsafe { query_fn(std::ptr::null_mut(), &mut query_list.header) };
            if rc != FFX_API_RETURN_OK {
                return Err(format!("ffxQuery(GET_VERSIONS) failed with code {rc}"));
            }

            let mut best: Option<(u64, String, (u32, u32, u32))> = None;
            let mut available_names = Vec::with_capacity(count as usize);
            for i in 0..(count as usize).min(cap) {
                let name = if name_ptrs[i].is_null() {
                    String::new()
                } else {
                    unsafe { CStr::from_ptr(name_ptrs[i]) }
                        .to_string_lossy()
                        .into_owned()
                };
                available_names.push(name.clone());
                let ver = parse_version_tuple(&name);
                if ver.0 == 4 {
                    let take = best.as_ref().is_none_or(|(_, _, prev)| ver > *prev);
                    if take {
                        best = Some((ids[i], name, ver));
                    }
                }
            }
            let Some((version_id, version_name, _)) = best else {
                return Err(format!(
                    "GPU or driver does not support FSR 4 (available providers: {})",
                    if available_names.is_empty() {
                        "none".to_owned()
                    } else {
                        available_names.join(", ")
                    }
                ));
            };

            let mut override_desc = FfxOverrideVersion {
                header: FfxApiHeader {
                    r#type: FFX_API_DESC_TYPE_OVERRIDE_VERSION,
                    p_next: std::ptr::null_mut(),
                },
                version_id,
            };
            let mut version_desc = FfxCreateContextDescUpscaleVersion {
                header: FfxApiHeader {
                    r#type: FFX_API_CREATE_CONTEXT_DESC_TYPE_UPSCALE_VERSION,
                    p_next: &mut override_desc.header,
                },
                version: FFX_UPSCALER_VERSION,
            };
            let mut backend_desc = FfxCreateBackendVkDesc {
                header: FfxApiHeader {
                    r#type: FFX_API_CREATE_CONTEXT_DESC_TYPE_BACKEND_VK,
                    p_next: &mut version_desc.header,
                },
                device_context: vk_ctx,
            };
            let mut create_desc = FfxCreateContextDescUpscale {
                header: FfxApiHeader {
                    r#type: FFX_API_CREATE_CONTEXT_DESC_TYPE_UPSCALE,
                    p_next: &mut backend_desc.header,
                },
                flags: FFX_UPSCALE_ENABLE_HIGH_DYNAMIC_RANGE
                    | FFX_UPSCALE_ENABLE_DEPTH_INVERTED
                    | FFX_UPSCALE_ENABLE_AUTO_EXPOSURE,
                max_render_size: FfxApiDimensions2D {
                    width: max_render_size[0].max(1),
                    height: max_render_size[1].max(1),
                },
                max_upscale_size: FfxApiDimensions2D {
                    width: max_upscale_size[0].max(1),
                    height: max_upscale_size[1].max(1),
                },
                fp_message: std::ptr::null(),
            };

            let mut context: FfxContext = std::ptr::null_mut();
            let rc = unsafe { create_fn(&mut context, &mut create_desc.header, std::ptr::null()) };
            if rc != FFX_API_RETURN_OK || context.is_null() {
                return Err(format!(
                    "ffxCreateContext for FSR {version_name} failed with code {rc}"
                ));
            }

            Ok(Self {
                context,
                destroy_fn,
                dispatch_fn,
                _loader: loader,
                version_name,
            })
        }

        /// Dispatches FSR 4 upscaling into `encoder` using raw Vulkan image/command buffer handles.
        pub fn dispatch(
            &mut self,
            device: &wgpu::Device,
            encoder: &mut wgpu::CommandEncoder,
            p: &DispatchParams<'_>,
        ) -> Result<(), String> {
            let hal_device = unsafe { device.as_hal::<Vulkan>() }
                .ok_or_else(|| "Vulkan HAL device unavailable".to_owned())?;
            let color_img = unsafe { p.color.as_hal::<Vulkan>() }
                .map(|t| unsafe { t.raw_handle() })
                .ok_or_else(|| "color texture is not a Vulkan image".to_owned())?;
            let depth_img = unsafe { p.depth.as_hal::<Vulkan>() }
                .map(|t| unsafe { t.raw_handle() })
                .ok_or_else(|| "depth texture is not a Vulkan image".to_owned())?;
            let mv_img = unsafe { p.motion_vectors.as_hal::<Vulkan>() }
                .map(|t| unsafe { t.raw_handle() })
                .ok_or_else(|| "motion vectors texture is not a Vulkan image".to_owned())?;
            let out_img = unsafe { p.output.as_hal::<Vulkan>() }
                .map(|t| unsafe { t.raw_handle() })
                .ok_or_else(|| "output texture is not a Vulkan image".to_owned())?;

            let mut result = Ok(());
            unsafe {
                encoder.as_hal_mut::<Vulkan, _, _>(|hal_enc| {
                    let Some(hal_enc) = hal_enc else {
                        result = Err("Vulkan command encoder unavailable".to_owned());
                        return;
                    };
                    let cmd = hal_enc.raw_handle();
                    let raw_dev = hal_device.raw_device();

                    // `fs_prep` rendered `color` & `motion_vectors` into COLOR_ATTACHMENT_OPTIMAL;
                    // transition them to SHADER_READ_ONLY_OPTIMAL before handing them to FidelityFX.
                    let subresource = vk::ImageSubresourceRange {
                        aspect_mask: vk::ImageAspectFlags::COLOR,
                        base_mip_level: 0,
                        level_count: 1,
                        base_array_layer: 0,
                        layer_count: 1,
                    };
                    let pre_barriers = [
                        vk::ImageMemoryBarrier::default()
                            .src_access_mask(vk::AccessFlags::COLOR_ATTACHMENT_WRITE)
                            .dst_access_mask(vk::AccessFlags::SHADER_READ)
                            .old_layout(vk::ImageLayout::COLOR_ATTACHMENT_OPTIMAL)
                            .new_layout(vk::ImageLayout::SHADER_READ_ONLY_OPTIMAL)
                            .src_queue_family_index(vk::QUEUE_FAMILY_IGNORED)
                            .dst_queue_family_index(vk::QUEUE_FAMILY_IGNORED)
                            .image(color_img)
                            .subresource_range(subresource),
                        vk::ImageMemoryBarrier::default()
                            .src_access_mask(vk::AccessFlags::COLOR_ATTACHMENT_WRITE)
                            .dst_access_mask(vk::AccessFlags::SHADER_READ)
                            .old_layout(vk::ImageLayout::COLOR_ATTACHMENT_OPTIMAL)
                            .new_layout(vk::ImageLayout::SHADER_READ_ONLY_OPTIMAL)
                            .src_queue_family_index(vk::QUEUE_FAMILY_IGNORED)
                            .dst_queue_family_index(vk::QUEUE_FAMILY_IGNORED)
                            .image(mv_img)
                            .subresource_range(subresource),
                        vk::ImageMemoryBarrier::default()
                            .src_access_mask(vk::AccessFlags::SHADER_WRITE)
                            .dst_access_mask(
                                vk::AccessFlags::SHADER_READ | vk::AccessFlags::SHADER_WRITE,
                            )
                            .old_layout(vk::ImageLayout::GENERAL)
                            .new_layout(vk::ImageLayout::GENERAL)
                            .src_queue_family_index(vk::QUEUE_FAMILY_IGNORED)
                            .dst_queue_family_index(vk::QUEUE_FAMILY_IGNORED)
                            .image(out_img)
                            .subresource_range(subresource),
                    ];
                    raw_dev.cmd_pipeline_barrier(
                        cmd,
                        vk::PipelineStageFlags::COLOR_ATTACHMENT_OUTPUT
                            | vk::PipelineStageFlags::COMPUTE_SHADER,
                        vk::PipelineStageFlags::COMPUTE_SHADER,
                        vk::DependencyFlags::empty(),
                        &[],
                        &[],
                        &pre_barriers,
                    );

                    let desc = FfxDispatchDescUpscale {
                        header: FfxApiHeader {
                            r#type: FFX_API_DISPATCH_DESC_TYPE_UPSCALE,
                            p_next: std::ptr::null_mut(),
                        },
                        command_list: cmd.as_raw() as usize as *mut c_void,
                        color: tex2d_resource(
                            color_img,
                            p.render_size,
                            FFX_API_SURFACE_FORMAT_R16G16B16A16_FLOAT,
                            FFX_API_RESOURCE_USAGE_UAV,
                            FFX_API_RESOURCE_STATE_PIXEL_COMPUTE_READ,
                        ),
                        depth: tex2d_resource(
                            depth_img,
                            p.render_size,
                            FFX_API_SURFACE_FORMAT_R32_FLOAT,
                            FFX_API_RESOURCE_USAGE_DEPTHTARGET,
                            FFX_API_RESOURCE_STATE_PIXEL_COMPUTE_READ,
                        ),
                        motion_vectors: tex2d_resource(
                            mv_img,
                            p.render_size,
                            FFX_API_SURFACE_FORMAT_R16G16_FLOAT,
                            FFX_API_RESOURCE_USAGE_UAV,
                            FFX_API_RESOURCE_STATE_PIXEL_COMPUTE_READ,
                        ),
                        exposure: empty_resource(),
                        reactive: empty_resource(),
                        transparency_and_composition: empty_resource(),
                        output: tex2d_resource(
                            out_img,
                            p.upscale_size,
                            FFX_API_SURFACE_FORMAT_R16G16B16A16_FLOAT,
                            FFX_API_RESOURCE_USAGE_UAV,
                            FFX_API_RESOURCE_STATE_UNORDERED_ACCESS,
                        ),
                        jitter_offset: FfxApiFloatCoords2D {
                            x: p.jitter_offset[0],
                            y: p.jitter_offset[1],
                        },
                        motion_vector_scale: FfxApiFloatCoords2D {
                            x: p.render_size[0] as f32,
                            y: p.render_size[1] as f32,
                        },
                        render_size: FfxApiDimensions2D {
                            width: p.render_size[0],
                            height: p.render_size[1],
                        },
                        upscale_size: FfxApiDimensions2D {
                            width: p.upscale_size[0],
                            height: p.upscale_size[1],
                        },
                        enable_sharpening: p.sharpness > 0.0,
                        sharpness: p.sharpness.clamp(0.0, 1.0),
                        frame_time_delta: p.frame_time_ms.max(0.1),
                        pre_exposure: 1.0,
                        reset: p.reset,
                        camera_near: p.camera_near.max(0.001),
                        camera_far: p.camera_far.max(1.0),
                        camera_fov_angle_vertical: p.camera_fov_y,
                        view_space_to_meters_factor: 1.0,
                        flags: 0,
                    };

                    let rc = (self.dispatch_fn)(&mut self.context, &desc.header);

                    // Restore `color` & `motion_vectors` back to COLOR_ATTACHMENT_OPTIMAL for wgpu.
                    let post_barriers = [
                        vk::ImageMemoryBarrier::default()
                            .src_access_mask(vk::AccessFlags::SHADER_READ)
                            .dst_access_mask(
                                vk::AccessFlags::COLOR_ATTACHMENT_READ
                                    | vk::AccessFlags::COLOR_ATTACHMENT_WRITE,
                            )
                            .old_layout(vk::ImageLayout::SHADER_READ_ONLY_OPTIMAL)
                            .new_layout(vk::ImageLayout::COLOR_ATTACHMENT_OPTIMAL)
                            .src_queue_family_index(vk::QUEUE_FAMILY_IGNORED)
                            .dst_queue_family_index(vk::QUEUE_FAMILY_IGNORED)
                            .image(color_img)
                            .subresource_range(subresource),
                        vk::ImageMemoryBarrier::default()
                            .src_access_mask(vk::AccessFlags::SHADER_READ)
                            .dst_access_mask(
                                vk::AccessFlags::COLOR_ATTACHMENT_READ
                                    | vk::AccessFlags::COLOR_ATTACHMENT_WRITE,
                            )
                            .old_layout(vk::ImageLayout::SHADER_READ_ONLY_OPTIMAL)
                            .new_layout(vk::ImageLayout::COLOR_ATTACHMENT_OPTIMAL)
                            .src_queue_family_index(vk::QUEUE_FAMILY_IGNORED)
                            .dst_queue_family_index(vk::QUEUE_FAMILY_IGNORED)
                            .image(mv_img)
                            .subresource_range(subresource),
                    ];
                    raw_dev.cmd_pipeline_barrier(
                        cmd,
                        vk::PipelineStageFlags::COMPUTE_SHADER,
                        vk::PipelineStageFlags::ALL_COMMANDS,
                        vk::DependencyFlags::empty(),
                        &[],
                        &[],
                        &post_barriers,
                    );

                    if rc != FFX_API_RETURN_OK {
                        result = Err(format!(
                            "ffxDispatch for FSR {} failed with code {rc}",
                            self.version_name
                        ));
                    }
                });
            }
            result
        }
    }
}

#[cfg(all(target_os = "windows", target_arch = "x86_64"))]
pub use win64::{DispatchParams, Fsr4Context};

#[cfg(not(all(target_os = "windows", target_arch = "x86_64")))]
mod stub {
    use std::path::Path;

    pub struct DispatchParams<'a> {
        pub color: &'a wgpu::Texture,
        pub depth: &'a wgpu::Texture,
        pub motion_vectors: &'a wgpu::Texture,
        pub output: &'a wgpu::Texture,
        pub render_size: [u32; 2],
        pub upscale_size: [u32; 2],
        pub jitter_offset: [f32; 2],
        pub sharpness: f32,
        pub frame_time_ms: f32,
        pub reset: bool,
        pub camera_near: f32,
        pub camera_far: f32,
        pub camera_fov_y: f32,
    }

    pub struct Fsr4Context {
        pub version_name: String,
    }

    impl Fsr4Context {
        pub fn new(
            _device: &wgpu::Device,
            _dll_dir: &Path,
            _max_render_size: [u32; 2],
            _max_upscale_size: [u32; 2],
        ) -> Result<Self, String> {
            Err("FSR 4 runtime DLLs are only supported on Windows x64".to_owned())
        }

        pub fn dispatch(
            &mut self,
            _device: &wgpu::Device,
            _encoder: &mut wgpu::CommandEncoder,
            _p: &DispatchParams<'_>,
        ) -> Result<(), String> {
            Err("FSR 4 runtime DLLs are only supported on Windows x64".to_owned())
        }
    }
}

#[cfg(not(all(target_os = "windows", target_arch = "x86_64")))]
pub use stub::{DispatchParams, Fsr4Context};
