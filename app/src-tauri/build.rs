/// Declaring an app ACL manifest is what makes Tauri generate an `allow-<command>`
/// permission for each app-defined command, which is the only way a capability can
/// grant one to a webview loading a remote origin (see `capabilities/collab.json`).
///
/// Note the trade-off: once an app manifest exists, Tauri ACL-gates *every* app
/// command for *every* window -- not just remote ones -- so each command the main
/// window calls must be listed in `capabilities/default.json` too. Anything missing
/// there fails at runtime with "Command X not allowed by ACL", not at compile time.
fn main() {
    tauri_build::try_build(
        tauri_build::Attributes::new().app_manifest(tauri_build::AppManifest::new().commands(&[
            "import_folder",
            "pick_folder",
            "clear_folder",
            "save_text_file",
            "get_config",
            "save_config",
            "reset_config",
            "get_api_key_status",
            "set_api_key",
            "clear_api_key",
            "generate_keywords",
            "generate_keywords_batch",
            "normalize_text",
            "open_collab_window",
            "receive_scraped_text",
            "compare_with_collab_doc",
            "diagnose_collab_bridge",
            "collab_health",
            "collab_reset_cache",
            "export_collab_text",
            "append_to_collab_doc_checked",
            "compare_evening",
            "generate_group_keywords",
            "load_evening_state",
            "save_evening_state",
            "import_inews",
            "test_inews_connection",
            "get_inews_credential_status",
            "set_inews_credentials",
            "clear_inews_credentials",
            "open_inews_log_folder",
            "correct_collab_times",
            "append_decision_log",
            "collab_idle_seconds",
            "search_rundown_slugs",
            "load_rundown_story",
            "fetch_prelist",
            "get_autostart",
            "set_autostart",
            "load_evening_from_records",
            "load_write_session",
            "save_write_session",
            "set_window_size",
            "cut_load_day",
            "cut_save_review",
            "cut_reveal",
            "cut_request",
            "cut_preview",
            "cut_thumbs",
            "cut_watch_status",
            "cut_watch_start",
            "cut_watch_stop",
            "cut_check",
            "cut_evening",
            "cut_marks",
            "cut_runtime_status",
            "cut_runtime_install",
            "cut_notify",
        ])),
    )
    .expect("failed to run tauri-build");
}
