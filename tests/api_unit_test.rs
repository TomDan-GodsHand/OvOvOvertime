//! api / dpapi 的不联网单元测试（设计文档 §14.1）。
//!
//! 这里**只测纯函数**：seed 提取、Set-Cookie 解析、表单编码、errcode 映射、
//! HTML 登录页判定，以及 DPAPI 的 protect→unprotect 往返。
//! 不访问 oa.mikoptik.cn，也不需要真的 OA 服务器。

use overtime_tracker::api::{
    extract_security_seed, form_encode, has_captcha, is_login_page, normalize_cookie,
    parse_att_response, parse_jsessionid, ApiError, OaClient,
};
use overtime_tracker::config::{AuthMode, Cfg};
use overtime_tracker::dpapi;

// ---------------------------------------------------------------------------
// 登录页解析
// ---------------------------------------------------------------------------

#[test]
fn seed_extracted_from_single_quoted_assignment() {
    let html = "<html><script>var _SecuritySeed = '-1018908807';</script></html>";
    assert_eq!(
        extract_security_seed(html).as_deref(),
        Some("-1018908807")
    );
}

#[test]
fn seed_extracted_from_double_quoted_assignment() {
    let html = r#"<script type="text/javascript">window._SecuritySeed = "1234567890";</script>"#;
    assert_eq!(
        extract_security_seed(html).as_deref(),
        Some("1234567890")
    );
}

#[test]
fn seed_extracted_from_unquoted_assignment() {
    let html = "var _SecuritySeed = -42;";
    assert_eq!(extract_security_seed(html).as_deref(), Some("-42"));
}

#[test]
fn seed_missing_or_not_numeric_returns_none() {
    assert_eq!(extract_security_seed("<html>登录</html>"), None);
    assert_eq!(extract_security_seed("var _SecuritySeed = 'abc';"), None);
    assert_eq!(extract_security_seed("var _SecuritySeed = '';"), None);
    // 只是提到变量名、没有赋值时也不能瞎猜。
    assert_eq!(extract_security_seed("_SecuritySeed 未定义"), None);
}

#[test]
fn captcha_detection_matches_real_a8_login_page() {
    // 真实 A8 V9 登录页（2026-10-19 抓取）的结构：验证码容器永远在 DOM 里，
    // 默认 display:none，是否显示由 needShowVerifyCode 决定。
    let hidden = r#"
        var needShowVerifyCode = false;
        <div class="captcha">
          <div id="verifyCodeDiv" style="display: none">
            <input id="VerifyCode" name="login.VerifyCode" type="text" maxlength="4" />
          </div>
        </div>
    "#;
    assert!(
        !has_captcha(hidden),
        "隐藏的验证码容器不应判定为需要验证码（否则密码登录永远被挡住）"
    );

    // 页面脚本明确要求验证码。
    let required = r#"
        var needShowVerifyCode = true;
        <div id="verifyCodeDiv" style="display: none"></div>
    "#;
    assert!(has_captcha(required));

    // 容器可见。
    let visible = r#"<div id="verifyCodeDiv" style="display: block"><input name="login.VerifyCode"></div>"#;
    assert!(has_captcha(visible));

    // 完全没有验证码的登录页。
    assert!(!has_captcha(
        "<form id=login_form><input name=login_username></form>"
    ));
}

#[test]
fn html_login_page_detected() {
    assert!(is_login_page("<!DOCTYPE html><html><body>login</body></html>"));
    assert!(is_login_page("  \n<html><body>登录</body></html>"));
    assert!(is_login_page("<div id=\"login_form\"></div>"));
    assert!(!is_login_page("{\"errcode\":\"0\",\"data\":{}}"));
    assert!(!is_login_page(""));
}

// ---------------------------------------------------------------------------
// Set-Cookie 解析
// ---------------------------------------------------------------------------

#[test]
fn jsessionid_parsed_from_set_cookie_with_attributes() {
    let header = "JSESSIONID=ABCDEF0123456789; Path=/seeyon; HttpOnly";
    assert_eq!(
        parse_jsessionid(header).as_deref(),
        Some("JSESSIONID=ABCDEF0123456789")
    );
}

#[test]
fn jsessionid_parsed_case_insensitively() {
    assert_eq!(
        parse_jsessionid("jsessionid=xyz; path=/").as_deref(),
        Some("JSESSIONID=xyz")
    );
}

#[test]
fn jsessionid_absent_or_empty_returns_none() {
    assert_eq!(parse_jsessionid("Path=/seeyon; HttpOnly"), None);
    assert_eq!(parse_jsessionid("JSESSIONID=; Path=/"), None);
    assert_eq!(parse_jsessionid(""), None);
}

// ---------------------------------------------------------------------------
// 表单编码（UTF-8 百分号编码）
// ---------------------------------------------------------------------------

#[test]
fn form_encoding_keeps_unreserved_and_encodes_the_rest() {
    assert_eq!(form_encode("abcXYZ019-_.~"), "abcXYZ019-_.~");
    assert_eq!(form_encode("a b"), "a+b");
    assert_eq!(form_encode("a&b=c"), "a%26b%3Dc");
    assert_eq!(form_encode(""), "");
}

#[test]
fn form_encoding_uses_utf8_percent_encoding() {
    // 中文 "密码" = E5 AF 86 E7 A0 81
    assert_eq!(form_encode("密码"), "%E5%AF%86%E7%A0%81");
    assert_eq!(form_encode("中 文"), "%E4%B8%AD+%E6%96%87");
}

// ---------------------------------------------------------------------------
// 网关响应映射
// ---------------------------------------------------------------------------

#[test]
fn errcode_zero_with_data_is_ok() {
    let body = r#"{
      "errcode": "0",
      "errmsg": "ok",
      "data": {
        "memberName": "张三",
        "memberCode": "251015",
        "attCycStartDate": "2026-09-26 00:00:00",
        "attCycEndDate": "2026-10-25 23:59:59",
        "dateList": [ { "date": "2026-10-16", "is_holiday": "0" } ]
      }
    }"#;
    let data = parse_att_response(body).expect("errcode=0 且有 data 应成功");
    assert_eq!(data.member_name, "张三");
    assert_eq!(data.cycle_label(), "2026-09-26 ~ 2026-10-25");
    assert_eq!(data.real_days().count(), 1);
}

#[test]
fn errcode_nonzero_maps_to_oa_error_with_errmsg() {
    let body = r#"{"errcode":"-1","errmsg":"会话已失效，请重新登录","data":null}"#;
    match parse_att_response(body) {
        Err(ApiError::Oa { code, message }) => {
            assert_eq!(code, "-1");
            assert_eq!(message, "会话已失效，请重新登录");
            // 错误文案遵循 §10.3。
            assert_eq!(
                ApiError::Oa { code, message }.to_string(),
                "OA 返回错误：会话已失效，请重新登录（错误码 -1）"
            );
        }
        other => panic!("非 0 errcode 应映射成 ApiError::Oa，实际：{other:?}"),
    }
}

#[test]
fn invalid_json_maps_to_parse_error() {
    match parse_att_response("not json at all") {
        Err(ApiError::Parse(msg)) => assert!(!msg.is_empty()),
        other => panic!("非 JSON 应映射成 ApiError::Parse，实际：{other:?}"),
    }
}

// ---------------------------------------------------------------------------
// 登录方式 B（Cookie）：纯配置校验，不联网
// ---------------------------------------------------------------------------

#[test]
fn cookie_mode_without_cookie_is_config_error() {
    let mut cfg = Cfg::default();
    cfg.auth.mode = AuthMode::Cookie;
    cfg.auth.cookie = String::new();
    let mut client = OaClient::new(&cfg);
    match client.login() {
        Err(ApiError::Config(msg)) => assert!(msg.contains("Cookie")),
        other => panic!("Cookie 为空时应报配置错误，实际：{other:?}"),
    }
}

#[test]
fn cookie_mode_keeps_configured_cookie() {
    let mut cfg = Cfg::default();
    cfg.auth.mode = AuthMode::Cookie;
    cfg.auth.cookie = "JSESSIONID=unit-test".to_string();
    let mut client = OaClient::new(&cfg);
    client.login().expect("Cookie 模式配置完整时不应失败");
    assert_eq!(client.cookie_header(), Some("JSESSIONID=unit-test"));
}

#[test]
fn empty_range_fetches_nothing_and_calls_no_progress() {
    let cfg = Cfg::default();
    let mut client = OaClient::new(&cfg);
    let mut calls = 0usize;
    let out = client
        .fetch_range((2026, 5), (2026, 4), &mut |_, _, _| calls += 1)
        .expect("空的周期区间应直接返回空列表");
    assert!(out.is_empty());
    assert_eq!(calls, 0);
}

// ---------------------------------------------------------------------------
// DPAPI 凭据保护
// ---------------------------------------------------------------------------

#[test]
fn dpapi_protect_unprotect_roundtrip() {
    let plain = "P@ssw0rd-中文-123";
    let token = dpapi::protect(plain);
    #[cfg(windows)]
    assert!(
        token.starts_with("dpapi:"),
        "Windows 上应使用 DPAPI 加密，实际 token 前缀不符：{}",
        token.get(0..7).unwrap_or("")
    );
    #[cfg(not(windows))]
    assert!(token.starts_with("plain:"));
    // 密文里不能出现明文（Windows DPAPI 分支）。
    #[cfg(windows)]
    assert!(!token.contains(plain));
    assert_eq!(dpapi::unprotect(&token).expect("应能解密"), plain);
}

#[test]
fn plain_token_is_still_readable() {
    assert_eq!(
        dpapi::unprotect("plain:直接存明文").expect("plain: 前缀应可读"),
        "直接存明文"
    );
}

#[test]
fn unknown_token_format_is_rejected() {
    assert!(dpapi::unprotect("garbage-without-prefix").is_err());
    assert!(dpapi::unprotect("").is_err());
    // dpapi: 后面不是合法 Base64 时也不能 panic。
    assert!(dpapi::unprotect("dpapi:%%%not-base64%%%").is_err());
}

#[cfg(windows)]
#[test]
fn dpapi_reports_available_on_windows() {
    assert!(dpapi::is_available());
}

#[cfg(not(windows))]
#[test]
fn dpapi_not_available_off_windows() {
    assert!(!dpapi::is_available());
}

// ---------------------------------------------------------------------------
// Cookie 粘贴规范化
// ---------------------------------------------------------------------------

#[test]
fn cookie_table_paste_from_devtools_is_normalized() {
    // 真实形态：Chrome 开发者工具「应用 → Cookie」表格，制表符分隔、值带引号，
    // 其中 loginPageURL 是空值。
    let pasted = "avatarImageUrl\t\"-1\"\nJSESSIONID\t\"00000000000000000000000000000000\"\nlogin_locale\t\"zh_CN\"\nloginPageURL\t\"\"\nts\t\"1792404832070\"";
    assert_eq!(
        normalize_cookie(pasted),
        "avatarImageUrl=-1; JSESSIONID=00000000000000000000000000000000; login_locale=zh_CN; ts=1792404832070"
    );
}

#[test]
fn cookie_request_header_is_kept_as_is() {
    let header = "JSESSIONID=abc123; ts=42; login_locale=zh_CN";
    assert_eq!(normalize_cookie(header), "JSESSIONID=abc123; ts=42; login_locale=zh_CN");
    // 多余空白/行尾分号也能清理。
    assert_eq!(
        normalize_cookie("  JSESSIONID = abc123 ;  ts=42 ; "),
        "JSESSIONID=abc123; ts=42"
    );
}

#[test]
fn cookie_colon_or_equals_lines_are_accepted() {
    let pasted = "JSESSIONID: \"abc\"\nts = 1792404832070\n";
    assert_eq!(normalize_cookie(pasted), "JSESSIONID=abc; ts=1792404832070");
}

#[test]
fn cookie_empty_values_and_header_words_are_dropped() {
    let pasted = "名称\t值\nCookie\tJSESSIONID=abc\nloginPageURL\t\"\"\nJSESSIONID\t\"abc\"";
    assert_eq!(normalize_cookie(pasted), "JSESSIONID=abc");
    assert_eq!(normalize_cookie(""), "");
    assert_eq!(normalize_cookie("   \n  "), "");
}

#[test]
fn cookie_normalization_is_idempotent() {
    let once = normalize_cookie("JSESSIONID\t\"abc\"\nts\t\"42\"");
    assert_eq!(normalize_cookie(&once), once);
}

#[test]
fn cookie_without_jsessionid_still_round_trips() {
    // 有些部署用别的会话 Cookie 名；不做硬性要求，只保证格式正确。
    assert_eq!(normalize_cookie("SESSION=xyz"), "SESSION=xyz");
}
