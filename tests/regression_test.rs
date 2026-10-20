//! 真实数据回归测试（10 个真实考勤周期，fixtures 已脱敏）。
//!
//! 固定口径（不再从配置读取）：
//! - 加班只看打卡（工作日/休息日统一 18:00 起算，30 分钟取整）；
//! - 请假只扣「调休假」，整日请假也计入；
//! - 扣除后允许负数。

use overtime_tracker::model::AttResponse;
use overtime_tracker::rules::{compute_days, summarize, ComputeCtx, DayKind, DayOvertime, Summary};

const FIXTURE_DIR: &str = concat!(env!("CARGO_MANIFEST_DIR"), "/tests/fixtures");
const TODAY: &str = "2026-10-19";

struct Case {
    file: &'static str,
    cycle: &'static str,
    workday: f64,
    restday: f64,
    total: f64,
    leave: f64,
    net: f64,
}

const CASES: &[Case] = &[
    Case { file: "2026-01.json", cycle: "2025-12-26 ~ 2026-01-25", workday: 13.0, restday: 0.0, total: 13.0, leave: 0.0, net: 13.0 },
    Case { file: "2026-02.json", cycle: "2026-01-26 ~ 2026-02-25", workday: 12.0, restday: 6.0, total: 18.0, leave: 16.0, net: 2.0 },
    Case { file: "2026-03.json", cycle: "2026-02-26 ~ 2026-03-25", workday: 20.5, restday: 0.0, total: 20.5, leave: 0.0, net: 20.5 },
    Case { file: "2026-04.json", cycle: "2026-03-26 ~ 2026-04-25", workday: 18.5, restday: 0.0, total: 18.5, leave: 0.0, net: 18.5 },
    Case { file: "2026-05.json", cycle: "2026-04-26 ~ 2026-05-25", workday: 8.0, restday: 0.0, total: 8.0, leave: 8.0, net: 0.0 },
    Case { file: "2026-06.json", cycle: "2026-05-26 ~ 2026-06-25", workday: 22.0, restday: 0.0, total: 22.0, leave: 0.0, net: 22.0 },
    Case { file: "2026-07.json", cycle: "2026-06-26 ~ 2026-07-25", workday: 16.5, restday: 0.0, total: 16.5, leave: 0.0, net: 16.5 },
    Case { file: "2026-08.json", cycle: "2026-07-26 ~ 2026-08-25", workday: 16.5, restday: 0.0, total: 16.5, leave: 7.0, net: 9.5 },
    Case { file: "2026-09.json", cycle: "2026-08-26 ~ 2026-09-25", workday: 19.5, restday: 0.0, total: 19.5, leave: 0.0, net: 19.5 },
    Case { file: "2026-10.json", cycle: "2026-09-26 ~ 2026-10-25", workday: 7.5, restday: 0.0, total: 7.5, leave: 0.0, net: 7.5 },
];

fn load(file: &str) -> AttResponse {
    let path = format!("{FIXTURE_DIR}/{file}");
    let text = std::fs::read_to_string(&path).unwrap_or_else(|e| panic!("读取 {path} 失败：{e}"));
    serde_json::from_str(&text).unwrap_or_else(|e| panic!("解析 {path} 失败：{e}"))
}

fn compute_file(file: &str) -> (String, Vec<DayOvertime>) {
    let resp = load(file);
    assert_eq!(resp.errcode, "0", "{file} 的 errcode 不是 0");
    let data = resp.data.expect("缺少 data");
    let label = data.cycle_label();
    let ctx = ComputeCtx::new(TODAY);
    let days = compute_days(&label, &data.days, &ctx);
    (label, days)
}

fn assert_close(actual: f64, expected: f64, what: &str) {
    assert!(
        (actual - expected).abs() < 1e-9,
        "{what} 不一致：实际 {actual}，基准 {expected}"
    );
}

#[test]
fn ten_real_cycles_match_reference_table() {
    for case in CASES {
        let (label, days) = compute_file(case.file);
        assert_eq!(label, case.cycle, "{} 的周期标签不一致", case.file);
        let s: Summary = summarize(&days);
        assert_close(s.workday_ot, case.workday, &format!("{} 工作日加班", case.file));
        assert_close(s.restday_ot, case.restday, &format!("{} 休息日加班", case.file));
        assert_close(s.total_ot, case.total, &format!("{} 加班合计", case.file));
        assert_close(s.total_leave, case.leave, &format!("{} 请假合计", case.file));
        assert_close(s.net_ot, case.net, &format!("{} 扣除后", case.file));
    }
}

#[test]
fn totals_over_ten_cycles() {
    let mut days = Vec::new();
    for case in CASES {
        let (_, mut d) = compute_file(case.file);
        days.append(&mut d);
    }
    let s = summarize(&days);
    assert_close(s.workday_ot, 154.0, "10 周期工作日加班合计");
    assert_close(s.restday_ot, 6.0, "10 周期休息日加班合计");
    assert_close(s.total_ot, 160.0, "10 周期加班合计");
    // 只有调休假参与扣减：2 月 16h（2/14、2/24 整日调休）+ 5 月 8h + 8 月 7h
    assert_close(s.total_leave, 31.0, "10 周期请假合计");
    assert_close(s.net_ot, 129.0, "10 周期扣除后合计");
}

fn find_day(days: &[DayOvertime], date: &str) -> DayOvertime {
    days.iter()
        .find(|d| d.date == date)
        .unwrap_or_else(|| panic!("fixture 里找不到 {date}"))
        .clone()
}

#[test]
fn spot_checks() {
    let (_, sep) = compute_file("2026-09.json");
    let (_, aug) = compute_file("2026-08.json");
    let (_, oct) = compute_file("2026-10.json");
    let (_, jan) = compute_file("2026-01.json");
    let (_, apr) = compute_file("2026-04.json");
    let (_, feb) = compute_file("2026-02.json");

    // 2026-09-01 08:05 / 19:35 → 1.5h
    let d = find_day(&sep, "2026-09-01");
    assert_eq!(d.clock_in.as_deref(), Some("08:05"));
    assert_eq!(d.clock_out.as_deref(), Some("19:35"));
    assert_close(d.ot_hours, 1.5, "2026-09-01 加班");

    // 2026-09-20 周日调休上班（is_holiday=0）→ 17:34 下班 = 0
    let d = find_day(&sep, "2026-09-20");
    assert_eq!(d.day_kind, DayKind::Workday, "2026-09-20 必须是工作日");
    assert_eq!(d.clock_out.as_deref(), Some("17:34"));
    assert_close(d.ot_hours, 0.0, "2026-09-20 加班");

    // 2026-10-16 08:13 / 18:40 → 0.5h
    assert_close(find_day(&oct, "2026-10-16").ot_hours, 0.5, "2026-10-16 加班");

    // 2026-08-11 16:30 / 17:36 + 调休假 7.0 小时 → 加班 0，可扣减请假 7.0
    let d = find_day(&aug, "2026-08-11");
    assert_close(d.ot_hours, 0.0, "2026-08-11 加班");
    assert_close(d.leave_deduct_hours, 7.0, "2026-08-11 可扣减请假");
    assert_eq!(d.leave_types, vec!["调休假".to_string()]);
    assert!(d.leave_counted);

    // 2026-01-07 08:03 / 20:01 → 2.0h；2026-04-22 08:15 / 20:40 → 2.5h
    assert_close(find_day(&jan, "2026-01-07").ot_hours, 2.0, "2026-01-07 加班");
    assert_close(find_day(&apr, "2026-04-22").ot_hours, 2.5, "2026-04-22 加班");

    // 2026-01-31（周六）文本打卡（最早打卡:12:18 / 最晚打卡:19:35）：
    // 普通休息日按真实时长 437 分钟，扣午休覆盖 42 + 晚饭 30 = 365 → 6.0h。
    let d = find_day(&feb, "2026-01-31");
    assert_eq!(d.day_kind, DayKind::Restday);
    assert_eq!(d.clock_in.as_deref(), Some("12:18"));
    assert_eq!(d.clock_out.as_deref(), Some("19:35"));
    assert_eq!(d.deduct_min, 72);
    assert_close(d.ot_hours, 6.0, "2026-01-31 休息日加班");
}

#[test]
fn only_compensatory_leave_is_deducted_even_for_full_days() {
    // 2 月：年假 8h（不扣）+ 调休假 8h + 调休假 8h（整日，计入）→ 16.0
    let (_, feb) = compute_file("2026-02.json");
    assert_close(summarize(&feb).total_leave, 16.0, "2 月可扣减请假");

    // 5 月：丧假 24h + 调休假 8h + 年假 8h → 只有调休假 8.0
    let (_, may) = compute_file("2026-05.json");
    assert_close(summarize(&may).total_leave, 8.0, "5 月可扣减请假");

    // 9 月：出差 8h 不算请假
    let (_, sep) = compute_file("2026-09.json");
    assert_close(summarize(&sep).total_leave, 0.0, "9 月出差不计请假");
}

#[test]
fn single_card_day_and_future_days_are_annotated() {
    let (_, oct) = compute_file("2026-10.json");

    let d = find_day(&oct, "2026-10-19");
    assert_eq!(d.note, "缺下班卡");
    assert_close(d.ot_hours, 0.0, "2026-10-19 加班");

    for date in ["2026-10-20", "2026-10-21", "2026-10-22", "2026-10-23"] {
        let d = find_day(&oct, date);
        assert!(!d.has_punch, "{date} 不该被当成真实打卡");
        assert_close(d.ot_hours, 0.0, &format!("{date} 加班"));
        assert_eq!(d.note, "未来日期");
    }
}

#[test]
fn padding_rows_are_skipped() {
    let (_, days) = compute_file("2026-10.json");
    assert_eq!(days.len(), 30, "2026-10 周期应有 30 个真实日期行");
    assert!(days.iter().all(|d| !d.date.is_empty()));
}
