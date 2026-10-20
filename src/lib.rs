//! 加班时长小助手 —— 库入口。
//!
//! 分成 lib + bin 两个 target：
//! - 库：模型 / 规则 / 取数 / CSV / 配置 / 加密，全部可单测；
//! - bin（`main.rs`）：只做字体加载 + 启动窗口。
//!
//! 模块职责见设计文档 §7.3。

pub mod api;
pub mod app;
pub mod config;
pub mod crypto;
pub mod csv_export;
pub mod dates;
pub mod dpapi;
pub mod file_dialog;
pub mod fonts;
pub mod model;
pub mod rules;
pub mod updater;
pub mod version;
