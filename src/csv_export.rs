//! CSV 导出（设计文档 §11）。
//!
//! 约定：
//! - 编码 UTF-8 with BOM（Excel 直接双击不乱码）；
//! - 逗号分隔、CRLF 换行，字段按 RFC 4180 转义（含逗号/引号/换行时用双引号包住，内部引号双写）；
//! - 输出「明细」「汇总」两个文件，文件名取明细首末日期（明细为空时回退到区间标签，再回退到今天）；
//! - 本模块不做任何口径计算：detail 与 ranges 由调用方用 rules 算好后传入。

use std::path::{Path, PathBuf};

use anyhow::Context;

use crate::dates;
use crate::rules::{DayOvertime, Summary};

/// 导出结果的两个文件路径。
#[derive(Debug, Clone)]
pub struct ExportPaths {
    pub detail: PathBuf,
    pub summary: PathBuf,
}

/// UTF-8 BOM（U+FEFF，UTF-8 编码为 EF BB BF）。
const BOM: char = '\u{feff}';

/// RFC 4180 规定的行结束符。
const CRLF: &str = "\r\n";

/// 明细表头：12 列（不再输出「考勤周期」——直接看日期）。
const DETAIL_HEADER: [&str; 12] = [
    "日期",
    "星期",
    "日期类型",
    "班次",
    "上班打卡",
    "下班打卡",
    "在岗时长(h)",
    "休息扣除(h)",
    "加班时长(h)",
    "请假时长(h)",
    "请假类型",
    "备注",
];

/// 汇总表头：8 列，顺序固定（§11）。
const SUMMARY_HEADER: [&str; 8] = [
    "考勤周期",
    "工作日加班(h)",
    "休息日加班(h)",
    "加班合计(h)",
    "请假合计(h)",
    "扣除请假后(h)",
    "加班天数",
    "最晚下班",
];

/// 导出明细与汇总 CSV。
///
/// - dir：输出目录，不存在时自动创建；
/// - detail：全部日期的加班明细（按调用方给定顺序输出）；
/// - ranges：按考勤周期分组的汇总（rules::summarize_by_cycle 的结果），每个周期一行。
pub fn export(
    dir: &std::path::Path,
    detail: &[DayOvertime],
    ranges: &[(String, Summary)],
) -> anyhow::Result<ExportPaths> {
    let detail_path = dir.join(suggest_file_name(detail, ranges));
    export_to(&detail_path, detail, ranges)
}

/// 建议的明细文件名（不含目录），如 `加班明细_2026-09-26_2026-10-25.csv`。
pub fn suggest_file_name(detail: &[DayOvertime], ranges: &[(String, Summary)]) -> String {
    let (start, end) = file_date_range(detail, ranges);
    format!("加班明细_{start}_{end}.csv")
}

/// 导出到用户选择的明细文件路径；汇总文件写在同一目录。
pub fn export_to(
    detail_path: &std::path::Path,
    detail: &[DayOvertime],
    ranges: &[(String, Summary)],
) -> anyhow::Result<ExportPaths> {
    if let Some(parent) = detail_path.parent() {
        std::fs::create_dir_all(parent)
            .with_context(|| format!("创建输出目录失败：{}", parent.display()))?;
    }
    let summary_path = summary_sibling(detail_path);

    write_csv(detail_path, &render_detail(detail))?;
    write_csv(&summary_path, &render_summary(ranges))?;

    Ok(ExportPaths {
        detail: detail_path.to_path_buf(),
        summary: summary_path,
    })
}

/// 由明细文件路径推导汇总文件路径（同目录，`加班明细` → `加班汇总`）。
fn summary_sibling(detail_path: &std::path::Path) -> PathBuf {
    let parent = detail_path.parent().unwrap_or_else(|| std::path::Path::new("."));
    let stem = detail_path
        .file_stem()
        .map(|s| s.to_string_lossy().to_string())
        .unwrap_or_default();
    let name = if stem.contains("加班明细") {
        stem.replace("加班明细", "加班汇总")
    } else {
        format!("加班汇总_{stem}")
    };
    parent.join(format!("{name}.csv"))
}

/// 写一个 CSV 文件（内容里已含 BOM 与 CRLF）。
fn write_csv(path: &Path, content: &str) -> anyhow::Result<()> {
    std::fs::write(path, content.as_bytes())
        .with_context(|| format!("写入 CSV 失败：{}", path.display()))
}

/// 明细文件内容：BOM + 表头 + 每天一行。
fn render_detail(detail: &[DayOvertime]) -> String {
    let mut out = String::from(BOM);
    push_row(&mut out, &DETAIL_HEADER);

    for d in detail {
        let row = [
            d.date.clone(),
            d.weekday.clone(),
            d.day_kind.label().to_string(),
            d.shift.clone(),
            d.clock_in.clone().unwrap_or_default(),
            d.clock_out.clone().unwrap_or_default(),
            minutes_to_hours2(d.span_min),
            minutes_to_hours2(d.deduct_min),
            hours1(d.ot_hours),
            hours1(d.leave_hours),
            d.leave_types.join("/"),
            d.note.clone(),
        ];
        push_row(&mut out, &row);
    }

    out
}

/// 汇总文件内容：BOM + 表头 + 每个考勤周期一行。
///
/// 这里只做展示，不重算规则（ranges 是调用方按 rules::summarize_by_cycle 生成的）。
fn render_summary(ranges: &[(String, Summary)]) -> String {
    let mut out = String::from(BOM);
    push_row(&mut out, &SUMMARY_HEADER);

    for (cycle, s) in ranges {
        let row = [
            cycle.clone(),
            hours1(s.workday_ot),
            hours1(s.restday_ot),
            hours1(s.total_ot),
            hours1(s.total_leave),
            hours1(s.net_ot),
            s.ot_days.to_string(),
            s.latest_off.clone().unwrap_or_default(),
        ];
        push_row(&mut out, &row);
    }

    out
}

/// 追加一整行（含 CRLF）。
fn push_row<S: AsRef<str>>(out: &mut String, fields: &[S]) {
    for (i, field) in fields.iter().enumerate() {
        if i > 0 {
            out.push(',');
        }
        push_field(out, field.as_ref());
    }
    out.push_str(CRLF);
}

/// 追加一个字段：含逗号、双引号、换行（CR/LF）时按 RFC 4180 用双引号包裹，内部引号双写。
fn push_field(out: &mut String, raw: &str) {
    let need_quote = raw.chars().any(|c| matches!(c, ',' | '"' | '\n' | '\r'));
    if !need_quote {
        out.push_str(raw);
        return;
    }
    out.push('"');
    for c in raw.chars() {
        if c == '"' {
            out.push('"');
        }
        out.push(c);
    }
    out.push('"');
}

/// 小时数保留 1 位小数（加班/请假/汇总）。
fn hours1(v: f64) -> String {
    format!("{v:.1}")
}

/// 分钟 → 小时数，保留 2 位小数（在岗时长/休息扣除）。
fn minutes_to_hours2(min: i32) -> String {
    format!("{:.2}", min as f64 / 60.0)
}

/// 计算文件名里的起止日期 (起, 止)。
///
/// 优先级：明细首末日期 → 区间标签首尾日期 → 今天。
fn file_date_range(detail: &[DayOvertime], ranges: &[(String, Summary)]) -> (String, String) {
    // 明细顺序由调用方决定（界面按日期倒序显示），所以取最小/最大日期而不是首尾元素。
    let mut dates: Vec<String> = detail
        .iter()
        .filter_map(|item| normalize_date(&item.date))
        .collect();
    if !dates.is_empty() {
        dates.sort();
        let start = dates.first().cloned().unwrap_or_default();
        let end = dates.last().cloned().unwrap_or_default();
        return (start, end);
    }

    // 明细为空（或日期异常）时，从「2026-09-26 ~ 2026-10-25」形式的标签里取首尾日期。
    let start = ranges
        .iter()
        .find_map(|(label, _)| label_dates(label).map(|(s, _)| s));
    let end = ranges
        .iter()
        .rev()
        .find_map(|(label, _)| label_dates(label).map(|(_, e)| e));
    if let (Some(start), Some(end)) = (start, end) {
        return (start, end);
    }

    let today = today_ymd();
    (today.clone(), today)
}

/// 解析周期标签 YYYY-MM-DD ~ YYYY-MM-DD 的两端日期。
fn label_dates(label: &str) -> Option<(String, String)> {
    let (left, right) = label.split_once('~')?;
    Some((normalize_date(left)?, normalize_date(right)?))
}

/// 校验并规范化成 YYYY-MM-DD；不是合法日期返回 None。
fn normalize_date(raw: &str) -> Option<String> {
    let (year, month, day) = dates::parse_date(raw.trim())?;
    Some(format!("{year:04}-{month:02}-{day:02}"))
}

/// 今天（按 UTC+8 本地日，YYYY-MM-DD），仅作为空数据的兜底文件名。
///
/// 导出接口不接收时区参数；本工具面向中国 OA（默认 tz_offset_minutes = 480），
/// 所以按固定 +08:00 计算。
fn today_ymd() -> String {
    let secs = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_secs() as i64)
        .unwrap_or(0);
    let days = (secs + 8 * 3600).div_euclid(86_400);
    let (year, month, day) = dates::civil_from_days(days);
    format!("{year:04}-{month:02}-{day:02}")
}