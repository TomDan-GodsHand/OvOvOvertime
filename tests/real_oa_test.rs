//! 真实 OA 联调测试（默认 `#[ignore]`，不参与日常 `cargo test`）。
//!
//! 用法：先配置好 `%USERPROFILE%\.config\overtime-tracker\config.json`（账号密码或 Cookie），然后：
//!
//! ```powershell
//! cargo test --offline --test real_oa_test -- --ignored --nocapture
//! ```
//!
//! 只读：只调用考勤查询接口，不写任何数据。

use overtime_tracker::api::OaClient;
use overtime_tracker::config::Cfg;
use overtime_tracker::config::TZ_OFFSET_MINUTES;
use overtime_tracker::dates;

#[test]
#[ignore = "需要真实 OA 与本地配置：cargo test --offline --test real_oa_test -- --ignored --nocapture"]
fn fetch_current_cycle_from_real_oa() {
    let cfg = Cfg::load();
    let configured = match cfg.auth.mode {
        overtime_tracker::config::AuthMode::Password => {
            !cfg.auth.username.trim().is_empty() && !cfg.auth.password_enc.trim().is_empty()
        }
        overtime_tracker::config::AuthMode::Cookie => !cfg.auth.cookie.trim().is_empty(),
    };
    if !configured {
        eprintln!("未配置登录凭据，`%APPDATA%\\overtime-tracker\\config.json` 为空；跳过。");
        return;
    }

    let (year, month, day) = dates::today_local(TZ_OFFSET_MINUTES);
    let (cycle_year, cycle_month) = dates::cycle_of_date(year, month, day);

    let mut client = OaClient::new(&cfg);
    let data = client
        .fetch_cycle(cycle_year, cycle_month)
        .expect("真实 OA 取数失败");

    println!(
        "member={} ({}) cycle={} ~ {} 真实日期行={}",
        data.member_name,
        data.member_code,
        data.cycle_start,
        data.cycle_end,
        data.real_days().count()
    );
    assert!(!data.days.is_empty(), "OA 返回了空 dateList");
    assert!(data.real_days().count() > 0, "dateList 没有任何真实日期行");
}

///
/// 用真实账号验证「密码模式」全链路：拉登录页（跟随 302 + 会话 Cookie）→ 取 seed →
/// 本地 DES 签名 → 表单 POST → 拿会话 → 取当前周期数据。
///
/// 凭据从环境变量读取，不写进仓库；没有设置就跳过。
/// ```powershell
/// $env:OA_TEST_USER = "工号"; $env:OA_TEST_PASS = "密码"
/// cargo test --offline --test real_oa_test -- --ignored --nocapture
/// ```
#[test]
#[ignore = "需要真实 OA 与 OA_TEST_USER / OA_TEST_PASS 环境变量"]
fn password_login_with_real_credentials() {
    use overtime_tracker::config::AuthMode;
    use overtime_tracker::dpapi;

    let (Ok(user), Ok(pass)) = (
        std::env::var("OA_TEST_USER"),
        std::env::var("OA_TEST_PASS"),
    ) else {
        eprintln!("未设置 OA_TEST_USER / OA_TEST_PASS，跳过。");
        return;
    };

    let mut cfg = Cfg::default();
    cfg.auth.mode = AuthMode::Password;
    cfg.auth.username = user;
    cfg.auth.password_enc = dpapi::protect(&pass);

    let mut client = OaClient::new(&cfg);
    client.login().expect("密码登录失败");

    let (y, m, d) = dates::today_local(TZ_OFFSET_MINUTES);
    let (cycle_year, cycle_month) = dates::cycle_of_date(y, m, d);
    let data = client
        .fetch_cycle(cycle_year, cycle_month)
        .expect("登录成功但取数失败");
    println!(
        "password login ok: member={} cycle={} ~ {} days={}",
        data.member_name,
        data.cycle_start,
        data.cycle_end,
        data.real_days().count()
    );
    assert!(data.real_days().count() > 0);
}

/// 把环境变量里的账号密码写成正式配置（密码用 DPAPI 加密，不落明文）。
#[test]
#[ignore = "需要真实 OA 与 OA_TEST_USER / OA_TEST_PASS 环境变量"]
fn configure_password_mode_from_env() {
    use overtime_tracker::config::AuthMode;

    let (Ok(user), Ok(pass)) = (
        std::env::var("OA_TEST_USER"),
        std::env::var("OA_TEST_PASS"),
    ) else {
        eprintln!("未设置 OA_TEST_USER / OA_TEST_PASS，跳过。");
        return;
    };

    let mut cfg = Cfg::load();
    cfg.auth.mode = AuthMode::Password;
    cfg.auth.username = user;
    cfg.auth.password_enc = overtime_tracker::dpapi::protect(&pass);
    cfg.auth.cookie = String::new();
    cfg.last_range = Some(overtime_tracker::config::Range::current(TZ_OFFSET_MINUTES));
    cfg.save().expect("写入配置失败");
    println!("已写入配置：{}", Cfg::path().display());
    assert!(overtime_tracker::dpapi::is_available());
}