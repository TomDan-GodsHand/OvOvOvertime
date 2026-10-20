//! 手写日期/时间运算。
//!
//! 设计文档 §6.1：本机离线构建，冻结依赖集合里没有 `chrono`，所以日历换算
//! 全部自己实现（Howard Hinnant 的 civil-from-days 算法，公历 1970 起算）。
//!
//! 另一个关键约定：OA 返回的时间是**真实 UTC epoch 毫秒**（实测
//! `1790553660000` = 2026-09-28 08:01 +08:00），而业务口径是本地墙钟时间。
//! 中国标准时间没有夏令时，默认固定 +480 分钟；可通过配置 `tz_offset_minutes` 调整。

/// 闰年判定。
pub fn is_leap_year(year: i32) -> bool {
    (year % 4 == 0 && year % 100 != 0) || year % 400 == 0
}

/// 某年某月的天数；非法月份返回 0。
pub fn days_in_month(year: i32, month: u32) -> u32 {
    match month {
        1 | 3 | 5 | 7 | 8 | 10 | 12 => 31,
        4 | 6 | 9 | 11 => 30,
        2 => {
            if is_leap_year(year) {
                29
            } else {
                28
            }
        }
        _ => 0,
    }
}

/// 解析 `YYYY-MM-DD`。
pub fn parse_date(s: &str) -> Option<(i32, u32, u32)> {
    let mut it = s.trim().split('-');
    let year: i32 = it.next()?.parse().ok()?;
    let month: u32 = it.next()?.parse().ok()?;
    let day: u32 = it.next()?.parse().ok()?;
    if it.next().is_some() || !(1..=12).contains(&month) {
        return None;
    }
    if day < 1 || day > days_in_month(year, month) {
        return None;
    }
    Some((year, month, day))
}

/// 公历日期 → 1970-01-01 起的天数（可为负）。
pub fn days_from_civil(year: i32, month: u32, day: u32) -> i64 {
    let y = if month <= 2 { year - 1 } else { year } as i64;
    let era = if y >= 0 { y } else { y - 399 } / 400;
    let yoe = y - era * 400; // [0, 399]
    let mp = if month > 2 { month - 3 } else { month + 9 } as i64; // [0, 11]
    let doy = (153 * mp + 2) / 5 + day as i64 - 1; // [0, 365]
    let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy; // [0, 146096]
    era * 146097 + doe - 719468
}

/// 天数 → 公历日期。
pub fn civil_from_days(days: i64) -> (i32, u32, u32) {
    let z = days + 719468;
    let era = if z >= 0 { z } else { z - 146096 } / 146097;
    let doe = z - era * 146097; // [0, 146096]
    let yoe = (doe - doe / 1460 + doe / 36524 - doe / 146096) / 365; // [0, 399]
    let y = yoe + era * 400;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100); // [0, 365]
    let mp = (5 * doy + 2) / 153; // [0, 11]
    let d = doy - (153 * mp + 2) / 5 + 1; // [1, 31]
    let m = if mp < 10 { mp + 3 } else { mp - 9 }; // [1, 12]
    ((if m <= 2 { y + 1 } else { y }) as i32, m as u32, d as u32)
}

/// 星期索引：0=周日, 1=周一 … 6=周六。1970-01-01 是周四。
pub fn weekday_index(year: i32, month: u32, day: u32) -> u32 {
    let days = days_from_civil(year, month, day);
    (days.rem_euclid(7) as u32 + 4) % 7
}

/// 中文星期：日/一/二/三/四/五/六。
pub fn weekday_cn(year: i32, month: u32, day: u32) -> String {
    const NAMES: [&str; 7] = ["日", "一", "二", "三", "四", "五", "六"];
    NAMES[weekday_index(year, month, day) as usize].to_string()
}

/// `YYYY-MM-DD` → 中文星期；解析失败返回空串。
pub fn weekday_cn_of(date: &str) -> String {
    match parse_date(date) {
        Some((y, m, d)) => weekday_cn(y, m, d),
        None => String::new(),
    }
}

/// 月份加减；
pub fn add_months(year: i32, month: u32, delta: i32) -> (i32, u32) {
    let total = year * 12 + (month as i32 - 1) + delta;
    let y = total.div_euclid(12);
    let m = total.rem_euclid(12) as u32 + 1;
    (y, m)
}

/// OA 考勤周期的起止：`monthInt = M` → 上月 26 日 ~ 本月 25 日。
pub fn cycle_start(year: i32, month: u32) -> (i32, u32, u32) {
    let (y, m) = add_months(year, month, -1);
    (y, m, 26)
}

/// OA 考勤周期的结束日。
pub fn cycle_end(year: i32, month: u32) -> (i32, u32, u32) {
    (year, month, 25)
}

/// 周期标签，如 `2026-09-26 ~ 2026-10-25`。
pub fn cycle_label(year: i32, month: u32) -> String {
    let (sy, sm, sd) = cycle_start(year, month);
    let (ey, em, ed) = cycle_end(year, month);
    format!("{sy:04}-{sm:02}-{sd:02} ~ {ey:04}-{em:02}-{ed:02}")
}

/// 起止周期（含两端）展开为 [(year, month), ...]。
pub fn cycles_between(start: (i32, u32), end: (i32, u32)) -> Vec<(i32, u32)> {
    let mut out = Vec::new();
    let mut cur = start;
    let mut guard = 0;
    while cur <= end && guard < 600 {
        out.push(cur);
        cur = add_months(cur.0, cur.1, 1);
        guard += 1;
    }
    out
}

/// 周期内天数（26 日到次月 25 日，共 28~31 天）。
pub fn days_in_cycle(year: i32, month: u32) -> u32 {
    let (sy, sm, _) = cycle_start(year, month);
    let end = days_from_civil(year, month, 25);
    let start = days_from_civil(sy, sm, 26);
    (end - start + 1).max(0) as u32
}

/// `HH:MM` → 当天分钟数。
pub fn parse_hhmm(s: &str) -> Option<i32> {
    let s = s.trim();
    let (h, m) = s.split_once(':')?;
    let h: i32 = h.trim().parse().ok()?;
    let m: i32 = m.trim().parse().ok()?;
    if !(0..=23).contains(&h) || !(0..=59).contains(&m) {
        return None;
    }
    Some(h * 60 + m)
}

/// 分钟数 → `HH:MM`（超过 1440 按 24h 取模，便于跨夜展示）。
pub fn format_hhmm(minutes: i32) -> String {
    let m = minutes.rem_euclid(1440);
    format!("{:02}:{:02}", m / 60, m % 60)
}

/// epoch 毫秒 → （本地日序号, 本地当天分钟数）。
///
/// `tz_offset_minutes` 是与 UTC 的偏移（中国 = 480）。
pub fn local_day_and_minute(epoch_ms: i64, tz_offset_minutes: i32) -> (i64, i32) {
    let total_min = epoch_ms.div_euclid(60_000) + tz_offset_minutes as i64;
    (
        total_min.div_euclid(1440),
        total_min.rem_euclid(1440) as i32,
    )
}

/// 某天属于哪个 OA 考勤周期（monthInt 口径）。
///
/// 26 日及以后属于「下个月」周期（例如 2026-10-26 → 2026-11 周期，
/// 即 2026-10-26 ~ 2026-11-25）；25 日及以前属于本月周期。
pub fn cycle_of_date(year: i32, month: u32, day: u32) -> (i32, u32) {
    if day >= 26 {
        add_months(year, month, 1)
    } else {
        (year, month)
    }
}

/// 当前本地日期（按 `tz_offset_minutes` 换算）；用于默认周期和「未来日期」判定。
pub fn today_local(tz_offset_minutes: i32) -> (i32, u32, u32) {
    let epoch_ms = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|elapsed| elapsed.as_millis() as i64)
        .unwrap_or(0);
    let (days, _minute) = local_day_and_minute(epoch_ms, tz_offset_minutes);
    civil_from_days(days)
}

/// `YYYY-MM-DD` → 1970 起的天数；解析失败返回 None。
pub fn day_number(date: &str) -> Option<i64> {
    let (y, m, d) = parse_date(date)?;
    Some(days_from_civil(y, m, d))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn leap_years() {
        assert!(is_leap_year(2024));
        assert!(!is_leap_year(2025));
        assert!(!is_leap_year(1900));
        assert!(is_leap_year(2000));
    }

    #[test]
    fn roundtrip_days_from_civil() {
        for &(y, m, d) in &[
            (1970, 1, 1),
            (2000, 2, 29),
            (2025, 12, 26),
            (2026, 1, 25),
            (2026, 10, 19),
        ] {
            let days = days_from_civil(y, m, d);
            assert_eq!(civil_from_days(days), (y, m, d));
        }
        assert_eq!(days_from_civil(1970, 1, 1), 0);
    }

    #[test]
    fn weekday_is_correct() {
        // 2026-09-28 周一 / 2026-10-19 周一 / 2026-10-24 周六
        assert_eq!(weekday_cn_of("2026-09-28"), "一");
        assert_eq!(weekday_cn_of("2026-10-19"), "一");
        assert_eq!(weekday_cn_of("2026-10-24"), "六");
        assert_eq!(weekday_cn_of("1970-01-01"), "四");
    }

    #[test]
    fn cycle_bounds() {
        assert_eq!(cycle_start(2026, 1), (2025, 12, 26));
        assert_eq!(cycle_end(2026, 1), (2026, 1, 25));
        assert_eq!(cycle_label(2026, 10), "2026-09-26 ~ 2026-10-25");
        assert_eq!(days_in_cycle(2026, 2), 31); // 01-26 ~ 02-25
        assert_eq!(days_in_cycle(2026, 3), 28); // 02-26 ~ 03-25
    }

    #[test]
    fn cycles_between_inclusive() {
        let all = cycles_between((2025, 12), (2026, 10));
        assert_eq!(all.len(), 11);
        assert_eq!(all[0], (2025, 12));
        assert_eq!(all[10], (2026, 10));
    }

    #[test]
    fn hhmm_roundtrip() {
        assert_eq!(parse_hhmm("18:00"), Some(1080));
        assert_eq!(parse_hhmm(" 8:5 "), Some(8 * 60 + 5)); // 宽松解析，两侧空白忽略
        assert_eq!(parse_hhmm("24:00"), None);
        assert_eq!(format_hhmm(1080), "18:00");
        assert_eq!(format_hhmm(1500), "01:00");
    }

    #[test]
    fn cycle_of_date_follows_26th_rule() {
        assert_eq!(cycle_of_date(2026, 10, 19), (2026, 10));
        assert_eq!(cycle_of_date(2026, 10, 25), (2026, 10));
        assert_eq!(cycle_of_date(2026, 10, 26), (2026, 11));
        assert_eq!(cycle_of_date(2025, 12, 26), (2026, 1));
        assert_eq!(cycle_of_date(2026, 1, 5), (2026, 1));
    }

    #[test]
    fn today_local_is_reasonable() {
        let (year, month, day) = today_local(480);
        assert!((2024..=2100).contains(&year), "年：{year}");
        assert!((1..=12).contains(&month), "月：{month}");
        assert!((1..=31).contains(&day), "日：{day}");
    }

    #[test]
    fn epoch_to_local_minute() {
        // 1790553660000 = 2026-09-28T00:01:00Z = 08:01 +08:00
        let (day, minute) = local_day_and_minute(1_790_553_660_000, 480);
        assert_eq!(minute, 8 * 60 + 1);
        assert_eq!(civil_from_days(day), (2026, 9, 28));
    }
}