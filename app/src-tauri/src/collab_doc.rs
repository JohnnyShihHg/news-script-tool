//! 協作文件比對、大量變動防呆、安全寫入與時間校正。

use crate::aired_events::{
    normalize_aired, record_aired_events_now, AiredEventInput, AiredEventSource,
};
use crate::collab_bridge::{
    append_error_for_frontend, collab_turn, compare_error_for_frontend, eval_in_collab_and_wait,
    eval_in_collab_locked, pre_write_scrape_error_for_frontend, scrape_collab_text,
    COLLAB_EVAL_TIMEOUT,
};
use crate::collab_scripts::{build_append_script, build_correct_script, SCRAPE_SCRIPT};
use crate::storage::{app_subdir, atomic_write, log_decision};
use crate::{inews, lock_or_recover, require_main_window, AppState};
use news_script_core::doc_match::{
    day_sections, filter_write_parts_with_prelist, show_divider_key, WritePart,
};
use serde::{Deserialize, Serialize};
use tauri::Manager;

/// 協作文件大量變動偵測：扣掉工具自身寫入後若單輪增減超過門檻，暫停寫入與時間校正。
#[derive(Default)]
pub(crate) struct BulkWatch {
    day: String,
    lines: Option<usize>,
    pub(crate) own: usize,
    hold_until: Option<std::time::Instant>,
}

fn bulk_check(
    state: &AppState,
    doc_text: &str,
    today: &str,
    cfg: &news_script_core::config::Config,
) -> Option<u64> {
    let wait = cfg.inews.bulk_change_wait_seconds;
    if wait == 0 {
        return None;
    }
    let n = news_script_core::doc_match::date_section(doc_text, today)
        .map_or_else(|| doc_text.lines().count(), |s| s.lines().count());
    let mut w = lock_or_recover(&state.bulk);
    let (left, log) = bulk_step(
        &mut w,
        today,
        n,
        cfg.inews.bulk_change_lines,
        wait,
        std::time::Instant::now(),
    );
    if let Some(line) = log {
        log_decision(&line);
    }
    left
}

pub(crate) fn bulk_step(
    w: &mut BulkWatch,
    today: &str,
    n: usize,
    threshold: u32,
    wait: u64,
    now: std::time::Instant,
) -> (Option<u64>, Option<String>) {
    if w.day != today {
        *w = BulkWatch {
            day: today.to_string(),
            lines: Some(n),
            ..Default::default()
        };
        return (None, None);
    }
    let mut log = None;
    if let Some(prev) = w.lines {
        let delta = n as i64 - prev as i64 - w.own as i64;
        if delta.unsigned_abs() >= u64::from(threshold.max(1)) {
            w.hold_until = Some(now + std::time::Duration::from_secs(wait));
            log = Some(format!(
                "[大量變動] 今天段落 {prev} → {n} 行（扣掉工具寫的 {} 行，變動 {delta:+} 行），暫停寫入與時間校正 {wait} 秒",
                w.own
            ));
        }
    }
    w.lines = Some(n);
    w.own = 0;
    (
        w.hold_until
            .and_then(|t| t.checked_duration_since(now))
            .map(|d| d.as_secs().max(1)),
        log,
    )
}

#[derive(Default)]
pub(crate) struct TimeFixState {
    seen: news_script_core::doc_match::TimeStreaks,
    logged: std::collections::HashSet<String>,
    day: String,
}

#[derive(Serialize)]
struct MatchResultDto {
    slug: String,
    status: String, // "to_cut" | "in_doc" | "keep_refresh" | "removed"
    matched_line: Option<String>,
    cross_day: bool,
    prelisted: bool,
    same_show_in_doc: bool,
    prior_refresh_count: u32,
}

#[derive(Serialize)]
struct CompareDayDto {
    today: String,
    today_found: bool,
    header_to_add: Option<String>,
    warning: Option<String>,
    hold_auto_write: bool,
    prelist_wanted: bool,
    bulk_hold_seconds: u64,
}

#[derive(Serialize)]
pub struct CompareDto {
    results: Vec<MatchResultDto>,
    day: CompareDayDto,
}

#[tauri::command]
pub async fn export_collab_text(
    window: tauri::Window,
    app: tauri::AppHandle,
    state: tauri::State<'_, AppState>,
) -> Result<String, String> {
    require_main_window(&window)?;
    scrape_collab_text(&app, &state).await
}

#[derive(Debug, Clone, Deserialize)]
pub struct WriteEventMeta {
    #[serde(default)]
    pub show: String,
    #[serde(default)]
    pub aired: String,
    #[serde(default)]
    pub refresh: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct CheckedAppendDto {
    pub message: Option<String>,
    pub timed_out: bool,
    pub dropped: Vec<String>,
    pub dropped_slugs: Vec<String>,
}

fn is_valid_log_aired(raw: &str) -> bool {
    !normalize_aired(raw).is_empty()
}

pub(crate) fn build_aired_events_from_parts(
    parts: &[WritePart],
    event_metas: Option<&[WriteEventMeta]>,
    dropped_indices: &[usize],
    manual: bool,
    select_dropped: bool,
) -> Vec<AiredEventInput> {
    let mut out = Vec::new();
    for (idx, part) in parts.iter().enumerate() {
        if part.text.trim().is_empty() {
            continue;
        }
        let Some(slug) = &part.slug else {
            continue;
        };
        let is_dropped = dropped_indices.contains(&idx);
        if is_dropped != select_dropped {
            continue;
        }
        let meta = event_metas.and_then(|ms| ms.get(idx));
        out.push(AiredEventInput {
            slug: slug.trim().to_string(),
            show: meta.map_or_else(String::new, |m| m.show.trim().to_string()),
            aired: meta.map_or_else(String::new, |m| m.aired.trim().to_string()),
            source: if select_dropped {
                AiredEventSource::DroppedInDoc
            } else {
                AiredEventSource::Local
            },
            manual,
            refresh: meta.is_some_and(|m| m.refresh),
        });
    }
    out
}

pub(crate) fn reconstruct_actual_log_note(
    parts: &[WritePart],
    event_metas: Option<&[WriteEventMeta]>,
    dropped_indices: &[usize],
    header: Option<&str>,
    doc_text: &str,
    days_mmdd: (&str, &str),
    manual: bool,
) -> String {
    let (today, previous) = days_mmdd;
    let days = day_sections(doc_text, today, previous);
    let scope: &str = if days.has_dividers {
        days.today.as_deref().unwrap_or("")
    } else {
        doc_text
    };
    let scope_lines: Vec<&str> = scope.lines().map(str::trim).collect();

    let mut slugs = Vec::new();
    let mut aireds = Vec::new();
    let mut refreshed = Vec::new();
    let mut kept_dividers = Vec::new();

    for (idx, part) in parts.iter().enumerate() {
        if part.text.trim().is_empty() {
            continue;
        }
        match &part.slug {
            Some(slug) => {
                if dropped_indices.contains(&idx) {
                    continue;
                }
                let s = slug.trim();
                slugs.push(s.to_string());
                if let Some(metas) = event_metas {
                    let meta = metas.get(idx);
                    let a = meta.map_or("", |m| m.aired.trim());
                    aireds.push(if is_valid_log_aired(a) {
                        a.to_string()
                    } else {
                        "-".to_string()
                    });
                    if meta.is_some_and(|m| m.refresh) && !s.is_empty() {
                        refreshed.push(s.to_string());
                    }
                }
            }
            None => {
                for b in part.text.split("\n\n").filter(|b| !b.trim().is_empty()) {
                    let line = b.trim();
                    let single = b.lines().filter(|l| !l.trim().is_empty()).count() == 1;
                    let key = show_divider_key(line);
                    let present = scope_lines
                        .iter()
                        .any(|l| *l == line || (key.is_some() && show_divider_key(l) == key));
                    if !(single && present) {
                        kept_dividers.push(line.to_string());
                    }
                }
            }
        }
    }

    let header = header.map(str::trim).filter(|h| !h.is_empty());
    let header_needed = header.is_some() && !(days.has_dividers && days.today.is_some());

    let mut out = String::new();
    if manual {
        out.push_str("手動寫入 ");
    }
    out.push_str(&format!("{} 則", slugs.len()));
    if !slugs.is_empty() {
        out.push_str(&format!("（{}）", slugs.join("、")));
    }
    if !kept_dividers.is_empty() {
        out.push_str(&format!("｜分隔線 {}", kept_dividers.join("、")));
    }
    if let Some(h) = header.filter(|_| header_needed) {
        out.push_str(&format!("｜日期分隔線 {h}"));
    }
    if event_metas.is_some() && aireds.iter().any(|a| a != "-") {
        out.push_str(&format!("｜播出 {}", aireds.join("、")));
    }
    if event_metas.is_some() && !refreshed.is_empty() {
        out.push_str(&format!("｜抓新 {}", refreshed.join("、")));
    }
    out
}

/// 持 `collab_turn` 鎖執行「重讀文件 → 濾除已存在項目 → 寫入」，縮小雙機並發重寫視窗。
#[tauri::command]
pub async fn append_to_collab_doc_checked(
    window: tauri::Window,
    parts: Vec<WritePart>,
    header: Option<String>,
    log_note: Option<String>,
    prelist: Option<Vec<String>>,
    event_metas: Option<Vec<WriteEventMeta>>,
    manual: Option<bool>,
) -> Result<CheckedAppendDto, String> {
    require_main_window(&window)?;
    if parts.iter().all(|p| p.text.trim().is_empty()) {
        return Err("沒有可寫入的內容。".to_string());
    }
    let app = window.app_handle().clone();
    let state = window.state::<AppState>();
    let is_manual = manual.unwrap_or(false);
    let cfg = lock_or_recover(&state.config).clone();
    let (today, previous) =
        inews::broadcast_days(inews::taipei_now(), &cfg.inews.broadcast_day_start);

    let _turn = collab_turn(&state).await?;
    let doc_text = eval_in_collab_locked(&app, &state, SCRAPE_SCRIPT)
        .await
        .map_err(|e| pre_write_scrape_error_for_frontend(&e))?;
    if let Some(left) = bulk_check(&state, &doc_text, &today, &cfg) {
        return Err(format!(
            "[未就緒] 協作文件剛有大量變動（有人整段貼上或刪除），等 {left} 秒文件穩定再寫入。"
        ));
    }
    let prelist = prelist.unwrap_or_default();
    let filtered = filter_write_parts_with_prelist(
        &parts,
        header.as_deref(),
        &prelist,
        &doc_text,
        &today,
        &previous,
        &cfg.markers.refresh_keywords,
    );

    if !filtered.dropped.is_empty() {
        log_decision(&format!(
            "[寫入] 寫入前重新比對，濾掉已在文件裡的：{}",
            filtered.dropped.join("、")
        ));
    }
    let dropped_events = build_aired_events_from_parts(
        &parts,
        event_metas.as_deref(),
        &filtered.dropped_indices,
        is_manual,
        true,
    );
    if !dropped_events.is_empty() {
        let _ = record_aired_events_now(&cfg, &dropped_events);
    }

    if filtered.text.trim().is_empty() {
        if let Some(note) = &log_note {
            log_decision(&format!("[寫入] 整批都已經在文件裡，沒有寫入：{note}"));
        }
        return Ok(CheckedAppendDto {
            message: None,
            timed_out: false,
            dropped: filtered.dropped,
            dropped_slugs: filtered.dropped_slugs,
        });
    }

    let actual_log_note = log_note.as_deref().map(|note| {
        if filtered.dropped_indices.is_empty() {
            note.to_string()
        } else {
            reconstruct_actual_log_note(
                &parts,
                event_metas.as_deref(),
                &filtered.dropped_indices,
                header.as_deref(),
                &doc_text,
                (&today, &previous),
                is_manual,
            )
        }
    });

    let r = eval_in_collab_locked(&app, &state, &build_append_script(&filtered.text)).await;
    let timed_out = matches!(&r, Err(e) if e == COLLAB_EVAL_TIMEOUT);
    if r.is_ok() || timed_out {
        // 含逾時情況皆計入自身寫入行數，避免下一輪被誤判為大量變動。
        lock_or_recover(&state.bulk).own += filtered.text.lines().count() + 1;
    }
    if let Some(note) = &actual_log_note {
        match &r {
            Ok(_) => log_decision(&format!("[寫入] 成功：{note}")),
            Err(_) if timed_out => log_decision(&format!(
                "[寫入] 未確認：{note}｜10 秒內沒收到回覆，稿子可能已經寫進文件；自動刷新不停，下一輪重新比對確認"
            )),
            Err(e) => log_decision(&format!("[寫入] 失敗：{note}｜{e}")),
        }
    }
    match r {
        Ok(message) => {
            let local_events = build_aired_events_from_parts(
                &parts,
                event_metas.as_deref(),
                &filtered.dropped_indices,
                is_manual,
                false,
            );
            if !local_events.is_empty() {
                let _ = record_aired_events_now(&cfg, &local_events);
            }
            Ok(CheckedAppendDto {
                message: Some(message),
                timed_out: false,
                dropped: filtered.dropped,
                dropped_slugs: filtered.dropped_slugs,
            })
        }
        Err(_) if timed_out => Ok(CheckedAppendDto {
            message: None,
            timed_out: true,
            dropped: filtered.dropped,
            dropped_slugs: filtered.dropped_slugs,
        }),
        Err(e) => Err(append_error_for_frontend(&e)),
    }
}

#[derive(Deserialize)]
struct CorrectReply {
    ok: bool,
    #[serde(default)]
    reason: Option<String>,
}

#[derive(Serialize, Default)]
pub struct CorrectDto {
    corrected: Vec<String>,
    failed: Vec<String>,
    waiting: usize,
    held_seconds: u64,
}

#[tauri::command]
pub async fn correct_collab_times(
    window: tauri::Window,
    app: tauri::AppHandle,
    state: tauri::State<'_, AppState>,
    rows: Vec<news_script_core::doc_match::TimeRow>,
) -> Result<CorrectDto, String> {
    use news_script_core::doc_match::{plan_time_corrections, stable_corrections, streak_key};
    require_main_window(&window)?;
    let cfg = lock_or_recover(&state.config).clone();
    if !cfg.inews.correct_time {
        return Ok(CorrectDto::default());
    }
    let (today, _) = inews::broadcast_days(inews::taipei_now(), &cfg.inews.broadcast_day_start);
    let plan = if rows.is_empty() {
        Default::default()
    } else {
        let doc = scrape_collab_text(&app, &state).await?;
        if let Some(left) = bulk_check(&state, &doc, &today, &cfg) {
            return Ok(CorrectDto {
                held_seconds: left,
                ..Default::default()
            });
        }
        plan_time_corrections(
            &doc,
            &today,
            &rows,
            &cfg.markers.refresh_keywords,
            cfg.inews.correct_time_max_delta_minutes,
        )
    };
    let (ready, waiting) = {
        let mut fix = lock_or_recover(&state.time_fix);
        if fix.day != today {
            fix.day = today.clone();
            fix.logged.clear();
        }
        let r = stable_corrections(
            &mut fix.seen,
            &plan.corrections,
            cfg.inews.correct_time_stable_rounds,
        );
        for s in &plan.skips {
            if fix.logged.insert(s.clone()) {
                log_decision(&format!("[校正略過] {s}"));
            }
        }
        r
    };

    let mut dto = CorrectDto {
        waiting,
        ..Default::default()
    };
    if ready.is_empty() {
        return Ok(dto);
    }
    let reply = eval_in_collab_and_wait(&app, &state, &build_correct_script(&ready)).await?;
    let results: Vec<CorrectReply> =
        serde_json::from_str(&reply).map_err(|e| format!("校正結果無法解讀：{e}"))?;
    let mut fix = lock_or_recover(&state.time_fix);
    for (c, r) in ready.iter().zip(results) {
        let what = format!("{} {} → {}", c.slug, c.old_time, c.new_time);
        if r.ok {
            log_decision(&format!("[校正] {what}"));
            fix.seen.remove(&streak_key(c));
            dto.corrected.push(what);
        } else {
            let reason = r.reason.unwrap_or_default();
            log_decision(&format!(
                "[校正略過] {}：內容不符，下一輪重新判斷（{what}；{reason}）",
                c.slug
            ));
            dto.failed.push(format!("{what}（{reason}）"));
        }
    }
    Ok(dto)
}

#[derive(Deserialize)]
pub struct CompareEntry {
    slug: String,
    #[serde(default)]
    time: String,
    #[serde(default)]
    title: String,
    #[serde(default)]
    show: String,
}

#[derive(Serialize, Deserialize)]
struct CollabTitlesFile {
    day: String,
    entries: Vec<news_script_core::doc_match::DocTitleEntry>,
}

fn write_collab_titles_for_day(
    dir: &std::path::Path,
    day: chrono::NaiveDate,
    section: &str,
    now_ts: i64,
) -> Result<(), String> {
    use news_script_core::doc_match::{extract_doc_titles, merge_doc_titles};
    let fresh = extract_doc_titles(section);
    if fresh.is_empty() {
        return Ok(());
    }
    let key = day.format("%Y%m%d").to_string();
    let path = dir.join(format!("{key}.json"));
    let prev = std::fs::read_to_string(&path)
        .ok()
        .and_then(|s| serde_json::from_str::<CollabTitlesFile>(&s).ok())
        .map(|f| f.entries)
        .unwrap_or_default();
    let merged = merge_doc_titles(&prev, fresh, now_ts);
    if merged == prev {
        return Ok(());
    }
    let json = serde_json::to_string(&CollabTitlesFile {
        day: day.format("%Y-%m-%d").to_string(),
        entries: merged,
    })
    .map_err(|e| format!("序列化協作標題檔失敗：{e}"))?;
    atomic_write(&path, &json)
}

fn prune_old_collab_titles(dir: &std::path::Path, today: chrono::NaiveDate) {
    let Ok(rd) = std::fs::read_dir(dir) else {
        return;
    };
    for ent in rd.flatten() {
        let p = ent.path();
        if p.extension().and_then(|e| e.to_str()) != Some("json") {
            continue;
        }
        let Some(stem) = p.file_stem().and_then(|s| s.to_str()) else {
            continue;
        };
        let Ok(d) = chrono::NaiveDate::parse_from_str(stem, "%Y%m%d") else {
            continue;
        };
        if (today - d).num_days() > 14 {
            let _ = std::fs::remove_file(&p);
        }
    }
}

pub(crate) fn persist_collab_titles(
    dir: &std::path::Path,
    doc_text: &str,
    day_start: &str,
    now: chrono::NaiveDateTime,
    now_ts: i64,
) -> Result<(), String> {
    use news_script_core::doc_match::day_sections;
    let bday = inews::broadcast_date(now, day_start);
    let prev_day = bday.pred_opt().unwrap_or(bday);
    let today_mmdd = bday.format("%m%d").to_string();
    let prev_mmdd = prev_day.format("%m%d").to_string();
    let days = day_sections(doc_text, &today_mmdd, &prev_mmdd);
    if let Some(sec) = days.today.as_deref() {
        write_collab_titles_for_day(dir, bday, sec, now_ts)?;
    }
    if let Some(sec) = days.previous.as_deref() {
        write_collab_titles_for_day(dir, prev_day, sec, now_ts)?;
    }
    prune_old_collab_titles(dir, bday);
    Ok(())
}

#[tauri::command]
pub async fn compare_with_collab_doc(
    window: tauri::Window,
    app: tauri::AppHandle,
    state: tauri::State<'_, AppState>,
    entries: Vec<CompareEntry>,
    quiet: Option<bool>,
) -> Result<CompareDto, String> {
    use news_script_core::doc_match::{
        day_sections, match_in_days, normalize_title, previous_day_lines, EntryQuery, MatchStatus,
    };
    require_main_window(&window)?;
    let is_quiet = quiet.unwrap_or(false);
    let doc_text = scrape_collab_text(&app, &state)
        .await
        .map_err(|e| compare_error_for_frontend(&e))?;

    let cfg = lock_or_recover(&state.config).clone();
    let now_tp = inews::taipei_now();
    let (today, previous) = inews::broadcast_days(now_tp, &cfg.inews.broadcast_day_start);
    let bulk_hold_seconds = if is_quiet {
        0
    } else {
        bulk_check(&state, &doc_text, &today, &cfg).unwrap_or(0)
    };
    if !is_quiet && bulk_hold_seconds == 0 {
        if let Some(dir) = app_subdir("collab-titles") {
            let now_ts = chrono::Utc::now().timestamp();
            if let Err(e) = persist_collab_titles(
                &dir,
                &doc_text,
                &cfg.inews.broadcast_day_start,
                now_tp,
                now_ts,
            ) {
                log_decision(&format!("[協作標題] 警告：寫入失敗：{e}"));
            }
        }
    }
    let days = day_sections(&doc_text, &today, &previous);
    let a = &cfg.annotations;
    let strip: Vec<String> = [
        &a.latest_prefix,
        &a.exclusive_prefix,
        &a.no_upload_label,
        &a.copyright_label,
        &a.allowed_upload_label,
    ]
    .into_iter()
    .cloned()
    .collect();
    let title_strip = cfg.inews.cross_day_title_match.then_some(strip.as_slice());

    let hold_auto_write = days.has_dividers && title_strip.is_some() && days.previous.is_none();
    let warning = if !days.has_dividers {
        Some("協作文件裡找不到任何日期分隔線（==========MMDD==========），改成比對整份文件：跨天重複使用的 slug 可能被誤判為已上傳。".to_string())
    } else if hold_auto_write {
        Some(format!("協作文件裡找不到前一天 {previous} 的日期分隔線：前一天已上傳的重播會被當成新稿，這一輪不自動寫入，請確認後手動寫入。"))
    } else {
        None
    };
    let header_to_add = match (&days.today, cfg.inews.auto_date_header) {
        (None, true) => days.today_header.clone(),
        _ => None,
    };

    // 依傳入順序回傳，供前端按位置配對同名異時稿件。
    let ranges = {
        let r = lock_or_recover(&state.show_ranges);
        if r.0 == today {
            r.1.clone()
        } else {
            Default::default()
        }
    };
    let mut counts = [0usize; 5];
    let mut suspects = Vec::new();
    let results: Vec<MatchResultDto> = entries
        .iter()
        .map(|e| {
            let q = EntryQuery {
                slug: &e.slug,
                time: &e.time,
                title: &e.title,
                show: &e.show,
                range: ranges.get(&e.show),
                divider_position: cfg.inews.divider_position,
            };
            let r = match_in_days(
                q,
                &days,
                &doc_text,
                &cfg.markers.refresh_keywords,
                title_strip,
            );
            counts[match r.status {
                MatchStatus::ToCut => 0,
                MatchStatus::InDoc => 1,
                MatchStatus::KeepRefresh | MatchStatus::PreListed => 2,
                MatchStatus::Removed => 3,
            }] += 1;
            counts[4] += r.cross_day as usize;
            if r.status == MatchStatus::ToCut {
                let prev = previous_day_lines(&e.slug, &days, &strip);
                if !prev.is_empty() {
                    let theirs: Vec<String> = prev
                        .iter()
                        .map(|(line, t)| format!("「{line}」→{t}"))
                        .collect();
                    suspects.push(format!(
                        "{}｜這則標題「{}」→{}｜前一天 {}",
                        e.slug,
                        e.title,
                        normalize_title(&e.title, &strip),
                        theirs.join("、")
                    ));
                }
            }
            MatchResultDto {
                slug: e.slug.clone(),
                status: match r.status {
                    MatchStatus::ToCut => "to_cut",
                    MatchStatus::InDoc => "in_doc",
                    MatchStatus::KeepRefresh | MatchStatus::PreListed => "keep_refresh",
                    MatchStatus::Removed => "removed",
                }
                .to_string(),
                prelisted: r.status == MatchStatus::PreListed,
                matched_line: r.matched_line,
                cross_day: r.cross_day,
                same_show_in_doc: r.same_show_in_doc,
                prior_refresh_count: r.prior_refresh_count,
            }
        })
        .collect();

    if !is_quiet {
        let found = |s: &Option<String>| {
            s.as_ref()
                .map_or("找不到".to_string(), |t| format!("{} 行", t.lines().count()))
        };
        let mut log = vec![format!(
            "[比對] 播出日 {today}：{}・前一天 {previous}：{}・跨天標題比對{}・文件 {} 行｜{} 則：待處理 {}、已在文件 {}、要重貼 {}、已剔除 {}（其中跨天 {}）",
            found(&days.today),
            found(&days.previous),
            if title_strip.is_some() { "開" } else { "關" },
            doc_text.lines().count(),
            entries.len(),
            counts[0],
            counts[1],
            counts[2],
            counts[3],
            counts[4],
        )];
        if let Some(w) = &warning {
            log.push(format!("[比對] 警告：{w}"));
        }
        log.extend(
            suspects
                .iter()
                .map(|s| format!("[比對] 前一天有同 slug，當新稿寫：{s}")),
        );
        let log = log.join("\n");
        let mut last = lock_or_recover(&state.last_compare_log);
        if *last != log {
            for line in log.lines() {
                log_decision(line);
            }
            *last = log;
        }
        drop(last);

        if days.today.is_some() || header_to_add.is_some() {
            let to_save = {
                let mut st = lock_or_recover(&state.inews);
                st.mark_sweeps_compared(&today).then(|| st.saved(&today))
            };
            if let (Some(saved), Some(path)) =
                (to_save, crate::storage::state_file("inews-session.json"))
            {
                if let Err(e) = crate::inews_cmds::save_inews_session(&path, &saved) {
                    log_decision(&format!("[錯誤] 更新 inews-session.json 失敗：{e}"));
                }
            }
        }
    }

    Ok(CompareDto {
        results,
        day: CompareDayDto {
            today: today.clone(),
            today_found: days.today.is_some(),
            header_to_add,
            warning,
            hold_auto_write,
            prelist_wanted: !cfg.inews.prelist_queue.trim().is_empty()
                && news_script_core::doc_match::prelist_wanted(&doc_text, &today, &previous),
            bulk_hold_seconds,
        },
    })
}

#[derive(Serialize)]
pub struct EveningMatchDto {
    slug: String,
    status: String, // "hit" | "no_online" | "unclaimed" | "not_found"
    matched_line: Option<String>,
    doc_title: Option<String>,
}

#[tauri::command]
pub async fn compare_evening(
    window: tauri::Window,
    app: tauri::AppHandle,
    state: tauri::State<'_, AppState>,
    slugs: Vec<String>,
    mmdd: String,
) -> Result<Vec<EveningMatchDto>, String> {
    use news_script_core::doc_match::{date_section, extract_doc_titles, match_evening, EveningStatus};
    require_main_window(&window)?;
    let doc_text = scrape_collab_text(&app, &state).await?;
    let section = date_section(&doc_text, &mmdd).ok_or_else(|| {
        format!("協作文件裡找不到 {mmdd} 的日期分隔線（========{mmdd}========），請確認日期。")
    })?;
    let mut titles = std::collections::HashMap::new();
    for entry in extract_doc_titles(&section) {
        titles.insert(entry.header, entry.title);
    }
    let markers = lock_or_recover(&state.config)
        .evening
        .no_online_markers
        .clone();
    Ok(slugs
        .into_iter()
        .map(|slug| {
            let r = match_evening(&slug, &section, &markers);
            let doc_title = r
                .matched_line
                .as_deref()
                .and_then(|line| titles.get(line).cloned());
            EveningMatchDto {
                slug,
                status: match r.status {
                    EveningStatus::Hit => "hit",
                    EveningStatus::NoOnline => "no_online",
                    EveningStatus::Unclaimed => "unclaimed",
                    EveningStatus::NotFound => "not_found",
                }
                .to_string(),
                matched_line: r.matched_line,
                doc_title,
            }
        })
        .collect())
}
