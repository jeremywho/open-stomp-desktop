#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

mod asio;
mod config;
mod fw;
mod slots_convert;
mod ui;

use eframe::egui;

fn main() -> eframe::Result<()> {
    let options = eframe::NativeOptions {
        viewport: egui::ViewportBuilder::default()
            .with_title("Open Stomp Desktop")
            .with_inner_size([1140.0, 680.0])
            .with_min_inner_size([760.0, 520.0])
            .with_drag_and_drop(true),
        // Disable MSAA/depth/stencil and GL VSync spin-wait (DWM already composites
        // Windows desktop windows tear-free, and our adaptive repaint timer caps FPS).
        vsync: false,
        multisampling: 0,
        depth_buffer: 0,
        stencil_buffer: 0,
        ..Default::default()
    };

    eframe::run_native(
        "Open Stomp Desktop",
        options,
        Box::new(|cc| Ok(Box::new(ui::OpenStompApp::new(cc)))),
    )
}
