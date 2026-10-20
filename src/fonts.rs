//! 中文字体加载（设计文档 §13.2）。
//!
//! egui 自带字体没有 CJK 字形。启动时按平台探测系统字体，读入字节后替换
//! FontDefinitions，把中文字体插到 Proportional / Monospace 家族首位
//! （家族列表里越靠前优先级越高），再 ctx.set_fonts(...)。
//!
//! .ttc 是字体集合，需要指定子字体索引；这里统一取第 0 个（通常是常规字重）。
//!
//! 契约：install_fonts(&egui::Context) -> bool，返回是否找到并安装了中文字体。

use std::path::PathBuf;

use eframe::egui;

/// 一个候选字体文件。
struct Candidate {
    path: PathBuf,
    /// .ttc 集合中的子字体索引；.ttf 为 0。
    index: u32,
}

/// 按平台列出候选字体（顺序即优先级）。
fn candidates() -> Vec<Candidate> {
    let mut list: Vec<Candidate> = Vec::new();

    #[cfg(target_os = "windows")]
    {
        // 微软雅黑优先（屏显最清晰），其次黑体、宋体。
        for path in [
            r"C:\Windows\Fonts\msyh.ttc",
            r"C:\Windows\Fonts\msyhbd.ttc",
            r"C:\Windows\Fonts\simhei.ttf",
            r"C:\Windows\Fonts\simsun.ttc",
        ] {
            list.push(Candidate {
                path: PathBuf::from(path),
                index: 0,
            });
        }
    }

    #[cfg(target_os = "macos")]
    {
        for path in [
            "/System/Library/Fonts/PingFang.ttc",
            "/System/Library/Fonts/Hiragino Sans GB.ttc",
        ] {
            list.push(Candidate {
                path: PathBuf::from(path),
                index: 0,
            });
        }
    }

    #[cfg(target_os = "linux")]
    {
        // 发行版字体路径不固定：扫一遍 /usr/share/fonts，找常见 CJK 字体。
        let mut found: Vec<PathBuf> = Vec::new();
        scan_fonts(std::path::Path::new("/usr/share/fonts"), 0, &mut found);
        found.sort();
        for path in found {
            list.push(Candidate { path, index: 0 });
        }
    }

    list
}

/// 递归扫描 Linux 系统字体目录（深度有限，避免异常目录结构）。
#[cfg(target_os = "linux")]
fn scan_fonts(dir: &std::path::Path, depth: usize, out: &mut Vec<PathBuf>) {
    if depth > 5 {
        return;
    }
    let Ok(entries) = std::fs::read_dir(dir) else {
        return;
    };
    let mut entries: Vec<_> = entries.flatten().collect();
    entries.sort_by_key(|entry| entry.file_name());
    for entry in entries {
        let path = entry.path();
        if path.is_dir() {
            scan_fonts(&path, depth + 1, out);
            continue;
        }
        let name = entry.file_name().to_string_lossy().to_lowercase();
        let is_font = name.ends_with(".ttc") || name.ends_with(".ttf") || name.ends_with(".otf");
        if !is_font {
            continue;
        }
        let is_cjk = name.starts_with("notosanscjk")
            || name.starts_with("notoserifcjk")
            || name.contains("wqy-zenhei")
            || name.contains("wqy-microhei");
        if is_cjk {
            out.push(path);
        }
    }
}

/// 按平台探测并安装系统字体；找不到返回 false。
pub fn install_fonts(ctx: &egui::Context) -> bool {
    for candidate in candidates() {
        let Ok(bytes) = std::fs::read(&candidate.path) else {
            continue;
        };
        if bytes.is_empty() {
            continue;
        }

        let mut data = egui::FontData::from_owned(bytes);
        data.index = candidate.index;

        let mut fonts = egui::FontDefinitions::default();
        let name = "cjk".to_string();
        fonts
            .font_data
            .insert(name.clone(), std::sync::Arc::new(data));
        for family in [egui::FontFamily::Proportional, egui::FontFamily::Monospace] {
            fonts
                .families
                .entry(family)
                .or_default()
                .insert(0, name.clone());
        }
        ctx.set_fonts(fonts);
        return true;
    }
    false
}

#[cfg(test)]
mod tests {
    use super::*;

    /// 固定的候选路径平台至少应列出一个候选（Linux 是扫描结果，可能为空）。
    #[cfg(any(target_os = "windows", target_os = "macos"))]
    #[test]
    fn candidates_are_not_empty() {
        assert!(!candidates().is_empty());
    }

    /// 目标平台是 Windows：系统自带微软雅黑，必须能真正装进 egui 的字体表。
    #[cfg(target_os = "windows")]
    #[test]
    fn installs_windows_cjk_font() {
        let ctx = egui::Context::default();
        assert!(install_fonts(&ctx), "未能加载任何 Windows 中文字体候选");
    }
}
