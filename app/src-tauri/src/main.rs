#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

mod aired_events;
mod collab_bridge;
mod collab_doc;
mod collab_scripts;
mod cut;
mod cutter;
mod import_cmds;
mod inews;
mod inews_cmds;
mod storage;
mod weather;
mod window_ops;

use std::collections::HashMap;
use std::sync::{Arc, Mutex};

use news_script_core::config::Config;
use news_script_core::doc_match::ShowRange;

pub(crate) use storage::{atomic_write, resolve_api_key};

/// 拿鎖並在毒化時直接取回內部值，避免單一執行緒 panic 導致全 App 連鎖閃退。
pub fn lock_or_recover<T>(m: &Mutex<T>) -> std::sync::MutexGuard<'_, T> {
    m.lock().unwrap_or_else(|poisoned| poisoned.into_inner())
}

pub(crate) type ScrapeReplyTx = tokio::sync::oneshot::Sender<Result<String, String>>;

pub(crate) struct PendingScrape {
    pub(crate) id: u64,
    pub(crate) tx: ScrapeReplyTx,
}

pub(crate) struct AppState {
    pub(crate) config: Mutex<Config>,
    /// 現行協作操作回覆通道（帶請求編號防遲到／錯配覆寫文件）。
    pub(crate) scrape_reply: Mutex<Option<PendingScrape>>,
    /// 協作操作排隊鎖（讀／寫／校正共用同一條回覆通道）。
    pub(crate) collab_turn: tokio::sync::Mutex<()>,
    pub(crate) inews: Arc<Mutex<inews::InewsState>>,
    pub(crate) last_compare_log: Mutex<String>,
    pub(crate) time_fix: Mutex<collab_doc::TimeFixState>,
    pub(crate) bulk: Mutex<collab_doc::BulkWatch>,
    pub(crate) show_ranges: Mutex<(String, HashMap<String, ShowRange>)>,
    pub(crate) collab_page: Mutex<collab_bridge::CollabPage>,
    pub(crate) evening_cut: Mutex<cut::media::EveningCutState>,
}

/// Tauri v2 不對 App 自訂指令做 ACL，`withGlobalTauri` 又會將 `__TAURI__` 暴露給
/// 遠端 origin 的 collab 視窗；除 `receive_scraped_text` 外一律限制僅主視窗可呼叫。
pub(crate) fn require_main_window(window: &tauri::Window) -> Result<(), String> {
    if window.label() == "main" {
        Ok(())
    } else {
        Err("此操作僅限主視窗呼叫".to_string())
    }
}

fn main() {
    tauri::Builder::default()
        .plugin(tauri_plugin_dialog::init())
        .plugin(tauri_plugin_updater::Builder::new().build())
        .plugin(tauri_plugin_process::init())
        .setup(|app| {
            window_ops::apply_initial_window(app);
            cut::start_alive_beat(app.handle().clone());
            Ok(())
        })
        .register_asynchronous_uri_scheme_protocol("cutvideo", cut::video_protocol)
        .on_window_event(window_ops::on_main_window_event)
        .manage(AppState {
            config: Mutex::new(storage::load_config_from_disk_or_default()),
            scrape_reply: Mutex::new(None),
            collab_turn: tokio::sync::Mutex::new(()),
            inews: Default::default(),
            last_compare_log: Mutex::new(String::new()),
            time_fix: Default::default(),
            bulk: Default::default(),
            show_ranges: Default::default(),
            collab_page: Default::default(),
            evening_cut: Default::default(),
        })
        .invoke_handler(tauri::generate_handler![
            import_cmds::import_folder,
            import_cmds::pick_folder,
            import_cmds::clear_folder,
            import_cmds::save_text_file,
            storage::get_config,
            storage::save_config,
            storage::reset_config,
            storage::export_config_template,
            storage::import_config_template,
            import_cmds::get_api_key_status,
            import_cmds::set_api_key,
            import_cmds::clear_api_key,
            import_cmds::generate_keywords,
            import_cmds::generate_keywords_batch,
            import_cmds::normalize_text,
            collab_bridge::open_collab_window,
            collab_bridge::collab_health,
            collab_bridge::collab_reset_cache,
            collab_bridge::receive_scraped_text,
            collab_doc::compare_with_collab_doc,
            collab_bridge::diagnose_collab_bridge,
            collab_doc::export_collab_text,
            collab_doc::append_to_collab_doc_checked,
            collab_doc::compare_evening,
            import_cmds::generate_group_keywords,
            storage::load_evening_state,
            storage::save_evening_state,
            inews_cmds::import_inews,
            inews_cmds::test_inews_connection,
            inews_cmds::get_inews_credential_status,
            inews_cmds::set_inews_credentials,
            inews_cmds::clear_inews_credentials,
            storage::open_inews_log_folder,
            collab_doc::correct_collab_times,
            storage::append_decision_log,
            collab_bridge::collab_idle_seconds,
            inews_cmds::search_rundown_slugs,
            inews_cmds::load_rundown_story,
            inews_cmds::fetch_prelist,
            window_ops::get_autostart,
            window_ops::set_autostart,
            inews_cmds::load_evening_from_records,
            storage::load_write_session,
            storage::save_write_session,
            window_ops::set_window_size,
            cut::day_ops::cut_load_day,
            cut::day_ops::cut_save_review,
            cut::day_ops::cut_reveal,
            cut::day_ops::cut_request,
            cut::media::cut_preview,
            cut::media::cut_thumbs,
            cut::watch_video::cut_watch_status,
            cut::watch_video::cut_watch_start,
            cut::watch_video::cut_watch_stop,
            cut::media::cut_check,
            cut::media::cut_evening,
            cut::media::cut_evening_cancel,
            cut::media::cut_marks,
            cutter::cut_runtime_status,
            cutter::cut_runtime_install,
            cutter::cut_runtime_install_from_file,
            cut::watch_video::cut_notify,
            aired_events::record_aired_events
        ])
        .run(tauri::generate_context!())
        .expect("error while running tauri application");
}

#[cfg(test)]
#[path = "tests/main_tests.rs"]
mod tests;
