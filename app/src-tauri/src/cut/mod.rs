//! 剪輯頁狀態與對外指令匯出。

pub(crate) mod day_ops;
pub(crate) mod media;
pub(crate) mod watch_video;

pub use watch_video::{start_alive_beat, video_protocol};

#[cfg(test)]
use day_ops::{
    cancel_requests, cancel_requests_at, explorer_reveal_arg, load_day, load_day_with_deliver,
    load_requests, resolve_reveal_target, save_review, write_request, Sender,
};
#[cfg(test)]
use media::{
    cleanup_part_mp4s, is_clamped_media, iso_day, last_json_line, media_name, old_cutter_hint,
    preview_memo_allows_marks_cache, remember_marks_cache, reuse_marks_cache, reuse_media,
    trim_previews, valid_iso_day, EveningCutState, FRAME,
};
#[cfg(test)]
use watch_video::{parse_range, percent_decode, serve_video, watch_view, watch_view_with};

use super::{lock_or_recover, AppState};
use std::path::{Path, PathBuf};

pub(super) fn cut_root(state: &AppState) -> PathBuf {
    PathBuf::from(lock_or_recover(&state.config).cut.root.trim())
}

pub(super) fn cut_config(state: &AppState) -> news_script_core::config::CutConfig {
    lock_or_recover(&state.config).cut.clone()
}

/// 只收 8 位數字，避免拼出 root 以外的路徑。
pub(super) fn valid_day(day: &str) -> Result<&str, String> {
    if day.len() == 8 && day.bytes().all(|b| b.is_ascii_digit()) {
        Ok(day)
    } else {
        Err(format!("日期格式不對：{day}"))
    }
}

/// 頁面給的名字只收英數、底線、減號，拼不出別的路徑。
pub(super) fn valid_name(name: &str) -> Result<&str, String> {
    if !name.is_empty()
        && name.len() <= 64
        && name
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b == b'_' || b == b'-')
    {
        Ok(name)
    } else {
        Err(format!("預覽名稱不合規則：{name}"))
    }
}

/// slug 當檔名：Windows 不准的字元和控制字元換成底線，前後的點和空白去掉。
pub(super) fn safe_file_stem(slug: &str) -> String {
    let s: String = slug
        .chars()
        .map(|c| {
            if c.is_control() || r#"\/:*?"<>|"#.contains(c) {
                '_'
            } else {
                c
            }
        })
        .collect();
    let s = s
        .trim_matches(|c: char| c == '.' || c.is_whitespace())
        .to_string();
    if s.is_empty() {
        "_".into()
    } else {
        s
    }
}

pub(super) fn read_json(path: &Path) -> Result<serde_json::Value, String> {
    let text =
        std::fs::read_to_string(path).map_err(|e| format!("讀不到 {}：{e}", path.display()))?;
    serde_json::from_str(text.trim_start_matches('\u{feff}'))
        .map_err(|e| format!("{} 格式錯誤：{e}", path.display()))
}

pub(super) fn read_json_object(path: &Path) -> Option<serde_json::Value> {
    read_json(path).ok().filter(|v| v.is_object())
}

/// 路徑要真的存在、在 root 底下（解開 `..` 和捷徑之後），才放行。
pub(super) fn inside_root(root: &Path, path: &Path) -> Result<PathBuf, String> {
    let root = std::fs::canonicalize(root)
        .map_err(|e| format!("找不到自動剪輯資料夾 {}：{e}", root.display()))?;
    let p = std::fs::canonicalize(path).map_err(|e| format!("找不到 {}：{e}", path.display()))?;
    if p.starts_with(&root) {
        Ok(p)
    } else {
        Err(format!("不在自動剪輯資料夾裡：{}", path.display()))
    }
}

pub(super) fn computer_name() -> String {
    std::env::var("COMPUTERNAME").unwrap_or_default()
}

pub(super) fn now_secs() -> f64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_secs_f64())
        .unwrap_or(0.0)
}

#[cfg(test)]
#[path = "../tests/cut_tests.rs"]
mod tests;
