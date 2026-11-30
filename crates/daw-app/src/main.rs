//! 4P Studio — native DAW binary entrypoint (`eframe` + `cpal`: WASAPI on Windows, Core Audio
//! on macOS, ALSA on Linux).
//!
//! The window is drawn through `wgpu` (Direct3D 12 on Windows, Metal on macOS, Vulkan on Linux)
//! when the machine supports it and falls back to OpenGL (`glow`) otherwise. Set `FOURP_RENDERER=gl` to force OpenGL.

#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

use daw_audio::AudioEngineHandle;
use daw_core::Project;
use daw_ui::DawStudioApp;
use eframe::egui;

const APP_NAME: &str = "4P Studio";
const APP_ICON_PNG: &[u8] = include_bytes!("../../../assets/icon.png");

fn default_native_options(renderer: eframe::Renderer) -> eframe::NativeOptions {
    let mut viewport = egui::ViewportBuilder::default()
        .with_inner_size([1280.0, 760.0])
        .with_min_inner_size([960.0, 600.0])
        // Maximized on the first frame (see DawStudioApp::update), not here.
        .with_title(APP_NAME);
    if let Ok(icon) = eframe::icon_data::from_png_bytes(APP_ICON_PNG) {
        viewport = viewport.with_icon(icon);
    }
    let mut options = eframe::NativeOptions {
        viewport,
        renderer,
        ..Default::default()
    };
    // Stay on the integrated GPU of a dual-GPU laptop: drawing this UI is light work, and
    // waking the discrete GPU costs far more power than it saves.
    if let eframe::egui_wgpu::WgpuSetup::CreateNew(setup) = &mut options.wgpu_options.wgpu_setup {
        use eframe::wgpu;
        setup.power_preference = wgpu::PowerPreference::LowPower;
        // Direct3D 12 measured cheapest on the CPU on Windows; macOS has Metal, Linux Vulkan
        // (`WGPU_BACKEND` still overrides it).
        let native = if cfg!(windows) {
            wgpu::Backends::DX12
        } else if cfg!(target_os = "macos") {
            wgpu::Backends::METAL
        } else {
            wgpu::Backends::VULKAN
        };
        setup.instance_descriptor.backends = wgpu::Backends::from_env().unwrap_or(native);
        // Small GPU memory blocks: on integrated graphics "GPU memory" is ordinary RAM, and
        // the default (performance) hint reserves several hundred megabytes up front.
        setup.device_descriptor = std::sync::Arc::new(|adapter| {
            let base_limits = if adapter.get_info().backend == wgpu::Backend::Gl {
                wgpu::Limits::downlevel_webgl2_defaults()
            } else {
                wgpu::Limits::default()
            };
            wgpu::DeviceDescriptor {
                label: Some("4P Studio"),
                required_features: wgpu::Features::default(),
                required_limits: wgpu::Limits {
                    max_texture_dimension_2d: 8192,
                    ..base_limits
                },
                memory_hints: wgpu::MemoryHints::MemoryUsage,
            }
        });
    }
    options
}

/// Renderers to try, in order. OpenGL on Intel graphics spends more CPU presenting a frame
/// than the app spends drawing it, so Direct3D / Vulkan (through wgpu) comes first.
fn renderer_order() -> Vec<eframe::Renderer> {
    let force_gl = std::env::var("FOURP_RENDERER")
        .map(|v| v.eq_ignore_ascii_case("gl") || v.eq_ignore_ascii_case("opengl"))
        .unwrap_or(false);
    if force_gl {
        vec![eframe::Renderer::Glow]
    } else {
        vec![eframe::Renderer::Wgpu, eframe::Renderer::Glow]
    }
}


/// Tells Windows not to power-throttle this process. On hybrid CPUs the scheduler otherwise
/// parks the audio thread on efficiency cores (measured ~3x slower DSP), causing dropouts.
#[cfg(windows)]
fn request_full_speed_scheduling() {
    #[repr(C)]
    struct ProcessPowerThrottlingState {
        version: u32,
        control_mask: u32,
        state_mask: u32,
    }
    const PROCESS_POWER_THROTTLING: i32 = 4;
    const EXECUTION_SPEED: u32 = 0x1;

    #[link(name = "kernel32")]
    extern "system" {
        fn GetCurrentProcess() -> isize;
        fn SetProcessInformation(
            process: isize,
            class: i32,
            info: *const core::ffi::c_void,
            size: u32,
        ) -> i32;
    }

    // control_mask selects the setting, state_mask = 0 turns throttling off for it.
    let state = ProcessPowerThrottlingState {
        version: 1,
        control_mask: EXECUTION_SPEED,
        state_mask: 0,
    };
    // SAFETY: plain Win32 call with a correctly sized, initialized struct; failure is harmless.
    unsafe {
        SetProcessInformation(
            GetCurrentProcess(),
            PROCESS_POWER_THROTTLING,
            (&state as *const ProcessPowerThrottlingState).cast(),
            std::mem::size_of::<ProcessPowerThrottlingState>() as u32,
        );
    }
}

#[cfg(not(windows))]
fn request_full_speed_scheduling() {}

fn main() -> eframe::Result<()> {
    request_full_speed_scheduling();
    let initial_project = Project::default();
    let (audio, audio_status) = AudioEngineHandle::start_live(&initial_project);
    let device_name = audio
        .device_name()
        .map(ToString::to_string)
        .or_else(|| audio_status.clone());

    // The app state is handed to whichever renderer manages to start. A renderer that fails
    // (no usable Direct3D / Vulkan adapter on very old hardware) fails before the app is
    // created, so the state is still here for the next one.
    let pending = std::rc::Rc::new(std::cell::RefCell::new(Some((
        initial_project,
        audio,
        device_name,
        audio_status,
    ))));

    let mut result = Ok(());
    for renderer in renderer_order() {
        let slot = std::rc::Rc::clone(&pending);
        result = eframe::run_native(
            APP_NAME,
            default_native_options(renderer),
            Box::new(move |cc| {
                let (project, audio, device_name, audio_status) = slot
                    .borrow_mut()
                    .take()
                    .ok_or("the app was already started")?;
                DawStudioApp::configure_dark_theme(&cc.egui_ctx);
                Ok(Box::new(DawStudioApp::with_project(
                    project,
                    audio,
                    device_name,
                    audio_status,
                )))
            }),
        );
        // Started (and has now been closed), or failed in a way a second renderer cannot fix.
        if pending.borrow().is_none() {
            break;
        }
    }
    result
}

#[cfg(test)]
mod tests {
    use super::{default_native_options, APP_NAME};

    #[test]
    fn native_options_configure_title_and_viewport() {
        let opts = default_native_options(eframe::Renderer::Glow);
        assert_eq!(opts.viewport.title.as_deref(), Some(APP_NAME));
        assert!(opts.viewport.inner_size.is_some());
        assert!(opts.viewport.icon.is_some());
    }
}
