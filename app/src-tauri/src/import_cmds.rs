//! 資料夾匯入、檔案對話框、標點正規化與 Gemini 關鍵字產生。

use crate::storage::{
    api_key_from_keyring, keyring_delete, keyring_set, resolve_api_key, KEYRING_USER,
};
use crate::{inews, lock_or_recover, require_main_window, weather, AppState};
use news_script_core::config::Config;
use news_script_core::gemini::{self, GeminiConfig};
use news_script_core::model::{NewsEntry, Outcome};
use news_script_core::{import_files, parse};
use serde::{Deserialize, Serialize};
use tauri::Emitter;
use tauri_plugin_dialog::DialogExt;

#[derive(Serialize, Clone)]
#[serde(tag = "kind")]
pub(crate) enum EntryDto {
    Passed(EntryFields),
    UnknownStyle(EntryFields),
    NeedsManualContent(EntryFields),
    FilteredByStyle(EntryFields),
    ParseFailed(EntryFields),
}

#[derive(Serialize, Clone)]
pub(crate) struct EntryFields {
    file_name: String,
    slug: String,
    style: String,
    time: String,
    group: String,
    title: String,
    slug_marker: String,
    tel_marker: String,
    body: String,
    raw_title: String,
    raw_body: String,
    warnings: Vec<String>,
}

impl From<&NewsEntry> for EntryFields {
    fn from(e: &NewsEntry) -> Self {
        EntryFields {
            file_name: e.file_name.clone(),
            slug: e.slug.clone(),
            style: e.style.clone(),
            time: e.time.clone(),
            group: e.group.clone(),
            title: e.title.clone(),
            slug_marker: e.slug_marker.clone(),
            tel_marker: e.tel_marker.clone(),
            body: e.body.clone(),
            raw_title: e.raw_title.clone(),
            raw_body: e.raw_body.clone(),
            warnings: e.warnings.clone(),
        }
    }
}

#[derive(Serialize)]
pub struct ImportSummaryDto {
    pub(crate) total_files: usize,
    pub(crate) loaded: usize,
    pub(crate) passed: usize,
    pub(crate) filtered: usize,
    pub(crate) unknown: usize,
    pub(crate) needs_manual: usize,
    pub(crate) failed: usize,
    pub(crate) entries: Vec<EntryDto>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(crate) inews: Option<inews::InewsMeta>,
}

fn read_txt_files(folder: &str) -> std::io::Result<Vec<(String, String)>> {
    let mut files = Vec::new();
    for entry in std::fs::read_dir(folder)? {
        let entry = entry?;
        let path = entry.path();
        if path.is_file()
            && path
                .extension()
                .and_then(|e| e.to_str())
                .is_some_and(|e| e.eq_ignore_ascii_case("txt"))
        {
            let name = path.file_name().unwrap().to_string_lossy().to_string();
            let bytes = std::fs::read(&path)?;
            let text = parse::decode_and_normalize(&bytes);
            files.push((name, text));
        }
    }
    files.sort_by(|a, b| a.0.cmp(&b.0));
    Ok(files)
}

/// 資料夾與 iNEWS 匯入共用同一套規則，避免兩條路徑對稿件判定分歧。
pub(crate) async fn import_texts(files: &[(String, String)], cfg: &Config) -> ImportSummaryDto {
    let total_files = files.len();
    let mut summary = import_files(files, cfg);
    weather::fill_manual_weather(&mut summary.needs_manual).await;
    // 補完氣象署內文後仍無內文的才由 pass_weather_without_body 移入通過。
    news_script_core::pass_weather_without_body(&mut summary);

    let mut entries = Vec::new();
    for e in &summary.passed {
        entries.push(EntryDto::Passed(e.into()));
    }
    for o in &summary.unknown {
        if let Outcome::UnknownStyle(e) = o {
            entries.push(EntryDto::UnknownStyle(e.into()));
        }
    }
    for o in &summary.needs_manual {
        if let Outcome::NeedsManualContent(e) = o {
            entries.push(EntryDto::NeedsManualContent(e.into()));
        }
    }
    for o in &summary.filtered {
        if let Outcome::FilteredByStyle(e) = o {
            entries.push(EntryDto::FilteredByStyle(e.into()));
        }
    }
    for o in &summary.failed {
        if let Outcome::ParseFailed { entry, .. } = o {
            entries.push(EntryDto::ParseFailed(entry.as_ref().into()));
        }
    }

    ImportSummaryDto {
        total_files,
        loaded: summary.loaded,
        passed: summary.passed.len(),
        filtered: summary.filtered.len(),
        unknown: summary.unknown.len(),
        needs_manual: summary.needs_manual.len(),
        failed: summary.failed.len(),
        entries,
        inews: None,
    }
}

#[tauri::command]
pub async fn import_folder(
    window: tauri::Window,
    state: tauri::State<'_, AppState>,
    folder: String,
) -> Result<ImportSummaryDto, String> {
    require_main_window(&window)?;
    let files = read_txt_files(&folder).map_err(|e| e.to_string())?;
    let cfg = lock_or_recover(&state.config).clone();
    Ok(import_texts(&files, &cfg).await)
}

#[tauri::command]
pub async fn pick_folder(
    window: tauri::Window,
    app: tauri::AppHandle,
    start_dir: Option<String>,
) -> Result<Option<String>, String> {
    require_main_window(&window)?;
    let (tx, rx) = std::sync::mpsc::channel();
    let mut dialog = app.dialog().file();
    if let Some(dir) = start_dir.filter(|d| !d.trim().is_empty()) {
        dialog = dialog.set_directory(dir);
    }
    dialog.pick_folder(move |path| {
        let _ = tx.send(path);
    });
    let picked = tauri::async_runtime::spawn_blocking(move || rx.recv().ok().flatten())
        .await
        .map_err(|e| e.to_string())?;
    Ok(picked.map(|p| p.to_string()))
}

#[tauri::command]
pub fn clear_folder(window: tauri::Window, folder: String) -> Result<usize, String> {
    require_main_window(&window)?;
    let path = std::path::Path::new(&folder);
    if !path.is_dir() {
        return Err("找不到這個資料夾".to_string());
    }
    let mut deleted = 0usize;
    for entry in std::fs::read_dir(path).map_err(|e| e.to_string())? {
        let entry = entry.map_err(|e| e.to_string())?;
        let p = entry.path();
        if p.is_file()
            && p.extension()
                .and_then(|e| e.to_str())
                .is_some_and(|e| e.eq_ignore_ascii_case("txt"))
        {
            std::fs::remove_file(&p).map_err(|e| e.to_string())?;
            deleted += 1;
        }
    }
    Ok(deleted)
}

#[tauri::command]
pub async fn save_text_file(
    window: tauri::Window,
    app: tauri::AppHandle,
    default_name: String,
    content: String,
) -> Result<bool, String> {
    require_main_window(&window)?;
    let (tx, rx) = std::sync::mpsc::channel();
    app.dialog()
        .file()
        .set_file_name(&default_name)
        .add_filter("Text", &["txt"])
        .save_file(move |path| {
            let _ = tx.send(path);
        });
    let path = tauri::async_runtime::spawn_blocking(move || rx.recv().map_err(|e| e.to_string()))
        .await
        .map_err(|e| e.to_string())??;
    match path {
        Some(p) => {
            let path_buf = p.into_path().map_err(|e| e.to_string())?;
            std::fs::write(path_buf, content).map_err(|e| e.to_string())?;
            Ok(true)
        }
        None => Ok(false),
    }
}

#[derive(Serialize)]
pub struct NormalizeResultDto {
    text: String,
    warnings: Vec<String>,
}

#[tauri::command]
pub fn normalize_text(
    window: tauri::Window,
    state: tauri::State<AppState>,
    text: String,
    is_title: Option<bool>,
) -> Result<NormalizeResultDto, String> {
    require_main_window(&window)?;
    let cfg = lock_or_recover(&state.config);
    let result = if is_title.unwrap_or(false) {
        news_script_core::punctuation::normalize_title(&text, &cfg.punctuation)
    } else {
        news_script_core::punctuation::normalize(&text, &cfg.punctuation)
    };
    Ok(NormalizeResultDto {
        text: result.text,
        warnings: result.warnings,
    })
}

#[derive(Serialize)]
pub struct ApiKeyStatus {
    has_key: bool,
    source: String, // "keyring" | "env" | "none"
}

#[tauri::command]
pub fn get_api_key_status(window: tauri::Window) -> Result<ApiKeyStatus, String> {
    require_main_window(&window)?;
    Ok(if api_key_from_keyring().is_some() {
        ApiKeyStatus {
            has_key: true,
            source: "keyring".into(),
        }
    } else if gemini::api_key_from_env().is_some() {
        ApiKeyStatus {
            has_key: true,
            source: "env".into(),
        }
    } else {
        ApiKeyStatus {
            has_key: false,
            source: "none".into(),
        }
    })
}

#[tauri::command]
pub fn set_api_key(window: tauri::Window, key: String) -> Result<(), String> {
    require_main_window(&window)?;
    if key.trim().is_empty() {
        return Err("API key 不能是空白".to_string());
    }
    keyring_set(KEYRING_USER, key.trim())
}

#[tauri::command]
pub fn clear_api_key(window: tauri::Window) -> Result<(), String> {
    require_main_window(&window)?;
    keyring_delete(KEYRING_USER)
}

#[derive(Deserialize)]
pub struct KeywordRequest {
    id: String,
    title: String,
    body: String,
}

#[derive(Serialize, Clone)]
struct KeywordProgress {
    done: usize,
    total: usize,
    current: String,
}

#[derive(Serialize)]
pub struct KeywordResult {
    id: String,
    keywords: Option<Vec<String>>,
    error: Option<String>,
}

const GEMINI_TRANSPORT_ABORT_STREAK: usize = 2;

fn build_gemini_client() -> reqwest::Client {
    reqwest::Client::builder()
        .connect_timeout(std::time::Duration::from_secs(10))
        .timeout(std::time::Duration::from_secs(30))
        .build()
        .expect("failed to build HTTP client")
}

/// 循序執行 Gemini 批次請求並在連續 `max_transport_streak` 筆連線錯誤時短路，
/// 避免公司網路斷線期間以 15 × 90 秒鎖住自動刷新。
pub(crate) async fn run_transport_guarded_items<T, R>(
    items: Vec<T>,
    max_transport_streak: usize,
    mut on_progress: impl FnMut(usize, usize, &T),
    mut run_one: impl FnMut(
        T,
    ) -> std::pin::Pin<
        Box<dyn std::future::Future<Output = (bool, String, R)> + Send>,
    >,
    mut make_skipped: impl FnMut(T, String) -> R,
) -> Vec<R> {
    let total = items.len();
    let mut results = Vec::with_capacity(total);
    let mut transport_streak = 0usize;
    let mut abort_reason: Option<String> = None;

    for (idx, item) in items.into_iter().enumerate() {
        on_progress(idx, total, &item);
        if let Some(reason) = &abort_reason {
            results.push(make_skipped(
                item,
                format!("連線連續失敗，已略過本批剩餘項目（下一輪會再試）：{reason}"),
            ));
            continue;
        }
        let (is_transport_err, err_msg, res) = run_one(item).await;
        if is_transport_err {
            transport_streak += 1;
            if max_transport_streak > 0 && transport_streak >= max_transport_streak {
                abort_reason = Some(err_msg);
            }
        } else {
            transport_streak = 0;
        }
        results.push(res);
    }
    results
}

fn resolve_gemini_config(state: &tauri::State<AppState>) -> Result<GeminiConfig, String> {
    let api_key = resolve_api_key()
        .ok_or_else(|| "尚未設定 Gemini API key，請到設定頁輸入。".to_string())?;
    let model = lock_or_recover(&state.config).gemini.model.clone();
    Ok(GeminiConfig { api_key, model })
}

#[tauri::command]
pub async fn generate_keywords(
    window: tauri::Window,
    state: tauri::State<'_, AppState>,
    title: String,
    body: String,
    count: usize,
) -> Result<Vec<String>, String> {
    require_main_window(&window)?;
    let gemini_cfg = resolve_gemini_config(&state)?;
    let client = build_gemini_client();
    gemini::generate_keywords(&client, &gemini_cfg, &title, &body, count)
        .await
        .map_err(|e| e.to_string())
}

async fn run_keyword_batch<T, R>(
    window: &tauri::Window,
    state: &tauri::State<'_, AppState>,
    items: Vec<T>,
    label_of: impl Fn(usize, &T) -> String,
    mut run: impl FnMut(
        reqwest::Client,
        std::sync::Arc<GeminiConfig>,
        T,
    ) -> std::pin::Pin<Box<dyn std::future::Future<Output = R> + Send>>,
) -> Result<Vec<R>, String> {
    let gemini_cfg = std::sync::Arc::new(resolve_gemini_config(state)?);
    let client = build_gemini_client();
    let total = items.len();
    let mut results = Vec::with_capacity(total);
    for (idx, item) in items.into_iter().enumerate() {
        let _ = window.emit(
            "keyword-progress",
            KeywordProgress {
                done: idx,
                total,
                current: label_of(idx, &item),
            },
        );
        results.push(run(client.clone(), std::sync::Arc::clone(&gemini_cfg), item).await);
    }
    let _ = window.emit(
        "keyword-progress",
        KeywordProgress {
            done: total,
            total,
            current: String::new(),
        },
    );
    Ok(results)
}

/// 循序執行以避開 Gemini 速率限制；單則失敗只記在該筆結果中，連續連線失敗則短路跳過剩餘項目。
#[tauri::command]
pub async fn generate_keywords_batch(
    window: tauri::Window,
    state: tauri::State<'_, AppState>,
    items: Vec<KeywordRequest>,
    count: usize,
) -> Result<Vec<KeywordResult>, String> {
    require_main_window(&window)?;
    let gemini_cfg = std::sync::Arc::new(resolve_gemini_config(&state)?);
    let client = build_gemini_client();
    let total = items.len();
    let results = run_transport_guarded_items(
        items,
        GEMINI_TRANSPORT_ABORT_STREAK,
        |idx, total, item| {
            let _ = window.emit(
                "keyword-progress",
                KeywordProgress {
                    done: idx,
                    total,
                    current: item.title.clone(),
                },
            );
        },
        |item| {
            let client = client.clone();
            let cfg = std::sync::Arc::clone(&gemini_cfg);
            Box::pin(async move {
                match gemini::generate_keywords(&client, &cfg, &item.title, &item.body, count).await
                {
                    Ok(keywords) => (
                        false,
                        String::new(),
                        KeywordResult {
                            id: item.id,
                            keywords: Some(keywords),
                            error: None,
                        },
                    ),
                    Err(e) => {
                        let is_transport = matches!(e, gemini::GeminiError::Transport(_));
                        let msg = e.to_string();
                        (
                            is_transport,
                            msg.clone(),
                            KeywordResult {
                                id: item.id,
                                keywords: None,
                                error: Some(msg),
                            },
                        )
                    }
                }
            })
        },
        |item, skip_msg| KeywordResult {
            id: item.id,
            keywords: None,
            error: Some(skip_msg),
        },
    )
    .await;
    let _ = window.emit(
        "keyword-progress",
        KeywordProgress {
            done: total,
            total,
            current: String::new(),
        },
    );
    Ok(results)
}

#[derive(Deserialize)]
pub struct GroupKeywordRequest {
    id: String,
    header: String,
    titles: Vec<String>,
}

#[derive(Serialize)]
pub struct GroupKeywordResult {
    id: String,
    keywords: Option<Vec<String>>,
    error: Option<String>,
}

/// 晚報以組為單位循序產生關鍵字（同批次速率限制與單筆隔離規則）。
#[tauri::command]
pub async fn generate_group_keywords(
    window: tauri::Window,
    state: tauri::State<'_, AppState>,
    groups: Vec<GroupKeywordRequest>,
    count: usize,
) -> Result<Vec<GroupKeywordResult>, String> {
    require_main_window(&window)?;
    run_keyword_batch(
        &window,
        &state,
        groups,
        |idx, _| format!("第 {} 組", idx + 1),
        |client, cfg, group| {
            Box::pin(async move {
                match gemini::generate_group_keywords(
                    &client,
                    &cfg,
                    &group.header,
                    &group.titles,
                    count,
                )
                .await
                {
                    Ok(words) => GroupKeywordResult {
                        id: group.id,
                        keywords: Some(words),
                        error: None,
                    },
                    Err(e) => GroupKeywordResult {
                        id: group.id,
                        keywords: None,
                        error: Some(e.to_string()),
                    },
                }
            })
        },
    )
    .await
}
