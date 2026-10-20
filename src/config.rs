//! 配置读写（设计文档 §12）。
//!
//! 保存连接信息（服务器、登录方式、账号、Cookie）、上次查询区间和软件更新设置；
//! 加班计算规则全部固定在代码里（见 `rules` 模块），不再写进配置。
//!
//! 路径优先级：
//! 1. 环境变量 `OVERTIME_TRACKER_CONFIG`；
//! 2. `<用户目录>/.config/overtime-tracker/config.json`；
//! 3. 旧版 `%APPDATA%\overtime-tracker\config.json`（自动迁移）；
//! 4. `<exe 目录>/config.json`（兜底）。

use std::path::PathBuf;

use serde::{Deserialize, Serialize};

use crate::updater::UpdateSettings;

/// 默认 OA 地址。
pub const DEFAULT_SERVER: &str = "http://oa.mikoptik.cn:7777";
/// 本地时区相对 UTC 的分钟偏移（中国标准时间，固定）。
pub const TZ_OFFSET_MINUTES: i32 = 480;

/// 顶层配置。
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Cfg {
    #[serde(default = "default_server")]
    pub server: String,
    #[serde(default)]
    pub auth: Auth,
    /// 上次查询的周期区间（界面记忆用）。
    #[serde(default)]
    pub last_range: Option<Range>,
    /// 共享盘更新目录与启动检查开关；旧配置缺省时沿用默认设置。
    #[serde(default)]
    pub updates: UpdateSettings,
}

fn default_server() -> String {
    DEFAULT_SERVER.to_string()
}

impl Default for Cfg {
    fn default() -> Self {
        Self {
            server: default_server(),
            auth: Auth::default(),
            last_range: None,
            updates: UpdateSettings::default(),
        }
    }
}

impl Cfg {
    /// 配置文件绝对路径：`<用户目录>/.config/overtime-tracker/config.json`。
    pub fn path() -> PathBuf {
        if let Ok(explicit) = std::env::var("OVERTIME_TRACKER_CONFIG") {
            let explicit = explicit.trim();
            if !explicit.is_empty() {
                return PathBuf::from(explicit);
            }
        }
        match dirs::home_dir() {
            Some(home) => home
                .join(".config")
                .join("overtime-tracker")
                .join("config.json"),
            None => PathBuf::from(".config")
                .join("overtime-tracker")
                .join("config.json"),
        }
    }

    /// 旧版本默认位置（`%APPDATA%\overtime-tracker\config.json`），只用于迁移。
    fn legacy_path() -> Option<PathBuf> {
        dirs::config_dir().map(|base| base.join("overtime-tracker").join("config.json"))
    }

    /// 程序目录下的兜底位置 `<exe 目录>/config.json`。
    fn exe_dir_path() -> Option<PathBuf> {
        std::env::current_exe()
            .ok()
            .and_then(|exe| exe.parent().map(|dir| dir.join("config.json")))
    }

    /// 候选配置文件（按优先级）：环境变量 → `.config` → 旧 `%APPDATA%` → 程序目录。
    pub fn paths() -> Vec<PathBuf> {
        let mut out: Vec<PathBuf> = Vec::new();
        if let Ok(explicit) = std::env::var("OVERTIME_TRACKER_CONFIG") {
            let explicit = explicit.trim();
            if !explicit.is_empty() {
                return vec![PathBuf::from(explicit)];
            }
        }
        out.push(Self::path());
        if let Some(legacy) = Self::legacy_path() {
            if !out.contains(&legacy) {
                out.push(legacy);
            }
        }
        if let Some(exe_dir) = Self::exe_dir_path() {
            if !out.contains(&exe_dir) {
                out.push(exe_dir);
            }
        }
        out
    }

    /// 读取配置：按 `paths()` 顺序找第一个可读文件；解析失败回退默认值。
    pub fn load() -> Self {
        for path in Self::paths() {
            if let Ok(text) = std::fs::read_to_string(&path) {
                return serde_json::from_str(&text).unwrap_or_default();
            }
        }
        Self::default()
    }

    /// 写回配置：按 `paths()` 顺序尝试，返回实际写入的路径。
    pub fn save(&self) -> std::io::Result<PathBuf> {
        let text = serde_json::to_string_pretty(self)
            .map_err(|e| std::io::Error::new(std::io::ErrorKind::InvalidData, e))?;
        let candidates = Self::paths();
        let mut last_err: Option<std::io::Error> = None;
        for path in &candidates {
            let result = (|| -> std::io::Result<()> {
                if let Some(parent) = path.parent() {
                    std::fs::create_dir_all(parent)?;
                }
                std::fs::write(path, &text)
            })();
            match result {
                Ok(()) => return Ok(path.clone()),
                Err(err) => last_err = Some(err),
            }
        }
        Err(last_err.unwrap_or_else(|| {
            std::io::Error::new(std::io::ErrorKind::NotFound, "没有可用的配置文件路径")
        }))
    }
}

/// 默认导出目录：`<exe 目录>/exports`（导出时会弹窗让用户另选路径）。
pub fn default_export_dir() -> PathBuf {
    std::env::current_exe()
        .ok()
        .and_then(|path| path.parent().map(|dir| dir.join("exports")))
        .unwrap_or_else(|| PathBuf::from("exports"))
}

/// 登录凭据。
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Auth {
    #[serde(default)]
    pub mode: AuthMode,
    #[serde(default)]
    pub username: String,
    /// `dpapi:<base64>` 或 `plain:<原文>`，见 `dpapi` 模块。
    #[serde(default)]
    pub password_enc: String,
    /// 模式 B：整段 Cookie 请求头。
    #[serde(default)]
    pub cookie: String,
}

impl Default for Auth {
    fn default() -> Self {
        Self {
            mode: AuthMode::Password,
            username: String::new(),
            password_enc: String::new(),
            cookie: String::new(),
        }
    }
}

/// 登录方式。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum AuthMode {
    /// 账号密码自动登录（默认）。
    Password,
    /// 粘贴 Cookie。
    Cookie,
}

impl Default for AuthMode {
    fn default() -> Self {
        AuthMode::Password
    }
}

/// 考勤周期区间（monthInt 口径）。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct Range {
    pub start_year: i32,
    pub start_month: u32,
    pub end_year: i32,
    pub end_month: u32,
}

impl Range {
    pub fn start(&self) -> (i32, u32) {
        (self.start_year, self.start_month)
    }
    pub fn end(&self) -> (i32, u32) {
        (self.end_year, self.end_month)
    }

    /// 当前 OA 考勤周期（按今天 + 时区算 monthInt）。
    pub fn current(tz_offset_minutes: i32) -> Self {
        let (year, month, day) = crate::dates::today_local(tz_offset_minutes);
        let (cycle_year, cycle_month) = crate::dates::cycle_of_date(year, month, day);
        Range {
            start_year: cycle_year,
            start_month: cycle_month,
            end_year: cycle_year,
            end_month: cycle_month,
        }
    }
}

impl Default for Range {
    fn default() -> Self {
        Self::current(TZ_OFFSET_MINUTES)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn default_config_has_connection_and_updates() {
        let cfg = Cfg::default();
        assert_eq!(cfg.server, "http://oa.mikoptik.cn:7777");
        assert_eq!(cfg.auth.mode, AuthMode::Password);
        assert!(cfg.last_range.is_none());
        assert!(cfg.updates.auto_check);
        assert!(cfg.updates.directory.is_empty());
    }

    #[test]
    fn config_path_is_under_user_dot_config() {
        if std::env::var("OVERTIME_TRACKER_CONFIG").is_ok() {
            return;
        }
        let path = Cfg::path();
        let text = path.to_string_lossy().replace('\\', "/");
        assert!(
            text.ends_with(".config/overtime-tracker/config.json"),
            "实际配置路径：{text}"
        );
    }

    #[test]
    fn config_paths_put_user_dot_config_first() {
        if std::env::var("OVERTIME_TRACKER_CONFIG").is_ok() {
            return;
        }
        let paths = Cfg::paths();
        assert!(!paths.is_empty());
        let first = paths[0].to_string_lossy().replace('\\', "/");
        assert!(
            first.ends_with(".config/overtime-tracker/config.json"),
            "首选路径：{first}"
        );
        assert!(paths.len() >= 2, "候选路径不足：{paths:?}");
    }

    #[test]
    fn config_json_roundtrip() {
        let mut cfg = Cfg::default();
        cfg.auth.username = "000000".to_string();
        cfg.updates.auto_check = false;
        cfg.updates.directory = r"\\server\share\updates".to_string();
        cfg.last_range = Some(Range {
            start_year: 2026,
            start_month: 1,
            end_year: 2026,
            end_month: 10,
        });
        let text = serde_json::to_string_pretty(&cfg).unwrap();
        let back: Cfg = serde_json::from_str(&text).unwrap();
        assert_eq!(back.server, cfg.server);
        assert_eq!(back.auth.username, "000000");
        assert_eq!(back.last_range, cfg.last_range);
        assert!(!back.updates.auto_check);
        assert_eq!(back.updates.directory, cfg.updates.directory);
    }

    #[test]
    fn legacy_config_with_rules_field_still_loads() {
        // 旧配置里有 rules/tz_offset_minutes/output_dir，升级后应被忽略。
        let raw = r#"{"server":"http://x:7777","auth":{"mode":"cookie","cookie":"JSESSIONID=abc"},"rules":{"workday_ot_start":"18:00"},"tz_offset_minutes":480,"output_dir":""}"#;
        let cfg: Cfg = serde_json::from_str(raw).expect("旧配置应能反序列化");
        assert_eq!(cfg.server, "http://x:7777");
        assert_eq!(cfg.auth.mode, AuthMode::Cookie);
        // 缺少 updates 的旧配置仍保留原凭据，并获得默认更新设置。
        assert_eq!(cfg.auth.cookie, "JSESSIONID=abc");
        assert!(cfg.updates.auto_check);
        assert!(cfg.updates.directory.is_empty());
    }
}
