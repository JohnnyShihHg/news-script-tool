//! rundown 異常保護（v0.3.11）。
//!
//! 自動刷新每分鐘讀一次 rundown。製作人搬稿、還沒重設硬時間的那一分鐘，下面的列
//! 累積時間會整段往前縮，還沒播的稿被算成「已播出」（2026/11/9 12:45：5 則在
//! 12:15～12:24 的位置被寫進文件，下一輪就恢復了）。這裡一輪一輪比較同一節的
//! 已播出列，決定哪些稿這一輪不能寫：
//!
//! - **寫入確認**：連續 `stable_rounds` 輪都是已播出、累積時間沒有大跳才寫。
//! - **異常 → 冷卻**：同一節內「最後納入」倒退、新播出的稿排在已播出範圍之前、或 3 則
//!   以上已播出的稿同時大幅移動，就暫停寫入與校正；連續 `quiet_rounds` 輪穩定才恢復，
//!   最多 `max_cooldown` 秒。
//! - **可疑稿**：異常前還沒播、之後卻排在異常前的「最後納入」之前的稿。冷卻解除或逾時
//!   都不寫，要等它的時間真的推進到那條邊界之後（製作人重設硬時間、主播播到它）。
//!   一直沒推進就一直標在 App 裡讓人判斷。
//!
//! 時間都是拉到節次時間軸上的秒數（跨午夜已經處理過）。

use crate::inews::format_clock;
use serde::Serialize;
use std::collections::{HashMap, HashSet};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct GuardConfig {
    /// 新稿連續幾輪已播出才寫（1 = 不等）。
    pub stable_rounds: u32,
    /// 異常門檻（秒）。
    pub threshold: i64,
    /// 異常後連續幾輪穩定才恢復。
    pub quiet_rounds: u32,
    /// 冷卻上限（秒）。
    pub max_cooldown: i64,
}

impl GuardConfig {
    pub fn from_inews(c: &crate::config::InewsConfig) -> Self {
        GuardConfig {
            stable_rounds: c.write_stable_rounds.max(1),
            threshold: c.anomaly_threshold_seconds.max(1) as i64,
            quiet_rounds: c.anomaly_quiet_rounds.max(1),
            max_cooldown: c.anomaly_max_cooldown_minutes.max(1) as i64 * 60,
        }
    }
}

/// 一列在這一輪的樣子（算不出累積時間的列不放進來）。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RowObs {
    pub key: String,
    pub slug: String,
    pub cume: i64,
    pub aired: bool,
}

/// 這一輪不能寫的原因。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Hold {
    /// 第一次判定已播出，等下一輪確認。
    Confirm,
    /// rundown 時間異常，冷卻中。
    Cooldown,
    /// 異常時跑到已播出範圍之前的稿，時間還沒推進。
    Suspect,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Suspect {
    pub show: String,
    pub slug: String,
    /// 目前的累積時間。
    pub cume: i64,
    /// 異常前最後一輪正常時的「最後納入」。
    pub frontier: i64,
}

#[derive(Debug, Clone, PartialEq, Eq)]
struct Cooldown {
    since: i64,
    quiet: u32,
    /// 進入冷卻前一輪的「最後納入」。
    frontier: Option<i64>,
}

/// 一輪的判斷結果。
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Step {
    /// story key → 這一輪不能寫的原因（只列已播出的列）。
    pub holds: HashMap<String, Hold>,
    /// 這一輪判定異常的原因（決策紀錄用）。
    pub anomaly: Option<String>,
    /// 冷卻在這一輪結束（穩定或逾時）的說明。
    pub released: Option<String>,
    /// 冷卻是因為逾時才結束的。
    pub expired: bool,
    /// 這一輪暫停寫入與校正。
    pub cooling: bool,
    /// 這一輪新標成可疑的 story key。
    pub new_suspects: Vec<String>,
}

/// 空白列或 `=` 開頭的結構列（如 `=====CM3=====`）才適用 0:00 豁免；
/// 實體新聞稿（LIVE／直進／氣象／SOT 等）即使長度 0:00 也不豁免。
fn is_structure_slug(slug: &str) -> bool {
    let s = slug.trim();
    s.is_empty() || s.starts_with(['=', '＝'])
}

#[derive(Debug, Default)]
pub struct Guard {
    show: Option<String>,
    /// story key → (累積時間, 是否已播出)，上一輪。
    prev: HashMap<String, (i64, bool)>,
    prev_frontier: Option<i64>,
    /// story key → (上一輪的累積時間, 連續已播出輪數)。
    streak: HashMap<String, (i64, u32)>,
    cooldown: Option<Cooldown>,
    suspects: HashMap<String, Suspect>,
    /// 這一節在可信的輪次（沒有異常）播出過、又不是可疑的稿。搬走再搬回原位的稿本來就
    /// 播過，不能因為它「這一輪才又變成已播出」就標成可疑。
    known: HashSet<String>,
    /// story key → slug，上一輪（認出「換稿」用）。
    prev_slug: HashMap<String, String>,
}

impl Guard {
    /// 換播出日：全部重來。
    pub fn new_day(&mut self) {
        *self = Guard::default();
    }

    pub fn is_suspect(&self, key: &str) -> bool {
        self.suspects.contains_key(key)
    }

    pub fn is_suspect_in_show(&self, show: &str, key: &str, slug: &str) -> bool {
        if self.suspects.get(key).is_some_and(|s| s.show == show) {
            return true;
        }
        let slug = slug.trim();
        !slug.is_empty() && self.suspects.values().any(|s| s.show == show && s.slug.trim() == slug)
    }

    /// 目前所有可疑稿，依節次、時間排序（App 顯示用）。
    pub fn suspects(&self) -> Vec<&Suspect> {
        let mut v: Vec<&Suspect> = self.suspects.values().collect();
        v.sort_by(|a, b| (&a.show, a.cume, &a.slug).cmp(&(&b.show, b.cume, &b.slug)));
        v
    }

    /// 目前節次的一輪。`now` 是節次時間軸上的現在時間。
    pub fn step(&mut self, show: &str, rows: &[RowObs], now: i64, cfg: &GuardConfig) -> Step {
        if self.show.as_deref() != Some(show) {
            // 換節：時間軸不同，不能跟上一節比。可疑稿留著，補掃、複查還要用。
            self.show = Some(show.to_string());
            self.prev.clear();
            self.prev_slug.clear();
            self.prev_frontier = None;
            self.streak.clear();
            self.known.clear();
            self.cooldown = None;
        }
        let th = cfg.threshold;
        let aired: Vec<&RowObs> = rows.iter().filter(|r| r.aired).collect();
        let frontier = aired.iter().map(|r| r.cume).max();
        let by_key: HashMap<&str, &RowObs> = rows.iter().map(|r| (r.key.as_str(), r)).collect();

        // 0. 同一節次內的可疑稿重存換 key：沿用原可疑狀態與 frontier，
        //    不視為新插播、不重觸或延長異常冷卻。
        let mut missing_suspects: Vec<(i64, String)> = self
            .suspects
            .iter()
            .filter(|(k, s)| s.show == show && !by_key.contains_key(k.as_str()) && !s.slug.trim().is_empty())
            .map(|(k, s)| (s.cume, k.clone()))
            .collect();
        missing_suspects.sort();
        let mut migrated_suspects: HashSet<String> = HashSet::new();
        let mut migrated_old_keys: HashSet<String> = HashSet::new();
        for (_, old_key) in missing_suspects {
            let Some(s) = self.suspects.get(&old_key) else { continue };
            let target_slug = s.slug.trim();
            let target_cume = s.cume;
            let cand_key = aired
                .iter()
                .filter(|r| {
                    r.slug.trim() == target_slug
                        && !self.suspects.contains_key(&r.key)
                        && !matches!(self.prev.get(&r.key), Some((_, true)))
                        && !self.known.contains(&r.key)
                })
                .min_by_key(|r| (r.cume - target_cume).abs())
                .map(|r| r.key.clone());
            if let Some(new_key) = cand_key {
                if let Some(s) = self.suspects.remove(&old_key) {
                    self.suspects.insert(new_key.clone(), s);
                    migrated_suspects.insert(new_key);
                    migrated_old_keys.insert(old_key);
                }
            }
        }

        // 豁免不屬「往過去插播」的新列：同位置換新 ID（換稿）或與下一列同時間的 0 長度結構列（空白／`=` 開頭）。
        let present: HashSet<&str> = aired.iter().map(|r| r.key.as_str()).collect();
        let vanished: Vec<(&str, i64)> = self
            .prev
            .iter()
            .filter(|(k, (_, a))| *a && !present.contains(k.as_str()) && !migrated_old_keys.contains(k.as_str()))
            .filter_map(|(k, (c, _))| self.prev_slug.get(k).filter(|s| !s.trim().is_empty()).map(|s| (s.as_str(), *c)))
            .collect();
        let benign: HashSet<&str> = rows
            .iter()
            .enumerate()
            .filter(|(_, r)| r.aired && !matches!(self.prev.get(&r.key), Some((_, true))))
            .filter(|(i, r)| {
                let zero_len = is_structure_slug(&r.slug) && rows.get(i + 1).is_some_and(|next| next.cume == r.cume);
                let replaced = !r.slug.trim().is_empty()
                    && vanished.iter().any(|(s, c)| s.trim() == r.slug.trim() && (r.cume - c).abs() <= th);
                zero_len || replaced
            })
            .map(|(_, r)| r.key.as_str())
            .collect();
        let was_aired = |key: &str| {
            matches!(self.prev.get(key), Some((_, true)))
                || self.known.contains(key)
                || benign.contains(key)
                || migrated_suspects.contains(key)
        };

        // 1. 異常偵測（要有上一輪才比）。
        let mut reasons = Vec::new();
        if let Some(pf) = self.prev_frontier {
            match frontier {
                Some(f) if f < pf - th => {
                    reasons.push(format!("最後納入 {} → {}（倒退 {} 秒）", format_clock(pf), format_clock(f), pf - f))
                }
                None => reasons.push(format!("最後納入 {} → 沒有已播出的稿", format_clock(pf))),
                _ => {}
            }
            let inserted = aired.iter().filter(|r| !was_aired(&r.key) && r.cume < pf - th).count();
            if inserted > 0 {
                reasons.push(format!("{inserted} 則新播出的稿排在已播出範圍（{}）之前", format_clock(pf)));
            }
            let moved = aired
                .iter()
                .filter(|r| matches!(self.prev.get(&r.key), Some((c, true)) if (r.cume - c).abs() > th))
                .count();
            if moved >= 3 {
                reasons.push(format!("{moved} 則已播出的稿時間同時移動超過 {th} 秒"));
            }
        }
        let anomaly = (!reasons.is_empty()).then(|| reasons.join("；"));

        // 2. 可疑稿：這一輪才變成已播出、卻排在（異常前的）最後納入之前。
        let reference = self.cooldown.as_ref().and_then(|c| c.frontier).or(self.prev_frontier);
        let mut new_suspects = Vec::new();
        if let Some(rf) = reference {
            for r in aired.iter().filter(|r| !was_aired(&r.key) && r.cume < rf - th) {
                if !self.suspects.contains_key(&r.key) {
                    new_suspects.push(r.key.clone());
                }
                self.suspects.insert(
                    r.key.clone(),
                    Suspect { show: show.to_string(), slug: r.slug.clone(), cume: r.cume, frontier: rf },
                );
            }
        }
        // 時間推進到邊界之後、或不再是已播出（製作人改回去了）：不再可疑。
        self.suspects.retain(|key, s| {
            if s.show != show {
                return true;
            }
            match by_key.get(key.as_str()) {
                Some(r) if r.aired && r.cume < s.frontier - th => {
                    s.cume = r.cume;
                    true
                }
                _ => false,
            }
        });

        // 3. 冷卻。
        let mut released = None;
        let mut expired = false;
        if anomaly.is_some() {
            match &mut self.cooldown {
                Some(c) => c.quiet = 0,
                None => self.cooldown = Some(Cooldown { since: now, quiet: 0, frontier: self.prev_frontier }),
            }
        } else if let Some(c) = &mut self.cooldown {
            c.quiet += 1;
            if c.quiet >= cfg.quiet_rounds {
                released = Some(format!("連續 {} 輪穩定，冷卻 {} 分鐘", c.quiet, (now - c.since).max(0) / 60));
                self.cooldown = None;
            }
        }
        if let Some(c) = &self.cooldown {
            if now - c.since >= cfg.max_cooldown {
                expired = true;
                released = Some(format!(
                    "冷卻超過 {} 分鐘仍不穩定，恢復一般判定（可疑稿照樣不寫）",
                    cfg.max_cooldown / 60
                ));
                self.cooldown = None;
            }
        }
        let cooling = self.cooldown.is_some();

        // 4. 寫入確認。
        let mut streak = HashMap::new();
        for r in &aired {
            let n = match self.streak.get(&r.key) {
                Some((c, n)) if (r.cume - c).abs() <= th => n + 1,
                _ => 1,
            };
            streak.insert(r.key.clone(), (r.cume, n));
        }
        let mut holds = HashMap::new();
        for r in &aired {
            let hold = if self.suspects.contains_key(&r.key) {
                Some(Hold::Suspect)
            } else if cooling {
                Some(Hold::Cooldown)
            } else if streak[&r.key].1 < cfg.stable_rounds {
                Some(Hold::Confirm)
            } else {
                None
            };
            if let Some(h) = hold {
                holds.insert(r.key.clone(), h);
            }
        }

        self.streak = streak;
        self.prev = rows.iter().map(|r| (r.key.clone(), (r.cume, r.aired))).collect();
        self.prev_slug = rows.iter().map(|r| (r.key.clone(), r.slug.clone())).collect();
        self.prev_frontier = frontier;
        if anomaly.is_none() {
            for r in &aired {
                if !self.suspects.contains_key(&r.key) {
                    self.known.insert(r.key.clone());
                }
            }
        }
        Step { holds, anomaly, released, expired, cooling, new_suspects }
    }

    /// 補掃、換節最後同步、複查的稿：還是可疑就回 true。時間已經推進到邊界之後的
    /// 不再可疑。`cume` 是那一節時間軸上的累積時間。
    pub fn hold_suspect(&mut self, show: &str, key: &str, cume: i64, threshold: i64) -> bool {
        if let Some(s) = self.suspects.get_mut(key) {
            if s.show != show {
                return false;
            }
            if cume < s.frontier - threshold {
                s.cume = cume;
                return true;
            }
            self.suspects.remove(key);
        }
        false
    }

    /// 同 `hold_suspect`，但在 key 重存變更時改以（節次, slug）接續可疑狀態，
    /// 避免可疑稿在補掃／複查因換 key 被誤放行。
    pub fn hold_suspect_story(&mut self, show: &str, key: &str, slug: &str, cume: i64, threshold: i64) -> bool {
        if self.suspects.contains_key(key) {
            return self.hold_suspect(show, key, cume, threshold);
        }
        let slug = slug.trim();
        if slug.is_empty() {
            return false;
        }
        let old_key = self
            .suspects
            .iter()
            .find(|(_, s)| s.show == show && s.slug.trim() == slug)
            .map(|(k, _)| k.clone());
        let Some(old_key) = old_key else {
            return false;
        };
        let Some(mut s) = self.suspects.remove(&old_key) else {
            return false;
        };
        if cume < s.frontier - threshold {
            s.cume = cume;
            self.suspects.insert(key.to_string(), s);
            true
        } else {
            false
        }
    }
}

#[cfg(test)]
#[path = "../tests/unit/guard.rs"]
mod tests;
