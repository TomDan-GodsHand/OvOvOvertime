//! OA 客户端：登录、网关取数、401 自愈（设计文档 §4.2、§5）。
//!
//! 契约（由主开发者确定，替换实现时保持签名不变）：
//! - `OaClient::new(&Cfg)` 构造；
//! - `login()` 按配置的登录方式建立会话；
//! - `fetch_cycle(year, month)` 取一个考勤周期；
//! - `fetch_range(start, end, progress)` 逐周期取数并回报进度。
//!
//! 两种登录方式（§5.3）：
//! - A. 账号密码：GET 登录页取 `_SecuritySeed` → `crypto::signature` → 表单 POST → JSESSIONID；
//! - B. Cookie：直接把配置里的 Cookie 当请求头。
//!
//! 会话自愈（§5.3）：网关返回 401 / 登录页 HTML 时，模式 A 自动重登一次并重试原请求，
//! 模式 B 直接报 `Unauthorized`。凭据不写日志、不出现在错误文案里。

use std::time::Duration;

use crate::config::{AuthMode, Cfg};
use crate::crypto;
use crate::dates;
use crate::dpapi;
use crate::model::{AttData, AttResponse};

/// 网关地址（所有考勤业务请求都走这个统一入口，§4.1）。
const ATT_API_PATH: &str = "/seeyon/rest/lexmisAtt/attCommon/attApi";
/// 登录页 / 登录提交地址（§5.1）。
const LOGIN_PATH: &str = "/seeyon/main.do?method=login";
/// 单次请求全局超时。
const TIMEOUT_SECS: u64 = 30;
/// 请求 UA：A8 前端也带浏览器 UA，这里给一个稳定的桌面浏览器标识。
const USER_AGENT: &str =
    "Mozilla/5.0 (Windows NT 10.0; Win64; x64) AppleWebKit/537.36 (KHTML, like Gecko) Chrome/120.0 Safari/537.36";
/// 账号密码错误的统一文案（§10.3）。
const LOGIN_FAIL_MSG: &str = "账号或密码不正确";
/// 需要验证码的文案（§10.3）。
const CAPTCHA_MSG: &str = "该账号登录需要验证码，请改用 Cookie 模式";

/// 面向用户的 API 错误（§10.3 错误文案的依据）。
#[derive(Debug)]
pub enum ApiError {
    /// 连不上服务器。
    Network(String),
    /// 登录失败（账号密码错误 / Cookie 失效 / 验证码）。
    Login(String),
    /// 会话失效且无法自愈。
    Unauthorized,
    /// HTTP 状态码异常。
    Http { status: u16 },
    /// 网关返回 `errcode != "0"`。
    Oa { code: String, message: String },
    /// 响应不是预期 JSON。
    Parse(String),
    /// 配置不完整。
    Config(String),
}

impl std::fmt::Display for ApiError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            ApiError::Network(msg) => {
                write!(f, "无法连接 OA（服务器地址或网络/VPN 是否正确？）：{msg}")
            }
            ApiError::Login(msg) => write!(f, "登录失败：{msg}"),
            ApiError::Unauthorized => write!(f, "登录已过期，请重新登录或更新 Cookie"),
            ApiError::Http { status } => write!(f, "OA 返回 HTTP {status}"),
            ApiError::Oa { code, message } => {
                write!(f, "OA 返回错误：{message}（错误码 {code}）")
            }
            ApiError::Parse(msg) => write!(f, "无法解析 OA 响应：{msg}"),
            ApiError::Config(msg) => write!(f, "配置不完整：{msg}"),
        }
    }
}

impl std::error::Error for ApiError {}

pub type ApiResult<T> = Result<T, ApiError>;

/// 网关请求结果：拿到 JSON 文本，或发现会话已失效需要重登。
enum GatewayBody {
    /// 正常响应体（JSON 文本）。
    Json(String),
    /// 401 / 302 / 返回登录页 HTML：会话失效。
    NeedLogin,
}

/// 一次周期抓取的结果（内部用，区分「要重登」和「真错误」）。
enum FetchOutcome {
    Data(AttData),
    NeedLogin,
}

/// OA 会话客户端。
pub struct OaClient {
    cfg: Cfg,
    /// 复用的 HTTP Agent（连接池 + 超时 + 不自动跟随重定向）。
    agent: ureq::Agent,
    /// 当前会话的 Cookie 请求头（如 `JSESSIONID=...`）；None = 尚未登录。
    cookie: Option<String>,
}

impl OaClient {
    pub fn new(cfg: &Cfg) -> Self {
        Self {
            cfg: cfg.clone(),
            agent: build_agent(),
            cookie: None,
        }
    }

    /// 已建立的 Cookie 请求头（未登录时 None）。
    pub fn cookie_header(&self) -> Option<&str> {
        self.cookie.as_deref()
    }

    /// 按当前配置登录（密码模式会拉登录页取 seed 再 POST 表单）。
    pub fn login(&mut self) -> ApiResult<()> {
        match self.cfg.auth.mode {
            AuthMode::Cookie => {
                // 用户可能直接从浏览器开发者工具里粘贴「名称/值」表格，
                // 这里统一整理成 Cookie 请求头（见 normalize_cookie）。
                let cookie = normalize_cookie(&self.cfg.auth.cookie);
                if cookie.is_empty() {
                    return Err(ApiError::Config(
                        "登录方式为 Cookie，但配置里没有有效的 Cookie（请在设置中粘贴浏览器 Cookie）"
                            .to_string(),
                    ));
                }
                self.cookie = Some(cookie);
                Ok(())
            }
            AuthMode::Password => {
                let cookie = self.password_login()?;
                self.cookie = Some(cookie);
                Ok(())
            }
        }
    }

    /// 拉取一个考勤周期（会话失效时按配置自愈一次）。
    pub fn fetch_cycle(&mut self, year: i32, month: u32) -> ApiResult<AttData> {
        if self.cookie.is_none() {
            self.login()?;
        }

        match self.fetch_cycle_once(year, month)? {
            FetchOutcome::Data(data) => Ok(data),
            FetchOutcome::NeedLogin => match self.cfg.auth.mode {
                // 模式 A：自动重登一次，然后重试原请求。
                AuthMode::Password => {
                    self.cookie = None;
                    self.login()?;
                    match self.fetch_cycle_once(year, month)? {
                        FetchOutcome::Data(data) => Ok(data),
                        FetchOutcome::NeedLogin => Err(ApiError::Unauthorized),
                    }
                }
                // 模式 B：Cookie 无法自动续期，交回界面提示用户更新。
                AuthMode::Cookie => {
                    self.cookie = None;
                    Err(ApiError::Unauthorized)
                }
            },
        }
    }

    /// 从 `start` 到 `end`（含）逐周期拉取；
    /// `progress(done, total, cycle_label)` 在每个周期开始时回调。
    pub fn fetch_range(
        &mut self,
        start: (i32, u32),
        end: (i32, u32),
        progress: &mut dyn FnMut(usize, usize, &str),
    ) -> ApiResult<Vec<(String, AttData)>> {
        let cycles = dates::cycles_between(start, end);
        let total = cycles.len();
        let mut out: Vec<(String, AttData)> = Vec::with_capacity(total);
        for (done, (year, month)) in cycles.into_iter().enumerate() {
            let label = dates::cycle_label(year, month);
            progress(done, total, &label);
            let data = self.fetch_cycle(year, month)?;
            out.push((label, data));
        }
        Ok(out)
    }

    /// 模式 A 的登录流程（§5.2、§5.3）。
    fn password_login(&mut self) -> ApiResult<String> {
        let username = self.cfg.auth.username.trim().to_string();
        if username.is_empty() {
            return Err(ApiError::Config("未配置 OA 账号".to_string()));
        }
        if self.cfg.auth.password_enc.trim().is_empty() {
            return Err(ApiError::Config("未配置 OA 密码".to_string()));
        }
        let password = dpapi::unprotect(self.cfg.auth.password_enc.trim())
            .map_err(|e| ApiError::Config(format!("无法读取已保存的密码：{e}")))?;

        // 1) 拉登录页：先跟随 302 并带上登录会话 Cookie，才能拿到含 _SecuritySeed 的页面。
        let (html, mut jar) = self.fetch_login_page()?;

        if has_captcha(&html) {
            return Err(ApiError::Login(CAPTCHA_MSG.to_string()));
        }
        let seed = extract_security_seed(&html).ok_or_else(|| {
            ApiError::Login("登录页里找不到 _SecuritySeed，无法计算密码密文".to_string())
        })?;

        // 2) 本地算 login_password，再提交表单（字段见 §5.1）。
        let encrypted = crypto::signature(&password, &seed);
        // 字段与 A8 V9 登录页（/seeyon/main.do?method=login）实际提交的一致：
        // 隐藏域 + 前端追加的 fontSize/screenWidth/screenHeight/random。
        // 空值字段服务端会忽略，保留是为了最大程度贴近浏览器行为。
        let form = form_encode_pairs(&[
            ("loginType", "usernamePwd"),
            ("login_username", username.as_str()),
            ("login_password", encrypted.as_str()),
            ("login_validatePwdStrength", "4"),
            ("authorization", ""),
            ("login.timezone", ""),
            ("province", ""),
            ("city", ""),
            ("redirect_url", ""),
            ("token_login_app_id", ""),
            ("token_login_third_user_id", ""),
            ("request_auth_authenticator", ""),
            ("rectangle", ""),
            ("trustdo_type", ""),
            ("random", ""),
            ("fontSize", "12"),
            ("screenWidth", "1920"),
            ("screenHeight", "1080"),
        ]);
        let base = self.base_url()?;
        let login_url = format!("{base}{LOGIN_PATH}");
        let mut request = self
            .agent
            .post(&login_url)
            .header("Content-Type", "application/x-www-form-urlencoded")
            .header("Accept", "text/html,application/xhtml+xml,application/xml;q=0.9,*/*;q=0.8")
            .header("User-Agent", USER_AGENT);
        if !jar.is_empty() {
            request = request.header("Cookie", jar.header());
        }
        let res = request.send(form.as_str()).map_err(map_ureq_error)?;
        jar.absorb_response(&res);

        let status = res.status().as_u16();
        let login_error = header_value(&res, "LoginError");
        let failed = login_error.as_deref().map(|v| v.trim() == "1").unwrap_or(false);

        // 失败判据（§5.1）：响应头 LoginError: 1。
        if failed {
            // 失败时再看一眼登录页：如果这次验证码变成需要输入，说明是验证码
            // 把登录挡住了，而不是账号密码错（错误文案要区分，§10.3）。
            if self.login_page_requires_captcha().unwrap_or(false) {
                return Err(ApiError::Login(CAPTCHA_MSG.to_string()));
            }
            return Err(ApiError::Login(LOGIN_FAIL_MSG.to_string()));
        }
        if status >= 400 {
            return Err(ApiError::Http { status });
        }
        // 成功：302 跳到主页（带上已认证的会话 Cookie）；个别版本直接 200 返回首页。
        if (300..400).contains(&status) {
            return Ok(jar.header());
        }
        let body = response_text(res)?;
        if is_login_page(&body) {
            return Err(ApiError::Login(LOGIN_FAIL_MSG.to_string()));
        }
        Ok(jar.header())
    }

    /// 重新拉一次登录页，判断当前是否要求验证码；网络失败返回 None。
    fn login_page_requires_captcha(&mut self) -> Option<bool> {
        let html = self.fetch_login_page().ok()?.0;
        Some(has_captcha(&html))
    }

    /// 拉取登录页 HTML（只读诊断用；密码模式登录前需要它来取 seed）。
    ///
    /// A8 的 `/seeyon/main.do?method=login` 第一次 GET 会 302 到
    /// `/seeyon/main.do` 并下发登录会话 Cookie；不跟随重定向、不带 Cookie
    /// 会一直停在 302，拿不到含 `_SecuritySeed` 的页面。
    pub fn fetch_login_page_html(&mut self) -> ApiResult<String> {
        Ok(self.fetch_login_page()?.0)
    }

    fn fetch_login_page(&mut self) -> ApiResult<(String, CookieJar)> {
        let base = self.base_url()?;
        let mut jar = CookieJar::default();
        let mut url = format!("{base}{LOGIN_PATH}");

        for _ in 0..6 {
            let mut request = self
                .agent
                .get(&url)
                .header(
                    "Accept",
                    "text/html,application/xhtml+xml,application/xml;q=0.9,*/*;q=0.8",
                )
                .header("User-Agent", USER_AGENT);
            if !jar.is_empty() {
                request = request.header("Cookie", jar.header());
            }
            let res = request.call().map_err(map_ureq_error)?;
            jar.absorb_response(&res);

            let status = res.status().as_u16();
            if (300..400).contains(&status) {
                match header_value(&res, "location") {
                    Some(location) => {
                        url = resolve_url(&base, &location);
                        continue;
                    }
                    None => return Err(ApiError::Network("登录页 3xx 但没有 Location".to_string())),
                }
            }
            if status >= 400 {
                return Err(ApiError::Http { status });
            }
            let html = response_text(res)?;
            return Ok((html, jar));
        }
        Err(ApiError::Network("登录页重定向次数过多".to_string()))
    }

    /// 用当前会话请求一次网关（不处理自愈）。
    fn fetch_cycle_once(&mut self, year: i32, month: u32) -> ApiResult<FetchOutcome> {
        match self.post_att_api(year, month)? {
            GatewayBody::Json(text) => Ok(FetchOutcome::Data(parse_att_response(&text)?)),
            GatewayBody::NeedLogin => Ok(FetchOutcome::NeedLogin),
        }
    }

    /// POST 网关接口（§4.2）。
    fn post_att_api(&mut self, year: i32, month: u32) -> ApiResult<GatewayBody> {
        let cookie = match self.cookie.as_deref() {
            Some(cookie) => cookie.to_string(),
            None => return Ok(GatewayBody::NeedLogin),
        };
        let base = self.base_url()?;
        let url = format!("{base}{ATT_API_PATH}");
        let payload = serde_json::json!({
            "managerName": "attRptQueryManager",
            "methodName": "lookPersonalAttendanceList",
            "params": { "yearInt": year, "monthInt": month, "memberId": "" }
        });
        let body = payload.to_string();

        let res = self
            .agent
            .post(&url)
            .header("Content-Type", "application/json")
            .header("Accept", "application/json, text/plain, */*")
            .header("User-Agent", USER_AGENT)
            .header("Cookie", cookie.as_str())
            .send(body.as_str())
            .map_err(map_ureq_error)?;

        let status = res.status().as_u16();
        if status == 401 || (300..400).contains(&status) {
            return Ok(GatewayBody::NeedLogin);
        }
        if !(200..300).contains(&status) {
            return Err(ApiError::Http { status });
        }
        let text = response_text(res)?;
        // 会话过期时 OA 可能直接返回登录页 HTML 而不是 401（§5.3）。
        if is_login_page(&text) {
            return Ok(GatewayBody::NeedLogin);
        }
        Ok(GatewayBody::Json(text))
    }

    /// 归一化服务器地址（去掉末尾斜杠）。
    fn base_url(&self) -> ApiResult<String> {
        let server = self.cfg.server.trim().trim_end_matches('/');
        if server.is_empty() {
            return Err(ApiError::Config("未配置 OA 服务器地址".to_string()));
        }
        if let Some(rest) = server.strip_prefix("https://") {
            let _ = rest;
            return Err(ApiError::Config(
                "当前构建未启用 HTTPS（依赖里已关闭 TLS），请把服务器地址改成 http://".to_string(),
            ));
        }
        if !server.starts_with("http://") {
            return Err(ApiError::Config(
                "OA 服务器地址必须以 http:// 开头（例如 http://oa.example.com:7777）".to_string(),
            ));
        }
        Ok(server.to_string())
    }
}

/// 一次性拉一个周期（便捷函数）。
pub fn fetch_month(cfg: &Cfg, year: i32, month: u32) -> ApiResult<AttData> {
    let mut client = OaClient::new(cfg);
    client.fetch_cycle(year, month)
}

/// 登录并返回可复用的 Cookie 请求头（模式 A）。
pub fn login(cfg: &Cfg) -> ApiResult<String> {
    let mut client = OaClient::new(cfg);
    client.login()?;
    Ok(client.cookie.clone().unwrap_or_default())
}

// ---------------------------------------------------------------------------
// 以下纯函数不联网，便于单元测试（tests/api_unit_test.rs）。
// ---------------------------------------------------------------------------

/// 解析网关响应：`errcode == "0"` 且带 `data` 才算成功，否则映射成 `ApiError::Oa`。
pub fn parse_att_response(body: &str) -> ApiResult<AttData> {
    let resp: AttResponse = serde_json::from_str(body)
        .map_err(|e| ApiError::Parse(format!("网关响应不是预期 JSON：{e}")))?;
    if resp.errcode == "0" {
        if let Some(data) = resp.data {
            return Ok(data);
        }
    }
    Err(ApiError::Oa {
        code: resp.errcode,
        message: resp.errmsg,
    })
}

/// 从登录页 HTML 里取 `_SecuritySeed`（不用正则，§5.2）。
///
/// 兼容 `var _SecuritySeed = '-1018908807';`、双引号、无引号等写法。
pub fn extract_security_seed(html: &str) -> Option<String> {
    const KEY: &str = "_SecuritySeed";
    let mut search_from = 0usize;
    while let Some(rel) = html[search_from..].find(KEY) {
        let after_key = search_from + rel + KEY.len();
        if let Some(eq_rel) = html[after_key..].find('=') {
            let tail = html[after_key + eq_rel + 1..].trim_start();
            let mut chars = tail.chars();
            let candidate = match chars.next() {
                Some(quote @ ('\'' | '"')) => {
                    let rest = &tail[quote.len_utf8()..];
                    rest.find(quote).map(|end| &rest[..end])
                }
                Some(_) => {
                    // 无引号：只读到数字/负号为止。
                    let end = tail
                        .find(|c: char| !(c.is_ascii_digit() || c == '-'))
                        .unwrap_or(tail.len());
                    Some(&tail[..end])
                }
                None => None,
            };
            if let Some(candidate) = candidate {
                if is_seed_literal(candidate) {
                    return Some(candidate.to_string());
                }
            }
        }
        search_from = after_key;
    }
    None
}

/// seed 只允许是可带负号的数字串。
fn is_seed_literal(s: &str) -> bool {
    let digits = s.strip_prefix('-').unwrap_or(s);
    !digits.is_empty() && digits.bytes().all(|b| b.is_ascii_digit())
}

/// 登录页是否要求输入验证码。
///
/// A8 V9 的登录页**总是**带有验证码容器（`#verifyCodeDiv`，默认
/// `display: none`），是否显示由页面脚本的 `needShowVerifyCode` 决定。
/// 所以不能简单搜 "captcha"/"验证码" 字样，否则永远误判（实测真实登录页
/// 带 3 处 captcha、15 处「验证码」，但 `needShowVerifyCode = false`）。
pub fn has_captcha(html: &str) -> bool {
    // 1) 页面脚本的开关最权威。
    if let Some(flag) = script_bool(html, "needShowVerifyCode") {
        if flag {
            return true;
        }
        // 明确 false 时仍检查容器是否被显式显示（少数模板会直接写 style）。
    }

    // 2) 验证码容器只有可见时才需要用户输入。
    if let Some(idx) = html.find("id=\"verifyCodeDiv\"") {
        let tail = &html[idx..html.len().min(idx + 240)];
        let tag_end = tail.find('>').map(|pos| pos + 1).unwrap_or(tail.len());
        let tag = tail[..tag_end].to_ascii_lowercase();
        return !tag.contains("display: none") && !tag.contains("display:none");
    }

    // 3) 没有容器但有验证码输入框/图片：保守判定为需要。
    html.contains("login.VerifyCode") || html.contains("verifyCodeImage")
}

/// 读取页面脚本里 `var name = true/false` 形式的布尔开关。
fn script_bool(html: &str, name: &str) -> Option<bool> {
    let mut from = 0usize;
    while let Some(rel) = html[from..].find(name) {
        let idx = from + rel + name.len();
        let tail = &html[idx..html.len().min(idx + 40)];
        if let Some(eq) = tail.find('=') {
            let value = tail[eq + 1..].trim_start();
            if value.starts_with("true") {
                return Some(true);
            }
            if value.starts_with("false") {
                return Some(false);
            }
        }
        from = idx;
    }
    None
}

/// 响应体是否是 HTML 登录页（会话失效的判据之一，§5.3）。
pub fn is_login_page(body: &str) -> bool {
    body.trim_start().starts_with('<') || body.contains("login_form")
}

/// 从一个 `Set-Cookie` 头里解析 `JSESSIONID`，返回可直接用的 Cookie 头值。
pub fn parse_jsessionid(set_cookie: &str) -> Option<String> {
    const NAME: &str = "jsessionid=";
    let lower = set_cookie.to_ascii_lowercase();
    let start = lower.find(NAME)? + NAME.len();
    let rest = &set_cookie[start..];
    let value = rest.split(';').next().unwrap_or("").trim();
    if value.is_empty() {
        return None;
    }
    Some(format!("JSESSIONID={value}"))
}

/// 把用户从浏览器粘贴的 Cookie 规范成可直接发送的请求头。
///
/// 支持三种常见粘贴形态：
/// 1. 整段请求头：`JSESSIONID=abc; ts=123; login_locale=zh_CN`；
/// 2. 开发者工具 Cookie 表格（制表符分隔、值带引号）：
///    ```text
///    JSESSIONID	"abc"
///    ts	"123"
///    ```
/// 3. 每行一个 `name: value` 或 `name=value`。
///
/// 统一行为：去掉值两端的引号/空白；丢弃空值（例如 `loginPageURL ""`）；
/// 输出 `name=value; name=value`，保持粘贴顺序、同名只保留第一个。
pub fn normalize_cookie(raw: &str) -> String {
    let mut pairs: Vec<(String, String)> = Vec::new();
    for line in raw.lines() {
        let line = line.trim();
        if line.is_empty() {
            continue;
        }
        if let Some((name, value)) = line.split_once('\t') {
            push_cookie_pair(&mut pairs, name, value);
            continue;
        }
        if line.contains(';') {
            for segment in line.split(';') {
                push_cookie_segment(&mut pairs, segment);
            }
            continue;
        }
        push_cookie_segment(&mut pairs, line);
    }

    pairs
        .into_iter()
        .map(|(name, value)| format!("{name}={value}"))
        .collect::<Vec<_>>()
        .join("; ")
}

/// 解析一个 `name=value` 或 `name: value` 片段。
fn push_cookie_segment(pairs: &mut Vec<(String, String)>, segment: &str) {
    let segment = segment.trim();
    if segment.is_empty() {
        return;
    }
    if let Some((name, value)) = segment.split_once('=') {
        push_cookie_pair(pairs, name, value);
        return;
    }
    if let Some((name, value)) = segment.split_once(':') {
        push_cookie_pair(pairs, name, value);
    }
}

/// 校验并追加一个 Cookie 键值对。
fn push_cookie_pair(pairs: &mut Vec<(String, String)>, raw_name: &str, raw_value: &str) {
    let name = raw_name
        .trim()
        .trim_end_matches(&[':', '='][..])
        .trim();
    if !is_cookie_name(name) || is_cookie_header_word(name) {
        return;
    }
    let value = strip_quotes(raw_value.trim());
    if value.is_empty() {
        return;
    }
    if pairs.iter().any(|(existing, _)| existing == name) {
        return;
    }
    pairs.push((name.to_string(), value.to_string()));
}

/// Cookie 名只允许 token 字符（拒绝把中文表头等误当成 Cookie）。
fn is_cookie_name(name: &str) -> bool {
    !name.is_empty()
        && name
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b == b'_' || b == b'-' || b == b'.')
}

/// 粘贴表格的表头行（`名称`/`Name`/`Cookie` 等）不是 Cookie。
fn is_cookie_header_word(name: &str) -> bool {
    let lower = name.to_ascii_lowercase();
    matches!(
        lower.as_str(),
        "name" | "value" | "cookie" | "请求头" | "请求标头"
    ) || name == "名称"
        || name == "值"
}

/// 去掉值两端的成对引号。
fn strip_quotes(value: &str) -> &str {
    for quote in ['"', '\''] {
        if value.len() >= 2 && value.starts_with(quote) && value.ends_with(quote) {
            return value[1..value.len() - 1].trim();
        }
    }
    value
}

/// `application/x-www-form-urlencoded` 的百分号编码（UTF-8；空格→`+`）。
pub fn form_encode(value: &str) -> String {
    let mut out = String::with_capacity(value.len());
    for &byte in value.as_bytes() {
        match byte {
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'_' | b'.' | b'~' => {
                out.push(byte as char)
            }
            b' ' => out.push('+'),
            other => out.push_str(&format!("%{other:02X}")),
        }
    }
    out
}

/// 把多个表单字段编码成请求体。
fn form_encode_pairs(pairs: &[(&str, &str)]) -> String {
    let mut body = String::new();
    for (key, value) in pairs {
        if !body.is_empty() {
            body.push('&');
        }
        body.push_str(&form_encode(key));
        body.push('=');
        body.push_str(&form_encode(value));
    }
    body
}

// ---------------------------------------------------------------------------
// HTTP 辅助
// ---------------------------------------------------------------------------

/// 构造 HTTP Agent：不自动跟随重定向、4xx/5xx 不转成 Err、全局 30s 超时。
fn build_agent() -> ureq::Agent {
    let config = ureq::Agent::config_builder()
        .max_redirects(0)
        .http_status_as_error(false)
        .timeout_global(Some(Duration::from_secs(TIMEOUT_SECS)))
        .build();
    let agent: ureq::Agent = config.into();
    agent
}

/// 把 ureq 的传输层错误映射成面向用户的 `ApiError`（不含凭据）。
fn map_ureq_error(err: ureq::Error) -> ApiError {
    match err {
        ureq::Error::StatusCode(status) => ApiError::Http { status },
        ureq::Error::Timeout(timeout) => ApiError::Network(format!("请求超时（{timeout}）")),
        ureq::Error::BadUri(msg) => ApiError::Config(format!("OA 服务器地址不合法：{msg}")),
        other => ApiError::Network(other.to_string()),
    }
}

/// 读取响应体文本。
fn response_text(res: ureq::http::Response<ureq::Body>) -> ApiResult<String> {
    let mut body = res.into_body();
    body.read_to_string()
        .map_err(|e| ApiError::Network(format!("读取 OA 响应失败：{e}")))
}

/// 取一个响应头的值（大小写不敏感）。
fn header_value(res: &ureq::http::Response<ureq::Body>, name: &str) -> Option<String> {
    res.headers()
        .get(name)
        .and_then(|value| value.to_str().ok())
        .map(|value| value.trim().to_string())
}


// ---------------------------------------------------------------------------
// 登录页重定向 / 会话 Cookie
// ---------------------------------------------------------------------------

/// 登录流程内的极简 Cookie 罐（不引入 cookie crate）。
#[derive(Debug, Default, Clone)]
struct CookieJar {
    pairs: Vec<(String, String)>,
}

impl CookieJar {
    fn is_empty(&self) -> bool {
        self.pairs.is_empty()
    }

    /// 拼成 Cookie 请求头。
    fn header(&self) -> String {
        self.pairs
            .iter()
            .map(|(name, value)| format!("{name}={value}"))
            .collect::<Vec<_>>()
            .join("; ")
    }

    #[cfg(test)]
    fn get(&self, name: &str) -> Option<&str> {
        self.pairs
            .iter()
            .find(|(key, _)| key.eq_ignore_ascii_case(name))
            .map(|(_, value)| value.as_str())
    }

    fn upsert(&mut self, name: &str, value: &str) {
        if name.is_empty() || value.is_empty() {
            return;
        }
        if let Some(pair) = self
            .pairs
            .iter_mut()
            .find(|(key, _)| key.eq_ignore_ascii_case(name))
        {
            pair.1 = value.to_string();
        } else {
            self.pairs.push((name.to_string(), value.to_string()));
        }
    }

    fn absorb_response(&mut self, res: &ureq::http::Response<ureq::Body>) {
        for value in res.headers().get_all("set-cookie") {
            if let Ok(text) = value.to_str() {
                self.absorb_set_cookie(text);
            }
        }
    }

    /// 解析一个 Set-Cookie 头。
    ///
    /// A8 会把多个 Cookie 用逗号塞进同一个头（实测）：
    /// `ts=1792408979196, JSESSIONID=271988...; Path=/seeyon; HttpOnly`
    fn absorb_set_cookie(&mut self, header: &str) {
        for piece in header.split(',') {
            let piece = piece.trim();
            let Some((name, rest)) = piece.split_once('=') else {
                continue;
            };
            let name = name.trim();
            if is_cookie_attribute(name) {
                continue;
            }
            let value = rest.split(';').next().unwrap_or("").trim();
            self.upsert(name, value);
        }
    }
}

/// Set-Cookie 里的属性名（不是 Cookie 本身）。
fn is_cookie_attribute(name: &str) -> bool {
    matches!(
        name.to_ascii_lowercase().as_str(),
        "path"
            | "domain"
            | "expires"
            | "max-age"
            | "secure"
            | "httponly"
            | "samesite"
            | "priority"
            | "version"
            | "comment"
    )
}

/// 把 Location（绝对 URL / 根路径 / 相对路径）解析成绝对 URL。
fn resolve_url(base: &str, location: &str) -> String {
    let location = location.trim();
    if location.starts_with("http://") || location.starts_with("https://") {
        return location.to_string();
    }
    if let Some(rest) = location.strip_prefix('/') {
        return format!("{base}/{rest}");
    }
    format!("{base}/{location}")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn resolve_url_handles_absolute_root_and_relative() {
        let base = "http://oa.example.com:7777";
        assert_eq!(
            resolve_url(base, "http://x/main.do"),
            "http://x/main.do"
        );
        assert_eq!(
            resolve_url(base, "/seeyon/main.do"),
            "http://oa.example.com:7777/seeyon/main.do"
        );
        assert_eq!(
            resolve_url(base, "main.do"),
            "http://oa.example.com:7777/main.do"
        );
    }

    #[test]
    fn cookie_jar_parses_comma_joined_set_cookie() {
        let mut jar = CookieJar::default();
        jar.absorb_set_cookie("ts=1792408979196, JSESSIONID=271988FB6683; Path=/seeyon; HttpOnly");
        assert_eq!(jar.get("ts"), Some("1792408979196"));
        assert_eq!(jar.get("JSESSIONID"), Some("271988FB6683"));
        assert_eq!(
            jar.header(),
            "ts=1792408979196; JSESSIONID=271988FB6683"
        );
        // 同名覆盖、属性不进入 Cookie。
        jar.absorb_set_cookie("JSESSIONID=NEW; Path=/seeyon");
        assert_eq!(jar.get("JSESSIONID"), Some("NEW"));
        assert_eq!(jar.get("Path"), None);
    }
}