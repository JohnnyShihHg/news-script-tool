//! 台北時間／播出日計算、決策紀錄與本地 JSON 寫入／淘汰。

use super::types::{SearchShow, ShowSnapshot};
use news_script_core::inews;
use news_script_core::rundown::RundownDay;
use news_script_core::search::SearchDay;
use std::io::Write;

/// 紀錄保留天數。
pub const LOG_KEEP_DAYS: i64 = 14;
/// `rundown\YYYYMMDD.json` 保留天數。
pub const RUNDOWN_KEEP_DAYS: i64 = 30;

/// 播出日的 (今天 MMDD, 前一天 MMDD)。`day_start`（`02:00`）之前還算前一天；格式錯當 00:00。
pub fn broadcast_days(now: chrono::NaiveDateTime, day_start: &str) -> (String, String) {
    let today = broadcast_date(now, day_start);
    let previous = today.pred_opt().unwrap_or(today);
    (
        today.format("%m%d").to_string(),
        previous.format("%m%d").to_string(),
    )
}

pub fn taipei_now() -> chrono::NaiveDateTime {
    chrono::Utc::now()
        .with_timezone(&chrono::FixedOffset::east_opt(8 * 3600).unwrap())
        .naive_local()
}

fn taipei_stamp() -> (String, String) {
    let now = taipei_now();
    (
        now.format("%Y%m%d").to_string(),
        now.format("%Y-%m-%d %H:%M:%S").to_string(),
    )
}

/// 附加一行到 `dir/inews-YYYYMMDD.log`，並淘汰超過 14 天的紀錄（失敗不擋匯入）。
pub fn append_log(dir: &std::path::Path, line: &str) {
    let (day, stamp) = taipei_stamp();
    if std::fs::create_dir_all(dir).is_err() {
        return;
    }
    let path = dir.join(format!("inews-{day}.log"));
    if let Ok(mut f) = std::fs::OpenOptions::new()
        .create(true)
        .append(true)
        .open(&path)
    {
        let _ = writeln!(f, "{stamp} {line}");
    }
    prune_logs(dir, &day);
}

fn prune_expired(
    dir: &std::path::Path,
    today: chrono::NaiveDate,
    keep_days: i64,
    is_dir: bool,
    extract_date: impl Fn(&str) -> Option<&str>,
) {
    let Ok(entries) = std::fs::read_dir(dir) else {
        return;
    };
    for entry in entries.flatten() {
        let name = entry.file_name().to_string_lossy().to_string();
        let Some(date_str) = extract_date(&name) else {
            continue;
        };
        if let Ok(d) = chrono::NaiveDate::parse_from_str(date_str, "%Y%m%d") {
            if (today - d).num_days() >= keep_days {
                let _ = if is_dir {
                    std::fs::remove_dir_all(entry.path())
                } else {
                    std::fs::remove_file(entry.path())
                };
            }
        }
    }
}

/// 刪掉超過 14 天的 `inews-YYYYMMDD.log` 與 `anomaly-YYYYMMDD-HHMMSS.json`。
pub(super) fn prune_logs(dir: &std::path::Path, today: &str) {
    let Ok(today) = chrono::NaiveDate::parse_from_str(today, "%Y%m%d") else {
        return;
    };
    prune_expired(dir, today, LOG_KEEP_DAYS, false, |name| {
        name.strip_prefix("inews-")
            .and_then(|n| n.strip_suffix(".log"))
            .or_else(|| {
                name.strip_prefix("anomaly-")
                    .and_then(|n| n.strip_suffix(".json"))
                    .and_then(|n| n.get(..8))
            })
    });
}

/// 播出日分界（`02:00`）；格式錯當 00:00。
pub(crate) fn day_offset(day_start: &str) -> chrono::Duration {
    chrono::NaiveTime::parse_from_str(day_start.trim(), "%H:%M")
        .map(|t| t.signed_duration_since(chrono::NaiveTime::MIN))
        .unwrap_or_default()
}

/// 現在屬於哪一個播出日（02:00 分界：01:30 還算前一天）。
pub fn broadcast_date(now: chrono::NaiveDateTime, day_start: &str) -> chrono::NaiveDate {
    (now - day_offset(day_start)).date()
}

/// 節次資料夾名稱（`0900`）在播出日裡的先後；認不得的排最後。
pub fn show_day_order(day_start: &str, show: &str) -> i64 {
    inews::show_start(show).map_or(i64::MAX, |n| day_order(day_start, n))
}

/// 節次在播出日裡的先後（秒）：02:00 分界下 0100 排在 2300 後面。
pub(super) fn day_order(day_start: &str, nominal: u32) -> i64 {
    (i64::from(nominal) - day_offset(day_start).num_seconds()).rem_euclid(86_400)
}

/// 同播出日內 `w` 的結束時間對應的 Unix 秒數（以 `day_start` 對齊，跨午夜不會錯日）。
pub(super) fn window_end_unix(
    now: chrono::NaiveDateTime,
    day_start: &str,
    w: &inews::Window,
) -> i64 {
    let offset = day_offset(day_start);
    let bdate = broadcast_date(now, day_start);
    let nominal_local = bdate.and_time(chrono::NaiveTime::MIN)
        + offset
        + chrono::Duration::seconds(day_order(day_start, w.slot.nominal));
    let end_local =
        nominal_local + chrono::Duration::seconds(w.end() - i64::from(w.slot.nominal));
    end_local.and_utc().timestamp() - 8 * 3600
}

/// 一節屬於哪個播出日：取離 `now` 最近的開始時間，再扣掉播出日分界（0100 算前一天）。
pub fn show_broadcast_date(
    now: chrono::NaiveDateTime,
    day_start: &str,
    nominal: u32,
) -> chrono::NaiveDate {
    let offset = day_offset(day_start);
    let start = chrono::Duration::seconds(i64::from(nominal));
    let air = (-1..=1)
        .map(|d| now.date().and_time(chrono::NaiveTime::MIN) + chrono::Duration::days(d) + start)
        .min_by_key(|t| (*t - now).num_seconds().abs())
        .unwrap_or(now);
    (air - offset).date()
}

/// 合併寫入播出日 `dir/YYYYMMDD.json`（壞檔保留 `.json.bad`，原子寫檔），淘汰超過 30 天。
pub fn write_rundown(
    dir: &std::path::Path,
    now: chrono::NaiveDateTime,
    day_start: &str,
    snapshots: Vec<ShowSnapshot>,
) -> Result<(), String> {
    std::fs::create_dir_all(dir).map_err(|e| format!("建立資料夾失敗：{e}"))?;
    let mut by_day: std::collections::BTreeMap<chrono::NaiveDate, Vec<ShowSnapshot>> =
        Default::default();
    for s in snapshots {
        by_day
            .entry(show_broadcast_date(now, day_start, s.nominal))
            .or_default()
            .push(s);
    }
    for (date, shows) in by_day {
        let path = dir.join(format!("{}.json", date.format("%Y%m%d")));
        let mut day = match std::fs::read_to_string(&path) {
            Ok(text) => RundownDay::from_json(&text).unwrap_or_else(|_| {
                let _ = std::fs::rename(&path, path.with_extension("json.bad"));
                RundownDay::default()
            }),
            Err(_) => RundownDay::default(),
        };
        day.date = date.format("%Y-%m-%d").to_string();
        for s in shows {
            day.merge(&s.show, s.stories);
        }
        crate::atomic_write(&path, &day.to_json())?;
    }
    prune_expired(dir, now.date(), RUNDOWN_KEEP_DAYS, false, |name| {
        name.strip_suffix(".json")
    });
    Ok(())
}

/// 搜尋紀錄寫入 `dir\YYYYMMDD\index.json`（原子寫檔）與稿件原文 `stories\*.nsml`，淘汰超過 14 天。
pub fn write_search(
    dir: &std::path::Path,
    now: chrono::NaiveDateTime,
    day_start: &str,
    shows: Vec<SearchShow>,
) -> Result<(), String> {
    let mut by_day: std::collections::BTreeMap<chrono::NaiveDate, Vec<SearchShow>> =
        Default::default();
    for s in shows {
        by_day
            .entry(show_broadcast_date(now, day_start, s.nominal))
            .or_default()
            .push(s);
    }
    for (date, shows) in by_day {
        let day_dir = dir.join(date.format("%Y%m%d").to_string());
        let stories_dir = day_dir.join("stories");
        std::fs::create_dir_all(&stories_dir)
            .map_err(|e| format!("建立 {} 失敗：{e}", stories_dir.display()))?;
        let index = day_dir.join("index.json");
        let mut day = std::fs::read_to_string(&index)
            .ok()
            .and_then(|t| SearchDay::from_json(&t).ok())
            .unwrap_or_default();
        day.date = date.format("%Y-%m-%d").to_string();
        for s in shows {
            let mut entries = Vec::with_capacity(s.stories.len());
            for row in s.stories {
                if let (Some(raw), Some(name)) = (
                    &row.raw,
                    news_script_core::search::story_file_name(&row.entry.id, &row.entry.version),
                ) {
                    let path = stories_dir.join(name);
                    if !path.exists() {
                        std::fs::write(&path, raw)
                            .map_err(|e| format!("寫入 {} 失敗：{e}", path.display()))?;
                    }
                }
                entries.push(row.entry);
            }
            day.merge(&s.show, entries);
        }
        crate::atomic_write(&index, &day.to_json())?;
    }
    prune_expired(dir, now.date(), LOG_KEEP_DAYS, true, |name| Some(name));
    Ok(())
}

/// 讀搜尋紀錄裡的一個稿件原文；沒有回 None。
pub fn read_search_story(
    dir: &std::path::Path,
    date: chrono::NaiveDate,
    id: &str,
    version: &str,
) -> Option<String> {
    let name = news_script_core::search::story_file_name(id, version)?;
    std::fs::read_to_string(
        dir.join(date.format("%Y%m%d").to_string())
            .join("stories")
            .join(name),
    )
    .ok()
}
