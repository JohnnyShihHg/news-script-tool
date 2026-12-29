//! 自動刷新核心狀態機（換節最後同步、延遲補掃、定時複查、異常保護）。

use super::ftp::{FtpError, FtpResult, FtpSession};
use super::store::{broadcast_days, day_order, taipei_now, window_end_unix};
use super::types::{
    CachedStory, Credentials, FetchMode, FetchResult, InewsMeta, RecheckCtx, RecheckMeta,
    RecheckState, Rundown, SavedSession, SearchRow, SearchShow, ShowSnapshot, StoryMeta,
};
use super::{clock, seen_key};
use news_script_core::config::InewsConfig;
use news_script_core::doc_match::TimeRow;
use news_script_core::guard::{Guard, GuardConfig, Hold, RowObs};
use news_script_core::inews::{self, RundownRow};
use news_script_core::rundown;
use news_script_core::search::SearchEntry;
use std::collections::{HashMap, HashSet};
use std::time::Instant;

/// 定時複查最大回溯時間（秒）：節次結束超過 2 小時不再回頭複查或校時。
const RECHECK_MAX_AGE_SECS: i64 = 2 * 3600;

/// 自動匯入跨輪保留狀態（連線、快取、換節／補掃狀態、異常保護與複查進度）。
#[derive(Default)]
pub struct InewsState {
    pub(super) session: Option<FtpSession>,
    pub(super) session_key: String,
    pub(super) shows: Option<(Instant, Vec<String>)>,
    /// key = LIST 完整名稱（含修改時間戳）：稿件一改即換 key 並重新 RETR。
    pub(super) cache: HashMap<String, CachedStory>,
    last_show: Option<String>,
    swept_for: Option<String>,
    versions: HashMap<String, String>,
    /// 這個播出日看過的「節次|slug」（story key 每次存檔都會換，複查改認節次＋slug）。
    seen_slugs: HashSet<String>,
    resume: Option<SavedSession>,
    guard: Guard,
    guard_day: String,
    followed: HashSet<String>,
    /// 本播出日已補掃但尚未完成協作文件比對的節次（跨重開保留，防止 `[未就緒]` 時重開漏掉補掃）。
    uncompared_sweeps: HashSet<String>,
    /// 目前這個前端實例已從 `import_inews` 收到、待比對完成後清除的補掃節次（僅存記憶體）。
    delivered_sweeps: HashSet<String>,
    /// 這個播出日實際完成延遲補掃的節次（只有補掃完成的節次才進定時複查）。
    swept_shows: HashSet<String>,
    confirm_prev: HashMap<String, String>,
    confirm_show: String,
    last_obs: Vec<RowObs>,
    recheck: RecheckState,
}

/// 現在是台北時間的當天第幾秒（與本機時區無關）。
pub fn taipei_seconds_of_day() -> u32 {
    let now = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |d| d.as_secs());
    ((now + 8 * 3600) % 86_400) as u32
}

struct Pick {
    show: String,
    index: usize,
    cume: Option<i64>,
    hold: Option<Hold>,
    recheck: bool,
}

impl Pick {
    fn new(show: &str, index: usize, cume: Option<i64>) -> Self {
        Pick {
            show: show.to_string(),
            index,
            cume,
            hold: None,
            recheck: false,
        }
    }
}

fn describe_window(w: &inews::Window) -> String {
    let end = match &w.next {
        Some(n) => format!("{}（{} {}）", clock(w.end()), n.show, n.source.label()),
        None => format!("{}（沒有下一節）", clock(w.end())),
    };
    format!("{}（{}）～ {end}", clock(w.start()), w.slot.source.label())
}

/// 看現在時間的判斷（`select_rows` ＋預告區暫緩＋直進暫緩）。
fn select_now(
    cfg: &InewsConfig,
    rows: &[RundownRow],
    now: u32,
    w: &inews::Window,
    marker: inews::MarkerCutoff,
    (events, warnings): &mut (&mut Vec<String>, &mut Vec<String>),
) -> inews::Selection {
    let mut s = inews::select_rows(rows, Some(now), w, cfg.include_floated, marker);
    let teasers = inews::hold_preview_teasers(
        rows,
        &mut s,
        &cfg.cutoff_preview_keyword,
        &cfg.cutoff_page_prefix,
    );
    if !teasers.is_empty() {
        let names: Vec<&str> = teasers.iter().map(|&i| rows[i].title.as_str()).collect();
        events.push(format!(
            "預告區先不寫（排在預告底下、長度 0:00，真的播出時才寫）：{}",
            names.join("、")
        ));
    }
    if cfg.hold_after_open_live {
        for h in inews::hold_after_open_live(rows, &mut s, now, w, cfg.open_live_max_minutes) {
            let live = format!("{} {}", clock(h.live_cume), rows[h.live].title);
            if h.expired {
                warnings.push(format!(
                    "{} 直進暫緩逾 {} 分鐘仍沒有新的硬時間，已恢復一般判定：{live}",
                    w.slot.show, cfg.open_live_max_minutes
                ));
            } else {
                events.push(format!(
                    "直進暫緩：{live} 起，後續 {} 則等待新硬時間",
                    h.held.len()
                ));
            }
        }
    }
    s
}

/// 不看現在時間的判斷（延遲補掃、定時複查、時間校正）。
fn select_aired(
    cfg: &InewsConfig,
    rows: &[RundownRow],
    w: &inews::Window,
    marker: inews::MarkerCutoff,
) -> inews::Selection {
    let mut s = inews::select_rows(rows, None, w, cfg.include_floated, marker);
    inews::hold_preview_teasers(
        rows,
        &mut s,
        &cfg.cutoff_preview_keyword,
        &cfg.cutoff_page_prefix,
    );
    s
}

fn program_of(cfg: &InewsConfig, rundown: &Rundown) -> Option<String> {
    rundown.iter().find_map(|(entry, story)| {
        let slugs = [story.title().trim(), entry.slug()];
        cfg.programs
            .iter()
            .find(|(prefix, _)| {
                let prefix = prefix.trim();
                !prefix.is_empty() && slugs.iter().any(|s| s.starts_with(prefix))
            })
            .map(|(_, name)| name.clone())
    })
}

fn anomaly_json(
    show: &str,
    now: u32,
    reason: &str,
    previous: &[RowObs],
    current: &[RowObs],
) -> String {
    let rows = |v: &[RowObs]| -> Vec<serde_json::Value> {
        v.iter()
            .map(|o| {
                serde_json::json!({
                    "key": o.key,
                    "slug": o.slug,
                    "cume": clock(o.cume),
                    "aired": o.aired
                })
            })
            .collect()
    };
    serde_json::json!({
        "show": show,
        "now": clock(now as i64),
        "reason": reason,
        "previous": rows(previous),
        "current": rows(current),
    })
    .to_string()
}

fn describe_row(rows: &[RundownRow], sel: &inews::Selection, i: Option<usize>) -> String {
    match i {
        Some(i) => format!(
            "{} {}",
            sel.cume[i].map(clock).unwrap_or_else(|| "--:--:--".into()),
            rows[i].title
        ),
        None => "（無）".into(),
    }
}

impl InewsState {
    fn fetch_once(
        &mut self,
        cfg: &InewsConfig,
        creds: &Credentials,
        now: u32,
        mode: FetchMode,
    ) -> FtpResult<FetchResult> {
        let names = self.show_names(cfg, creds)?;
        let queue_of = |show: &str| format!("{}.{}.{}", cfg.root, show, cfg.queue);
        let mut retrieved = 0;

        let mut rundowns: HashMap<String, Rundown> = HashMap::new();
        let mut probe_err: Option<FtpError> = None;
        let plan = {
            let mut probe = |show: &str| {
                self.probe_show(cfg, creds, show, &mut rundowns, &mut retrieved, &mut probe_err)
            };
            inews::plan_slots(
                &names,
                now,
                &cfg.slot_spans,
                cfg.lead_minutes,
                cfg.off_air_on_empty,
                &mut probe,
            )
        };
        if let Some(e) = probe_err {
            return Err(e);
        }
        let plan = plan.ok_or_else(|| {
            FtpError::Protocol(format!("{} 底下找不到 4 位數的節次資料夾", cfg.root))
        })?;

        let rundown_of = |state: &mut Self,
                          rundowns: &mut HashMap<String, Rundown>,
                          show: &str,
                          retrieved: &mut usize|
         -> FtpResult<()> {
            if !rundowns.contains_key(show) {
                let r = state.read_queue(cfg, creds, &queue_of(show), retrieved)?;
                rundowns.insert(show.to_string(), r);
            }
            Ok(())
        };
        let cur = plan.current.clone();
        rundown_of(self, &mut rundowns, &cur.slot.show, &mut retrieved)?;
        let marker = cfg.cutoff_by_marker.then_some((
            cfg.cutoff_preview_keyword.as_str(),
            cfg.cutoff_page_prefix.as_str(),
        ));
        let rows_of = |rundowns: &HashMap<String, Rundown>, show: &str| -> Vec<RundownRow> {
            rundowns[show]
                .iter()
                .map(|(e, s)| RundownRow::from_story(s, e.floated))
                .collect()
        };

        let mut events: Vec<String> = Vec::new();
        let mut warnings = Vec::new();
        let program = cur
            .slot
            .off_air
            .then(|| program_of(cfg, &rundowns[&cur.slot.show]))
            .flatten();
        let cur_rows = if cur.slot.off_air {
            Vec::new()
        } else {
            rows_of(&rundowns, &cur.slot.show)
        };
        let sel = select_now(
            cfg,
            &cur_rows,
            now,
            &cur,
            marker,
            &mut (&mut events, &mut warnings),
        );
        if cur.slot.off_air {
            events.push(format!(
                "{} 停播節次{}，不匯入",
                cur.slot.show,
                program
                    .as_deref()
                    .map(|p| format!("（{p}）"))
                    .unwrap_or_default()
            ));
        }

        for (show, reason) in &plan.skipped {
            events.push(match reason {
                inews::SkipReason::Spanned(by) => format!("跳過 {show}（併入 {by}）"),
                inews::SkipReason::Empty => format!("跳過 {show}（沒有帶樣式的稿）"),
                inews::SkipReason::OffAir(by) => format!("跳過 {show}（併入停播的 {by}）"),
            });
        }

        let mut extra: Vec<Pick> = Vec::new();
        let mut switched_from = None;
        let mut closed_show = None;
        let mut program_divider = None;
        let mut resumed_show = None;
        let now_taipei = taipei_now();
        let today = broadcast_days(now_taipei, &cfg.broadcast_day_start).0;
        // 區域暫存至所有 FTP 讀取成功後才寫回 self，避開斷線重試遺失換節狀態。
        let mut next_last_show = self.last_show.clone();
        let mut next_swept_for = self.swept_for.clone();
        let mut next_uncompared_sweeps = self.uncompared_sweeps.clone();
        let mut next_delivered_sweeps = self.delivered_sweeps.clone();
        let mut reswept_windows: Vec<inews::Window> = Vec::new();
        if let FetchMode::Auto { session_start } = mode {
            if self.guard_day != today {
                self.guard.new_day();
                self.seen_slugs.clear();
                self.followed.clear();
                self.uncompared_sweeps.clear();
                self.delivered_sweeps.clear();
                next_uncompared_sweeps.clear();
                next_delivered_sweeps.clear();
                self.swept_shows.clear();
                self.confirm_prev.clear();
                self.last_obs.clear();
                self.guard_day = today.clone();
            }
            if session_start || self.recheck.day != today {
                self.recheck = RecheckState {
                    day: today.clone(),
                    last: Some(now),
                    ..Default::default()
                };
            }
            if session_start {
                next_last_show = None;
                next_swept_for = None;
                next_uncompared_sweeps.clear();
                next_delivered_sweeps.clear();
                self.followed.clear();
                self.swept_shows.clear();
                self.seen_slugs.clear();
                if let Some(saved) = self.resume.clone() {
                    for show in &saved.followed {
                        if !show.is_empty() {
                            self.followed.insert(show.clone());
                        }
                    }
                    for show in &saved.uncompared_sweeps {
                        if !show.is_empty() && show != &cur.slot.show {
                            next_uncompared_sweeps.insert(show.clone());
                        }
                    }
                    // 刻意不從舊版 `followed` 推測 `swept_shows`，避免升級重開當下把舊節次全量倒出。
                    for show in &saved.swept_shows {
                        if !show.is_empty() {
                            self.swept_shows.insert(show.clone());
                        }
                    }
                    for key in &saved.seen_slugs {
                        if !key.is_empty() {
                            self.seen_slugs.insert(key.clone());
                        }
                    }
                    let prev = plan.previous.as_ref().map(|p| p.slot.show.as_str());
                    match saved.last_show.as_deref() {
                        Some(last) if last == cur.slot.show => {
                            events.push(format!("接續上次的節次 {last}"));
                            next_last_show = saved.last_show.clone();
                            next_swept_for = saved.swept_for.clone();
                            resumed_show = saved.last_show.clone();
                        }
                        Some(last) if Some(last) == prev => {
                            events.push(format!(
                                "接續上次：程式停下時在跟 {last}，補做 {last} 的收尾"
                            ));
                            next_last_show = saved.last_show.clone();
                            next_swept_for =
                                saved.swept_for.clone().or_else(|| saved.last_show.clone());
                            resumed_show = saved.last_show.clone();
                        }
                        Some(last) => events.push(format!(
                            "上次停在 {last}，不是 {} 或它的上一個有效節次，中間沒跟到的節次不補（要補請手動匯入）",
                            cur.slot.show
                        )),
                        None => {}
                    }
                }
            }
            if !cur.slot.off_air {
                self.followed.insert(cur.slot.show.clone());
            }
            if next_swept_for.is_none() {
                next_swept_for = Some(cur.slot.show.clone());
            }
            let sweep = inews::sweep_target(
                &plan,
                now,
                cfg.sweep_delay_minutes,
                next_swept_for.as_deref(),
            )
            .cloned();
            if let Some(last) = next_last_show.clone().filter(|l| *l != cur.slot.show) {
                events.push(format!("換節 {last} → {}", cur.slot.show));
                match plan.previous.as_ref().filter(|p| p.slot.show == last) {
                    Some(prev) if prev.slot.off_air => {}
                    Some(prev)
                        if sweep.as_ref().map(|w| &w.slot.show) != Some(&last) =>
                    {
                        rundown_of(self, &mut rundowns, &last, &mut retrieved)?;
                        let rows = rows_of(&rundowns, &last);
                        let s = select_now(
                            cfg,
                            &rows,
                            now,
                            prev,
                            marker,
                            &mut (&mut events, &mut warnings),
                        );
                        events.push(format!(
                            "{last} 最後同步：納入 {} 則（累積時間 < {}）",
                            s.rows.len(),
                            clock(prev.end())
                        ));
                        extra.extend(s.rows.iter().map(|&i| Pick::new(&last, i, s.cume[i])));
                        switched_from = Some(last);
                    }
                    Some(_) => {}
                    None => events.push(format!(
                        "{last} 不是 {} 的上一個有效節次，不做最後同步",
                        cur.slot.show
                    )),
                }
            }
            if let Some(w) = sweep {
                rundown_of(self, &mut rundowns, &w.slot.show, &mut retrieved)?;
                let rows = rows_of(&rundowns, &w.slot.show);
                let s = select_aired(cfg, &rows, &w, marker);
                events.push(format!(
                    "補掃 {}：範圍 {}，納入 {} 則，最後一則 {}",
                    w.slot.show,
                    describe_window(&w),
                    s.rows.len(),
                    describe_row(&rows, &s, s.last_included())
                ));
                extra.extend(
                    s.rows
                        .iter()
                        .map(|&i| Pick::new(&w.slot.show, i, s.cume[i])),
                );
                closed_show = Some(w.slot.show.clone());
                next_uncompared_sweeps.insert(w.slot.show.clone());
                next_delivered_sweeps.insert(w.slot.show.clone());
                if let Some(name) = &program {
                    program_divider = Some(
                        cfg.program_divider_format
                            .replace("{hh}", &inews::show_hour_label(&cur.slot.show))
                            .replace("{show}", &cur.slot.show)
                            .replace("{name}", name),
                    );
                }
                next_swept_for = Some(cur.slot.show.clone());
            }
            let pending_resweeps: Vec<String> = {
                let mut v: Vec<String> = next_uncompared_sweeps
                    .iter()
                    .filter(|s| !next_delivered_sweeps.contains(*s))
                    .cloned()
                    .collect();
                v.sort();
                v
            };
            if !pending_resweeps.is_empty() {
                let day_start = cfg.broadcast_day_start.as_str();
                let mut earlier: Option<Vec<inews::Window>> = None;
                for show in pending_resweeps {
                    if show == cur.slot.show {
                        next_uncompared_sweeps.remove(&show);
                        continue;
                    }
                    let matched = if let Some(prev) =
                        plan.previous.as_ref().filter(|p| p.slot.show == show)
                    {
                        Some(prev.clone())
                    } else {
                        if earlier.is_none() {
                            let mut err: Option<FtpError> = None;
                            let ws = {
                                let mut probe = |s: &str| {
                                    self.probe_show(
                                        cfg,
                                        creds,
                                        s,
                                        &mut rundowns,
                                        &mut retrieved,
                                        &mut err,
                                    )
                                };
                                inews::earlier_windows(
                                    &names,
                                    now,
                                    &cfg.slot_spans,
                                    cfg.lead_minutes,
                                    cfg.off_air_on_empty,
                                    &mut probe,
                                    24,
                                )
                            };
                            if let Some(e) = err {
                                return Err(e);
                            }
                            earlier = Some(ws);
                        }
                        earlier
                            .as_ref()
                            .and_then(|ws| ws.iter().find(|w| w.slot.show == show).cloned())
                    };
                    let Some(w) = matched.filter(|w| {
                        !w.slot.off_air
                            && day_order(day_start, w.slot.nominal)
                                < day_order(day_start, cur.slot.nominal)
                    }) else {
                        next_uncompared_sweeps.remove(&show);
                        continue;
                    };
                    rundown_of(self, &mut rundowns, &w.slot.show, &mut retrieved)?;
                    let rows = rows_of(&rundowns, &w.slot.show);
                    let s = select_aired(cfg, &rows, &w, marker);
                    events.push(format!(
                        "補回未完成比對的補掃 {}：範圍 {}，納入 {} 則",
                        w.slot.show,
                        describe_window(&w),
                        s.rows.len(),
                    ));
                    extra.retain(|p| p.show != w.slot.show);
                    extra.extend(
                        s.rows
                            .iter()
                            .map(|&i| Pick::new(&w.slot.show, i, s.cume[i])),
                    );
                    reswept_windows.push(w);
                    next_delivered_sweeps.insert(show);
                }
            }
            next_last_show = Some(cur.slot.show.clone());
        }

        let mut recheck_picks: Vec<Pick> = Vec::new();
        let mut recheck_sels: Vec<(inews::Window, inews::Selection)> = Vec::new();
        let mut recheck_shows_done: Vec<String> = Vec::new();
        let mut recheck_next: Option<RecheckState> = None;
        let mut recheck_done = false;
        let mut extra_logs: Vec<String> = Vec::new();
        if let FetchMode::Auto {
            session_start: false,
        } = mode
        {
            let interval = i64::from(cfg.recheck_interval_minutes) * 60;
            let due = cfg.recheck_interval_minutes > 0
                && (self.recheck.pass == 1
                    || self
                        .recheck
                        .last
                        .is_some_and(|t| (now as i64 - t as i64).rem_euclid(86_400) >= interval));
            if due {
                let recheck_ctx = RecheckCtx {
                    cfg,
                    creds,
                    names: &names,
                    now,
                    plan: &plan,
                    closed_this_round: closed_show.as_deref(),
                    swept_for: next_swept_for.as_deref(),
                };
                let windows =
                    self.recheck_windows(&recheck_ctx, &mut rundowns, &mut retrieved)?;
                let second = self.recheck.pass == 1;
                let mut candidates = HashSet::new();
                let mut shows = Vec::new();
                for w in windows {
                    if reswept_windows.iter().any(|rw| rw.slot.show == w.slot.show) {
                        continue;
                    }
                    if second && !self.recheck.shows.contains(&w.slot.show) {
                        continue;
                    }
                    let rows = rows_of(&rundowns, &w.slot.show);
                    let s = select_aired(cfg, &rows, &w, marker);
                    let w_end_unix = window_end_unix(now_taipei, &cfg.broadcast_day_start, &w);
                    for &i in &s.rows {
                        let (_, story) = &rundowns[&w.slot.show][i];
                        // 僅撿具樣式且非空白／非 `=` 分隔列，並以節次＋slug 去重（避開 CM、主編與存檔換 key）。
                        let row = &rows[i];
                        let story_row = row.styled
                            && !row.title.trim().is_empty()
                            && !row.title.trim_start().starts_with('=');
                        if !story_row {
                            continue;
                        }
                        let slug_key = seen_key(&w.slot.show, &row.title);
                        let unseen = !self.seen_slugs.contains(&slug_key);
                        // 節次已播完後才新建（或無序號且事後修改）的稿，是借舊稿單改寫的草稿，不當補掃播出稿。
                        if let Some(skip) = inews::recheck_skip_reason(story, w_end_unix) {
                            if second && unseen {
                                let end_str = clock(w.end());
                                let detail = match skip {
                                    inews::RecheckSkip::CreatedAfterEnd { create_unix } => {
                                        format!(
                                            "撰稿時間 {} 晚於節次結束（{end_str}）",
                                            inews::format_date(&create_unix.to_string())
                                        )
                                    }
                                    inews::RecheckSkip::UnpagedModifiedAfterEnd { modify_unix } => {
                                        format!(
                                            "無序號且修改時間 {} 晚於節次結束（{end_str}）",
                                            inews::format_date(&modify_unix.to_string())
                                        )
                                    }
                                };
                                extra_logs.push(format!(
                                    "[複查略過] {} {}：{detail}，不當作補掃播出稿",
                                    w.slot.show,
                                    row.title.trim()
                                ));
                            }
                            continue;
                        }
                        let take = if second {
                            self.recheck.candidates.contains(&slug_key)
                        } else {
                            unseen
                        };
                        if take {
                            candidates.insert(slug_key);
                            let mut p = Pick::new(&w.slot.show, i, s.cume[i]);
                            p.recheck = true;
                            p.hold = (!second).then_some(Hold::Confirm);
                            recheck_picks.push(p);
                        }
                    }
                    shows.push(w.slot.show.clone());
                    recheck_sels.push((w, s));
                }
                if second {
                    recheck_shows_done = shows;
                    recheck_done = true;
                    recheck_next = Some(RecheckState {
                        day: today.clone(),
                        last: Some(now),
                        ..Default::default()
                    });
                } else {
                    recheck_next = Some(RecheckState {
                        day: today.clone(),
                        last: self.recheck.last,
                        pass: 1,
                        shows,
                        candidates,
                    });
                }
            }
        }

        if let (FetchMode::Auto { .. }, Some(prev)) = (mode, plan.previous.as_ref()) {
            if !prev.slot.off_air {
                rundown_of(self, &mut rundowns, &prev.slot.show, &mut retrieved)?;
            }
        }
        // 所有 FTP rundown 讀取均成功後才提交這輪的 last_show / swept_for / uncompared_sweeps / swept_shows。
        self.last_show = next_last_show;
        self.swept_for = next_swept_for;
        self.uncompared_sweeps = next_uncompared_sweeps;
        self.delivered_sweeps = next_delivered_sweeps;
        if let Some(ref s) = closed_show {
            self.swept_shows.insert(s.clone());
        }

        let gcfg = GuardConfig::from_inews(cfg);
        let mut holds: HashMap<String, Hold> = HashMap::new();
        let mut cooling = false;
        let mut anomaly_dump = None;
        if let (FetchMode::Auto { .. }, false) = (mode, cur.slot.off_air) {
            let aired: HashSet<usize> = sel.rows.iter().copied().collect();
            let obs: Vec<RowObs> = (0..cur_rows.len())
                .filter(|&i| sel.fates[i].is_some())
                .filter_map(|i| {
                    let c = sel.cume[i]?;
                    Some(RowObs {
                        key: rundowns[&cur.slot.show][i].0.story_key(),
                        slug: cur_rows[i].title.trim().to_string(),
                        cume: cur.slot.axis(c),
                        aired: aired.contains(&i),
                    })
                })
                .collect();
            let step = self
                .guard
                .step(&cur.slot.show, &obs, cur.slot.axis(now as i64), &gcfg);
            let show = &cur.slot.show;
            if let Some(why) = &step.anomaly {
                extra_logs.push(format!("[異常] {show} {why}，暫停寫入與時間校正"));
                anomaly_dump = Some(anomaly_json(show, now, why, &self.last_obs, &obs));
            }
            let obs_of: HashMap<&str, &RowObs> =
                obs.iter().map(|o| (o.key.as_str(), o)).collect();
            for k in &step.new_suspects {
                if let Some(o) = obs_of.get(k.as_str()) {
                    extra_logs.push(format!(
                        "[可疑] {show} {} {}：rundown 時間異常時排到已播出範圍之前，不寫入，等時間推進",
                        o.slug,
                        clock(o.cume)
                    ));
                }
            }
            if let Some(r) = &step.released {
                extra_logs.push(format!("[異常解除] {show} {r}"));
                if step.expired {
                    warnings.push(format!("{show} {r}"));
                }
            }
            let same_show = self.confirm_show == *show;
            for (k, slug) in self.confirm_prev.iter().filter(|_| same_show) {
                if !obs_of.get(k.as_str()).is_some_and(|o| o.aired) {
                    extra_logs.push(format!(
                        "[確認略過] {slug}：只有一輪判定已播出，下一輪就不是了，沒有寫入"
                    ));
                }
            }
            self.confirm_show = show.clone();
            self.confirm_prev = step
                .holds
                .iter()
                .filter(|(_, h)| **h == Hold::Confirm)
                .filter_map(|(k, _)| obs_of.get(k.as_str()).map(|o| (k.clone(), o.slug.clone())))
                .collect();
            if step.cooling {
                warnings.push(format!(
                    "{show} rundown 時間異常，暫停寫入與時間校正，等連續 {} 輪穩定（最多 {} 分鐘）。",
                    cfg.anomaly_quiet_rounds.max(1),
                    cfg.anomaly_max_cooldown_minutes.max(1)
                ));
            }
            cooling = step.cooling;
            holds = step.holds;
            self.last_obs = obs;
        }
        for p in extra.iter_mut().chain(recheck_picks.iter_mut()) {
            let (entry, story) = &rundowns[&p.show][p.index];
            let key = entry.story_key();
            let nominal = inews::show_start(&p.show).unwrap_or(0) as i64;
            if let Some(c) = p.cume {
                if self.guard.hold_suspect_story(
                    &p.show,
                    &key,
                    story.title(),
                    inews::unwrap_near(c, nominal),
                    gcfg.threshold,
                ) {
                    p.hold = Some(Hold::Suspect);
                }
            }
        }
        if recheck_done {
            let slugs: Vec<String> = recheck_picks
                .iter()
                .filter(|p| p.hold.is_none())
                .map(|p| rundowns[&p.show][p.index].1.title().trim().to_string())
                .collect();
            extra_logs.push(format!(
                "[複查] {}：補掃後才出現的已播出稿 {} 則{}",
                if recheck_shows_done.is_empty() {
                    "（沒有要複查的節次）".to_string()
                } else {
                    recheck_shows_done.join("、")
                },
                slugs.len(),
                if slugs.is_empty() {
                    String::new()
                } else {
                    format!("（{}），寫在文件最下面", slugs.join("、"))
                }
            ));
        }
        let suspects = self.guard.suspects();
        if !suspects.is_empty() {
            warnings.push(format!(
                "可疑稿 {} 則不寫入（rundown 時間異常時跑到已播出範圍之前，時間推進後才會寫；請人工確認）：{}",
                suspects.len(),
                suspects
                    .iter()
                    .map(|s| format!("{}（{} {}）", s.slug, s.show, clock(s.cume)))
                    .collect::<Vec<_>>()
                    .join("、")
            ));
        }
        if let Some(r) = recheck_next {
            self.recheck = r;
        }

        let time_row =
            |rundowns: &HashMap<String, Rundown>, w: &inews::Window, i: usize, cume: Option<i64>| {
                cume.map(|c| TimeRow {
                    show: w.slot.show.clone(),
                    slug: rundowns[&w.slot.show][i].1.title().trim().to_string(),
                    time: clock(c),
                    nominal: w.slot.nominal,
                    start: w.start(),
                    end: w.end(),
                })
            };
        let mut time_rows: Vec<TimeRow> = Vec::new();
        if let (FetchMode::Auto { .. }, Some(prev)) = (mode, plan.previous.as_ref()) {
            let open = self.swept_for.as_deref() != Some(cur.slot.show.as_str())
                || closed_show.as_deref() == Some(prev.slot.show.as_str());
            if open && !prev.slot.off_air {
                rundown_of(self, &mut rundowns, &prev.slot.show, &mut retrieved)?;
                let rows = rows_of(&rundowns, &prev.slot.show);
                let s = select_aired(cfg, &rows, prev, marker);
                time_rows.extend(
                    s.rows
                        .iter()
                        .filter(|&&i| {
                            let (entry, story) = &rundowns[&prev.slot.show][i];
                            !self.guard.is_suspect_in_show(
                                &prev.slot.show,
                                &entry.story_key(),
                                story.title(),
                            )
                        })
                        .filter_map(|&i| time_row(&rundowns, prev, i, s.cume[i])),
                );
            }
        }
        if !cur.slot.off_air && !cooling {
            time_rows.extend(
                sel.rows
                    .iter()
                    .filter(|&&i| {
                        holds.get(&rundowns[&cur.slot.show][i].0.story_key())
                            != Some(&Hold::Suspect)
                    })
                    .filter_map(|&i| time_row(&rundowns, &cur, i, sel.cume[i])),
            );
        }
        for (w, s) in &recheck_sels {
            time_rows.extend(
                s.rows
                    .iter()
                    .filter(|&&i| {
                        let (entry, story) = &rundowns[&w.slot.show][i];
                        !self.guard.is_suspect_in_show(
                            &w.slot.show,
                            &entry.story_key(),
                            story.title(),
                        )
                    })
                    .filter_map(|&i| time_row(&rundowns, w, i, s.cume[i])),
            );
        }
        let recheck_meta = recheck_done.then(|| {
            let mut aired_keys: Vec<String> = recheck_sels
                .iter()
                .flat_map(|(w, s)| {
                    s.rows
                        .iter()
                        .map(|&i| rundowns[&w.slot.show][i].0.story_key())
                        .collect::<Vec<_>>()
                })
                .collect();
            let mut shows: Vec<String> =
                recheck_sels.iter().map(|(w, _)| w.slot.show.clone()).collect();
            if !cur.slot.off_air {
                aired_keys.extend(
                    sel.rows
                        .iter()
                        .map(|&i| rundowns[&cur.slot.show][i].0.story_key()),
                );
                shows.push(cur.slot.show.clone());
            }
            let mut aired_slugs: Vec<String> = recheck_sels
                .iter()
                .flat_map(|(w, s)| {
                    s.rows
                        .iter()
                        .map(|&i| seen_key(&w.slot.show, rundowns[&w.slot.show][i].1.title()))
                        .collect::<Vec<_>>()
                })
                .collect();
            if !cur.slot.off_air {
                aired_slugs.extend(
                    sel.rows
                        .iter()
                        .map(|&i| seen_key(&cur.slot.show, rundowns[&cur.slot.show][i].1.title())),
                );
            }
            RecheckMeta {
                shows,
                aired_keys,
                aired_slugs,
            }
        });

        let snapshot_of = |w: &inews::Window| -> Option<ShowSnapshot> {
            let r = rundowns.get(&w.slot.show).filter(|_| !w.slot.off_air)?;
            let stories = r
                .iter()
                .filter_map(|(e, s)| rundown::story_record(e, s))
                .collect();
            Some(ShowSnapshot {
                show: w.slot.show.clone(),
                nominal: w.slot.nominal,
                stories,
            })
        };
        let search_of = |w: &inews::Window| -> Option<SearchShow> {
            let r = rundowns.get(&w.slot.show).filter(|_| !w.slot.off_air)?;
            let rows: Vec<RundownRow> = r
                .iter()
                .map(|(e, s)| RundownRow::from_story(s, e.floated))
                .collect();
            let cume = inews::compute_cume(&rows);
            let stories = r
                .iter()
                .zip(cume)
                .filter_map(|((e, s), c)| {
                    let rec = rundown::story_record(e, s)?;
                    Some(SearchRow {
                        entry: SearchEntry {
                            slug: rec.slug,
                            id: e.story_key(),
                            version: e.version().to_string(),
                            style: rec.style,
                            air_time: c.map(clock).unwrap_or_default(),
                            updated: rec.updated,
                        },
                        raw: self.cache.get(&e.name).map(|c| c.raw.clone()),
                    })
                })
                .collect();
            Some(SearchShow {
                show: w.slot.show.clone(),
                nominal: w.slot.nominal,
                stories,
            })
        };
        // 只收同一個播出日且排在目前節次前面的（排除昨晚繞回的殘留稿）。
        let day_start = cfg.broadcast_day_start.as_str();
        let same_day = |w: &&inews::Window| {
            day_order(day_start, w.slot.nominal) < day_order(day_start, cur.slot.nominal)
        };
        let snapshots: Vec<ShowSnapshot> = plan
            .previous
            .iter()
            .filter(same_day)
            .chain(std::iter::once(&cur))
            .filter_map(snapshot_of)
            .collect();
        let search: Vec<SearchShow> = plan
            .previous
            .iter()
            .filter(same_day)
            .chain(std::iter::once(&cur))
            .filter_map(search_of)
            .collect();

        let kept: HashSet<&String> = rundowns
            .values()
            .flatten()
            .map(|(e, _)| &e.name)
            .collect();
        self.cache.retain(|name, _| kept.contains(name));

        if cfg.cutoff_by_marker && sel.rule == inews::CutoffRule::None {
            warnings.push(format!(
                "已開啟標記式截止，但找不到截止點（標題含「{}」之後序號以「{}」開頭的列），只用時間判斷。",
                cfg.cutoff_preview_keyword, cfg.cutoff_page_prefix
            ));
        }
        if !cur_rows.is_empty() && cur_rows.iter().all(|r| r.hard.is_none()) {
            warnings.push(
                "這一節的 rundown 沒有任何硬時間（＠），算不出累積時間，暫時不匯入任何稿件。"
                    .into(),
            );
        }

        let picks: Vec<Pick> = extra
            .into_iter()
            .chain(recheck_picks)
            .chain(sel.rows.iter().map(|&i| {
                let mut p = Pick::new(&cur.slot.show, i, sel.cume[i]);
                p.hold = holds
                    .get(&rundowns[&cur.slot.show][i].0.story_key())
                    .copied();
                p
            }))
            .collect();
        let titles: Vec<String> = picks
            .iter()
            .map(|p| rundowns[&p.show][p.index].1.title().to_string())
            .collect();
        let file_names = inews::unique_file_names(&titles);
        let mut files = Vec::with_capacity(picks.len());
        let mut metas = Vec::with_capacity(picks.len());
        let (mut added, mut changed) = (0, 0);
        for (pick, file_name) in picks.iter().zip(file_names) {
            let (entry, story) = &rundowns[&pick.show][pick.index];
            let cume = pick.cume.map(inews::format_clock).unwrap_or_default();
            let fill = (cfg.fill_computed_time && !cume.is_empty()).then_some(cume.as_str());
            files.push((file_name.clone(), inews::story_to_text(story, fill)));
            let key = entry.story_key();
            if pick.hold.is_none() {
                self.seen_slugs
                    .insert(seen_key(&pick.show, story.title()));
            }
            match self
                .versions
                .insert(key.clone(), entry.version().to_string())
            {
                None => added += 1,
                Some(v) if v != entry.version() => changed += 1,
                _ => {}
            }
            metas.push(StoryMeta {
                file_name,
                key,
                version: entry.version().to_string(),
                cume,
                floated: entry.floated,
                show: pick.show.clone(),
                hold: pick.hold,
                recheck: pick.recheck,
            });
        }

        let log_line = format!(
            "節次 {}{}｜範圍 {}｜新增 {added}・變動 {changed}・納入 {}・排除 {}｜最後納入 {}｜第一則排除 {}{}",
            cur.slot.show,
            if plan.switched_early { "（提前換節）" } else { "" },
            describe_window(&cur),
            picks.len(),
            sel.excluded,
            describe_row(&cur_rows, &sel, sel.last_included()),
            describe_row(&cur_rows, &sel, sel.first_excluded()),
            if events.is_empty() {
                String::new()
            } else {
                format!("｜{}", events.join("；"))
            },
        );

        let ranges: Vec<news_script_core::doc_match::ShowRange> = plan
            .previous
            .iter()
            .chain(std::iter::once(&cur))
            .chain(reswept_windows.iter())
            .chain(recheck_sels.iter().map(|(w, _)| w))
            .filter(|w| !w.slot.off_air)
            .map(|w| w.show_range(&names))
            .collect();

        let previous_sweep_pending = matches!(mode, FetchMode::Auto { .. })
            && plan.previous.as_ref().is_some_and(|p| !p.slot.off_air)
            && self.swept_for.as_deref() != Some(cur.slot.show.as_str());

        Ok(FetchResult {
            ranges,
            files,
            log_line,
            rundown: snapshots,
            search,
            meta: InewsMeta {
                day: today.clone(),
                previous_show: plan.previous.as_ref().map(|p| p.slot.show.clone()),
                previous_sweep_pending,
                show_label: inews::show_hour_label(&cur.slot.show),
                show: cur.slot.show.clone(),
                queue_path: queue_of(&cur.slot.show),
                now: inews::format_clock(now as i64),
                switched_early: plan.switched_early,
                range_start: clock(cur.start()),
                range_end: clock(cur.end()),
                start_source: cur.slot.source.label().into(),
                end_show: cur.next.as_ref().map(|n| n.show.clone()),
                end_source: cur.next.as_ref().map(|n| n.source.label().to_string()),
                switched_from,
                closed_show,
                off_air: cur.slot.off_air,
                program,
                program_divider,
                cutoff_rule: match sel.rule {
                    inews::CutoffRule::AfterPreview => "after_preview",
                    inews::CutoffRule::LastPrefixed => "last_prefixed",
                    inews::CutoffRule::None => "none",
                }
                .into(),
                cutoff_title: sel.cutoff.map(|i| cur_rows[i].title.clone()),
                list_count: cur_rows.len(),
                retrieved,
                pending: sel.pending,
                stories: metas,
                events,
                warnings,
                resumed_show,
                time_rows,
                cooling,
                recheck: recheck_meta,
            },
            extra_logs,
            anomaly_dump,
        })
    }

    /// 定時複查要看的節次：同播出日、目前節次之前且已補掃完的非停播節次。
    fn recheck_windows(
        &mut self,
        ctx: &RecheckCtx<'_>,
        rundowns: &mut HashMap<String, Rundown>,
        retrieved: &mut usize,
    ) -> FtpResult<Vec<inews::Window>> {
        let RecheckCtx {
            cfg,
            creds,
            names,
            now,
            plan,
            closed_this_round,
            swept_for,
        } = *ctx;
        let queue_of = |show: &str| format!("{}.{}.{}", cfg.root, show, cfg.queue);
        let mut err: Option<FtpError> = None;
        let windows = {
            let mut probe = |show: &str| {
                self.probe_show(cfg, creds, show, rundowns, retrieved, &mut err)
            };
            inews::earlier_windows(
                names,
                now,
                &cfg.slot_spans,
                cfg.lead_minutes,
                cfg.off_air_on_empty,
                &mut probe,
                24,
            )
        };
        if let Some(e) = err {
            return Err(e);
        }
        let cur = &plan.current.slot;
        let day_start = cfg.broadcast_day_start.as_str();
        let now_ord = day_order(day_start, now);
        let prev_open = plan.previous.as_ref().map(|p| p.slot.show.as_str()).filter(|p| {
            swept_for != Some(cur.show.as_str()) || closed_this_round == Some(*p)
        });
        let picked: Vec<inews::Window> = windows
            .into_iter()
            .filter(|w| !w.slot.off_air)
            .filter(|w| day_order(day_start, w.slot.nominal) < day_order(day_start, cur.nominal))
            .filter(|w| self.swept_shows.contains(&w.slot.show))
            .filter(|w| {
                let end_ord = day_order(day_start, w.slot.nominal)
                    + (w.end() - i64::from(w.slot.nominal));
                let age = now_ord - end_ord;
                (0..=RECHECK_MAX_AGE_SECS).contains(&age)
            })
            .filter(|w| Some(w.slot.show.as_str()) != prev_open)
            .collect();
        for w in &picked {
            if !rundowns.contains_key(&w.slot.show) {
                let r = self.read_queue(cfg, creds, &queue_of(&w.slot.show), retrieved)?;
                rundowns.insert(w.slot.show.clone(), r);
            }
        }
        Ok(picked)
    }

    pub fn set_resume(&mut self, saved: Option<SavedSession>) {
        self.resume = saved;
    }

    pub fn mark_sweeps_compared(&mut self, day: &str) -> bool {
        if self.guard_day != day || self.delivered_sweeps.is_empty() {
            return false;
        }
        let mut changed = false;
        for show in self.delivered_sweeps.drain() {
            if self.uncompared_sweeps.remove(&show) {
                changed = true;
            }
        }
        changed
    }

    pub fn saved(&self, day: &str) -> SavedSession {
        let mut followed: Vec<String> = self.followed.iter().cloned().collect();
        followed.sort();
        let mut uncompared_sweeps: Vec<String> = self.uncompared_sweeps.iter().cloned().collect();
        uncompared_sweeps.sort();
        let mut swept_shows: Vec<String> = self.swept_shows.iter().cloned().collect();
        swept_shows.sort();
        let mut seen_slugs: Vec<String> = self.seen_slugs.iter().cloned().collect();
        seen_slugs.sort();
        SavedSession {
            day: day.to_string(),
            last_show: self.last_show.clone(),
            swept_for: self.swept_for.clone(),
            followed,
            uncompared_sweeps,
            swept_shows,
            seen_slugs,
        }
    }

    pub fn fetch(
        &mut self,
        cfg: &InewsConfig,
        creds: &Credentials,
        now: u32,
        mode: FetchMode,
    ) -> Result<FetchResult, String> {
        self.with_reconnect(true, |s| s.fetch_once(cfg, creds, now, mode))
    }
}
