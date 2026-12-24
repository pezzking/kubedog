//! Kubedog — a desktop Kubernetes client (eframe/egui).
//! A desktop Kubernetes client.

// Windows, release builds: a windowed program, so no console window opens behind it.
#![cfg_attr(all(windows, not(debug_assertions)), windows_subsystem = "windows")]
// The settings file is written with one json! of many fields.
#![recursion_limit = "256"]

mod app;
mod cron;
mod kube;
mod logo;
mod logparse;
mod menu;
mod cloudauth;
mod resources;
mod theme;

use eframe::egui;

fn main() -> eframe::Result<()> {
    let args: Vec<String> = std::env::args().skip(1).collect();
    // A windowed program on Windows has nowhere to print; borrow the console it was started from, if any.
    #[cfg(windows)]
    {
        #[link(name = "kernel32")]
        extern "system" {
            fn AttachConsole(process: u32) -> i32;
        }
        // SAFETY: a plain system call without pointers; failing (no console) is fine.
        unsafe { AttachConsole(u32::MAX) }; // ATTACH_PARENT_PROCESS
    }
    // kubectl asking for a token of a cluster Kubedog signs in to: print it and stop. No window, nothing else.
    if args.first().is_some_and(|a| a == "--cluster-token") {
        std::process::exit(cloudauth::helper(&args[1..]));
    }
    if args.iter().any(|a| a == "--version" || a == "-V") {
        println!("kubedog {}", env!("CARGO_PKG_VERSION"));
        return Ok(());
    }
    let screenshot = args
        .iter()
        .position(|a| a == "--screenshot")
        .and_then(|i| args.get(i + 1))
        .cloned();

    let mut viewport = egui::ViewportBuilder::default()
        .with_title("Kubedog")
        .with_inner_size(window_size())
        .with_min_inner_size([900.0, 560.0])
        // macOS: content runs under a transparent title bar.
        .with_fullsize_content_view(true)
        .with_titlebar_shown(false)
        .with_title_shown(false)
        // The Dock and window icon (assets/icons).
        .with_icon(std::sync::Arc::new({
            let (size, rgba) = logo::rgba(512);
            egui::IconData { rgba, width: size, height: size }
        }));
    if screenshot.is_some() {
        // A check must never steal focus from what the person is doing.
        viewport = viewport.with_active(false);
        #[cfg(target_os = "windows")]
        {
            viewport = viewport.with_window_level(egui::WindowLevel::AlwaysOnBottom);
        }
    }
    let options = eframe::NativeOptions {
        viewport,
        // Reopen at the size and place it was closed at (a screenshot always uses the fixed size).
        persist_window: screenshot.is_none(),
        ..Default::default()
    };
    #[cfg(any(target_os = "windows", target_os = "macos"))]
    let mut options = options;
    // Windows: ask DirectX 12 and Vulkan first, and OpenGL only when neither offers a way to draw.
    // Some OpenGL drivers crash the program while merely being asked what they can do (VMware's
    // vm3dglhelper64.dll, in a virtual machine), and a crash inside a driver can't be caught. DirectX 12
    // is on every Windows 10 and 11 and works without a graphics card too (WARP), so OpenGL is rarely
    // needed. WGPU_BACKEND (dx12, vulkan, gl) still decides when it is set.
    #[cfg(target_os = "windows")]
    if std::env::var_os("WGPU_BACKEND").is_none() {
        if let eframe::egui_wgpu::WgpuSetup::CreateNew(new) = &mut options.wgpu_options.wgpu_setup {
            new.instance_descriptor.backends = windows_backends(dx12_or_vulkan_found());
        }
    }
    #[cfg(target_os = "macos")]
    if screenshot.is_none() {
        options.wgpu_options.surface = eframe::egui_wgpu::SurfaceConfig::LOW_LATENCY;
    }
    #[cfg(target_os = "macos")]
    if screenshot.is_some() {
        options.event_loop_builder = Some(Box::new(|builder| {
            use winit::platform::macos::EventLoopBuilderExtMacOS;
            builder.with_activate_ignoring_other_apps(false);
        }));
    }

    eframe::run_native(
        "kubedog",
        options,
        Box::new(move |cc| {
            theme::install(&cc.egui_ctx);
            // The menu bar (not in screenshot mode: a check leaves the person's menus alone).
            #[cfg(target_os = "macos")]
            if screenshot.is_none() || std::env::var("KUBEDOG_SHOT_MENU").is_ok() {
                menu::install(cc.egui_ctx.clone());
            }
            Ok(Box::new(app::KubedogApp::new(
                cc.egui_ctx.clone(),
                screenshot,
            )))
        }),
    )
}

/// How Kubedog draws on Windows: DirectX 12 or Vulkan; OpenGL only when those two found nothing.
#[cfg_attr(not(target_os = "windows"), allow(dead_code))]
fn windows_backends(dx12_or_vulkan: bool) -> eframe::wgpu::Backends {
    use eframe::wgpu::Backends;
    if dx12_or_vulkan { Backends::DX12 | Backends::VULKAN } else { Backends::DX12 | Backends::VULKAN | Backends::GL }
}

/// Whether DirectX 12 or Vulkan offers a way to draw (a graphics card or Windows' own WARP). Asks
/// nothing of OpenGL.
#[cfg(target_os = "windows")]
fn dx12_or_vulkan_found() -> bool {
    use eframe::wgpu;
    let backends = wgpu::Backends::DX12 | wgpu::Backends::VULKAN;
    let mut desc = wgpu::InstanceDescriptor::new_without_display_handle();
    desc.backends = backends;
    let instance = wgpu::Instance::new(desc);
    !pollster::block_on(instance.enumerate_adapters(backends)).is_empty()
}

#[cfg(test)]
mod tests {
    use eframe::wgpu::Backends;

    #[test]
    fn windows_asks_opengl_only_when_nothing_else_draws() {
        let b = super::windows_backends(true);
        assert!(!b.contains(Backends::GL));
        assert!(b.contains(Backends::DX12 | Backends::VULKAN));
        assert!(super::windows_backends(false).contains(Backends::GL | Backends::DX12));
    }
}

/// 1440×900, or KUBEDOG_SHOT_SIZE=WxH (a test aid for screenshots of bigger windows).
fn window_size() -> [f32; 2] {
    std::env::var("KUBEDOG_SHOT_SIZE")
        .ok()
        .and_then(|v| {
            let (w, h) = v.split_once('x')?;
            Some([w.trim().parse().ok()?, h.trim().parse().ok()?])
        })
        .unwrap_or([1440.0, 900.0])
}
