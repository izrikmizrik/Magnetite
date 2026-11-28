//! HDR metadata for the swapchain: the Vulkan calls the game crate, which
//! forbids unsafe code, can't make itself. wgpu sets no HDR metadata, and
//! without it a compositor may clip or tone-map everything above 1.0 (80 nits)
//! of an scRGB swapchain.

#[cfg(target_os = "linux")]
pub mod wayland;

#[cfg(not(any(target_os = "android", target_os = "ios")))]
pub mod fsr4;

/// Opens a Vulkan device with `VK_EXT_hdr_metadata` (when HDR metadata is needed) plus
/// opportunistic FSR 4 ML extensions (`VK_KHR_cooperative_matrix`, `VK_EXT_shader_float8`) when
/// the physical device offers them. `None` leaves opening to wgpu.
#[cfg(not(any(target_os = "macos", target_os = "ios")))]
pub fn open_vulkan_device(
    adapter: &wgpu::Adapter,
    desc: &wgpu::DeviceDescriptor<'_>,
) -> Option<Result<(wgpu::Device, wgpu::Queue), wgpu::RequestDeviceError>> {
    use std::ffi::CStr;
    use wgpu::hal::api::Vulkan;
    let open = {
        // Safety: only read and opened from here; dropped before wgpu takes it back.
        let hal = unsafe { adapter.as_hal::<Vulkan>() }?;
        let instance = hal.shared_instance().raw_instance();
        // Safety: the adapter's own physical device on its own instance.
        let offered =
            unsafe { instance.enumerate_device_extension_properties(hal.raw_physical_device()) }
                .ok()?;
        let has_ext = |name: &CStr| {
            offered
                .iter()
                .any(|e| e.extension_name_as_c_str() == Ok(name))
        };
        let mut extra: Vec<&'static CStr> = Vec::new();
        if has_ext(ash::ext::hdr_metadata::NAME) {
            extra.push(ash::ext::hdr_metadata::NAME);
        }
        #[cfg(not(target_os = "android"))]
        {
            if has_ext(ash::khr::cooperative_matrix::NAME) {
                extra.push(ash::khr::cooperative_matrix::NAME);
            }
            const VK_EXT_SHADER_FLOAT8: &CStr = c"VK_EXT_shader_float8";
            if has_ext(VK_EXT_SHADER_FLOAT8) {
                extra.push(VK_EXT_SHADER_FLOAT8);
            }
        }
        if extra.is_empty() {
            return None;
        }
        // Safety: what wgpu's own request_device does, with any offered extra extensions deduplicated.
        unsafe {
            hal.open_with_callback(
                desc.required_features,
                &desc.required_limits,
                &desc.memory_hints,
                Some(Box::new(
                    move |args: wgpu::hal::vulkan::CreateDeviceCallbackArgs| {
                        for name in &extra {
                            if !args.extensions.contains(name) {
                                args.extensions.push(name);
                            }
                        }
                    },
                )),
            )
        }
        .ok()?
    };
    // Safety: opened from this adapter with exactly `desc`'s features.
    Some(unsafe { adapter.create_device_from_hal(open, desc) })
}

/// wgpu's opt-in to its `EXPERIMENTAL_*` features, which the crates that forbid unsafe code
/// can't give: hardware ray queries (`gfx/rt/query.rs`) and hardware mesh shaders
/// (`gfx/mesh_shader.rs`), asked for only when the player turns them on.
pub fn experimental_features() -> wgpu::ExperimentalFeatures {
    // Safety: wgpu warns that its experimental features may have bugs that reach undefined
    // behaviour through safe calls. Horizon accepts that only on explicit request.
    unsafe { wgpu::ExperimentalFeatures::enabled() }
}

/// Tells the compositor, through `VK_EXT_hdr_metadata`, that the swapchain's
/// content is BT.709, peaks at `peak` nits and is no darker than `black`. Needs a
/// device from `open_vulkan_device` and a configured surface; does nothing otherwise.
pub fn set_metadata(device: &wgpu::Device, surface: &wgpu::Surface<'_>, peak: f32, black: f32) {
    #[cfg(not(any(target_os = "macos", target_os = "ios")))]
    {
        use wgpu::hal::api::Vulkan;
        // Safety: read-only access to handles wgpu keeps alive while these guards live.
        let (Some(hal_device), Some(hal_surface)) =
            (unsafe { device.as_hal::<Vulkan>() }, unsafe {
                surface.as_hal::<Vulkan>()
            })
        else {
            return;
        };
        if !hal_device
            .enabled_device_extensions()
            .contains(&ash::ext::hdr_metadata::NAME)
        {
            return;
        }
        let Some(swapchain) = hal_surface.raw_native_swapchain() else {
            return;
        };
        let loader = ash::ext::hdr_metadata::Device::new(
            hal_device.shared_instance().raw_instance(),
            hal_device.raw_device(),
        );
        // Safety: a live swapchain of this device, one metadata entry for it.
        unsafe { loader.set_hdr_metadata(&[swapchain], &[metadata(peak, black)]) };
    }
    #[cfg(any(target_os = "macos", target_os = "ios"))]
    let _ = (device, surface, peak, black);
}

#[cfg(not(any(target_os = "macos", target_os = "ios")))]
fn metadata(peak: f32, black: f32) -> ash::vk::HdrMetadataEXT<'static> {
    let xy = |x, y| ash::vk::XYColorEXT { x, y };
    ash::vk::HdrMetadataEXT::default()
        .display_primary_red(xy(0.64, 0.33))
        .display_primary_green(xy(0.30, 0.60))
        .display_primary_blue(xy(0.15, 0.06))
        .white_point(xy(0.3127, 0.3290))
        .max_luminance(peak)
        .min_luminance(black)
        .max_content_light_level(peak)
        // Unknown (CTA-861.3): the game can't know a frame's average ahead of it, and
        // sky or snow can average above paper white; a display may dim against a low one.
        .max_frame_average_light_level(0.0)
}

#[cfg(all(test, not(any(target_os = "macos", target_os = "ios"))))]
mod tests {
    #[test]
    fn the_frame_average_is_sent_as_unknown() {
        let m = super::metadata(1000.0, 0.05);
        assert_eq!(m.max_frame_average_light_level, 0.0);
        assert_eq!(m.max_content_light_level, 1000.0);
        assert_eq!(m.max_luminance, 1000.0);
        assert_eq!(m.min_luminance, 0.05);
    }
}
