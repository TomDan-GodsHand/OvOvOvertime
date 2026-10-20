//! OA 接口响应的 serde 模型（设计文档 §8）。
//!
//! 容错原则（§15）：所有字段尽量 `default`，字段缺失/类型漂移不应让整次拉取失败。
//! 特别注意 `sign_datetime` 在样本里是字符串毫秒（`"1790553660000"`），
//! 但设计文档 §4.3.3 记录过它也可能是数字 `0`，因此用自定义反序列化统一成字符串。

use serde::{Deserialize, Deserializer};

/// 网关统一响应：`{"errcode":"0","errmsg":"ok","data":{...}}`。
#[derive(Debug, Default, Clone, Deserialize)]
pub struct AttResponse {
    #[serde(default)]
    pub errcode: String,
    #[serde(default)]
    pub errmsg: String,
    #[serde(default)]
    pub data: Option<AttData>,
}

/// `data` 字段：当前登录人的周期考勤。
#[derive(Debug, Default, Clone, Deserialize)]
pub struct AttData {
    #[serde(rename = "memberName", default)]
    pub member_name: String,
    #[serde(rename = "memberCode", default)]
    pub member_code: String,
    #[serde(rename = "memberId", default)]
    pub member_id: String,
    #[serde(rename = "isAdmin", default)]
    pub is_admin: String,
    #[serde(rename = "attCycStartDate", default)]
    pub cycle_start: String,
    #[serde(rename = "attCycEndDate", default)]
    pub cycle_end: String,
    #[serde(rename = "dateList", default)]
    pub days: Vec<DayRecord>,
}

impl AttData {
    /// 周期标签 `2025-12-26 ~ 2026-01-25`；接口字段异常时返回空串。
    pub fn cycle_label(&self) -> String {
        let start = self.cycle_start.get(0..10).unwrap_or("");
        let end = self.cycle_end.get(0..10).unwrap_or("");
        if start.is_empty() || end.is_empty() {
            String::new()
        } else {
            format!("{start} ~ {end}")
        }
    }

    /// 真实日期行（`date` 缺失的是补位行/末尾汇总行，§4.3.1）。
    pub fn real_days(&self) -> impl Iterator<Item = &DayRecord> {
        self.days.iter().filter(|d| d.date.is_some())
    }
}

/// 一天。
#[derive(Debug, Default, Clone, Deserialize)]
pub struct DayRecord {
    /// `YYYY-MM-DD`；`None` = 补位行/汇总行。
    #[serde(default)]
    pub date: Option<String>,
    /// `"0"` 工作日（含调休上班）/ `"1"` 休息日 —— 判定工作日的**唯一**依据（§4.4）。
    #[serde(rename = "is_holiday", default)]
    pub is_holiday: String,
    /// 班次名，如 `八点半班` / `休` / `休息(国庆节)`。
    #[serde(rename = "team_name", default)]
    pub team_name: String,
    #[serde(rename = "short_name", default)]
    pub short_name: String,
    #[serde(rename = "work_in_num", default)]
    pub work_in_num: String,
    #[serde(default)]
    pub data: Vec<Punch>,
    #[serde(rename = "leaveDatas", default)]
    pub leave_datas: Vec<LeaveItem>,
    #[serde(rename = "overtimeDatas", default)]
    pub overtime_datas: Vec<serde_json::Value>,
    #[serde(rename = "addRecordData", default)]
    pub add_record_data: Vec<serde_json::Value>,
}

impl DayRecord {
    pub fn date_str(&self) -> Option<&str> {
        self.date.as_deref()
    }

    /// `is_holiday == "0"` 才是工作日（调休上班日也是 `"0"`）。
    pub fn is_workday(&self) -> bool {
        self.is_holiday.trim() == "0"
    }
}

/// `data[]` 条目：打卡记录，也可能是请假/出差的占位行。
#[derive(Debug, Default, Clone, Deserialize)]
pub struct Punch {
    /// epoch 毫秒字符串；`""` 表示非打卡记录，`"0"`/0 表示未来占位（§4.3.3）。
    #[serde(rename = "sign_datetime", default, deserialize_with = "de_epoch_string")]
    pub sign_datetime: String,
    /// `"1"` 上班 / `"2"` 下班；缺失 = 非打卡行。
    #[serde(rename = "onoff_state", default)]
    pub onoff_state: String,
    /// 展示状态：`正常` / `公出` / `请假` / `无考勤数据`。
    #[serde(rename = "sign_state_display", default)]
    pub state_display: String,
    #[serde(rename = "work_time_context", default)]
    pub context: String,
}

impl Punch {
    /// 真实打卡的 epoch 毫秒（> 0）；占位/非打卡行返回 None。
    pub fn epoch_ms(&self) -> Option<i64> {
        let s = self.sign_datetime.trim();
        if s.is_empty() {
            return None;
        }
        let ms: i64 = s.parse().ok()?;
        if ms > 0 {
            Some(ms)
        } else {
            None
        }
    }

    /// `"1"` = 上班卡。
    pub fn is_clock_in(&self) -> bool {
        self.onoff_state.trim() == "1"
    }

    /// `"2"` = 下班卡。
    pub fn is_clock_out(&self) -> bool {
        self.onoff_state.trim() == "2"
    }

    /// 解析**文本形式的打卡时间**。
    ///
    /// 部分打卡（实测是休息日的周末加班打卡）没有 `sign_datetime`，
    /// OA 把时间写在 `work_time_context` 里，例如：
    /// - 上班：`"最早打卡:12:18"`
    /// - 下班：`"最晚打卡:19:35"`
    ///
    /// 返回当天的分钟数（`HH:MM` → 分钟）。
    pub fn text_punch_minute(&self) -> Option<i32> {
        const MARKERS: [&str; 4] = ["最早打卡", "最晚打卡", "最早打卡", "最晚打卡"];
        let _ = MARKERS;
        let text = self.context.trim();
        let tail = if let Some(idx) = text.find("最早打卡") {
            &text[idx + "最早打卡".len()..]
        } else if let Some(idx) = text.find("最晚打卡") {
            &text[idx + "最晚打卡".len()..]
        } else {
            return None;
        };
        let tail = tail
            .trim_start_matches([':', '：', ' ', '\t', '=', '，', ','])
            .trim();
        let time = tail
            .split(|c: char| c.is_whitespace() || c == '，' || c == ',')
            .next()?;
        let (hour, minute) = time.split_once(':')?;
        let hour: i32 = hour.trim().parse().ok()?;
        let minute: i32 = minute.trim().parse().ok()?;
        if !(0..=23).contains(&hour) || !(0..=59).contains(&minute) {
            return None;
        }
        Some(hour * 60 + minute)
    }
}

/// `leaveDatas[]` 条目：请假/出差登记。
#[derive(Debug, Default, Clone, Deserialize)]
pub struct LeaveItem {
    /// 请假时段，如 `08:30 - 16:30`。
    #[serde(rename = "work_time", default)]
    pub work_time: String,
    /// `<类型> <小时数>小时`，如 `调休假 7.0小时`（§4.3.4）。
    #[serde(rename = "work_time_context", default)]
    pub context: String,
}

/// `sign_datetime` 可能是字符串毫秒、数字 0 或 `""`，统一成字符串。
fn de_epoch_string<'de, D>(deserializer: D) -> Result<String, D::Error>
where
    D: Deserializer<'de>,
{
    let value = serde_json::Value::deserialize(deserializer)?;
    Ok(match value {
        serde_json::Value::Null => String::new(),
        serde_json::Value::String(s) => s,
        serde_json::Value::Number(n) => n.to_string(),
        other => other.to_string(),
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parse_real_day_from_design_appendix_c() {
        let raw = r#"{
          "date": "2026-09-01", "is_holiday": "0", "team_name": "八点半班", "short_name": "八点半班",
          "work_in_num": "8.0", "check_in_num": "2", "sign_num": "0", "state": "1", "err_state": "0",
          "data": [
            { "onoff_state": "1", "sign_datetime": "1788221100000", "sign_state_display": "正常",
              "work_time": "08:30上班 ", "on_work_state": "1", "work_time_context": "正常  0.5天 08:05:00" },
            { "onoff_state": "2", "sign_datetime": "1788262500000", "sign_state_display": "正常",
              "work_time": "17:30下班 ", "off_work_state": "1", "work_time_context": "正常  0.5天 19:35:00" }
          ],
          "leaveDatas": [], "overtimeDatas": [], "addRecordData": []
        }"#;
        let day: DayRecord = serde_json::from_str(raw).unwrap();
        assert_eq!(day.date_str(), Some("2026-09-01"));
        assert!(day.is_workday());
        assert_eq!(day.data.len(), 2);
        assert_eq!(day.data[0].epoch_ms(), Some(1_788_221_100_000));
        assert!(day.data[0].is_clock_in());
        assert!(day.data[1].is_clock_out());
    }

    #[test]
    fn placeholder_punch_is_ignored() {
        let raw = r#"{"sign_datetime":"0","onoff_state":"1","sign_state_display":"无考勤数据"}"#;
        let p: Punch = serde_json::from_str(raw).unwrap();
        assert_eq!(p.epoch_ms(), None);

        let raw = r#"{"sign_datetime":"","onoff_state":"1","sign_state_display":"请假"}"#;
        let p: Punch = serde_json::from_str(raw).unwrap();
        assert_eq!(p.epoch_ms(), None);
    }

    #[test]
    fn numeric_zero_and_missing_date_are_tolerated() {
        let raw = r#"{"sign_num":"0"}"#;
        let day: DayRecord = serde_json::from_str(raw).unwrap();
        assert!(day.date.is_none());
        assert!(!day.is_workday());
    }

    #[test]
    fn text_punch_minute_is_parsed() {
        let raw = r#"{"onoff_state":"1","work_time_context":"最早打卡:12:18"}"#;
        let p: Punch = serde_json::from_str(raw).unwrap();
        assert_eq!(p.text_punch_minute(), Some(12 * 60 + 18));

        let raw = r#"{"onoff_state":"2","work_time_context":"最晚打卡:19:35"}"#;
        let p: Punch = serde_json::from_str(raw).unwrap();
        assert_eq!(p.text_punch_minute(), Some(19 * 60 + 35));

        // 全角冒号/空格也兼容。
        let raw = r#"{"onoff_state":"2","work_time_context":"最晚打卡： 01:30"}"#;
        let p: Punch = serde_json::from_str(raw).unwrap();
        assert_eq!(p.text_punch_minute(), Some(90));

        // 普通打卡上下文不是这种格式。
        let raw = r#"{"onoff_state":"2","sign_datetime":"1788262500000","work_time_context":"正常  0.5天 19:35:00"}"#;
        let p: Punch = serde_json::from_str(raw).unwrap();
        assert_eq!(p.text_punch_minute(), None);
    }

    #[test]
    fn leave_item_parses() {
        let raw = r#"{"skip":"1","summaryId":"1","work_time":"08:30 - 16:30","work_time_context":"调休假 7.0小时"}"#;
        let lv: LeaveItem = serde_json::from_str(raw).unwrap();
        assert_eq!(lv.context, "调休假 7.0小时");
        assert_eq!(lv.work_time, "08:30 - 16:30");
    }
}