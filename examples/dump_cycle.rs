//! 诊断工具：抓一个考勤周期，按日期打印打卡/请假/是否休息日。
//!
//! 用法（需要先配置好账号密码或 Cookie）：
//! ```powershell
//! cargo run --offline --example dump_cycle -- 2026 2
//! ```

use overtime_tracker::api::OaClient;
use overtime_tracker::config::{Cfg, TZ_OFFSET_MINUTES};
use overtime_tracker::dates;

fn main() {
    let args: Vec<String> = std::env::args().collect();
    let cfg = Cfg::load();

    // scan 模式：扫 2026 年 1~10 月，报告「休息日有打卡」和「加班单/补卡记录」。
    if args.get(1).map(|s| s == "scan").unwrap_or(false) {
        let mut client = OaClient::new(&cfg);
        for month in 1..=10u32 {
            let data = match client.fetch_cycle(2026, month) {
                Ok(data) => data,
                Err(err) => {
                    println!("{month} 月取数失败：{err}");
                    continue;
                }
            };
            for day in data.real_days() {
                let date = day.date_str().unwrap_or("");
                let punches: Vec<String> = day
                    .data
                    .iter()
                    .filter_map(|p| {
                        let ms = p.epoch_ms()?;
                        let (_, minute) = dates::local_day_and_minute(ms, TZ_OFFSET_MINUTES);
                        Some(format!("{}{}", p.onoff_state, dates::format_hhmm(minute)))
                    })
                    .collect();
                let ot = day.overtime_datas.len();
                let add = day.add_record_data.len();
                if (!punches.is_empty() && day.is_holiday.trim() == "1") || ot > 0 || add > 0 {
                    println!(
                        "{} W{} hol={} team={} punches=[{}] overtimeDatas={} addRecord={}",
                        date,
                        dates::weekday_cn_of(date),
                        day.is_holiday,
                        day.team_name,
                        punches.join(" "),
                        ot,
                        add
                    );
                    for item in &day.overtime_datas {
                        println!("    OT单: {item}");
                    }
                }
            }
        }
        return;
    }

    let year: i32 = args.get(1).and_then(|s| s.parse().ok()).unwrap_or(2026);
    let month: u32 = args.get(2).and_then(|s| s.parse().ok()).unwrap_or(1);
    let mut client = OaClient::new(&cfg);
    let data = client.fetch_cycle(year, month).expect("取数失败");
    println!(
        "member={} cycle={} ~ {}",
        data.member_name, data.cycle_start, data.cycle_end
    );

    // 用默认规则算一遍，打印汇总与有加班/请假的明细。
    let (ty, tm, td) = dates::today_local(TZ_OFFSET_MINUTES);
    let today = format!("{ty:04}-{tm:02}-{td:02}");
    let ctx = overtime_tracker::rules::ComputeCtx::new(&today);
    let computed = overtime_tracker::rules::compute_days(&data.cycle_label(), &data.days, &ctx);
    let summary = overtime_tracker::rules::summarize(&computed);
    println!(
        "summary: 工作日={:.1} 休息日={:.1} 合计={:.1} 请假={:.1} 扣除后={:.1} 加班天数={}",
        summary.workday_ot,
        summary.restday_ot,
        summary.total_ot,
        summary.total_leave,
        summary.net_ot,
        summary.ot_days
    );
    for d in computed.iter().filter(|d| d.ot_hours > 0.0 || d.leave_hours > 0.0) {
        println!(
            "  {} {} 上班={} 下班={} 加班={:.1} 请假={:.1}({:?}) 备注={}",
            d.date,
            d.day_kind.label(),
            d.clock_in.as_deref().unwrap_or("—"),
            d.clock_out.as_deref().unwrap_or("—"),
            d.ot_hours,
            d.leave_hours,
            d.leave_types,
            d.note
        );
    }

    for day in data.real_days() {
        let date = day.date_str().unwrap_or("");
        let punches: Vec<String> = day
            .data
            .iter()
            .filter_map(|p| {
                let ms = p.epoch_ms()?;
                let (_, minute) = dates::local_day_and_minute(ms, TZ_OFFSET_MINUTES);
                Some(format!("{}{}", p.onoff_state, dates::format_hhmm(minute)))
            })
            .collect();
        if punches.is_empty() {
            continue;
        }
        let leave: Vec<String> = day
            .leave_datas
            .iter()
            .map(|l| l.context.clone())
            .collect();
        println!(
            "{} W{} hol={} team={} punches=[{}] leave=[{}]",
            date,
            dates::weekday_cn_of(date),
            day.is_holiday,
            day.team_name,
            punches.join(" "),
            leave.join(" | ")
        );
    }
}