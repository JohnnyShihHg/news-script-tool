//! 本機結構化播出事件檔（`%APPDATA%\ebc\news-script-tool\aired-events\YYYYMMDD.jsonl`）。
//!
//! 所有 JSONL 寫入皆經由此模組單一出口串行化 append，寫檔失敗僅記進決策紀錄，不中斷協作文件寫入。

use std::fs::OpenOptions;
use std::io::Write;
use std::path::Path;
use std::sync::Mutex;

use chrono::{NaiveDate, NaiveDateTime};
use news_script_core::config::Config;
use serde::{Deserialize, Serialize};

use crate::inews::{broadcast_date, taipei_now, LOG_KEEP_DAYS};
use crate::storage::{app_subdir, log_decision};
use crate::{lock_or_recover, require_main_window, AppState};

static AIRED_EVENTS_LOCK: Mutex<()> = Mutex::new(());

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum AiredEventSource {
    Local,
    Other,
    DroppedInDoc,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct AiredEventInput {
    pub slug: String,
    #[serde(default)]
    pub show: String,
    #[serde(default)]
    pub aired: String,
    pub source: AiredEventSource,
    #[serde(default)]
    pub manual: bool,
    #[serde(default)]
    pub refresh: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct AiredEventRecord {
    pub v: u8,
    pub ts: String,
    pub slug: String,
    pub show: String,
    pub aired: String,
    pub source: AiredEventSource,
    pub manual: bool,
    pub refresh: bool,
}

/// 將 rundown 播出時間正規化為 `"HH:MM:SS"`（允許 `"24:MM:SS"`，單位數小時補零）；無效或空白回 `""`。
pub(crate) fn normalize_aired(raw: &str) -> String {
    let trimmed = raw.trim();
    let mut parts = trimmed.split(':');
    let (Some(hh), Some(mm), Some(ss), None) =
        (parts.next(), parts.next(), parts.next(), parts.next())
    else {
        return String::new();
    };
    if !(1..=2).contains(&hh.len()) || mm.len() != 2 || ss.len() != 2 {
        return String::new();
    }
    if !hh.bytes().all(|b| b.is_ascii_digit())
        || !mm.bytes().all(|b| b.is_ascii_digit())
        || !ss.bytes().all(|b| b.is_ascii_digit())
    {
        return String::new();
    }
    let (Ok(h), Ok(m), Ok(s)) = (hh.parse::<u32>(), mm.parse::<u32>(), ss.parse::<u32>()) else {
        return String::new();
    };
    if h > 29 || m >= 60 || s >= 60 {
        return String::new();
    }
    format!("{h:02}:{m:02}:{s:02}")
}

fn prune_old_aired_events(dir: &Path, today: NaiveDate) {
    let Ok(rd) = std::fs::read_dir(dir) else {
        return;
    };
    for entry in rd.flatten() {
        let p = entry.path();
        if p.extension().and_then(|e| e.to_str()) != Some("jsonl") {
            continue;
        }
        let Some(stem) = p.file_stem().and_then(|s| s.to_str()) else {
            continue;
        };
        let Ok(d) = NaiveDate::parse_from_str(stem, "%Y%m%d") else {
            continue;
        };
        if (today - d).num_days() >= LOG_KEEP_DAYS {
            let _ = std::fs::remove_file(&p);
        }
    }
}

/// 單一寫入出口：依 `day_start`（預設 `02:00`）歸入播出日 `YYYYMMDD.jsonl` 並原子 append 整批事件。
pub(crate) fn append_aired_events_at(
    dir: &Path,
    now: NaiveDateTime,
    day_start: &str,
    inputs: &[AiredEventInput],
) -> Result<usize, String> {
    let ts = now.format("%Y-%m-%d %H:%M:%S").to_string();
    let mut records = Vec::with_capacity(inputs.len());
    for input in inputs {
        let slug = input.slug.trim();
        if slug.is_empty() {
            continue;
        }
        records.push(AiredEventRecord {
            v: 1,
            ts: ts.clone(),
            slug: slug.to_string(),
            show: input.show.trim().to_string(),
            aired: normalize_aired(&input.aired),
            source: input.source,
            manual: input.manual,
            refresh: input.refresh,
        });
    }
    if records.is_empty() {
        return Ok(0);
    }

    let mut buf = String::new();
    for rec in &records {
        let line = serde_json::to_string(rec)
            .map_err(|e| format!("序列化 aired-events 失敗：{e}"))?;
        buf.push_str(&line);
        buf.push('\n');
    }

    let bday = broadcast_date(now, day_start);
    let path = dir.join(format!("{}.jsonl", bday.format("%Y%m%d")));

    let _guard = lock_or_recover(&AIRED_EVENTS_LOCK);
    std::fs::create_dir_all(dir)
        .map_err(|e| format!("建立 {} 失敗：{e}", dir.display()))?;
    let mut f = OpenOptions::new()
        .create(true)
        .append(true)
        .open(&path)
        .map_err(|e| format!("開啟 {} 失敗：{e}", path.display()))?;
    f.write_all(buf.as_bytes())
        .map_err(|e| format!("寫入 {} 失敗：{e}", path.display()))?;
    f.flush()
        .map_err(|e| format!("寫入 {} 失敗：{e}", path.display()))?;
    prune_old_aired_events(dir, bday);
    Ok(records.len())
}

/// 寫入目前台北時間的播出事件；寫檔失敗時記進決策紀錄並回傳 `Err`。
pub(crate) fn record_aired_events_now(
    cfg: &Config,
    inputs: &[AiredEventInput],
) -> Result<usize, String> {
    if inputs.iter().all(|i| i.slug.trim().is_empty()) {
        return Ok(0);
    }
    let res = app_subdir("aired-events")
        .ok_or_else(|| "找不到 aired-events 資料夾路徑".to_string())
        .and_then(|dir| {
            append_aired_events_at(&dir, taipei_now(), &cfg.inews.broadcast_day_start, inputs)
        });
    if let Err(ref e) = res {
        log_decision(&format!("[事件檔] 警告：寫入 aired-events 失敗：{e}"));
    }
    res
}

/// 供前端（`noteOtherWritten` 與 `COLLAB_EVAL_TIMEOUT` 補認）寫入本機 JSONL 事件檔。
#[tauri::command]
pub fn record_aired_events(
    window: tauri::Window,
    state: tauri::State<'_, AppState>,
    events: Vec<AiredEventInput>,
) -> Result<usize, String> {
    require_main_window(&window)?;
    let cfg = lock_or_recover(&state.config).clone();
    record_aired_events_now(&cfg, &events)
}

#[cfg(test)]
mod tests {
    use super::*;
    use chrono::NaiveDate;

    fn temp_dir(tag: &str) -> std::path::PathBuf {
        let dir = std::env::temp_dir().join(format!(
            "nst-aired-events-{tag}-{}",
            std::process::id()
        ));
        let _ = std::fs::remove_dir_all(&dir);
        dir
    }

    #[test]
    fn normalize_aired_pads_single_hour_allows_24_and_rejects_invalid() {
        assert_eq!(normalize_aired("9:05:00"), "09:05:00");
        assert_eq!(normalize_aired(" 18:31:44 "), "18:31:44");
        assert_eq!(normalize_aired("24:15:00"), "24:15:00");
        assert_eq!(normalize_aired("-"), "");
        assert_eq!(normalize_aired(""), "");
        assert_eq!(normalize_aired("9:5:00"), "");
        assert_eq!(normalize_aired("12:60:00"), "");
        assert_eq!(normalize_aired("30:00:00"), "");
        assert_eq!(normalize_aired("ab:cd:ef"), "");
    }

    #[test]
    fn append_aired_events_writes_schema_skips_blank_slugs_and_rolls_broadcast_day() {
        let dir = temp_dir("schema");
        // 2026-12-20 00:15:00 在 02:00 分界下屬於 20261219 播出日（2400 節跨午夜）。
        let after_midnight = NaiveDate::from_ymd_opt(2026, 12, 20)
            .unwrap()
            .and_hms_opt(0, 15, 0)
            .unwrap();
        let inputs = vec![
            AiredEventInput {
                slug: "   ".into(),
                show: "2400".into(),
                aired: "00:10:00".into(),
                source: AiredEventSource::Local,
                manual: false,
                refresh: false,
            },
            AiredEventInput {
                slug: " 合成跨夜2400 ".into(),
                show: " 2400 ".into(),
                aired: "0:10:05".into(),
                source: AiredEventSource::Local,
                manual: false,
                refresh: true,
            },
            AiredEventInput {
                slug: "合成別台2400".into(),
                show: "2400".into(),
                aired: "-".into(),
                source: AiredEventSource::DroppedInDoc,
                manual: false,
                refresh: false,
            },
        ];
        let count = append_aired_events_at(&dir, after_midnight, "02:00", &inputs).unwrap();
        assert_eq!(count, 2);

        let path = dir.join("20261219.jsonl");
        assert!(path.exists(), "00:15 應寫入前一個播出日 20261219.jsonl");
        assert!(!dir.join("20261220.jsonl").exists());

        let raw = std::fs::read_to_string(&path).unwrap();
        let lines: Vec<&str> = raw.lines().collect();
        assert_eq!(lines.len(), 2);

        let r0: serde_json::Value = serde_json::from_str(lines[0]).unwrap();
        assert_eq!(r0["v"], 1);
        assert_eq!(r0["ts"], "2026-12-20 00:15:00");
        assert_eq!(r0["slug"], "合成跨夜2400");
        assert_eq!(r0["show"], "2400");
        assert_eq!(r0["aired"], "00:10:05");
        assert_eq!(r0["source"], "local");
        assert_eq!(r0["manual"], false);
        assert_eq!(r0["refresh"], true);

        let r1: serde_json::Value = serde_json::from_str(lines[1]).unwrap();
        assert_eq!(r1["source"], "dropped_in_doc");
        assert_eq!(r1["aired"], "");

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn append_aired_events_prunes_files_older_than_keep_days_only() {
        let dir = temp_dir("prune");
        std::fs::create_dir_all(&dir).unwrap();
        // 今日播出日 2026-12-19：14 天前（2026-12-05）與更早應淘汰；13 天前（2026-12-06）保留。
        let expired = dir.join("20261205.jsonl");
        let kept = dir.join("20261206.jsonl");
        let non_jsonl = dir.join("20261101.txt");
        std::fs::write(&expired, "{}\n").unwrap();
        std::fs::write(&kept, "{}\n").unwrap();
        std::fs::write(&non_jsonl, "keep").unwrap();

        let now = NaiveDate::from_ymd_opt(2026, 12, 19)
            .unwrap()
            .and_hms_opt(18, 30, 0)
            .unwrap();
        let count = append_aired_events_at(
            &dir,
            now,
            "02:00",
            &[AiredEventInput {
                slug: "合成新聞1800".into(),
                show: "1800".into(),
                aired: "18:25:00".into(),
                source: AiredEventSource::Other,
                manual: false,
                refresh: false,
            }],
        )
        .unwrap();
        assert_eq!(count, 1);
        assert!(!expired.exists(), ">= 14 天舊檔應被清理");
        assert!(kept.exists(), "13 天內檔案應保留");
        assert!(non_jsonl.exists(), "非 .jsonl 檔不應刪除");
        assert!(dir.join("20261219.jsonl").exists());

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn append_aired_events_returns_err_when_target_dir_is_a_file() {
        let dir = temp_dir("badpath");
        std::fs::write(&dir, "not a directory").unwrap();
        let now = NaiveDate::from_ymd_opt(2026, 12, 19)
            .unwrap()
            .and_hms_opt(12, 0, 0)
            .unwrap();
        let res = append_aired_events_at(
            &dir,
            now,
            "02:00",
            &[AiredEventInput {
                slug: "合成失敗1200".into(),
                show: "1200".into(),
                aired: "12:01:00".into(),
                source: AiredEventSource::Local,
                manual: false,
                refresh: false,
            }],
        );
        assert!(res.is_err());
        let _ = std::fs::remove_file(&dir);
    }

    #[test]
    fn concurrent_appends_produce_valid_jsonl_lines() {
        let dir = std::sync::Arc::new(temp_dir("concurrent"));
        let now = NaiveDate::from_ymd_opt(2026, 12, 19)
            .unwrap()
            .and_hms_opt(18, 0, 0)
            .unwrap();
        let handles: Vec<_> = (0..8)
            .map(|t| {
                let d = std::sync::Arc::clone(&dir);
                std::thread::spawn(move || {
                    let inputs = vec![AiredEventInput {
                        slug: format!("合成並發{t}"),
                        show: "1800".into(),
                        aired: "18:01:00".into(),
                        source: AiredEventSource::Local,
                        manual: false,
                        refresh: false,
                    }];
                    append_aired_events_at(&d, now, "02:00", &inputs).unwrap()
                })
            })
            .collect();
        for h in handles {
            assert_eq!(h.join().unwrap(), 1);
        }
        let raw = std::fs::read_to_string(dir.join("20261219.jsonl")).unwrap();
        let lines: Vec<&str> = raw.lines().collect();
        assert_eq!(lines.len(), 8);
        for line in lines {
            let v: AiredEventRecord = serde_json::from_str(line).unwrap();
            assert_eq!(v.v, 1);
        }
        let _ = std::fs::remove_dir_all(&*dir);
    }
}
