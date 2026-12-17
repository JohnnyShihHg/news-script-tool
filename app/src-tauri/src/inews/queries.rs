//! iNEWS FTP 連線／快取重試層與單發查詢（搜尋載入、晚報備援、預列清單）。

use super::clock;
use super::ftp::{FtpError, FtpResult, FtpSession};
use super::sync::InewsState;
use super::types::{CachedStory, Credentials, Rundown};
use news_script_core::config::InewsConfig;
use news_script_core::inews::{self, ListEntry, ListKind, NsmlStory, RundownRow};
use news_script_core::rundown;
use std::collections::HashMap;
use std::time::{Duration, Instant};

const SHOW_LIST_TTL: Duration = Duration::from_secs(600);

/// 預列清單跳過開頭空白列，拿到第一則後遇空白列即停。
#[derive(Debug, PartialEq)]
pub(super) enum TopBlockStep {
    Skip,
    Stop,
    Take,
}

pub(super) fn top_block_step(collected: usize, slug: &str) -> TopBlockStep {
    match (slug.trim().is_empty(), collected) {
        (true, 0) => TopBlockStep::Skip,
        (true, _) => TopBlockStep::Stop,
        (false, _) => TopBlockStep::Take,
    }
}

impl InewsState {
    pub(super) fn session(
        &mut self,
        cfg: &InewsConfig,
        creds: &Credentials,
    ) -> FtpResult<&mut FtpSession> {
        let key = format!("{}:{}|{}", cfg.server, cfg.port, creds.user);
        if self.session_key != key {
            self.drop_session();
        }
        if self.session.is_none() {
            let mut s = FtpSession::connect(&cfg.server, cfg.port)?;
            s.login(&creds.user, &creds.pass)?;
            self.session = Some(s);
            self.session_key = key;
        }
        Ok(self.session.as_mut().unwrap())
    }

    pub(crate) fn drop_session(&mut self) {
        if let Some(s) = self.session.take() {
            s.quit();
        }
        self.session_key.clear();
    }

    pub(super) fn list_dir(
        &mut self,
        cfg: &InewsConfig,
        creds: &Credentials,
        path: &str,
    ) -> FtpResult<Vec<ListEntry>> {
        let s = self.session(cfg, creds)?;
        match s.cwd(path) {
            Ok(()) => s.list(),
            // 空 queue 連 CWD 也可能回 550。
            Err(FtpError::Reply { reply, .. }) if reply.code == 550 => Ok(Vec::new()),
            Err(e) => Err(e),
        }
    }

    pub(super) fn show_names(
        &mut self,
        cfg: &InewsConfig,
        creds: &Credentials,
    ) -> FtpResult<Vec<String>> {
        if let Some((at, names)) = &self.shows {
            if at.elapsed() < SHOW_LIST_TTL && !names.is_empty() {
                return Ok(names.clone());
            }
        }
        let root = cfg.root.clone();
        let names: Vec<String> = self
            .list_dir(cfg, creds, &root)?
            .into_iter()
            .filter(|e| e.kind == ListKind::Folder && inews::show_start(&e.name).is_some())
            .map(|e| e.name)
            .collect();
        self.shows = Some((Instant::now(), names.clone()));
        Ok(names)
    }

    /// 斷線／閒置被踢 (421)／登入失效 (530) 時重連再試一次；`drop_on_err` 會在其他失敗時也丟棄連線。
    pub(super) fn with_reconnect<T>(
        &mut self,
        drop_on_err: bool,
        mut op: impl FnMut(&mut Self) -> FtpResult<T>,
    ) -> Result<T, String> {
        match op(self) {
            Ok(r) => Ok(r),
            Err(FtpError::Io(_)) | Err(FtpError::Protocol(_)) if self.session.is_some() => {
                self.drop_session();
                op(self).map_err(|e| e.to_string())
            }
            Err(FtpError::Reply { ref reply, .. })
                if self.session.is_some() && matches!(reply.code, 421 | 530) =>
            {
                self.drop_session();
                op(self).map_err(|e| e.to_string())
            }
            Err(e) => {
                if drop_on_err {
                    self.drop_session();
                }
                Err(e.to_string())
            }
        }
    }

    pub(super) fn get_or_retr_story(
        &mut self,
        cfg: &InewsConfig,
        creds: &Credentials,
        name: &str,
        retrieved: Option<&mut usize>,
    ) -> FtpResult<NsmlStory> {
        if let Some(c) = self.cache.get(name) {
            return Ok(c.story.clone());
        }
        let text = self.session(cfg, creds)?.retr(name)?;
        if let Some(n) = retrieved {
            *n += 1;
        }
        let story = inews::parse_nsml(&text);
        self.cache.insert(
            name.to_string(),
            CachedStory {
                story: story.clone(),
                raw: text,
            },
        );
        Ok(story)
    }

    pub(super) fn probe_show(
        &mut self,
        cfg: &InewsConfig,
        creds: &Credentials,
        show: &str,
        rundowns: &mut HashMap<String, Rundown>,
        retrieved: &mut usize,
        err: &mut Option<FtpError>,
    ) -> inews::ShowProbe {
        if err.is_some() {
            return inews::ShowProbe::default();
        }
        if !rundowns.contains_key(show) {
            let path = format!("{}.{}.{}", cfg.root, show, cfg.queue);
            match self.read_queue(cfg, creds, &path, retrieved) {
                Ok(r) => {
                    rundowns.insert(show.to_string(), r);
                }
                Err(e) => {
                    *err = Some(e);
                    return inews::ShowProbe::default();
                }
            }
        }
        let rows: Vec<RundownRow> = rundowns[show]
            .iter()
            .map(|(e, s)| RundownRow::from_story(s, e.floated))
            .collect();
        inews::ShowProbe::of_show(&rows, cfg.programs.keys().map(String::as_str))
    }

    pub(super) fn read_queue(
        &mut self,
        cfg: &InewsConfig,
        creds: &Credentials,
        path: &str,
        retrieved: &mut usize,
    ) -> FtpResult<Rundown> {
        let entries: Vec<ListEntry> = self
            .list_dir(cfg, creds, path)?
            .into_iter()
            .filter(|e| e.kind == ListKind::Story)
            .collect();
        let mut out = Vec::with_capacity(entries.len());
        for entry in entries {
            let story = self.get_or_retr_story(cfg, creds, &entry.name, Some(retrieved))?;
            out.push((entry, story));
        }
        Ok(out)
    }

    /// 搜尋結果「載入成卡片」用：讀一節 LIST 找到同則稿（先 key 後 slug）並 RETR。
    pub fn fetch_story(
        &mut self,
        cfg: &InewsConfig,
        creds: &Credentials,
        show: &str,
        key: &str,
        slug: &str,
    ) -> Result<Option<(ListEntry, NsmlStory)>, String> {
        self.with_reconnect(false, |s| s.fetch_story_once(cfg, creds, show, key, slug))
    }

    /// 晚報備援：直接讀一節 rundown 並依 `compute_cume` 推算每則播出時間。
    pub fn read_show_with_air_times(
        &mut self,
        cfg: &InewsConfig,
        creds: &Credentials,
        show: &str,
    ) -> Result<Vec<(String, i64, NsmlStory)>, String> {
        self.with_reconnect(false, |s| s.read_show_with_air_times_once(cfg, creds, show))
    }

    fn read_show_with_air_times_once(
        &mut self,
        cfg: &InewsConfig,
        creds: &Credentials,
        show: &str,
    ) -> FtpResult<Vec<(String, i64, NsmlStory)>> {
        let path = format!("{}.{}.{}", cfg.root, show, cfg.queue);
        let mut retrieved = 0;
        let r = self.read_queue(cfg, creds, &path, &mut retrieved)?;
        let rows: Vec<RundownRow> = r
            .iter()
            .map(|(e, s)| RundownRow::from_story(s, e.floated))
            .collect();
        let cume = inews::compute_cume(&rows);
        Ok(r.into_iter()
            .zip(cume)
            .filter_map(|((e, s), c)| {
                if e.floated {
                    return None;
                }
                rundown::story_record(&e, &s)?;
                let t = c?;
                Some((clock(t), t, s))
            })
            .collect())
    }

    /// 預列清單：讀 queue 最上段（跳過開頭空白列、遇到下一個空白列即停，最多看 30 列）。
    pub fn read_top_block(
        &mut self,
        cfg: &InewsConfig,
        creds: &Credentials,
        path: &str,
    ) -> Result<(Vec<(String, String)>, String), String> {
        self.with_reconnect(false, |s| s.read_top_block_once(cfg, creds, path))
    }

    fn read_top_block_once(
        &mut self,
        cfg: &InewsConfig,
        creds: &Credentials,
        path: &str,
    ) -> FtpResult<(Vec<(String, String)>, String)> {
        let entries: Vec<ListEntry> = self
            .list_dir(cfg, creds, path)?
            .into_iter()
            .filter(|e| e.kind == ListKind::Story)
            .take(30)
            .collect();
        let mut out = Vec::new();
        let mut trace = Vec::new();
        for (n, entry) in entries.into_iter().enumerate() {
            let story = self.get_or_retr_story(cfg, creds, &entry.name, None)?;
            let slug = match story.title().trim() {
                "" => entry.slug().trim().to_string(),
                t => t.to_string(),
            };
            match top_block_step(out.len(), &slug) {
                TopBlockStep::Skip => trace.push(format!("第{}列空白（跳過）", n + 1)),
                TopBlockStep::Stop => {
                    trace.push(format!("第{}列空白（停）", n + 1));
                    break;
                }
                TopBlockStep::Take => {
                    let style = story.raw("v-style").trim().to_string();
                    trace.push(format!("第{}列 {slug} {style}", n + 1));
                    out.push((slug, style));
                }
            }
        }
        Ok((out, trace.join("、")))
    }

    fn fetch_story_once(
        &mut self,
        cfg: &InewsConfig,
        creds: &Credentials,
        show: &str,
        key: &str,
        slug: &str,
    ) -> FtpResult<Option<(ListEntry, NsmlStory)>> {
        let path = format!("{}.{}.{}", cfg.root, show, cfg.queue);
        let entries: Vec<ListEntry> = self
            .list_dir(cfg, creds, &path)?
            .into_iter()
            .filter(|e| e.kind == ListKind::Story)
            .collect();
        let found = entries
            .iter()
            .find(|e| !key.is_empty() && e.story_key() == key)
            .or_else(|| entries.iter().find(|e| e.slug().trim() == slug.trim()));
        let Some(entry) = found.cloned() else {
            return Ok(None);
        };
        let story = self.get_or_retr_story(cfg, creds, &entry.name, None)?;
        Ok(Some((entry, story)))
    }
}
