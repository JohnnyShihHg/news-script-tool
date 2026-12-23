//! iNEWS FTP 用戶端與自動匯入（純 std `TcpStream`，阻塞呼叫由上層放入 `spawn_blocking`）。
//!
//! 實測協定規格（Rxnet 3.5.0.121）：UTF-8 **不可帶 BOM**、`TYPE A`、`SITE FORMAT=3NSML`（勿送 `SITE LONGNAMES`，會回 501）、點號完整路徑一次 CWD 到底、PASV `0.0.0.0` 回退控制端 IP、空 queue 回 550。

mod ftp;
mod queries;
mod store;
mod sync;
mod types;

pub use ftp::test_connection;
pub use store::{
    append_log, broadcast_date, broadcast_days, read_search_story, show_day_order, taipei_now,
    write_rundown, write_search, LOG_KEEP_DAYS,
};
pub(crate) use store::day_offset;
pub use sync::{taipei_seconds_of_day, InewsState};
pub use types::{Credentials, FetchMode, InewsMeta, SavedSession};

#[cfg(test)]
use store::{show_broadcast_date, window_end_unix};
#[cfg(test)]
use types::{FetchResult, SearchRow, SearchShow, ShowSnapshot};

#[cfg(test)]
use ftp::parse_pasv;
#[cfg(test)]
use news_script_core::config::InewsConfig;
#[cfg(test)]
use news_script_core::guard::Hold;
#[cfg(test)]
use news_script_core::rundown::{RundownDay, RundownStory};
#[cfg(test)]
use news_script_core::search::{SearchDay, SearchEntry};
#[cfg(test)]
use queries::{top_block_step, TopBlockStep};
#[cfg(test)]
use std::collections::HashMap;
#[cfg(test)]
use std::io::{BufRead, BufReader, Write};
#[cfg(test)]
use std::net::TcpStream;
#[cfg(test)]
use store::prune_logs;

pub(super) fn clock(t: i64) -> String {
    news_script_core::inews::format_clock(t)
}

/// 「節次|slug」：定時複查、疑似誤寫認稿用，比 story key 穩定。
pub(super) fn seen_key(show: &str, slug: &str) -> String {
    format!("{show}|{}", slug.trim())
}

#[cfg(test)]
#[path = "../tests/inews_tests.rs"]
mod tests;
