//! iNEWS 匯入、搜尋、預列、帳密管理與晚報紀錄讀取指令。

use crate::import_cmds::{import_texts, ImportSummaryDto};
use crate::storage::{
    app_subdir, inews_credentials, keyring_delete, keyring_set, log_decision, state_file,
    KEYRING_INEWS_PASS, KEYRING_INEWS_USER,
};
use crate::{inews, lock_or_recover, require_main_window, AppState};
use news_script_core::config::Config;
use serde::Serialize;

pub(crate) fn parse_broadcast_day_start_secs(hhmm: &str) -> i64 {
    inews::day_offset(hhmm).num_seconds()
}

pub(crate) fn load_inews_session(
    path: &std::path::Path,
    today: &str,
    log_dir: Option<&std::path::Path>,
) -> Option<inews::SavedSession> {
    if !path.exists() {
        return None;
    }
    match std::fs::read_to_string(path) {
        Ok(text) => match serde_json::from_str::<inews::SavedSession>(&text) {
            Ok(saved) if saved.day == today => Some(saved),
            Ok(_) => None,
            Err(e) => {
                if let Some(dir) = log_dir {
                    inews::append_log(
                        dir,
                        &format!("[錯誤] 讀取 inews-session.json 失敗（已忽略損毀檔案）：{e}"),
                    );
                }
                None
            }
        },
        Err(e) => {
            if let Some(dir) = log_dir {
                inews::append_log(dir, &format!("[錯誤] 讀取 inews-session.json 失敗：{e}"));
            }
            None
        }
    }
}

pub(crate) fn save_inews_session(
    path: &std::path::Path,
    saved: &inews::SavedSession,
) -> Result<(), String> {
    let json = serde_json::to_string(saved)
        .map_err(|e| format!("序列化 inews-session.json 失敗：{e}"))?;
    crate::atomic_write(path, &json)
}

#[tauri::command]
pub async fn import_inews(
    window: tauri::Window,
    state: tauri::State<'_, AppState>,
    auto: Option<bool>,
    session_start: Option<bool>,
) -> Result<ImportSummaryDto, String> {
    require_main_window(&window)?;
    let cfg = lock_or_recover(&state.config).clone();
    let creds = inews_credentials()?;
    let shared = state.inews.clone();
    let inews_cfg = cfg.inews.clone();
    let mode = if auto.unwrap_or(false) {
        inews::FetchMode::Auto {
            session_start: session_start.unwrap_or(false),
        }
    } else {
        inews::FetchMode::Manual
    };
    let log_dir = app_subdir("logs");
    let state_file = state_file("inews-session.json");
    let rundown_dir = app_subdir("rundown");
    let search_dir = app_subdir("search");
    let (day, _) = inews::broadcast_days(inews::taipei_now(), &inews_cfg.broadcast_day_start);
    let ranges_day = day.clone();
    let fetched = tauri::async_runtime::spawn_blocking(move || {
        let mut st = shared.lock().unwrap_or_else(|p| p.into_inner());
        if let inews::FetchMode::Auto { session_start } = mode {
            // 只接續同一個播出日的狀態：隔天的同名節次是另一節。
            let saved = state_file
                .as_deref()
                .filter(|_| session_start)
                .and_then(|f| load_inews_session(f, &day, log_dir.as_deref()));
            st.set_resume(saved);
        }
        let mut r = st.fetch(&inews_cfg, &creds, inews::taipei_seconds_of_day(), mode);
        if let (Ok(_), inews::FetchMode::Auto { .. }, Some(f)) = (&r, mode, &state_file) {
            if let Err(e) = save_inews_session(f, &st.saved(&day)) {
                if let Some(dir) = &log_dir {
                    inews::append_log(dir, &format!("[錯誤] 寫入 inews-session.json 失敗：{e}"));
                }
            }
        }
        if let Some(dir) = &log_dir {
            let tag = if mode == inews::FetchMode::Manual {
                "[手動]"
            } else {
                "[自動]"
            };
            match &r {
                Ok(f) => {
                    inews::append_log(dir, &format!("{tag} {}", f.log_line));
                    for line in &f.extra_logs {
                        inews::append_log(dir, line);
                    }
                    if let Some(json) = &f.anomaly_dump {
                        let stamp = inews::taipei_now().format("%Y%m%d-%H%M%S");
                        let _ = std::fs::write(dir.join(format!("anomaly-{stamp}.json")), json);
                    }
                }
                Err(e) => inews::append_log(dir, &format!("{tag} 錯誤：{e}")),
            }
        }
        if let Ok(f) = &mut r {
            let snapshots = std::mem::take(&mut f.rundown);
            let written = rundown_dir.as_ref().map(|dir| {
                std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
                    inews::write_rundown(
                        dir,
                        inews::taipei_now(),
                        &inews_cfg.broadcast_day_start,
                        snapshots,
                    )
                }))
                .unwrap_or_else(|_| Err("寫入時發生未預期錯誤".to_string()))
            });
            if let (Some(Err(e)), Some(dir)) = (written, &log_dir) {
                inews::append_log(dir, &format!("[rundown] 警告：寫入 rundown JSON 失敗：{e}"));
            }
            let search = std::mem::take(&mut f.search);
            let written = search_dir.as_ref().map(|dir| {
                std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
                    inews::write_search(
                        dir,
                        inews::taipei_now(),
                        &inews_cfg.broadcast_day_start,
                        search,
                    )
                }))
                .unwrap_or_else(|_| Err("寫入時發生未預期錯誤".to_string()))
            });
            if let (Some(Err(e)), Some(dir)) = (written, &log_dir) {
                inews::append_log(dir, &format!("[搜尋紀錄] 警告：寫入失敗：{e}"));
            }
        }
        r
    })
    .await
    .map_err(|e| e.to_string())??;
    {
        let mut ranges = lock_or_recover(&state.show_ranges);
        if ranges.0 != ranges_day {
            *ranges = (ranges_day, Default::default());
        }
        for r in fetched.ranges {
            ranges.1.insert(r.show.clone(), r);
        }
    }
    let mut dto = import_texts(&fetched.files, &cfg).await;
    dto.inews = Some(fetched.meta);
    Ok(dto)
}

#[derive(Serialize)]
pub struct SlugSearchDto {
    date: String,
    shows: usize,
    stories: usize,
    hits: Vec<news_script_core::search::SlugHit>,
}

#[tauri::command]
pub fn search_rundown_slugs(
    window: tauri::Window,
    state: tauri::State<'_, AppState>,
    query: String,
) -> Result<SlugSearchDto, String> {
    require_main_window(&window)?;
    let day_start = lock_or_recover(&state.config)
        .inews
        .broadcast_day_start
        .clone();
    let dir = app_subdir("search").ok_or_else(|| "找不到搜尋紀錄資料夾路徑".to_string())?;
    let date = inews::broadcast_date(inews::taipei_now(), &day_start);
    let path = dir.join(date.format("%Y%m%d").to_string()).join("index.json");
    let mut day = match std::fs::read_to_string(&path) {
        Ok(text) => news_script_core::search::SearchDay::from_json(&text)
            .map_err(|e| format!("讀不懂 {}：{e}", path.display()))?,
        Err(_) => news_script_core::search::SearchDay::default(),
    };
    // 補入同日較早節次的剪輯 rundown 檔，確保當日全節次皆可搜尋。
    if let Some(rundown) = app_subdir("rundown")
        .and_then(|dir| {
            std::fs::read_to_string(dir.join(format!("{}.json", date.format("%Y%m%d")))).ok()
        })
        .and_then(|text| news_script_core::rundown::RundownDay::from_json(&text).ok())
    {
        day.fill_from_rundown(&rundown);
    }
    let hits = news_script_core::search::search_slugs(&day, &query, |show| {
        inews::show_day_order(&day_start, show)
    });
    Ok(SlugSearchDto {
        date: date.format("%Y-%m-%d").to_string(),
        shows: day.shows.len(),
        stories: day.shows.values().map(Vec::len).sum(),
        hits,
    })
}

#[derive(Serialize)]
pub struct EveningRecordsDto {
    summary: ImportSummaryDto,
    picked: usize,
    missing: Vec<String>,
    from: String,
    to: String,
    source: String,
    fallback_reason: String,
}

type EveningPick = (Vec<(String, String)>, usize, Vec<String>);

fn evening_from_records(
    cfg: &Config,
    day: chrono::NaiveDate,
    from: &str,
    to: &str,
) -> Result<Result<EveningPick, String>, String> {
    let date = day.format("%Y-%m-%d");
    let dir = app_subdir("search").ok_or_else(|| "找不到搜尋紀錄資料夾路徑".to_string())?;
    let path = dir.join(day.format("%Y%m%d").to_string()).join("index.json");
    let Ok(text) = std::fs::read_to_string(&path) else {
        return Ok(Err(format!(
            "這台電腦沒有 {date} 的本地紀錄（那天 App 沒開著，或已超過保留天數）"
        )));
    };
    let search_day = news_script_core::search::SearchDay::from_json(&text)
        .map_err(|e| format!("讀不懂 {}：{e}", path.display()))?;
    let show = cfg.evening.inews_show.trim();
    let show_filter = (!show.is_empty()).then_some(show);
    let picked = news_script_core::search::stories_in_window_for_show(
        &search_day,
        from,
        to,
        show_filter,
    );
    if picked.is_empty() {
        let scope = if show.is_empty() {
            String::new()
        } else {
            format!("{show} 節 ")
        };
        return Ok(Err(format!(
            "這台電腦 {date} 的本地紀錄裡沒有 {scope}{from}～{to} 播出的稿（那段時間 App 可能沒開著）"
        )));
    }
    let mut files = Vec::new();
    let mut missing = Vec::new();
    let mut names = Vec::new();
    for (_, s) in &picked {
        match inews::read_search_story(&dir, day, &s.id, &s.version) {
            Some(raw) => {
                let story = news_script_core::inews::parse_nsml(&raw);
                let fill = (cfg.inews.fill_computed_time && !s.air_time.is_empty())
                    .then_some(s.air_time.as_str());
                files.push(news_script_core::inews::story_to_text(&story, fill));
                names.push(story.title().to_string());
            }
            None => missing.push(s.slug.clone()),
        }
    }
    let file_names = news_script_core::inews::unique_file_names(&names);
    Ok(Ok((
        file_names.into_iter().zip(files).collect(),
        picked.len(),
        missing,
    )))
}

async fn evening_from_inews(
    cfg: &Config,
    state: &tauri::State<'_, AppState>,
    from: &str,
    to: &str,
) -> Result<(Vec<(String, String)>, usize, String), String> {
    let creds = inews_credentials().map_err(|e| format!("沒辦法連 iNEWS（{e}）"))?;
    let show = cfg.evening.inews_show.trim().to_string();
    let shared = state.inews.clone();
    let inews_cfg = cfg.inews.clone();
    let show2 = show.clone();
    let rows = tauri::async_runtime::spawn_blocking(move || {
        let mut st = shared.lock().unwrap_or_else(|p| p.into_inner());
        st.read_show_with_air_times(&inews_cfg, &creds, &show2)
    })
    .await
    .map_err(|e| format!("讀 iNEWS {show} 節時出錯（{e}）"))?
    .map_err(|e| format!("讀 iNEWS {show} 節失敗（{e}）"))?;
    let bds = parse_broadcast_day_start_secs(&cfg.inews.broadcast_day_start);
    let shift = |s: i64| if s < bds { s + 86_400 } else { s };
    let now_adj = shift(i64::from(inews::taipei_seconds_of_day()));
    // 同 slug 保留 rundown 順序最後一筆，避免重複出現在晚報清單
    let mut picked: Vec<(String, i64, news_script_core::inews::NsmlStory)> = Vec::new();
    for (t, secs, story) in rows {
        if !(news_script_core::search::air_time_in_window(&t, from, to) && shift(secs) <= now_adj) {
            continue;
        }
        let key = news_script_core::search::fold_lower_ws(story.title());
        if !key.is_empty() {
            picked.retain(|(_, _, prev)| {
                news_script_core::search::fold_lower_ws(prev.title()) != key
            });
        }
        picked.push((t, secs, story));
    }
    if picked.is_empty() {
        return Err(format!(
            "iNEWS {show} 節裡目前沒有 {from}～{to} 已播出的稿"
        ));
    }
    let mut files = Vec::new();
    let mut names = Vec::new();
    for (t, _, story) in &picked {
        let fill = cfg.inews.fill_computed_time.then_some(t.as_str());
        files.push(news_script_core::inews::story_to_text(story, fill));
        names.push(story.title().to_string());
    }
    let file_names = news_script_core::inews::unique_file_names(&names);
    let count = picked.len();
    Ok((file_names.into_iter().zip(files).collect(), count, show))
}

/// 今天優先直讀 iNEWS 晚報節次（確保各台結果一致），離線或過去日期自動改讀本地紀錄。
#[tauri::command]
pub async fn load_evening_from_records(
    window: tauri::Window,
    state: tauri::State<'_, AppState>,
    date: String,
) -> Result<EveningRecordsDto, String> {
    require_main_window(&window)?;
    let cfg = lock_or_recover(&state.config).clone();
    let day = chrono::NaiveDate::parse_from_str(date.trim(), "%Y-%m-%d")
        .map_err(|_| format!("日期格式不對：{date}"))?;
    let (from, to) = (
        cfg.evening.window_start.trim().to_string(),
        cfg.evening.window_end.trim().to_string(),
    );
    let now = inews::taipei_now();
    let today = inews::broadcast_date(now, &cfg.inews.broadcast_day_start);

    let fallback_reason = if day == today {
        match evening_from_inews(&cfg, &state, &from, &to).await {
            Ok((files, picked, show)) => {
                let summary = import_texts(&files, &cfg).await;
                log_decision(&format!(
                    "[晚報] 直接讀 iNEWS {show} 節抓 {date} {from}～{to} 已播出的稿：{picked} 則"
                ));
                return Ok(EveningRecordsDto {
                    summary,
                    picked,
                    missing: Vec::new(),
                    from,
                    to,
                    source: format!("iNEWS {show} 節"),
                    fallback_reason: String::new(),
                });
            }
            Err(reason) => reason,
        }
    } else {
        format!(
            "iNEWS 上只有今天（{}）的 rundown，讀不到 {date} 的稿",
            today.format("%Y-%m-%d")
        )
    };

    match evening_from_records(&cfg, day, &from, &to)? {
        Ok((files, picked, missing)) => {
            let summary = import_texts(&files, &cfg).await;
            log_decision(&format!(
                "[晚報] {fallback_reason}，改從本地紀錄抓 {date} {from}～{to}：{picked} 則，缺原文 {} 則",
                missing.len()
            ));
            Ok(EveningRecordsDto {
                summary,
                picked,
                missing,
                from,
                to,
                source: "本地紀錄".into(),
                fallback_reason,
            })
        }
        Err(local_err) => {
            let msg = format!(
                "{fallback_reason}；{local_err}。請改用「更多 → 匯入資料夾」匯入從 iNEWS 匯出的晚報稿。"
            );
            log_decision(&format!("[晚報] {date} 抓不到：{msg}"));
            Err(msg)
        }
    }
}

#[derive(Serialize)]
pub struct LoadedStoryDto {
    summary: ImportSummaryDto,
    key: String,
    version: String,
    show: String,
    source: String,
}

#[tauri::command]
pub async fn load_rundown_story(
    window: tauri::Window,
    state: tauri::State<'_, AppState>,
    show: String,
    slug: String,
    id: String,
    version: String,
    air_time: String,
) -> Result<LoadedStoryDto, String> {
    require_main_window(&window)?;
    let cfg = lock_or_recover(&state.config).clone();
    let date = inews::broadcast_date(inews::taipei_now(), &cfg.inews.broadcast_day_start);
    let local =
        app_subdir("search").and_then(|dir| inews::read_search_story(&dir, date, &id, &version));
    let (story, key, story_version, source) = match local {
        Some(raw) => (
            news_script_core::inews::parse_nsml(&raw),
            id.clone(),
            version.clone(),
            "本地紀錄",
        ),
        None => {
            let creds = inews_credentials()?;
            let shared = state.inews.clone();
            let inews_cfg = cfg.inews.clone();
            let (show2, id2, slug2) = (show.clone(), id.clone(), slug.clone());
            let found = tauri::async_runtime::spawn_blocking(move || {
                let mut st = shared.lock().unwrap_or_else(|p| p.into_inner());
                st.fetch_story(&inews_cfg, &creds, &show2, &id2, &slug2)
            })
            .await
            .map_err(|e| e.to_string())??;
            let Some((entry, story)) = found else {
                return Err(format!(
                    "本地沒有存到「{slug}」的原文，{show} 的 rundown 裡也已經找不到（可能被抽掉或搬到別節）。"
                ));
            };
            (story, entry.story_key(), entry.version().to_string(), "iNEWS")
        }
    };
    let fill = (cfg.inews.fill_computed_time && !air_time.trim().is_empty())
        .then_some(air_time.trim());
    let text = news_script_core::inews::story_to_text(&story, fill);
    let file_name =
        news_script_core::inews::unique_file_names(&[story.title().to_string()]).remove(0);
    let summary = import_texts(&[(file_name, text)], &cfg).await;
    log_decision(&format!("[手動載入] {slug}（{show} {air_time}，{source}）"));
    Ok(LoadedStoryDto {
        summary,
        key,
        version: story_version,
        show,
        source: source.to_string(),
    })
}

#[derive(Serialize)]
pub struct PrelistDto {
    slug: String,
    style: String,
}

#[tauri::command]
pub async fn fetch_prelist(
    window: tauri::Window,
    state: tauri::State<'_, AppState>,
) -> Result<Vec<PrelistDto>, String> {
    require_main_window(&window)?;
    let cfg = lock_or_recover(&state.config).clone();
    let path = cfg.inews.prelist_queue.trim().to_string();
    if path.is_empty() {
        return Ok(Vec::new());
    }
    let creds = inews_credentials()?;
    let shared = state.inews.clone();
    let inews_cfg = cfg.inews.clone();
    let (rows, trace) = tauri::async_runtime::spawn_blocking(move || {
        let mut st = shared.lock().unwrap_or_else(|p| p.into_inner());
        st.read_top_block(&inews_cfg, &creds, &path)
    })
    .await
    .map_err(|e| e.to_string())??;
    let list: Vec<PrelistDto> = rows
        .into_iter()
        .filter(|(slug, _)| news_script_core::clean::slug_timecode(slug).is_some())
        .map(|(slug, style)| PrelistDto { slug, style })
        .collect();
    let names: Vec<&str> = list.iter().map(|p| p.slug.as_str()).collect();
    log_decision(&format!(
        "[預列] 讀 {}：{} 則（{}）",
        cfg.inews.prelist_queue,
        list.len(),
        names.join("、")
    ));
    log_decision(&format!("[預列] 讀取過程：{trace}"));
    Ok(list)
}

#[tauri::command]
pub async fn test_inews_connection(
    window: tauri::Window,
    state: tauri::State<'_, AppState>,
) -> Result<String, String> {
    require_main_window(&window)?;
    let cfg = lock_or_recover(&state.config).inews.clone();
    let creds = inews_credentials()?;
    tauri::async_runtime::spawn_blocking(move || inews::test_connection(&cfg, &creds))
        .await
        .map_err(|e| e.to_string())?
}

#[derive(Serialize)]
pub struct InewsCredentialStatus {
    has_credentials: bool,
    username: String,
}

#[tauri::command]
pub fn get_inews_credential_status(
    window: tauri::Window,
) -> Result<InewsCredentialStatus, String> {
    require_main_window(&window)?;
    Ok(match inews_credentials() {
        Ok(c) => InewsCredentialStatus {
            has_credentials: true,
            username: c.user,
        },
        Err(_) => InewsCredentialStatus {
            has_credentials: false,
            username: String::new(),
        },
    })
}

#[tauri::command]
pub fn set_inews_credentials(
    window: tauri::Window,
    username: String,
    password: String,
) -> Result<(), String> {
    require_main_window(&window)?;
    if username.trim().is_empty() || password.is_empty() {
        return Err("帳號和密碼都不能是空白".to_string());
    }
    keyring_set(KEYRING_INEWS_USER, username.trim())?;
    keyring_set(KEYRING_INEWS_PASS, &password)
}

#[tauri::command]
pub fn clear_inews_credentials(
    window: tauri::Window,
    state: tauri::State<AppState>,
) -> Result<(), String> {
    require_main_window(&window)?;
    for user in [KEYRING_INEWS_USER, KEYRING_INEWS_PASS] {
        keyring_delete(user)?;
    }
    // 下一輪要用新的帳密重新登入，不能沿用舊的連線。
    *lock_or_recover(&state.inews) = inews::InewsState::default();
    Ok(())
}
