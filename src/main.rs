#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

mod asio;
mod config;
mod fw;
mod slots_convert;
mod ui;

use eframe::{egui, egui_wgpu, wgpu};

fn main() -> eframe::Result<()> {
    let mut wgpu_setup = egui_wgpu::WgpuSetupCreateNew::default();
    wgpu_setup.instance_descriptor.backends = wgpu::Backends::VULKAN;
    wgpu_setup.power_preference = wgpu::PowerPreference::HighPerformance;

    let wgpu_options = egui_wgpu::WgpuConfiguration {
        present_mode: wgpu::PresentMode::Fifo,
        desired_maximum_frame_latency: Some(1),
        wgpu_setup: egui_wgpu::WgpuSetup::CreateNew(wgpu_setup),
        ..Default::default()
    };

    let options = eframe::NativeOptions {
        viewport: egui::ViewportBuilder::default()
            .with_title("Open Stomp Desktop")
            .with_inner_size([1140.0, 680.0])
            .with_min_inner_size([760.0, 520.0])
            .with_drag_and_drop(true),
        renderer: eframe::Renderer::Wgpu,
        vsync: true,
        multisampling: 0,
        depth_buffer: 0,
        stencil_buffer: 0,
        wgpu_options,
        ..Default::default()
    };

    eframe::run_native(
        "Open Stomp Desktop",
        options,
        Box::new(|cc| Ok(Box::new(ui::OpenStompApp::new(cc)))),
    )
}
