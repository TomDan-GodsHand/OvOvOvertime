//! 端到端流水线测试（不含网络与界面）：
//! 真实 fixture → 规则引擎 → 汇总 → CSV 导出 → 校验文件内容。

use std::path::PathBuf;

use overtime_tracker::csv_export;
use overtime_tracker::model::AttResponse;
use overtime_tracker::rules::{compute_days, summarize, summarize_by_cycle, ComputeCtx, DayOvertime, Summary};

const FIXTURE_DIR: &str = concat!(env!("CARGO_MANIFEST_DIR"), "/tests/fixtures");
const TODAY: &str = "2026-10-19";
const FILES: [&str; 10] = [
    "2026-01.json",
    "2026-02.json",
    "2026-03.json",
    "2026-04.json",
    "2026-05.json",
    "2026-06.json",
    "2026-07.json",
    "2026-08.json",
    "2026-09.json",
    "2026-10.json",
];

fn temp_dir(tag: &str) -> PathBuf {
    let base = option_env!("CARGO_TARGET_TMPDIR")
        .map(PathBuf::from)
        .unwrap_or_else(|| PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("target").join("tmp"));
    let unique = format!(
        "overtime-pipeline-{tag}-{}-{}",
        std::process::id(),
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|d| d.as_nanos())
            .unwrap_or(0)
    );
    base.join(unique)
}

fn load_all() -> Vec<DayOvertime> {
    let mut all = Vec::new();
    for file in FILES {
        let path = format!("{FIXTURE_DIR}/{file}");
        let text = std::fs::read_to_string(&path).unwrap();
        let resp: AttResponse = serde_json::from_str(&text).unwrap();
        let data = resp.data.expect("fixture 缺少 data");
        let ctx = ComputeCtx::new(TODAY);
        let mut days = compute_days(&data.cycle_label(), &data.days, &ctx);
        all.append(&mut days);
    }
    all.sort_by(|a, b| b.date.cmp(&a.date));
    all
}

#[test]
fn fixtures_to_csv_export_pipeline() {
    let days = load_all();
    assert_eq!(days.len(), 304, "10 个周期合计应有 304 个真实日期行");

    let overall: Summary = summarize(&days);
    // 休息日按真实时长：2026-01-31（周六）12:18–19:35 扣午休/晚饭后 6.0h。
    assert!((overall.total_ot - 160.0).abs() < 1e-9);
    assert!((overall.total_leave - 31.0).abs() < 1e-9);
    assert!((overall.net_ot - 129.0).abs() < 1e-9);

    let mut by_cycle = summarize_by_cycle(&days);
    by_cycle.sort_by(|a, b| a.0.cmp(&b.0));
    assert_eq!(by_cycle.len(), 10);

    let dir = temp_dir("csv");
    let paths = csv_export::export(dir.as_path(), &days, &by_cycle).expect("导出失败");

    let detail_name = paths.detail.file_name().unwrap().to_string_lossy().to_string();
    let summary_name = paths.summary.file_name().unwrap().to_string_lossy().to_string();
    assert!(detail_name.starts_with("加班明细_2025-12-26_2026-10-25"), "实际：{detail_name}");
    assert!(summary_name.starts_with("加班汇总_2025-12-26_2026-10-25"), "实际：{summary_name}");

    let detail_bytes = std::fs::read(&paths.detail).unwrap();
    assert_eq!(&detail_bytes[0..3], &[0xEF, 0xBB, 0xBF], "明细缺少 UTF-8 BOM");
    let summary_bytes = std::fs::read(&paths.summary).unwrap();
    assert_eq!(&summary_bytes[0..3], &[0xEF, 0xBB, 0xBF], "汇总缺少 UTF-8 BOM");

    let detail_csv = String::from_utf8(detail_bytes[3..].to_vec()).unwrap();
    let summary_csv = String::from_utf8(summary_bytes[3..].to_vec()).unwrap();

    assert_eq!(detail_csv.lines().count(), 1 + days.len());
    assert!(detail_csv.starts_with("日期,星期,日期类型,班次,上班打卡,下班打卡,在岗时长(h),休息扣除(h)"));
    assert!(detail_csv.contains("2026-09-01,二,工作日"));
    // 休息日文本打卡行：12:18 / 19:35，在岗 7.28h，扣 1.20h，加班 6.0h。
    assert!(detail_csv.contains("2026-01-31,六,休息日,休,12:18,19:35,7.28,1.20,6.0"));

    assert_eq!(summary_csv.lines().count(), 1 + 10);
    let first_line = summary_csv.lines().nth(1).unwrap();
    assert!(
        first_line.starts_with("2025-12-26 ~ 2026-01-25,13.0,0.0,13.0,0.0,13.0"),
        "第一行：{first_line}"
    );
    // 2 月周期：加班 18.0（工作日 12 + 休息日 6）、可扣减请假 16.0、扣除后 2.0。
    assert!(
        summary_csv.contains("2026-01-26 ~ 2026-02-25,12.0,6.0,18.0,16.0,2.0,10"),
        "缺少 2 月周期行"
    );
    assert!(
        summary_csv.contains("2026-07-26 ~ 2026-08-25,16.5,0.0,16.5,7.0,9.5,11"),
        "缺少 8 月周期行"
    );
    let last_line = summary_csv.lines().last().unwrap();
    assert!(
        last_line.starts_with("2026-09-26 ~ 2026-10-25,7.5,0.0,7.5,0.0,7.5,6"),
        "最后一行：{last_line}"
    );

    let _ = std::fs::remove_dir_all(&dir);
}
