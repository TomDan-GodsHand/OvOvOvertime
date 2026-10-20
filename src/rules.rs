//! 加班规则引擎（规则固定，不再从配置读取）。
//!
//! 纯函数、无 IO、可单测：输入 OA 的 `DayRecord`，输出一天的 `DayOvertime`。
//!
//! 固定口径：
//! - **工作日/休息日只看 `is_holiday`**（`"0"` 工作日含调休上班日；`"1"` 休息日），绝不用星期几；
//! - 加班统计**只看打卡**，加班单 `overtimeDatas` 不参与（那是申请调休额度用的）；
//! - **工作日**（`is_holiday="0"`，含调休上班的周末）从 **18:00** 起算，只有 18:00 后算加班；
//! - **普通休息日**（`is_holiday="1"`，周末/法定节假日）按**真实在岗时长**算，
//!   扣掉午休 12:00–13:00 和晚饭 17:30–18:00（只扣实际覆盖部分）；
//! - 取整单位固定 **30 分钟**（向下取整，满 30 分钟计 0.5h）；
//! - 请假只把 **调休假** 计入扣减（年假/丧假/事假/病假只展示），出差/公出不算请假；
//! - 整日请假（当天无打卡）也计入扣减；
//! - 扣除后允许负数（`加班 - 请假`，不按 0 截断）；
//! - 打卡有两种：`sign_datetime`（epoch 毫秒）和文本形式（`最早打卡:12:18` / `最晚打卡:19:35`）。

use crate::config::TZ_OFFSET_MINUTES;
use crate::dates;
use crate::model::{DayRecord, LeaveItem};

/// 加班起算时间（分钟）：固定 18:00。
pub const OT_START_MINUTE: i32 = 18 * 60;
/// 取整单位（分钟）：固定 30。
pub const ROUND_UNIT_MINUTES: u32 = 30;
/// 休息日要扣掉的休息时段（分钟）：午休 12:00–13:00、晚饭 17:30–18:00。
pub const REST_DEDUCT_WINDOWS: [(i32, i32); 2] = [(12 * 60, 13 * 60), (17 * 60 + 30, 18 * 60)];
/// 不算请假、算作出勤的关键词（固定）。
const LEAVE_EXCLUDE_KEYWORDS: [&str; 2] = ["出差", "公出"];
/// 参与加班扣减的请假类型（固定）：只有调休假。
const LEAVE_DEDUCT_KEYWORDS: [&str; 1] = ["调休假"];

/// 日期类型。
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum DayKind {
    /// `is_holiday == "0"`，含调休上班日。
    #[default]
    Workday,
    /// `is_holiday == "1"`，周末与法定节假日。
    Restday,
}

impl DayKind {
    pub fn label(self) -> &'static str {
        match self {
            DayKind::Workday => "工作日",
            DayKind::Restday => "休息日",
        }
    }
}

/// 计算上下文：时区 + 今天（用于识别未来占位行）。
pub struct ComputeCtx<'a> {
    /// 本地时区相对 UTC 的分钟偏移，中国 = 480。
    pub tz_offset_minutes: i32,
    /// 今天，`YYYY-MM-DD`；空串表示不做未来日期判定。
    pub today: &'a str,
}

impl<'a> ComputeCtx<'a> {
    pub fn new(today: &'a str) -> Self {
        Self {
            tz_offset_minutes: TZ_OFFSET_MINUTES,
            today,
        }
    }

    /// 指定时区（测试用；正式运行固定 +480）。
    pub fn with_tz(mut self, tz_offset_minutes: i32) -> Self {
        self.tz_offset_minutes = tz_offset_minutes;
        self
    }
}

/// 一天的加班明细。
#[derive(Clone, Debug, Default)]
pub struct DayOvertime {
    /// 考勤周期标签（界面/CSV 明细不再展示，保留给按周期汇总使用）。
    pub cycle: String,
    pub date: String,
    /// 中文星期：一…日。
    pub weekday: String,
    pub day_kind: DayKind,
    pub shift: String,
    /// 上班卡 `HH:MM`。
    pub clock_in: Option<String>,
    /// 下班卡 `HH:MM`。
    pub clock_out: Option<String>,
    /// 在岗跨度（分钟，原始）。
    pub span_min: i32,
    /// 保留字段（休息日不再扣午休/晚饭，恒为 0）。
    pub deduct_min: i32,
    /// 加班（小时，已按 30 分钟取整）。
    pub ot_hours: f64,
    /// 请假（小时，全部可显示的请假，已排除「出差/公出」）。
    pub leave_hours: f64,
    /// **参与加班扣减**的请假小时（只有「调休假」）。
    pub leave_deduct_hours: f64,
    /// 请假类型（去重保序）。
    pub leave_types: Vec<String>,
    /// 备注：缺卡/跨夜/无打卡等。
    pub note: String,
    /// 取整前的原始加班分钟（便于核对）。
    pub raw_ot_min: f64,
    /// 当天是否有真实打卡。
    pub has_punch: bool,
    /// 当天请假是否计入汇总（有调休假即可，含整日请假）。
    pub leave_counted: bool,
    /// 是否跨夜。
    pub cross_night: bool,
}

/// 一个聚合口径的汇总（固定口径：净加班允许负数）。
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Summary {
    pub workday_ot: f64,
    pub restday_ot: f64,
    pub total_ot: f64,
    pub total_leave: f64,
    /// `total_ot - total_leave`（允许负数）。
    pub net_ot: f64,
    /// 加班天数（当天加班 > 0）。
    pub ot_days: usize,
    /// 有下班卡的日子里的最晚下班 `HH:MM`。
    pub latest_off: Option<String>,
}

/// 按 `unit_minutes` 向下取整成小时数。
pub fn round_hours(minutes: f64, unit_minutes: u32) -> f64 {
    if unit_minutes == 0 {
        return 0.0;
    }
    let unit = unit_minutes as f64;
    // 加 1e-9 抵消浮点误差（与原型脚本一致）。
    ((minutes / unit + 1e-9).floor() * unit) / 60.0
}

/// 以 30 分钟为单位向下取整成小时（§14.1 的 `floor_half`）。
pub fn floor_half(minutes: f64) -> f64 {
    round_hours(minutes, ROUND_UNIT_MINUTES)
}

/// 解析 `<类型> <小时数>小时`，返回 (小时数, 类型)。
///
/// 例：`"调休假 7.0小时"` → `(7.0, "调休假")`。
pub fn parse_leave_context(context: &str) -> Option<(f64, String)> {
    let text = context.trim();
    let idx = text.find("小时")?;
    let prefix = text[..idx].trim_end();

    let bytes = prefix.as_bytes();
    let mut end = bytes.len();
    while end > 0 && (bytes[end - 1].is_ascii_digit() || bytes[end - 1] == b'.') {
        end -= 1;
    }
    if end == bytes.len() {
        return None;
    }
    let hours: f64 = prefix[end..].parse().ok()?;
    let kind = prefix[..end].trim_end().to_string();
    Some((hours, kind))
}

/// 当天请假解析结果。
#[derive(Debug, Default, Clone, PartialEq)]
pub struct DayLeave {
    /// 全部请假小时（排除「出差/公出」后）。
    pub hours: f64,
    /// 请假类型（去重保序）。
    pub kinds: Vec<String>,
    /// 参与加班扣减的小时数（只有「调休假」）。
    pub deduct_hours: f64,
}

/// 解析当天请假（固定口径：出差/公出不算；只有调休假参与扣减）。
pub fn parse_day_leave(items: &[LeaveItem]) -> DayLeave {
    let mut result = DayLeave::default();
    for item in items {
        let context = item.context.trim();
        if context.is_empty() {
            continue;
        }
        if LEAVE_EXCLUDE_KEYWORDS
            .iter()
            .any(|kw| context.contains(kw))
        {
            continue;
        }
        if let Some((hours, kind)) = parse_leave_context(context) {
            result.hours += hours;
            if !kind.is_empty() && !result.kinds.iter().any(|k| k == &kind) {
                result.kinds.push(kind.clone());
            }
            if LEAVE_DEDUCT_KEYWORDS.iter().any(|kw| context.contains(kw)) {
                result.deduct_hours += hours;
            }
        }
    }
    result
}

/// 计算一天的加班；补位行/汇总行（无 `date`）返回 None。
pub fn compute_day(cycle: &str, day: &DayRecord, ctx: &ComputeCtx<'_>) -> Option<DayOvertime> {
    let date = day.date_str()?.trim();
    if date.is_empty() {
        return None;
    }
    let record_day = dates::day_number(date);
    let weekday = dates::weekday_cn_of(date);
    let kind = if day.is_workday() {
        DayKind::Workday
    } else {
        DayKind::Restday
    };
    let shift = if day.team_name.trim().is_empty() {
        day.short_name.trim().to_string()
    } else {
        day.team_name.trim().to_string()
    };

    // 1. 收集打卡：常规 epoch 打卡 + 文本打卡（周末加班那种）。
    let mut clock_in: Option<(i64, i32)> = None;
    let mut clock_out: Option<(i64, i32)> = None;
    let mut has_punch = false;
    let mut placeholder_only = true;
    let mut any_punch_entry = false;
    let mut cross_night_pending = false;

    for punch in &day.data {
        // A. 常规打卡：sign_datetime 是 epoch 毫秒。
        if let Some(ms) = punch.epoch_ms() {
            any_punch_entry = true;
            placeholder_only = false;
            has_punch = true;

            let (punch_day, minute_of_day) =
                dates::local_day_and_minute(ms, ctx.tz_offset_minutes);
            let rel = match record_day {
                Some(base) => (punch_day - base) * 1440 + minute_of_day as i64,
                None => minute_of_day as i64,
            };

            if punch.is_clock_in() {
                if clock_in.map_or(true, |(best, _)| rel < best) {
                    clock_in = Some((rel, minute_of_day));
                }
            } else if punch.is_clock_out() {
                if clock_out.map_or(true, |(best, _)| rel > best) {
                    clock_out = Some((rel, minute_of_day));
                }
            }
            continue;
        }

        // B. 文本打卡：休息日加班打卡没有 sign_datetime，只有
        //    "最早打卡:12:18" / "最晚打卡:19:35"。
        if let Some(minute_of_day) = punch.text_punch_minute() {
            if punch.is_clock_in() || punch.is_clock_out() {
                any_punch_entry = true;
                placeholder_only = false;
                has_punch = true;
                let rel = minute_of_day as i64;
                if punch.is_clock_in() {
                    if clock_in.map_or(true, |(best, _)| rel < best) {
                        clock_in = Some((rel, minute_of_day));
                    }
                } else if clock_out.map_or(true, |(best, _)| rel > best) {
                    clock_out = Some((rel, minute_of_day));
                }
                continue;
            }
        }

        // C. 非打卡行（请假/出差/未来占位）。
        if !punch.sign_datetime.trim().is_empty()
            || punch.state_display.trim() == "无考勤数据"
        {
            any_punch_entry = true;
        }
    }

    // 文本打卡没有日期：下班早于上班视为跨夜。
    if let (Some((in_rel, _)), Some((out_rel, minute))) = (clock_in, clock_out) {
        if out_rel < in_rel {
            clock_out = Some((out_rel + 1440, minute));
            cross_night_pending = true;
        }
    }

    let leave = parse_day_leave(&day.leave_datas);
    // 固定口径：整日请假也计入扣减；有调休假就算。
    let leave_counted = leave.deduct_hours > 0.0;

    let mut out = DayOvertime {
        cycle: cycle.to_string(),
        date: date.to_string(),
        weekday,
        day_kind: kind,
        shift,
        clock_in: clock_in.map(|(_, m)| dates::format_hhmm(m)),
        clock_out: clock_out.map(|(_, m)| dates::format_hhmm(m)),
        leave_hours: leave.hours,
        leave_deduct_hours: leave.deduct_hours,
        leave_types: leave.kinds,
        has_punch,
        leave_counted,
        ..Default::default()
    };

    // 2. 加班：工作日 18:00 起算；普通休息日按真实在岗时长扣午休/晚饭。
    if let (Some((in_rel, _)), Some((out_rel, _))) = (clock_in, clock_out) {
        out.span_min = (out_rel - in_rel).max(0) as i32;
        out.cross_night = cross_night_pending;
    }
    if let Some((out_rel, _)) = clock_out {
        if out_rel > 1440 {
            out.cross_night = true;
        }
    }

    match kind {
        // 工作日（含节假日调休上班日）：18:00 之后才算加班。
        DayKind::Workday => match clock_out {
            Some((out_rel, _)) => {
                out.raw_ot_min = (out_rel - OT_START_MINUTE as i64).max(0) as f64;
                if clock_in.is_none() {
                    out.note = "缺上班卡".to_string();
                }
                if out.cross_night && out.note.is_empty() {
                    out.note = "跨夜".to_string();
                }
            }
            None => {
                out.note = if has_punch { "缺下班卡" } else { "无打卡" }.to_string();
            }
        },
        // 普通休息日：按真实在岗时长，扣掉与午休/晚饭窗口重叠的部分。
        DayKind::Restday => match (clock_in, clock_out) {
            (Some((in_rel, _)), Some((out_rel, _))) => {
                let span = (out_rel - in_rel).max(0) as i32;
                let mut deduct = 0i32;
                // 跨度可能跨多天，按天重复扣窗口。
                let days = (out_rel / 1440) + 1;
                for k in 0..days {
                    let shift = (k * 1440) as i32;
                    for (window_start, window_end) in REST_DEDUCT_WINDOWS {
                        let lo = (in_rel as i32).max(window_start + shift);
                        let hi = (out_rel as i32).min(window_end + shift);
                        if hi > lo {
                            deduct += hi - lo;
                        }
                    }
                }
                out.deduct_min = deduct;
                out.raw_ot_min = (span - deduct).max(0) as f64;
                if out.cross_night && out.note.is_empty() {
                    out.note = "跨夜".to_string();
                }
            }
            _ => {
                out.note = "缺卡".to_string();
            }
        },
    }

    // 3. 没有任何打卡：区分未来占位 / 整日请假 / 缺勤。
    if !has_punch {
        if any_punch_entry && placeholder_only {
            if !ctx.today.is_empty() && date > ctx.today {
                out.note = "未来日期".to_string();
            } else {
                out.note = "无考勤数据".to_string();
            }
        } else if !out.leave_types.is_empty() {
            out.note = "整日请假".to_string();
        } else {
            out.note = "无打卡".to_string();
        }
    }

    out.ot_hours = round_hours(out.raw_ot_min, ROUND_UNIT_MINUTES);
    Some(out)
}

/// 计算一个周期内所有真实日期行。
pub fn compute_days(cycle: &str, days: &[DayRecord], ctx: &ComputeCtx<'_>) -> Vec<DayOvertime> {
    days.iter()
        .filter_map(|d| compute_day(cycle, d, ctx))
        .collect()
}

/// 汇总（固定口径：净加班允许负数）。
pub fn summarize(days: &[DayOvertime]) -> Summary {
    let mut s = Summary::default();
    let mut latest: Option<i32> = None;

    for d in days {
        match d.day_kind {
            DayKind::Workday => s.workday_ot += d.ot_hours,
            DayKind::Restday => s.restday_ot += d.ot_hours,
        }
        if d.ot_hours > 0.0 {
            s.ot_days += 1;
        }
        if d.leave_counted {
            s.total_leave += d.leave_deduct_hours;
        }
        if let Some(off) = d.clock_out.as_deref() {
            if let Some(minute) = dates::parse_hhmm(off) {
                latest = Some(latest.map_or(minute, |cur| cur.max(minute)));
            }
        }
    }

    s.total_ot = s.workday_ot + s.restday_ot;
    s.net_ot = s.total_ot - s.total_leave;
    s.latest_off = latest.map(dates::format_hhmm);
    s
}

/// 按周期分组汇总，保持出现顺序。
pub fn summarize_by_cycle(days: &[DayOvertime]) -> Vec<(String, Summary)> {
    let mut order: Vec<String> = Vec::new();
    let mut grouped: std::collections::HashMap<String, Vec<DayOvertime>> =
        std::collections::HashMap::new();
    for d in days {
        if !grouped.contains_key(&d.cycle) {
            order.push(d.cycle.clone());
        }
        grouped.entry(d.cycle.clone()).or_default().push(d.clone());
    }
    order
        .into_iter()
        .map(|cycle| {
            let summary = summarize(&grouped[&cycle]);
            (cycle, summary)
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    const TZ: i32 = 480;
    const TODAY: &str = "2026-10-19";

    /// 构造某天某时刻的 epoch 毫秒字符串（本地墙钟 → UTC）。
    fn ts(date: &str, hhmm: &str) -> String {
        let (y, m, d) = dates::parse_date(date).unwrap();
        let minute = dates::parse_hhmm(hhmm).unwrap();
        let days = dates::days_from_civil(y, m, d);
        ((days * 1440 + (minute - TZ) as i64) * 60_000).to_string()
    }

    fn day_value(date: &str, is_holiday: &str, punches: Vec<(&str, &str)>) -> DayRecord {
        let data: Vec<serde_json::Value> = punches
            .into_iter()
            .map(|(onoff, hhmm)| {
                let sign_datetime = if hhmm.is_empty() {
                    String::new()
                } else {
                    ts(date, hhmm)
                };
                json!({
                    "onoff_state": onoff,
                    "sign_datetime": sign_datetime,
                    "sign_state_display": if hhmm.is_empty() { "无考勤数据" } else { "正常" },
                })
            })
            .collect();
        serde_json::from_value(json!({
            "date": date,
            "is_holiday": is_holiday,
            "team_name": if is_holiday == "0" { "八点半班" } else { "休" },
            "data": data,
            "leaveDatas": [],
        }))
        .unwrap()
    }

    fn compute(date: &str, is_holiday: &str, punches: Vec<(&str, &str)>) -> DayOvertime {
        let ctx = ComputeCtx::new(TODAY);
        compute_day("test", &day_value(date, is_holiday, punches), &ctx).unwrap()
    }

    #[test]
    fn epoch_matches_real_oa_sample() {
        assert_eq!(ts("2026-09-01", "08:05"), "1788221100000");
        assert_eq!(ts("2026-09-01", "19:35"), "1788262500000");
    }

    #[test]
    fn floor_half_cases() {
        assert_eq!(floor_half(95.0), 1.5);
        assert_eq!(floor_half(119.0), 1.5);
        assert_eq!(floor_half(29.0), 0.0);
        assert_eq!(floor_half(30.0), 0.5);
        assert_eq!(floor_half(0.0), 0.0);
    }

    #[test]
    fn workday_1935_is_15() {
        let d = compute("2026-09-01", "0", vec![("1", "08:05"), ("2", "19:35")]);
        assert_eq!(d.ot_hours, 1.5);
        assert_eq!(d.clock_in.as_deref(), Some("08:05"));
        assert_eq!(d.clock_out.as_deref(), Some("19:35"));
        assert_eq!(d.day_kind, DayKind::Workday);
    }

    #[test]
    fn workday_1736_is_zero() {
        let d = compute("2026-10-16", "0", vec![("1", "08:13"), ("2", "18:40")]);
        assert_eq!(d.ot_hours, 0.5);
        let d = compute("2026-08-11", "0", vec![("1", "16:30"), ("2", "17:36")]);
        assert_eq!(d.ot_hours, 0.0);
        assert_eq!(d.raw_ot_min, 0.0);
    }

    #[test]
    fn workday_rest_day_adjustment_is_workday() {
        // 2026-09-20 周日调休上班：is_holiday="0" → 按工作日口径，17:34 下班 = 0。
        let d = compute("2026-09-20", "0", vec![("1", "08:08"), ("2", "17:34")]);
        assert_eq!(d.day_kind, DayKind::Workday);
        assert_eq!(d.ot_hours, 0.0);
    }

    #[test]
    fn restday_deducts_lunch_and_dinner() {
        // 普通休息日按真实在岗时长：09:00–19:00 = 600 分钟，扣午休 60 + 晚饭 30 = 510 → 8.5h。
        let d = compute("2026-10-17", "1", vec![("1", "09:00"), ("2", "19:00")]);
        assert_eq!(d.day_kind, DayKind::Restday);
        assert_eq!(d.span_min, 600);
        assert_eq!(d.deduct_min, 90);
        assert_eq!(d.ot_hours, 8.5);

        // 13:00–18:00：300 分钟，只覆盖晚饭 30 → 270 → 4.5h。
        let d = compute("2026-10-17", "1", vec![("1", "13:00"), ("2", "18:00")]);
        assert_eq!(d.span_min, 300);
        assert_eq!(d.deduct_min, 30);
        assert_eq!(d.ot_hours, 4.5);

        // 09:00–17:59：539 分钟，扣午休 60 + 晚饭覆盖 29 = 450 → 7.5h。
        let d = compute("2026-10-17", "1", vec![("1", "09:00"), ("2", "17:59")]);
        assert_eq!(d.ot_hours, 7.5);
    }

    #[test]
    fn restday_9am_to_8pm_is_95() {
        // 普通休息日 09:00–20:00：660 分钟 − 午休 60 − 晚饭 30 = 570 → 9.5h。
        let d = compute("2026-10-17", "1", vec![("1", "09:00"), ("2", "20:00")]);
        assert_eq!(d.day_kind, DayKind::Restday);
        assert_eq!(d.span_min, 660);
        assert_eq!(d.deduct_min, 90);
        assert_eq!(d.raw_ot_min, 570.0);
        assert_eq!(d.ot_hours, 9.5);
        // 取整边界：20:29 → 599 分钟 → 9.5h；20:30 → 600 → 10.0h。
        let d = compute("2026-10-17", "1", vec![("1", "09:00"), ("2", "20:29")]);
        assert_eq!(d.ot_hours, 9.5);
        let d = compute("2026-10-17", "1", vec![("1", "09:00"), ("2", "20:30")]);
        assert_eq!(d.ot_hours, 10.0);
    }

    #[test]
    fn restday_missing_card_is_zero() {
        let d = compute("2026-10-17", "1", vec![("1", "09:00"), ("2", "")]);
        assert_eq!(d.ot_hours, 0.0);
        assert_eq!(d.note, "缺卡");
    }

    #[test]
    fn restday_text_punch_is_counted_without_overtime_form() {
        let raw = json!({
            "date": "2026-01-31",
            "is_holiday": "1",
            "team_name": "休",
            "data": [
                {"onoff_state": "1", "work_time_context": "最早打卡:12:18"},
                {"onoff_state": "2", "work_time_context": "最晚打卡:19:35"}
            ],
            "leaveDatas": [],
            "overtimeDatas": [
                {"work_time": "12:18 - 19:35", "work_time_context": "加班 6.0小时"}
            ]
        });
        let ctx = ComputeCtx::new(TODAY);
        let day: DayRecord = serde_json::from_value(raw).unwrap();
        let d = compute_day("test", &day, &ctx).unwrap();
        assert_eq!(d.clock_in.as_deref(), Some("12:18"));
        assert_eq!(d.clock_out.as_deref(), Some("19:35"));
        // 休息日按真实时长：437 分钟 − 午休覆盖 42 − 晚饭 30 = 365 → 6.0h，
        // 正好与 OA 加班单申报的「加班 6.0小时」一致。
        assert_eq!(d.deduct_min, 72);
        assert_eq!(d.ot_hours, 6.0);
    }

    #[test]
    fn workday_ot_is_counted_without_overtime_form() {
        let d = compute("2026-02-02", "0", vec![("1", "08:25"), ("2", "19:32")]);
        assert_eq!(d.ot_hours, 1.5);
    }

    #[test]
    fn cross_night_adds_24h() {
        let ctx = ComputeCtx::new(TODAY);
        let mut day = day_value("2026-09-01", "0", vec![("1", "08:30")]);
        day.data.push(serde_json::from_value(json!({
            "onoff_state": "2",
            "sign_datetime": ts("2026-09-02", "01:30"),
            "sign_state_display": "正常",
        }))
        .unwrap());
        let d = compute_day("test", &day, &ctx).unwrap();
        assert!(d.cross_night);
        assert_eq!(d.ot_hours, 7.5);
    }

    #[test]
    fn text_punch_cross_night() {
        let raw = json!({
            "date": "2026-10-17",
            "is_holiday": "1",
            "data": [
                {"onoff_state": "1", "work_time_context": "最早打卡:20:00"},
                {"onoff_state": "2", "work_time_context": "最晚打卡:01:30"}
            ],
            "leaveDatas": []
        });
        let ctx = ComputeCtx::new(TODAY);
        let day: DayRecord = serde_json::from_value(raw).unwrap();
        let d = compute_day("test", &day, &ctx).unwrap();
        assert!(d.cross_night);
        // 20:00 → 次日 01:30：330 分钟，不覆盖午休/晚饭 → 5.5h。
        assert_eq!(d.ot_hours, 5.5);
    }

    #[test]
    fn placeholder_punch_is_discarded() {
        let d = compute("2026-10-20", "0", vec![("1", ""), ("2", "")]);
        assert_eq!(d.ot_hours, 0.0);
        assert_eq!(d.note, "未来日期");
        assert!(!d.has_punch);
    }

    #[test]
    fn missing_clock_out_has_zero_ot() {
        let d = compute("2026-10-19", "0", vec![("1", "08:28"), ("2", "")]);
        assert_eq!(d.ot_hours, 0.0);
        assert_eq!(d.note, "缺下班卡");
    }

    #[test]
    fn leave_parsing() {
        assert_eq!(parse_leave_context("调休假 7.0小时"), Some((7.0, "调休假".to_string())));
        assert_eq!(parse_leave_context("年假 8.0小时"), Some((8.0, "年假".to_string())));
        assert_eq!(parse_leave_context(" 年假"), None);
        assert_eq!(parse_leave_context("事假 4小时"), Some((4.0, "事假".to_string())));
    }

    fn leave_item(context: &str) -> LeaveItem {
        LeaveItem {
            context: context.to_string(),
            ..Default::default()
        }
    }

    #[test]
    fn business_trip_is_excluded_from_leave() {
        let leave = parse_day_leave(&[leave_item("出差 8.0小时")]);
        assert_eq!(leave.hours, 0.0);
        assert_eq!(leave.deduct_hours, 0.0);
        assert!(leave.kinds.is_empty());
    }

    #[test]
    fn only_compensatory_leave_is_deducted() {
        let leave = parse_day_leave(&[
            leave_item("调休假 7.0小时"),
            leave_item("年假 8.0小时"),
            leave_item("丧假 8.0小时"),
            leave_item("出差 8.0小时"),
        ]);
        assert_eq!(leave.hours, 23.0);
        assert_eq!(leave.deduct_hours, 7.0);
        assert_eq!(
            leave.kinds,
            vec!["调休假".to_string(), "年假".to_string(), "丧假".to_string()]
        );
    }

    #[test]
    fn full_day_compensatory_leave_is_deducted() {
        // 整日请假（无打卡）也计入扣减。
        let raw = json!({
            "date": "2026-02-14",
            "is_holiday": "0",
            "data": [],
            "leaveDatas": [{"work_time": "08:30 - 17:30", "work_time_context": "调休假 8.0小时"}]
        });
        let ctx = ComputeCtx::new(TODAY);
        let day: DayRecord = serde_json::from_value(raw).unwrap();
        let d = compute_day("test", &day, &ctx).unwrap();
        assert!(d.leave_counted);
        assert_eq!(d.leave_deduct_hours, 8.0);
        assert_eq!(d.note, "整日请假");
    }

    #[test]
    fn padding_row_is_skipped() {
        let ctx = ComputeCtx::new(TODAY);
        let day: DayRecord = serde_json::from_value(json!({"sign_num": "0"})).unwrap();
        assert!(compute_day("test", &day, &ctx).is_none());
    }

    #[test]
    fn summary_allows_negative_net() {
        let days = vec![
            DayOvertime {
                ot_hours: 2.0,
                day_kind: DayKind::Workday,
                leave_hours: 7.0,
                leave_deduct_hours: 7.0,
                leave_counted: true,
                has_punch: true,
                ..Default::default()
            },
        ];
        let s = summarize(&days);
        assert_eq!(s.total_ot, 2.0);
        assert_eq!(s.total_leave, 7.0);
        assert_eq!(s.net_ot, -5.0);
        assert_eq!(s.ot_days, 1);
    }
}
