//! CSV 导出集成测试（设计文档 §11 / §14.1）。
//!
//! 覆盖：BOM、CRLF、表头、列数、RFC 4180 转义、数字格式、文件名、目录自动创建、
//! 空明细不 panic。全部用例使用 std::env::temp_dir() 下带唯一后缀的目录，结束后清理。

use std::fs;
use std::path::{Path, PathBuf};
use std::time::{SystemTime, UNIX_EPOCH};

use overtime_tracker::csv_export::export;
use overtime_tracker::rules::{DayKind, DayOvertime, Summary};

/// 测试用考勤周期标签。
const CYCLE: &str = "2026-09-26 ~ 2026-10-25";

/// UTF-8 BOM 的三个字节。
const BOM_BYTES: [u8; 3] = [0xEF, 0xBB, 0xBF];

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

/// 每个用例独占的临时目录（进程 id + 纳秒 + 标签，避免并行测试互相踩）。
///
/// 优先使用 `std::env::temp_dir()`；少数受限环境（例如 Windows 沙箱）会拒绝工具
/// 子进程写工作区外的目录，此时回退到 Cargo 为集成测试准备的 `target/tmp`
/// （`CARGO_TARGET_TMPDIR`），保证 `cargo test --offline` 在受限环境也能跑通。
fn temp_dir(tag: &str) -> PathBuf {
    let nanos = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_nanos())
        .unwrap_or(0);
    let name = format!("overtime_csv_{}_{}_{}", std::process::id(), nanos, tag);

    let preferred = std::env::temp_dir().join(&name);
    if fs::create_dir_all(&preferred).is_ok() {
        return preferred;
    }

    let fallback = PathBuf::from(env!("CARGO_TARGET_TMPDIR")).join(&name);
    fs::create_dir_all(&fallback).expect("无法创建测试临时目录");
    fallback
}

fn cleanup(dir: &Path) {
    let _ = fs::remove_dir_all(dir);
}

/// 按 UTF-8 读回测试文件。
fn read_text(path: &Path) -> String {
    let bytes = fs::read(path).expect("读取 CSV 失败");
    String::from_utf8(bytes).expect("CSV 不是合法 UTF-8")
}

/// 断言并剥掉开头的 BOM，返回正文。
fn strip_bom(text: &str) -> &str {
    text.strip_prefix('\u{feff}').expect("CSV 缺少 UTF-8 BOM")
}

/// 极简 RFC 4180 解析器：支持双引号包裹、字段内逗号/引号/换行、CRLF 行结束。
///
/// 用于断言导出的转义可被标准方式还原，而不是只比对字符串。
fn parse_csv(text: &str) -> Vec<Vec<String>> {
    let body = strip_bom(text);
    let mut rows: Vec<Vec<String>> = Vec::new();
    let mut row: Vec<String> = Vec::new();
    let mut field = String::new();
    let mut chars = body.chars().peekable();
    let mut in_quotes = false;

    while let Some(c) = chars.next() {
        if in_quotes {
            if c == '"' {
                if chars.peek() == Some(&'"') {
                    chars.next();
                    field.push('"');
                } else {
                    in_quotes = false;
                }
            } else {
                field.push(c);
            }
        } else if c == '"' {
            in_quotes = true;
        } else if c == ',' {
            row.push(std::mem::take(&mut field));
        } else if c == '\r' && chars.peek() == Some(&'\n') {
            chars.next();
            row.push(std::mem::take(&mut field));
            rows.push(std::mem::take(&mut row));
        } else if c == '\n' {
            row.push(std::mem::take(&mut field));
            rows.push(std::mem::take(&mut row));
        } else {
            field.push(c);
        }
    }

    if !field.is_empty() || !row.is_empty() {
        row.push(field);
        rows.push(row);
    }
    rows
}

/// 构造一条工作日明细（其余字段走 Default）。
fn workday(
    date: &str,
    weekday: &str,
    in_time: &str,
    out_time: &str,
    span_min: i32,
    ot_hours: f64,
) -> DayOvertime {
    DayOvertime {
        cycle: CYCLE.to_string(),
        date: date.to_string(),
        weekday: weekday.to_string(),
        day_kind: DayKind::Workday,
        shift: "八点半班".to_string(),
        clock_in: Some(in_time.to_string()),
        clock_out: Some(out_time.to_string()),
        span_min,
        deduct_min: 0,
        ot_hours,
        has_punch: true,
        ..Default::default()
    }
}

#[test]
fn exports_detail_and_summary_with_bom_header_and_filename() {
    let root = temp_dir("basic");
    let out_dir = root.join("out").join("nested");

    let mut rest = workday("2026-10-17", "六", "09:00", "19:00", 600, 8.5);
    rest.day_kind = DayKind::Restday;
    rest.deduct_min = 90;
    rest.leave_hours = 7.0;
    rest.leave_types = vec!["调休假".to_string()];

    let detail = vec![
        workday("2026-09-01", "二", "08:05", "19:35", 690, 1.5),
        workday("2026-10-16", "五", "08:13", "18:40", 627, 0.5),
        rest,
    ];
    let ranges = vec![(
        CYCLE.to_string(),
        Summary {
            workday_ot: 2.0,
            restday_ot: 8.5,
            total_ot: 10.5,
            total_leave: 7.0,
            net_ot: 3.5,
            ot_days: 3,
            latest_off: Some("19:35".to_string()),
        },
    )];

    let paths = export(&out_dir, &detail, &ranges).expect("导出失败");

    // 文件名取明细首末日期（2026-09-01 / 2026-10-17）。
    assert_eq!(
        paths.detail,
        out_dir.join("加班明细_2026-09-01_2026-10-17.csv")
    );
    assert_eq!(
        paths.summary,
        out_dir.join("加班汇总_2026-09-01_2026-10-17.csv")
    );
    assert!(paths.detail.is_file());
    assert!(paths.summary.is_file());

    // BOM 三字节。
    let bytes = fs::read(&paths.detail).expect("读取明细失败");
    assert_eq!(&bytes[0..3], &BOM_BYTES, "明细文件缺少 UTF-8 BOM");
    let text = String::from_utf8(bytes).expect("明细不是合法 UTF-8");
    let body = strip_bom(&text);

    // CRLF：本用例数据不含字段内换行，去掉 CRLF 后不应再有裸 CR/LF。
    assert!(body.ends_with("\r\n"), "文件应以 CRLF 结尾");
    let no_crlf = body.replace("\r\n", "");
    assert!(!no_crlf.contains('\n'), "存在裸 LF，换行不是 CRLF");
    assert!(!no_crlf.contains('\r'), "存在裸 CR，换行不是 CRLF");

    let rows = parse_csv(&text);
    assert_eq!(rows.len(), 4, "表头 + 3 天");
    assert_eq!(rows[0], DETAIL_HEADER);
    for row in &rows {
        assert_eq!(row.len(), 12, "明细每行必须 12 列");
    }

    // 第一行：工作日 11.50h 在岗（690 分钟）、无休息扣除、加班 1.5、请假 0.0。
    assert_eq!(
        rows[1],
        vec![
            "2026-09-01",
            "二",
            "工作日",
            "八点半班",
            "08:05",
            "19:35",
            "11.50",
            "0.00",
            "1.5",
            "0.0",
            "",
            "",
        ]
    );

    // 第二行：627 分钟 → 10.45。
    assert_eq!(rows[2][6], "10.45");
    assert_eq!(rows[2][7], "0.00");
    assert_eq!(rows[2][8], "0.5");

    // 第三行：休息日 10.00h 在岗、扣 1.50h、加班 8.5、请假 7.0、请假类型。
    assert_eq!(rows[3][2], "休息日");
    assert_eq!(rows[3][6], "10.00");
    assert_eq!(rows[3][7], "1.50");
    assert_eq!(rows[3][8], "8.5");
    assert_eq!(rows[3][9], "7.0");
    assert_eq!(rows[3][10], "调休假");

    let summary_text = read_text(&paths.summary);
    assert_eq!(&fs::read(&paths.summary).unwrap()[0..3], &BOM_BYTES);
    let srows = parse_csv(&summary_text);
    assert_eq!(srows.len(), 2, "表头 + 1 个周期");
    assert_eq!(srows[0], SUMMARY_HEADER);
    assert_eq!(srows[1], vec![CYCLE, "2.0", "8.5", "10.5", "7.0", "3.5", "3", "19:35"]);

    cleanup(&root);
}

#[test]
fn escapes_rfc4180_special_characters() {
    let root = temp_dir("escape");
    let out_dir = root.join("out");

    let mut row = workday("2026-09-01", "二", "08:05", "19:35", 690, 1.5);
    row.shift = "八点半\"班\"".to_string();
    row.note = "逗号,引号\"和换行\n第二行".to_string();
    row.leave_types = vec!["调休假".to_string(), "年假".to_string()];

    let paths = export(
        &out_dir,
        &[row],
        &[(CYCLE.to_string(), Summary::default())],
    )
    .expect("导出失败");

    let text = read_text(&paths.detail);

    // 含逗号的字段被双引号包住。
    assert!(
        text.contains("\"逗号,引号"),
        "含逗号的字段没有按 RFC 4180 加引号"
    );
    // 内部双引号双写：八点半"班" → 八点半""班""
    assert!(
        text.contains("\"\"班\"\"\""),
        "字段内部双引号没有双写"
    );
    // 含换行的字段被引号包住，换行原样保留在字段内。
    assert!(
        text.contains("逗号,引号\"\"和换行\n第二行"),
        "含换行的字段转义不正确"
    );

    // 用标准解析器还原，值必须与构造的完全一致。
    let rows = parse_csv(&text);
    assert_eq!(rows.len(), 2, "表头 + 1 天");
    assert_eq!(rows[1].len(), 12);
    assert_eq!(rows[1][0], "2026-09-01");
    assert_eq!(rows[1][3], "八点半\"班\"");
    assert_eq!(rows[1][10], "调休假/年假");
    assert_eq!(rows[1][11], "逗号,引号\"和换行\n第二行");

    cleanup(&root);
}

#[test]
fn numbers_have_required_precision() {
    let root = temp_dir("numbers");
    let out_dir = root.join("out");

    let mut rest = workday("2026-10-17", "六", "09:00", "19:00", 600, 8.5);
    rest.day_kind = DayKind::Restday;
    rest.deduct_min = 90;
    rest.leave_hours = 7.0;

    let detail = vec![
        workday("2026-09-01", "二", "08:05", "19:35", 627, 0.5),
        workday("2026-09-02", "三", "", "", 0, 7.0),
        rest,
    ];
    let ranges = vec![(
        CYCLE.to_string(),
        Summary {
            workday_ot: 16.5,
            restday_ot: 0.0,
            total_ot: 16.5,
            total_leave: 7.0,
            net_ot: 9.5,
            ot_days: 12,
            latest_off: None,
        },
    )];

    let paths = export(&out_dir, &detail, &ranges).expect("导出失败");
    let rows = parse_csv(&read_text(&paths.detail));

    // 在岗/休息扣除 2 位小数；加班/请假 1 位小数。
    assert_eq!(rows[1][6], "10.45");
    assert_eq!(rows[1][7], "0.00");
    assert_eq!(rows[1][8], "0.5");
    assert_eq!(rows[1][9], "0.0");
    assert_eq!(rows[2][6], "0.00");
    assert_eq!(rows[2][7], "0.00");
    assert_eq!(rows[2][8], "7.0");
    assert_eq!(rows[3][6], "10.00");
    assert_eq!(rows[3][7], "1.50");

    let srows = parse_csv(&read_text(&paths.summary));
    assert_eq!(srows.len(), 2);
    assert_eq!(srows[1].len(), 8, "汇总每行必须 8 列");
    assert_eq!(srows[1][1], "16.5");
    assert_eq!(srows[1][2], "0.0");
    assert_eq!(srows[1][3], "16.5");
    assert_eq!(srows[1][4], "7.0");
    assert_eq!(srows[1][5], "9.5");
    assert_eq!(srows[1][6], "12");
    // 最晚下班为空时留空（不是 "None"）。
    assert_eq!(srows[1][7], "");

    cleanup(&root);
}

#[test]
fn creates_missing_output_directory() {
    let root = temp_dir("mkdir");
    let out_dir = root.join("a").join("b").join("c");
    assert!(!out_dir.exists(), "前置条件：目录不应存在");

    let paths = export(
        &out_dir,
        &[workday("2026-09-01", "二", "08:05", "19:35", 690, 1.5)],
        &[(CYCLE.to_string(), Summary::default())],
    )
    .expect("导出失败");

    assert!(out_dir.is_dir(), "输出目录应被自动创建");
    assert!(paths.detail.is_file());
    assert!(paths.summary.is_file());

    cleanup(&root);
}

#[test]
fn empty_detail_falls_back_to_range_label_dates() {
    let root = temp_dir("fallback");
    let out_dir = root.join("out");

    let ranges = vec![
        (
            "2025-12-26 ~ 2026-01-25".to_string(),
            Summary::default(),
        ),
        (
            "2026-09-26 ~ 2026-10-25".to_string(),
            Summary {
                total_ot: 7.5,
                ..Default::default()
            },
        ),
    ];

    let paths = export(&out_dir, &[], &ranges).expect("空明细导出不应报错");
    assert_eq!(
        paths.detail.file_name().unwrap().to_str().unwrap(),
        "加班明细_2025-12-26_2026-10-25.csv"
    );
    assert_eq!(
        paths.summary.file_name().unwrap().to_str().unwrap(),
        "加班汇总_2025-12-26_2026-10-25.csv"
    );

    // 明细只有表头，不 panic。
    let rows = parse_csv(&read_text(&paths.detail));
    assert_eq!(rows.len(), 1);
    assert_eq!(rows[0], DETAIL_HEADER);

    // 汇总仍按每个周期一行输出。
    let srows = parse_csv(&read_text(&paths.summary));
    assert_eq!(srows.len(), 3);
    assert_eq!(srows[1][0], "2025-12-26 ~ 2026-01-25");
    assert_eq!(srows[2][0], "2026-09-26 ~ 2026-10-25");
    assert_eq!(srows[2][3], "7.5");

    cleanup(&root);
}

#[test]
fn empty_detail_and_ranges_uses_today_without_panic() {
    let root = temp_dir("today");
    let out_dir = root.join("out");

    let paths = export(&out_dir, &[], &[]).expect("全部为空也不应报错");
    assert!(paths.detail.is_file());
    assert!(paths.summary.is_file());

    // 文件名兜底为今天，起止相同、形如 YYYY-MM-DD。
    let detail_name = paths.detail.file_name().unwrap().to_str().unwrap();
    assert!(detail_name.starts_with("加班明细_"));
    assert!(detail_name.ends_with(".csv"));
    let middle = detail_name
        .trim_start_matches("加班明细_")
        .trim_end_matches(".csv");
    let parts: Vec<&str> = middle.split('_').collect();
    assert_eq!(parts.len(), 2, "文件名应为 加班明细_起_止.csv：{detail_name}");
    assert_eq!(parts[0], parts[1], "空数据时起止都取今天");
    assert_eq!(parts[0].len(), 10, "日期应为 YYYY-MM-DD");
    assert_eq!(
        paths.summary.file_name().unwrap().to_str().unwrap(),
        format!("加班汇总_{}_{}.csv", parts[0], parts[1])
    );

    assert_eq!(parse_csv(&read_text(&paths.detail)).len(), 1);
    assert_eq!(parse_csv(&read_text(&paths.summary)).len(), 1);

    cleanup(&root);
}

#[test]
fn cross_night_row_keeps_clock_and_note() {
    let root = temp_dir("cross");
    let out_dir = root.join("out");

    let mut d = workday("2026-09-01", "二", "08:30", "01:30", 1020, 7.5);
    d.note = "跨夜".to_string();
    d.cross_night = true;

    let paths = export(&out_dir, &[d], &[(CYCLE.to_string(), Summary::default())])
        .expect("导出失败");
    let rows = parse_csv(&read_text(&paths.detail));
    assert_eq!(rows[1][4], "08:30");
    assert_eq!(rows[1][5], "01:30");
    assert_eq!(rows[1][6], "17.00");
    assert_eq!(rows[1][7], "0.00");
    assert_eq!(rows[1][8], "7.5");
    assert_eq!(rows[1][11], "跨夜");

    cleanup(&root);
}