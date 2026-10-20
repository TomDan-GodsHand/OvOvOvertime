//! egui 界面（设计文档 §10）。
//!
//! 契约：App::new(cc, has_cjk) + impl eframe::App（eframe 0.36 的 trait 方法叫 ui）。
//! 面板都在根 Ui 上用 egui::TopBottomPanel / egui::CentralPanel 的 show(ui, ...) 创建；
//! 弹窗仍用 egui::Window::show(ui.ctx(), ...)。
//!
//! 线程模型：网络请求（自动登录、逐周期拉取）全部在工作线程里跑，通过
//! std::sync::mpsc 把进度 (done, total, label) 与最终结果送回 UI 线程；
//! 工作线程每次发消息后调用 egui::Context::request_repaint() 唤醒界面，UI 线程不阻塞。
//!
//! 区间口径：界面/配置里的「年 / 月」就是 OA 的考勤周期 id（monthInt）——
//! (2026, 1) 表示周期 2025-12-26 ~ 2026-01-25。默认 2026-01 ~ 2026-10，
//! 即 2025-12-26 ~ 2026-10-25 共 10 个周期（与设计文档 §9.7 基准一致）。
//!
//! 离线调试：设置环境变量 `OVERTIME_TRACKER_FIXTURES=<目录>` 后，「拉取数据」
//! 改为读取该目录下 `YYYY-MM.json`（monthInt 口径）的本地响应，不联网，用于
//! 无 OA 环境下检查界面与导出（见 README §5.1）。

use std::sync::mpsc::{channel, Receiver, TryRecvError};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use eframe::egui;

use crate::api::{ApiError, OaClient};
use crate::config::{AuthMode, Cfg, Range};
use crate::csv_export;
use crate::dates;
use crate::dpapi;
use crate::model::AttData;
use crate::rules::{self, ComputeCtx, DayOvertime, Summary};
use crate::updater::{self, UpdateInfo, UpdateSettings};

/// 成功/已配置。
const COLOR_OK: egui::Color32 = egui::Color32::from_rgb(46, 160, 67);
/// 错误。
const COLOR_ERR: egui::Color32 = egui::Color32::from_rgb(200, 60, 60);
/// 提醒。
const COLOR_WARN: egui::Color32 = egui::Color32::from_rgb(180, 120, 0);
/// 加班 > 0 所在行的弱高亮色。
const COLOR_HIGHLIGHT: egui::Color32 = egui::Color32::from_rgb(24, 100, 190);

/// 顶栏登录状态圆点。
#[derive(Clone, Copy, PartialEq, Eq)]
enum LoginState {
    /// 服务器/账号/密码/Cookie 还没配全。
    NotConfigured,
    /// 已保存登录凭据（尚未验证）。
    Configured,
    /// 最近一次连接或登录失败。
    Failed,
}

/// 拉取线程 → UI 线程的消息。
enum FetchMsg {
    /// 逐周期进度：已完成数、总数、当前周期标签。
    Progress {
        done: usize,
        total: usize,
        label: String,
    },
    /// 最终结果。
    Done(Result<Vec<(String, AttData)>, ApiError>),
}

/// 更新任务独立于 OA 登录/拉取，错误只显示在更新状态中。
enum UpdateMsg {
    Checked(Result<Option<UpdateInfo>, String>),
    Installed(Result<(), String>),
}

struct UpdateUi {
    draft: UpdateSettings,
    show: bool,
    job: Option<Receiver<UpdateMsg>>,
    installing: bool,
    restarting: bool,
    status: String,
    error: bool,
    available: Option<UpdateInfo>,
    confirming: bool,
}

impl UpdateUi {
    fn new(settings: &UpdateSettings) -> Self {
        Self {
            draft: settings.clone(),
            show: false,
            job: None,
            installing: false,
            restarting: false,
            status: if settings.directory.trim().is_empty() {
                "尚未配置共享盘，请填写共享盘或本地更新目录".to_string()
            } else {
                "尚未检查更新".to_string()
            },
            error: false,
            available: None,
            confirming: false,
        }
    }

    fn busy(&self) -> bool {
        self.job.is_some() || self.restarting
    }

    fn invalidate_candidate(&mut self) {
        self.available = None;
        self.confirming = false;
        self.error = false;
        self.status = "更新目录已修改，请保存并重新检查".to_string();
    }
}

/// 设置窗口的编辑缓冲（只编辑连接信息，保存前不写回 Cfg）。
struct SettingsDraft {
    server: String,
    mode: AuthMode,
    username: String,
    /// 明文密码只存在于内存里；保存时用 dpapi::protect 加密，界面不回显。
    password: String,
    cookie: String,
    /// 保存校验失败时的中文提示。
    error: Option<String>,
}

impl SettingsDraft {
    fn from_cfg(cfg: &Cfg) -> Self {
        let password = dpapi::unprotect(&cfg.auth.password_enc).unwrap_or_default();
        Self {
            server: cfg.server.clone(),
            mode: cfg.auth.mode,
            username: cfg.auth.username.clone(),
            password,
            cookie: cfg.auth.cookie.clone(),
            error: None,
        }
    }

    /// 先校验、全部通过后再写回 cfg。
    fn apply_to(&self, cfg: &mut Cfg) -> Result<(), String> {
        let server = self.server.trim().to_string();
        if server.is_empty() {
            return Err("服务器地址不能为空（示例 http://oa.example.com:7777）".to_string());
        }
        if !(server.starts_with("http://") || server.starts_with("https://")) {
            return Err("服务器地址需以 http:// 或 https:// 开头".to_string());
        }

        let cookie = self.cookie.trim().to_string();
        let username = self.username.trim().to_string();

        cfg.server = server;
        cfg.auth.mode = self.mode;
        cfg.auth.username = username;
        cfg.auth.password_enc = if self.password.is_empty() {
            String::new()
        } else {
            dpapi::protect(&self.password)
        };
        // 允许直接粘贴开发者工具的「名称/值」表格，保存时统一成 Cookie 请求头。
        cfg.auth.cookie = crate::api::normalize_cookie(&cookie);
        Ok(())
    }
}

/// 应用状态机（§10.2）。
pub struct App {
    /// 是否找到中文字体（找不到时顶栏提示，界面仍可用）。
    pub has_cjk: bool,
    cfg: Cfg,
    updates: UpdateUi,
    /// 当前选择的周期区间。
    range: Range,
    show_settings: bool,
    draft: SettingsDraft,
    /// 最近一次错误/进度说明（底栏「状态」）。
    status: String,
    /// 最近一次连接/登录是否失败（决定顶栏圆点颜色）。
    login_failed: bool,
    /// 原始拉取结果（保留下来，改规则后不用重新拉取即可重算）。
    raw_results: Vec<(String, AttData)>,
    /// 明细（按日期倒序）。
    days: Vec<DayOvertime>,
    /// 总体汇总。
    summary: Summary,
    /// 按周期汇总（导出 CSV 汇总表用）。
    by_cycle: Vec<(String, Summary)>,
    /// 拉取工作线程的消息通道。
    fetch_job: Option<Receiver<FetchMsg>>,
    /// 自动登录工作线程的消息通道。
    login_job: Option<Receiver<Result<(), ApiError>>>,
    /// 拉取进度 (done, total, label)。
    progress: Option<(usize, usize, String)>,
    /// 导出结果：(是否成功, 面向用户的文案)。
    export_result: Option<(bool, String)>,
    /// 配置保存失败的提示（权限问题等）；保存成功时清空。
    config_warning: Option<String>,
    /// 最近一次实际写入成功的配置文件路径（可能是回退位置）。
    config_saved_path: Option<std::path::PathBuf>,
    /// 上次导出选择的目录（会话内记忆，默认 exe 目录/exports）。
    last_export_dir: Option<std::path::PathBuf>,
}

impl App {
    pub fn new(cc: &eframe::CreationContext<'_>, has_cjk: bool) -> Self {
        let cfg = Cfg::load();
        // 默认：当前 OA 考勤周期（用户上次选的区间优先）。
        let range = cfg
            .last_range
            .unwrap_or_else(|| Range::current(crate::config::TZ_OFFSET_MINUTES));
        let draft = SettingsDraft::from_cfg(&cfg);
        let mut app = Self {
            has_cjk,
            login_failed: false,
            range,
            draft,
            show_settings: false,
            status: String::new(),
            raw_results: Vec::new(),
            days: Vec::new(),
            summary: Summary::default(),
            by_cycle: Vec::new(),
            fetch_job: None,
            login_job: None,
            progress: None,
            export_result: None,
            config_warning: None,
            config_saved_path: None,
            last_export_dir: None,
            updates: UpdateUi::new(&cfg.updates),
            cfg,
        };

        if app.is_configured() {
            // §10.2：已配置 → 启动后静默自动登录（工作线程，不阻塞界面）。
            app.status = "已读取配置，正在自动登录…".to_string();
            app.start_login(&cc.egui_ctx);
            // 调试开关：启动即拉取一次（配合 OVERTIME_TRACKER_FIXTURES 走离线数据，
            // 不设置时走真实 OA；见 README §5.1）。
            if env_flag("OVERTIME_TRACKER_AUTOFETCH") {
                app.start_fetch(&cc.egui_ctx);
            }
        } else {
            app.status =
                "尚未配置登录信息：请在「设置」里填写服务器与账号/密码或 Cookie".to_string();
            app.draft = SettingsDraft::from_cfg(&app.cfg);
            app.show_settings = true;
        }
        if app.cfg.updates.auto_check && !app.cfg.updates.directory.trim().is_empty() {
            app.start_update_check(&cc.egui_ctx);
        }
        app
    }

    /// 登录凭据是否齐全。
    fn is_configured(&self) -> bool {
        if self.cfg.server.trim().is_empty() {
            return false;
        }
        match self.cfg.auth.mode {
            AuthMode::Password => {
                !self.cfg.auth.username.trim().is_empty()
                    && !self.cfg.auth.password_enc.trim().is_empty()
            }
            AuthMode::Cookie => !self.cfg.auth.cookie.trim().is_empty(),
        }
    }

    fn login_state(&self) -> LoginState {
        if self.login_failed {
            LoginState::Failed
        } else if self.is_configured() {
            LoginState::Configured
        } else {
            LoginState::NotConfigured
        }
    }

    /// 顶栏圆点的（颜色、文案、悬停提示）。
    fn login_badge(&self) -> (egui::Color32, &'static str, &'static str) {
        match self.login_state() {
            LoginState::NotConfigured => (
                egui::Color32::GRAY,
                "未配置",
                "请先在「设置」里填写服务器与账号/密码或 Cookie",
            ),
            LoginState::Configured => (COLOR_OK, "已配置", "登录凭据已保存；拉取时自动登录"),
            LoginState::Failed => (COLOR_ERR, "失败", "最近一次连接/登录失败，详见底部状态栏"),
        }
    }

    // ------------------------------------------------------------------
    // 工作线程
    // ------------------------------------------------------------------

    /// 只在保存成功后提交更新设置，避免重启后丢失当前配置。
    fn save_update_settings(&mut self) -> bool {
        let mut candidate = self.cfg.clone();
        candidate.updates = self.updates.draft.clone();
        candidate.updates.directory = candidate.updates.directory.trim().to_string();
        candidate.last_range = Some(self.range);
        match candidate.save() {
            Ok(path) => {
                self.cfg = candidate;
                self.updates.draft = self.cfg.updates.clone();
                self.config_saved_path = Some(path);
                self.config_warning = None;
                self.updates.error = false;
                true
            }
            Err(e) => {
                self.updates.error = true;
                self.updates.status =
                    format!("无法保存配置，尚未开始更新：{e}。请检查配置目录权限后重试");
                false
            }
        }
    }

    fn start_update_check(&mut self, ctx: &egui::Context) {
        if self.updates.busy() {
            return;
        }
        self.updates.available = None;
        self.updates.confirming = false;
        self.updates.error = false;
        if self.cfg.updates.directory.trim().is_empty() {
            self.updates.status = "尚未配置共享盘，请填写共享盘或本地更新目录".to_string();
            return;
        }
        self.updates.status = "正在检查更新…".to_string();
        let settings = self.cfg.updates.clone();
        let ctx = ctx.clone();
        let (tx, rx) = channel();
        std::thread::spawn(move || {
            let result = updater::check_for_update(&settings).map_err(|e| format!("{e:#}"));
            let _ = tx.send(UpdateMsg::Checked(result));
            ctx.request_repaint();
        });
        self.updates.job = Some(rx);
    }

    fn start_update_install(&mut self, ctx: &egui::Context) {
        if self.updates.busy() || !self.updates.confirming {
            return;
        }
        let Some(info) = self.updates.available.clone() else {
            return;
        };
        if !self.save_update_settings() {
            return;
        }
        self.updates.confirming = false;
        self.updates.installing = true;
        self.updates.error = false;
        self.updates.status = format!("正在准备安装 {}，完成后将自动重启…", info.tag);
        let ctx = ctx.clone();
        let (tx, rx) = channel();
        std::thread::spawn(move || {
            let result = updater::install_update(&info).map_err(|e| format!("{e:#}"));
            let _ = tx.send(UpdateMsg::Installed(result));
            ctx.request_repaint();
        });
        self.updates.job = Some(rx);
    }

    fn poll_updates(&mut self, ctx: &egui::Context) {
        let message = match &self.updates.job {
            Some(rx) => match rx.try_recv() {
                Ok(message) => message,
                Err(TryRecvError::Empty) => return,
                Err(TryRecvError::Disconnected) => {
                    self.updates.job = None;
                    self.updates.installing = false;
                    self.updates.error = true;
                    self.updates.status = "更新线程意外退出，请重试".to_string();
                    return;
                }
            },
            None => return,
        };
        self.updates.job = None;
        self.updates.installing = false;
        match message {
            UpdateMsg::Checked(Ok(Some(info))) => {
                self.updates.status = format!("发现新版本 {}", info.tag);
                self.updates.available = Some(info);
                self.updates.show = true;
            }
            UpdateMsg::Checked(Ok(None)) => {
                self.updates.status = "未发现可用的更新版本".to_string();
            }
            UpdateMsg::Checked(Err(e)) => {
                self.updates.error = true;
                self.updates.status = format!("检查更新失败：{e}");
            }
            UpdateMsg::Installed(Ok(())) => {
                self.updates.restarting = true;
                self.updates.status = "安装助手已启动，正在关闭并重启…".to_string();
                ctx.send_viewport_cmd(egui::ViewportCommand::Close);
            }
            UpdateMsg::Installed(Err(e)) => {
                self.updates.error = true;
                self.updates.status = format!("安装更新失败：{e}。可再次点击更新重试");
            }
        }
    }

    /// 启动一次自动登录（工作线程）。
    fn start_login(&mut self, ctx: &egui::Context) {
        if !self.is_configured() {
            return;
        }
        let cfg = self.cfg.clone();
        let ctx = ctx.clone();
        let (tx, rx) = channel::<Result<(), ApiError>>();
        std::thread::spawn(move || {
            let mut client = OaClient::new(&cfg);
            let _ = tx.send(client.login());
            ctx.request_repaint();
        });
        self.login_job = Some(rx);
    }

    /// 启动一次区间拉取（工作线程 + mpsc 进度）。
    fn start_fetch(&mut self, ctx: &egui::Context) {
        let cycle_ids = range_cycle_ids(&self.range);
        let Some(&start) = cycle_ids.first() else {
            self.status = "区间无效：结束周期不能早于起始周期".to_string();
            return;
        };
        let end = *cycle_ids.last().unwrap_or(&start);
        let fixtures = fixtures_dir();
        if !self.is_configured() {
            self.status = "尚未配置登录信息：请先在「设置」里填写账号/密码或 Cookie".to_string();
            self.draft = SettingsDraft::from_cfg(&self.cfg);
            self.show_settings = true;
            return;
        }

        // 记住本次区间（§12 last_range），失败也不影响拉取。
        self.cfg.last_range = Some(self.range);
        match self.cfg.save() {
            Ok(path) => {
                self.config_warning = None;
                self.config_saved_path = Some(path);
            }
            Err(e) => {
                let candidates = Cfg::paths()
                    .iter()
                    .map(|path| path.display().to_string())
                    .collect::<Vec<_>>()
                    .join("、");
                self.config_warning = Some(format!(
                    "配置未能保存（尝试过：{candidates}）：{e}；请检查这些目录的写入权限"
                ));
            }
        }

        self.login_failed = false;
        self.progress = Some((0, cycle_ids.len(), String::new()));
        self.status = format!("正在拉取 {} 个周期…", cycle_ids.len());
        self.export_result = None;

        // 离线调试模式：直接读本地 fixture，不建网络线程。
        if let Some(dir) = fixtures {
            let cycles = dates::cycles_between(start, end);
            let total = cycles.len();
            self.status = format!(
                "离线调试数据：正在读取 {} 个周期（{}）…",
                total,
                dir.display()
            );
            let (tx, rx) = channel::<FetchMsg>();
            let ctx_worker = ctx.clone();
            std::thread::spawn(move || {
                let mut out: Vec<(String, AttData)> = Vec::with_capacity(total);
                let mut failure: Option<ApiError> = None;
                for (done, (year, month)) in cycles.into_iter().enumerate() {
                    let label = dates::cycle_label(year, month);
                    let _ = tx.send(FetchMsg::Progress {
                        done,
                        total,
                        label: label.clone(),
                    });
                    ctx_worker.request_repaint();
                    match load_fixture(&dir, year, month) {
                        Ok(data) => out.push((label, data)),
                        Err(e) => {
                            failure = Some(e);
                            break;
                        }
                    }
                }
                let result = match failure {
                    Some(e) => Err(e),
                    None => Ok(out),
                };
                let _ = tx.send(FetchMsg::Done(result));
                ctx_worker.request_repaint();
            });
            self.fetch_job = Some(rx);
            return;
        }

        let cfg = self.cfg.clone();
        let (tx, rx) = channel::<FetchMsg>();
        let ctx_worker = ctx.clone();
        std::thread::spawn(move || {
            let mut client = OaClient::new(&cfg);
            let tx_progress = tx.clone();
            let ctx_tick = ctx_worker.clone();
            let mut tick = move |done: usize, total: usize, label: &str| {
                let _ = tx_progress.send(FetchMsg::Progress {
                    done,
                    total,
                    label: label.to_string(),
                });
                ctx_tick.request_repaint();
            };
            let result = client.fetch_range(start, end, &mut tick);
            let _ = tx.send(FetchMsg::Done(result));
            ctx_worker.request_repaint();
        });
        self.fetch_job = Some(rx);
    }

    /// 读取自动登录线程的结果。
    fn poll_login(&mut self) {
        let mut finished: Option<Result<(), ApiError>> = None;
        if let Some(rx) = &self.login_job {
            match rx.try_recv() {
                Ok(result) => finished = Some(result),
                Err(TryRecvError::Empty) => {}
                Err(TryRecvError::Disconnected) => {
                    finished = Some(Err(ApiError::Config("登录线程意外退出".to_string())));
                }
            }
        }
        let Some(result) = finished else { return };
        self.login_job = None;
        match result {
            Ok(()) => {
                self.login_failed = false;
                if self.fetch_job.is_none() {
                    self.status = "自动登录成功".to_string();
                }
            }
            Err(e) => {
                self.login_failed = true;
                self.status = e.to_string();
            }
        }
    }

    /// 读取拉取线程的消息（进度/结果）。
    fn poll_fetch(&mut self, ctx: &egui::Context) {
        if self.fetch_job.is_none() {
            return;
        }
        let mut finished: Option<Result<Vec<(String, AttData)>, ApiError>> = None;
        {
            let Some(rx) = &self.fetch_job else { return };
            loop {
                match rx.try_recv() {
                    Ok(FetchMsg::Progress { done, total, label }) => {
                        self.progress = Some((done, total, label));
                    }
                    Ok(FetchMsg::Done(result)) => {
                        finished = Some(result);
                        break;
                    }
                    Err(TryRecvError::Empty) => break,
                    Err(TryRecvError::Disconnected) => {
                        finished = Some(Err(ApiError::Config(
                            "拉取线程意外退出（没有拿到结果）".to_string(),
                        )));
                        break;
                    }
                }
            }
        }

        let Some(result) = finished else {
            // 工作线程还在跑：定时唤醒，避免进度停滞时界面不重绘。
            ctx.request_repaint_after(Duration::from_millis(120));
            return;
        };

        self.fetch_job = None;
        self.progress = None;
        match result {
            Ok(results) => {
                self.login_failed = false;
                let cycle_count = results.len();
                self.raw_results = results;
                self.recompute();
                if cycle_count == 0 || self.days.is_empty() {
                    self.status = "该周期没有考勤数据".to_string();
                } else {
                    self.status = format!(
                        "已拉取 {cycle_count} 个周期、{} 天明细，加班合计 {:.1} h",
                        self.days.len(),
                        self.summary.total_ot
                    );
                }
            }
            Err(e) => {
                if matches!(
                    e,
                    ApiError::Login(_) | ApiError::Unauthorized | ApiError::Network(_)
                ) {
                    self.login_failed = true;
                }
                self.status = format!("拉取失败：{e}");
            }
        }
    }

    /// 用固定规则把原始数据算成明细与汇总。
    fn recompute(&mut self) {
        if self.raw_results.is_empty() {
            self.days.clear();
            self.by_cycle.clear();
            self.summary = Summary::default();
            return;
        }

        let today = today_string(crate::config::TZ_OFFSET_MINUTES);
        let mut days: Vec<DayOvertime> = Vec::new();
        {
            let ctx = ComputeCtx::new(&today);
            for (label, data) in &self.raw_results {
                let cycle = if label.trim().is_empty() {
                    data.cycle_label()
                } else {
                    label.clone()
                };
                days.extend(rules::compute_days(&cycle, &data.days, &ctx));
            }
        }

        // 明细按日期倒序（最近的在上），与设计文档 §10.1 的表格一致。
        days.sort_by(|a, b| b.date.cmp(&a.date));
        self.summary = rules::summarize(&days);
        // 明细倒序显示，但按周期汇总按时间升序（CSV 的汇总表要按周期先后排）。
        let mut by_cycle = rules::summarize_by_cycle(&days);
        by_cycle.sort_by(|a, b| a.0.cmp(&b.0));
        self.by_cycle = by_cycle;
        self.days = days;
    }

    /// 导出 CSV：弹「另存为」对话框现场选择路径。
    fn export_csv(&mut self) {
        if self.days.is_empty() {
            self.status = "没有可导出的数据".to_string();
            return;
        }
        let suggested = csv_export::suggest_file_name(&self.days, &self.by_cycle);
        let initial_dir = self
            .last_export_dir
            .clone()
            .unwrap_or_else(crate::config::default_export_dir);
        let path = if crate::file_dialog::is_supported() {
            let Some(path) = crate::file_dialog::pick_save_path(
                "导出加班明细 CSV",
                Some(initial_dir.as_path()),
                &suggested,
                "CSV 文件 (*.csv)",
                "csv",
            ) else {
                self.status = "已取消导出".to_string();
                return;
            };
            path
        } else {
            // 非 Windows 平台没有原生对话框：直接导出到默认目录。
            initial_dir.join(&suggested)
        };
        self.last_export_dir = path.parent().map(|parent| parent.to_path_buf());

        match csv_export::export_to(&path, &self.days, &self.by_cycle) {
            Ok(paths) => {
                self.status = "导出完成".to_string();
                self.export_result = Some((
                    true,
                    format!(
                        "已导出：{} ；{}",
                        paths.detail.display(),
                        paths.summary.display()
                    ),
                ));
            }
            Err(e) => {
                self.status = "导出失败".to_string();
                self.export_result = Some((false, format!("导出失败：{e}")));
            }
        }
    }

    // ------------------------------------------------------------------
    // 界面布局
    // ------------------------------------------------------------------

    /// 顶栏：服务器、设置按钮、登录状态圆点。
    fn top_bar(&mut self, ui: &mut egui::Ui) {
        egui::Panel::top("top_bar").show(ui, |ui| {
            ui.add_space(4.0);
            ui.horizontal(|ui| {
                ui.label("服务器");
                ui.add(
                    egui::TextEdit::singleline(&mut self.cfg.server)
                        .desired_width(360.0)
                        .hint_text("http://oa.example.com:7777"),
                );
                if ui.button("设置").clicked() {
                    self.draft = SettingsDraft::from_cfg(&self.cfg);
                    self.show_settings = true;
                }
                if ui.button("软件更新").clicked() {
                    self.updates.show = true;
                }
                ui.separator();

                let (color, text, tip) = self.login_badge();
                let (rect, response) =
                    ui.allocate_exact_size(egui::vec2(12.0, 12.0), egui::Sense::hover());
                ui.painter().circle_filled(rect.center(), 5.0, color);
                let _ = response.on_hover_text(tip);
                ui.label(text);

                if !self.has_cjk {
                    ui.separator();
                    ui.colored_label(
                        COLOR_WARN,
                        "未找到中文字体，界面可能显示为方块 / No CJK font found",
                    );
                }
            });
            ui.add_space(4.0);
        });
    }

    /// 周期区间 + 拉取按钮 + 进度条。
    fn range_bar(&mut self, ui: &mut egui::Ui) {
        egui::Panel::top("range_bar").show(ui, |ui| {
            ui.add_space(2.0);
            ui.horizontal(|ui| {
                ui.label("周期");
                ui.add(egui::DragValue::new(&mut self.range.start_year).range(2000..=2100));
                ui.label("年");
                month_combo(ui, "range_start_month", &mut self.range.start_month);
                ui.label("月 ～");
                ui.add(egui::DragValue::new(&mut self.range.end_year).range(2000..=2100));
                ui.label("年");
                month_combo(ui, "range_end_month", &mut self.range.end_month);
                ui.label("月");
            });

            ui.horizontal(|ui| {
                let cycle_ids = range_cycle_ids(&self.range);
                let (start_date, end_date) = range_label_dates(&self.range);
                if cycle_ids.is_empty() {
                    ui.colored_label(
                        COLOR_ERR,
                        "区间无效：结束周期不能早于起始周期（至少包含一个考勤周期）",
                    );
                } else {
                    ui.label(format!(
                        "（{start_date} ~ {end_date}，共 {} 个周期）",
                        cycle_ids.len()
                    ));
                }

                let running = self.fetch_job.is_some();
                if ui
                    .add_enabled(
                        !running && !cycle_ids.is_empty(),
                        egui::Button::new("拉取数据"),
                    )
                    .clicked()
                {
                    let ctx = ui.ctx().clone();
                    self.start_fetch(&ctx);
                }

                if let Some((done, total, label)) = &self.progress {
                    // api 的进度回调在「每个周期开始前」触发，done 是已完成数（0 起）。
                    let fraction = if *total == 0 {
                        0.0
                    } else {
                        (*done as f32 / *total as f32).clamp(0.0, 1.0)
                    };
                    let text = if label.trim().is_empty() {
                        format!("已拉取 {done}/{total} 个周期")
                    } else {
                        format!("正在拉取第 {}/{} 个周期：{label}", done + 1, total)
                    };
                    ui.add(
                        egui::ProgressBar::new(fraction)
                            .desired_width(260.0)
                            .text(text),
                    );
                }
            });
            ui.add_space(2.0);
        });
    }

    /// 底栏：导出按钮、输出目录、状态文案。
    fn bottom_bar(&mut self, ui: &mut egui::Ui) {
        egui::Panel::bottom("bottom_bar").show(ui, |ui| {
            ui.add_space(3.0);
            ui.horizontal(|ui| {
                if ui
                    .add_enabled(!self.days.is_empty(), egui::Button::new("导出 CSV"))
                    .clicked()
                {
                    self.export_csv();
                }
                ui.separator();
                ui.label(format!(
                    "导出目录：{}（导出时可另选）",
                    crate::config::default_export_dir().display()
                ));
            });

            if let Some((ok, message)) = &self.export_result {
                let color = if *ok { COLOR_OK } else { COLOR_ERR };
                ui.colored_label(color, message.as_str());
            }
            if let Some(warning) = &self.config_warning {
                ui.colored_label(COLOR_WARN, warning.as_str());
            }
            if let Some(path) = &self.config_saved_path {
                if path != &Cfg::path() {
                    ui.weak(format!("配置已回退保存到：{}", path.display()));
                }
            }
            ui.label(format!("状态：{}", self.status));
            ui.horizontal_wrapped(|ui| {
                if self.updates.error {
                    ui.colored_label(COLOR_ERR, format!("更新：{}", self.updates.status));
                } else {
                    ui.weak(format!("更新：{}", self.updates.status));
                }
                if (self.updates.error || self.updates.available.is_some())
                    && ui.small_button("查看更新").clicked()
                {
                    self.updates.show = true;
                }
            });
            ui.add_space(3.0);
        });
    }

    /// 中央区：汇总面板 + 明细表。
    fn center_panel(&self, ui: &mut egui::Ui) {
        egui::CentralPanel::default().show(ui, |ui| {
            self.summary_panel(ui);
            ui.separator();
            self.detail_table(ui);
        });
    }

    /// 汇总面板。
    fn summary_panel(&self, ui: &mut egui::Ui) {
        ui.horizontal(|ui| {
            ui.heading("汇总");
            if !self.days.is_empty() {
                ui.weak(format!(
                    "（{} 天明细 / {} 个周期）",
                    self.days.len(),
                    self.by_cycle.len()
                ));
            }
        });

        if self.days.is_empty() {
            let hint = if self.fetch_job.is_some() {
                "正在拉取数据…"
            } else {
                "暂无数据：选择周期后点「拉取数据」。"
            };
            ui.label(hint);
            return;
        }

        let summary = &self.summary;
        ui.horizontal_wrapped(|ui| {
            metric(ui, "加班合计", &format!("{:.1} h", summary.total_ot));
            metric(ui, "工作日", &format!("{:.1} h", summary.workday_ot));
            metric(ui, "休息日", &format!("{:.1} h", summary.restday_ot));
            metric(ui, "请假", &format!("{:.1} h", summary.total_leave));
            metric(ui, "扣除后", &format!("{:.1} h", summary.net_ot));
            metric(ui, "加班天数", &format!("{} 天", summary.ot_days));
        });

        if let Some(latest_off) = &summary.latest_off {
            ui.weak(format!("最晚下班：{latest_off}"));
        }

        egui::CollapsingHeader::new("按周期汇总")
            .default_open(false)
            .show(ui, |ui| {
                egui::Grid::new("cycle_summary_grid")
                    .num_columns(5)
                    .striped(true)
                    .spacing([18.0, 3.0])
                    .show(ui, |ui| {
                        ui.strong("考勤周期");
                        ui.strong("加班合计(h)");
                        ui.strong("请假(h)");
                        ui.strong("扣除后(h)");
                        ui.strong("加班天数");
                        ui.end_row();
                        for (cycle, cycle_summary) in &self.by_cycle {
                            ui.label(cycle);
                            ui.label(format!("{:.1}", cycle_summary.total_ot));
                            ui.label(format!("{:.1}", cycle_summary.total_leave));
                            ui.label(format!("{:.1}", cycle_summary.net_ot));
                            ui.label(format!("{}", cycle_summary.ot_days));
                            ui.end_row();
                        }
                    });
            });
    }

    /// 明细表（可滚动；加班 > 0 的行用蓝色标出）。
    fn detail_table(&self, ui: &mut egui::Ui) {
        ui.horizontal(|ui| {
            ui.heading("明细");
            if self.days.is_empty() {
                ui.weak("（暂无数据）");
            } else {
                ui.weak("（加班 > 0 的行以蓝色标出）");
            }
        });

        if self.days.is_empty() {
            ui.label("暂无明细数据：选择周期后点「拉取数据」。");
            return;
        }

        egui::ScrollArea::vertical()
            .auto_shrink([false, false])
            .show(ui, |ui| {
                egui::Grid::new("detail_grid")
                    .num_columns(9)
                    .striped(true)
                    .spacing([16.0, 3.0])
                    .show(ui, |ui| {
                        for header in [
                            "日期",
                            "星期",
                            "类型",
                            "班次",
                            "上班",
                            "下班",
                            "加班(h)",
                            "请假(h)",
                            "备注",
                        ] {
                            ui.strong(header);
                        }
                        ui.end_row();

                        for day in &self.days {
                            let highlight = day.ot_hours > 0.0;
                            ui.label(highlight_text(&day.date, highlight));
                            ui.label(highlight_text(&day.weekday, highlight));
                            ui.label(highlight_text(day.day_kind.label(), highlight));
                            ui.label(highlight_text(or_dash(&day.shift), highlight));
                            ui.label(highlight_text(
                                day.clock_in.as_deref().unwrap_or("—"),
                                highlight,
                            ));
                            ui.label(highlight_text(
                                day.clock_out.as_deref().unwrap_or("—"),
                                highlight,
                            ));
                            ui.label(highlight_text(&format!("{:.1}", day.ot_hours), highlight));
                            let leave = if day.leave_hours > 0.0 {
                                format!("{:.1}", day.leave_hours)
                            } else {
                                "—".to_string()
                            };
                            ui.label(highlight_text(&leave, highlight));
                            ui.label(highlight_text(&day.note, highlight));
                            ui.end_row();
                        }
                    });
            });
    }

    /// 软件更新有自己的编辑缓冲，不要求先配置 OA 登录信息。
    fn updates_window(&mut self, ctx: &egui::Context) {
        if !self.updates.show {
            return;
        }
        let mut open = true;
        let mut do_check = false;
        let mut do_save = false;
        let mut do_install = false;
        let busy = self.updates.busy();
        egui::Window::new("软件更新")
            .open(&mut open)
            .resizable(true)
            .default_width(600.0)
            .show(ctx, |ui| {
                ui.label(format!("当前版本：{}", crate::version::VERSION));
                let mut directory_changed = false;
                ui.add_enabled_ui(!busy, |ui| {
                    ui.checkbox(&mut self.updates.draft.auto_check, "启动时自动检查更新");
                    ui.label("更新目录（共享盘或本地目录）");
                    directory_changed = ui
                        .add(
                            egui::TextEdit::singleline(&mut self.updates.draft.directory)
                                .desired_width(540.0)
                                .hint_text(r"\\server\share\updates 或 C:\updates"),
                        )
                        .changed();
                    ui.weak("仅推荐比当前版本更新的稳定版本。修改设置后请保存。");
                    ui.horizontal(|ui| {
                        do_save = ui.button("保存更新设置").clicked();
                        do_check = ui.button("保存并检查更新").clicked();
                    });
                });
                // 同一帧先丢弃旧候选，再绘制安装按钮；即使改回原目录也必须重新检查。
                if directory_changed {
                    self.updates.invalidate_candidate();
                }
                ui.separator();
                if busy {
                    ui.horizontal(|ui| {
                        ui.spinner();
                        ui.label(if self.updates.installing {
                            "正在准备更新，请稍候…"
                        } else if self.updates.restarting {
                            "正在重启…"
                        } else {
                            "正在检查更新，请稍候…"
                        });
                    });
                }
                if self.updates.error {
                    ui.colored_label(COLOR_ERR, &self.updates.status);
                } else {
                    ui.label(&self.updates.status);
                }
                if let Some(info) = &self.updates.available {
                    ui.label(egui::RichText::new(format!("可用版本：{}", info.tag)).strong());
                    ui.label(format!("来源：{}", info.source_label));
                    if !info.notes.trim().is_empty() {
                        egui::ScrollArea::vertical()
                            .id_salt("update_release_notes")
                            .max_height(180.0)
                            .show(ui, |ui| {
                                ui.label(&info.notes);
                            });
                    }
                    if ui
                        .add_enabled(!busy, egui::Button::new("更新并重启…"))
                        .clicked()
                    {
                        self.updates.confirming = true;
                    }
                }
                if self.updates.confirming && !busy {
                    ui.separator();
                    ui.colored_label(COLOR_WARN, "确认更新？程序将关闭，安装完成后自动重新启动。");
                    ui.weak("已保存的配置和当前查询区间将保留；明细可先导出 CSV。");
                    ui.horizontal(|ui| {
                        do_install = ui.button("确认更新并重启").clicked();
                        if ui.button("暂不更新").clicked() {
                            self.updates.confirming = false;
                        }
                    });
                }
            });
        self.updates.show = open;
        if (do_save || do_check) && self.save_update_settings() {
            if do_check {
                self.start_update_check(ctx);
            } else {
                self.updates.status = if self.cfg.updates.directory.trim().is_empty() {
                    "尚未配置共享盘，请填写共享盘或本地更新目录".to_string()
                } else {
                    "更新设置已保存".to_string()
                };
            }
        }
        if do_install {
            self.start_update_install(ctx);
        }
    }

    /// 设置窗口。
    fn settings_window(&mut self, ctx: &egui::Context) {
        if !self.show_settings {
            return;
        }

        let mut open = true;
        let mut do_save = false;
        let mut do_cancel = false;

        egui::Window::new("设置")
            .open(&mut open)
            .resizable(true)
            .default_width(680.0)
            .show(ctx, |ui| {
                ui.heading("连接");
                egui::Grid::new("settings_conn_grid")
                    .num_columns(2)
                    .spacing([12.0, 8.0])
                    .show(ui, |ui| {
                        ui.label("服务器地址");
                        ui.add(
                            egui::TextEdit::singleline(&mut self.draft.server)
                                .desired_width(460.0)
                                .hint_text("http://oa.example.com:7777"),
                        );
                        ui.end_row();

                        ui.label("登录方式");
                        ui.horizontal(|ui| {
                            ui.radio_value(&mut self.draft.mode, AuthMode::Password, "密码登录");
                            ui.radio_value(&mut self.draft.mode, AuthMode::Cookie, "Cookie 登录");
                        });
                        ui.end_row();

                        ui.label("账号");
                        ui.add(
                            egui::TextEdit::singleline(&mut self.draft.username)
                                .desired_width(220.0),
                        );
                        ui.end_row();

                        ui.label("密码");
                        ui.add_enabled(
                            self.draft.mode == AuthMode::Password,
                            egui::TextEdit::singleline(&mut self.draft.password)
                                .password(true)
                                .desired_width(220.0)
                                .hint_text("保存时用本机加密（不回显）"),
                        );
                        ui.end_row();

                        ui.label("Cookie");
                        ui.add_enabled(
                            self.draft.mode == AuthMode::Cookie,
                            egui::TextEdit::multiline(&mut self.draft.cookie)
                                .desired_width(460.0)
                                .desired_rows(3)
                                .hint_text("整段 Cookie 请求头，如 JSESSIONID=..."),
                        );
                        ui.end_row();
                    });

                ui.separator();
                ui.label(egui::RichText::new("计算规则（固定，不可修改）").strong());
                ui.weak("• 加班起算：18:00（工作日与休息日统一，周末上班算正常上班）");
                ui.weak("• 取整单位：30 分钟（不足 30 分钟舍弃）");
                ui.weak(
                    "• 请假扣减：只扣「调休假」（年假/丧假/事假/病假只展示），出差/公出不算请假",
                );
                ui.weak("• 整日请假也计入扣减；扣除后允许负数");
                ui.weak("• 加班统计只看打卡，与是否申请加班单无关");

                if let Some(error) = &self.draft.error {
                    ui.colored_label(COLOR_ERR, error.as_str());
                }

                ui.separator();
                ui.horizontal(|ui| {
                    if ui.button("保存").clicked() {
                        do_save = true;
                    }
                    if ui.button("取消").clicked() {
                        do_cancel = true;
                    }
                    ui.weak(format!("配置文件：{}", Cfg::path().display()));
                });
            });

        if do_cancel {
            open = false;
            self.draft = SettingsDraft::from_cfg(&self.cfg);
        }

        if do_save {
            let mut candidate = self.cfg.clone();
            match self.draft.apply_to(&mut candidate) {
                Ok(()) => match candidate.save() {
                    Ok(saved_path) => {
                        self.cfg = candidate;
                        self.config_saved_path = Some(saved_path.clone());
                        self.config_warning = None;
                        self.export_result = None;
                        self.login_failed = false;
                        self.recompute();
                        self.draft = SettingsDraft::from_cfg(&self.cfg);
                        open = false;
                        let saved_note = format!("配置已保存到 {}", saved_path.display());
                        if self.is_configured() {
                            self.status = format!("{saved_note}；正在重新登录…");
                            self.start_login(ctx);
                        } else {
                            self.show_settings = false;
                            self.status = format!("{saved_note}（登录信息尚不完整）");
                        }
                    }
                    Err(e) => {
                        self.draft.error = Some(format!("保存配置文件失败：{e}"));
                    }
                },
                Err(message) => {
                    self.draft.error = Some(message);
                }
            }
        }

        if !open {
            self.show_settings = false;
        }
    }
}

impl eframe::App for App {
    fn ui(&mut self, ui: &mut egui::Ui, _frame: &mut eframe::Frame) {
        let ctx = ui.ctx().clone();
        // 先收工作线程的消息，再画界面。
        self.poll_login();
        self.poll_fetch(&ctx);
        self.poll_updates(&ctx);

        self.top_bar(ui);
        self.range_bar(ui);
        self.bottom_bar(ui);
        self.center_panel(ui);
        self.settings_window(&ctx);
        self.updates_window(&ctx);
    }
}

// ----------------------------------------------------------------------
// 纯函数/小工具（可单测）
// ----------------------------------------------------------------------

/// 单行文本：缺省值显示成「—」。
fn or_dash(text: &str) -> &str {
    if text.trim().is_empty() {
        "—"
    } else {
        text
    }
}

/// 明细单元格文本（加班 > 0 的行弱高亮）。
fn highlight_text(text: &str, highlight: bool) -> egui::RichText {
    let rich = egui::RichText::new(text);
    if highlight {
        rich.color(COLOR_HIGHLIGHT)
    } else {
        rich
    }
}

/// 汇总面板里的一个小指标：浅色标签 + 粗体数值。
fn metric(ui: &mut egui::Ui, label: &str, value: &str) {
    ui.label(egui::RichText::new(label).weak());
    ui.label(egui::RichText::new(value).strong());
    ui.add_space(16.0);
}

/// 年/月选择框。
fn month_combo(ui: &mut egui::Ui, id: &str, month: &mut u32) {
    egui::ComboBox::from_id_salt(id)
        .selected_text(format!("{:02}", (*month).clamp(1, 12)))
        .width(72.0)
        .show_ui(ui, |ui| {
            for value in 1..=12u32 {
                ui.selectable_value(month, value, format!("{value:02} 月"));
            }
        });
}

/// 容忍配置里的非法月份（正常路径由 ComboBox 保证 1~12）。
fn normalized_month(year: i32, month: u32) -> (i32, u32) {
    (year, month.clamp(1, 12))
}

/// 区间两端的日期。
///
/// `Range` 里的年月就是 OA 的考勤周期口径（monthInt）：`(2026, 1)` 表示
/// 2025-12-26 ~ 2026-01-25。所以起始取「上一个月 26 日」，结束取「本月 25 日」。
fn range_label_dates(range: &Range) -> (String, String) {
    let (start_year, start_month) = normalized_month(range.start_year, range.start_month);
    let (end_year, end_month) = normalized_month(range.end_year, range.end_month);
    let (sy, sm, sd) = dates::cycle_start(start_year, start_month);
    let (ey, em, ed) = dates::cycle_end(end_year, end_month);
    (
        format!("{sy:04}-{sm:02}-{sd:02}"),
        format!("{ey:04}-{em:02}-{ed:02}"),
    )
}

/// 区间 → OA 周期 id 列表（含两端）；Range 的年月直接就是周期 id。
fn range_cycle_ids(range: &Range) -> Vec<(i32, u32)> {
    let (start_year, start_month) = normalized_month(range.start_year, range.start_month);
    let (end_year, end_month) = normalized_month(range.end_year, range.end_month);
    dates::cycles_between((start_year, start_month), (end_year, end_month))
}

/// epoch 毫秒 → 本地 YYYY-MM-DD（与规则引擎的「今天」口径一致）。
fn date_from_epoch_ms(epoch_ms: i64, tz_offset_minutes: i32) -> String {
    let (days, _minute) = dates::local_day_and_minute(epoch_ms, tz_offset_minutes);
    let (year, month, day) = dates::civil_from_days(days);
    format!("{year:04}-{month:02}-{day:02}")
}

/// 读取一个「开关型」环境变量：`1`/`true`/`yes`（大小写不敏感）算开启。
fn env_flag(name: &str) -> bool {
    match std::env::var(name) {
        Ok(value) => {
            let value = value.trim().to_ascii_lowercase();
            matches!(value.as_str(), "1" | "true" | "yes" | "on")
        }
        Err(_) => false,
    }
}

/// 离线调试数据目录（环境变量 `OVERTIME_TRACKER_FIXTURES`）。
///
/// 设置后「拉取数据」不联网，改为读取目录下 `YYYY-MM.json`（OA 周期 monthInt 口径）。
fn fixtures_dir() -> Option<std::path::PathBuf> {
    let raw = std::env::var("OVERTIME_TRACKER_FIXTURES").ok()?;
    let raw = raw.trim();
    if raw.is_empty() {
        None
    } else {
        Some(std::path::PathBuf::from(raw))
    }
}

/// 读取一个周期的离线响应（JSON 结构与网关响应一致，可用 tests/fixtures）。
fn load_fixture(dir: &std::path::Path, year: i32, month: u32) -> Result<AttData, ApiError> {
    let path = dir.join(format!("{year:04}-{month:02}.json"));
    let text = std::fs::read_to_string(&path)
        .map_err(|e| ApiError::Network(format!("读取离线数据失败（{}）：{e}", path.display())))?;
    crate::api::parse_att_response(&text)
}

/// 今天（本地时区）YYYY-MM-DD；用于识别「未来日期」占位行。
fn today_string(tz_offset_minutes: i32) -> String {
    let epoch_ms = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|elapsed| elapsed.as_millis() as i64)
        .unwrap_or(0);
    date_from_epoch_ms(epoch_ms, tz_offset_minutes)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn unconfigured_update_directory_is_idle_without_error() {
        let settings = UpdateSettings {
            auto_check: true,
            directory: "   ".to_string(),
        };
        let updates = UpdateUi::new(&settings);
        assert!(!updates.busy());
        assert!(!updates.error);
        assert!(updates.available.is_none());
        assert!(updates.status.contains("尚未配置共享盘"));
    }

    #[test]
    fn ten_cycle_range_display_matches_design_doc() {
        // 设计文档 §10.1 的示例区间：2026-01 ~ 2026-10 共 10 个周期。
        let range = Range {
            start_year: 2026,
            start_month: 1,
            end_year: 2026,
            end_month: 10,
        };
        let (start, end) = range_label_dates(&range);
        assert_eq!(start, "2025-12-26");
        assert_eq!(end, "2026-10-25");
        let ids = range_cycle_ids(&range);
        assert_eq!(ids.len(), 10);
        assert_eq!(ids.first().copied(), Some((2026, 1)));
        assert_eq!(ids.last().copied(), Some((2026, 10)));
    }

    #[test]
    fn default_range_is_current_single_cycle() {
        // 默认区间 = 当前 OA 周期，只有一个周期。
        let range = Range::current(480);
        assert_eq!(range.start(), range.end());
        assert_eq!(range_cycle_ids(&range), vec![range.start()]);
        // 默认 impl 也要是「当前周期」。
        let default = Range::default();
        assert_eq!(default.start(), default.end());
    }

    #[test]
    fn single_cycle_range_is_valid() {
        // Range 的年月就是周期 id：(2026, 1) = 2025-12-26 ~ 2026-01-25。
        let range = Range {
            start_year: 2026,
            start_month: 1,
            end_year: 2026,
            end_month: 1,
        };
        assert_eq!(range_cycle_ids(&range), vec![(2026, 1)]);
        assert_eq!(
            range_label_dates(&range),
            ("2025-12-26".into(), "2026-01-25".into())
        );
    }

    #[test]
    fn same_month_is_single_cycle() {
        let range = Range {
            start_year: 2026,
            start_month: 3,
            end_year: 2026,
            end_month: 3,
        };
        assert_eq!(range_cycle_ids(&range), vec![(2026, 3)]);
    }

    #[test]
    fn today_from_epoch_matches_known_sample() {
        // 1790553660000 = 2026-09-28T00:01:00Z = 2026-09-28 08:01 +08:00
        assert_eq!(date_from_epoch_ms(1_790_553_660_000, 480), "2026-09-28");
        assert_eq!(date_from_epoch_ms(0, 480), "1970-01-01");
    }

    #[test]
    fn invalid_month_is_clamped() {
        let range = Range {
            start_year: 2025,
            start_month: 0,
            end_year: 2026,
            end_month: 99,
        };
        // month=0 → 1（周期 2025-01 = 2024-12-26 ~ 2025-01-25）；month=99 → 12。
        assert_eq!(
            range_label_dates(&range),
            ("2024-12-26".into(), "2026-12-25".into())
        );
    }

    #[test]
    fn settings_draft_only_edits_connection() {
        let mut cfg = Cfg::default();
        let mut draft = SettingsDraft::from_cfg(&cfg);
        draft.password = "secret".to_string();
        draft.username = "000000".to_string();
        draft.apply_to(&mut cfg).unwrap();
        assert_eq!(cfg.auth.username, "000000");
        assert!(!cfg.auth.password_enc.is_empty());
        // 保存后能还原出明文，且不会把明文直接写进配置。
        assert_eq!(dpapi::unprotect(&cfg.auth.password_enc).unwrap(), "secret");
        assert!(!cfg.auth.password_enc.contains("secret"));
    }

    #[test]
    fn settings_draft_rejects_bad_values() {
        let mut cfg = Cfg::default();
        let mut draft = SettingsDraft::from_cfg(&Cfg::default());
        draft.server = "oa.example.com:7777".to_string();
        assert!(draft.apply_to(&mut cfg).is_err());

        let mut draft = SettingsDraft::from_cfg(&Cfg::default());
        draft.server = "http://oa.example.com:7777".to_string();
        assert!(draft.apply_to(&mut cfg).is_ok());
    }
}
