//! 程序入口：加载中文字体与窗口图标 → 打开原生窗口。

// Windows release 构建不要额外弹出控制台窗口。
#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

use eframe::egui;
use overtime_tracker::app::App;

fn main() -> eframe::Result<()> {
    let mut viewport = egui::ViewportBuilder::default()
        .with_inner_size([1180.0, 760.0])
        .with_min_inner_size([900.0, 560.0])
        .with_title("加班时长小助手");
    if let Some(icon) = load_window_icon() {
        viewport = viewport.with_icon(icon);
    }

    let options = eframe::NativeOptions {
        viewport,
        ..Default::default()
    };

    eframe::run_native(
        "加班时长小助手",
        options,
        Box::new(|cc| {
            let has_cjk = overtime_tracker::fonts::install_fonts(&cc.egui_ctx);
            Ok(Box::new(App::new(cc, has_cjk)))
        }),
    )
}

/// 把编译期嵌入的 `assets/icon.png` 解码成 egui 的窗口图标。
fn load_window_icon() -> Option<egui::IconData> {
    let bytes = include_bytes!("../assets/icon.png");
    let image = image::load_from_memory(bytes).ok()?.to_rgba8();
    let (width, height) = image.dimensions();
    Some(egui::IconData {
        rgba: image.into_raw(),
        width,
        height,
    })
}
