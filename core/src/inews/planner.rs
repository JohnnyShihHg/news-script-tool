use super::selection::RundownRow;
use super::{show_start, unwrap_near, DAY};
use std::collections::HashMap;

/// 依開始時間排好的節次（2400 排最前面）；跨節合併與空節次判斷在 `plan_slots` 處理。
fn sorted_shows(names: &[String]) -> Vec<(String, u32)> {
    let mut shows: Vec<(String, u32)> =
        names.iter().filter_map(|n| show_start(n).map(|s| (n.clone(), s))).collect();
    shows.sort_by_key(|(_, s)| *s);
    shows.dedup_by_key(|(_, s)| *s);
    shows
}

/// 距離 `target` 還有幾秒（循環，0..86400）。
fn seconds_until(target: u32, now: u32) -> u32 {
    (target as i64 - now as i64).rem_euclid(DAY) as u32
}

/// 從 `from` 往後到 `to` 的整點距離（循環，1..=86400：同一個時間算一整天）。
fn forward_gap(from: u32, to: u32) -> i64 {
    match seconds_until(to, from) {
        0 => DAY,
        g => g as i64,
    }
}

/// 第一個硬時間相對整點的最早/最晚容許偏移（超出視為殘留舊稿，改用 `lead_minutes`）。
pub const START_EARLY_LIMIT: i64 = 30 * 60;
pub const START_LATE_LIMIT: i64 = 15 * 60;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum StartSource {
    /// 該節 rundown 的第一個硬時間。
    HardTime,
    /// 沒有硬時間，或硬時間不在整點 −30 分 ～ +15 分之間：整點 − lead_minutes。
    Fallback,
    /// 停播節次（空節次）沒有可信的硬時間：就用整點，前一節播到整點才結束。
    Nominal,
}

impl StartSource {
    pub fn label(self) -> &'static str {
        match self {
            StartSource::HardTime => "硬時間",
            StartSource::Fallback => "fallback",
            StartSource::Nominal => "整點",
        }
    }
}

/// 節次的實際開始時間（拉到整點附近，可能是負的或超過 86400）與來源。
pub fn slot_start(nominal: u32, first_hard: Option<u32>, lead_minutes: u32) -> (i64, StartSource) {
    let nominal = nominal as i64;
    if let Some(hard) = first_hard {
        let h = unwrap_near(hard as i64, nominal);
        if h >= nominal - START_EARLY_LIMIT && h <= nominal + START_LATE_LIMIT {
            return (h, StartSource::HardTime);
        }
    }
    (nominal - lead_minutes as i64 * 60, StartSource::Fallback)
}

/// 選節次時需要知道的 rundown 資訊。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct ShowProbe {
    pub first_hard: Option<u32>,
    /// 有沒有「帶樣式的非 float 稿」。沒有就是空節次，自動跳過。
    pub has_stories: bool,
}

impl ShowProbe {
    pub fn of(rows: &[RundownRow]) -> Self {
        ShowProbe {
            first_hard: rows.iter().find_map(|r| r.hard),
            has_stories: rows.iter().any(|r| !r.floated && r.styled),
        }
    }

    /// 同 `of` 但識別停播節目：slug 開頭符合 `programs` 且整份無硬時間時視同空節次（防止新聞節還沒打硬時間被誤判）。
    pub fn of_show<'a>(rows: &[RundownRow], programs: impl IntoIterator<Item = &'a str>) -> Self {
        let mut probe = Self::of(rows);
        if probe.has_stories && probe.first_hard.is_none() {
            let prefixes: Vec<&str> = programs.into_iter().map(str::trim).filter(|p| !p.is_empty()).collect();
            if rows.iter().any(|r| prefixes.iter().any(|p| r.title.trim().starts_with(p))) {
                probe.has_stories = false;
            }
        }
        probe
    }
}

/// 一個有效節次：名稱、整點、實際開始時間。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Slot {
    pub show: String,
    pub nominal: u32,
    /// 拉到 `nominal` 附近的實際開始時間。
    pub start: i64,
    pub source: StartSource,
    /// 停播節次（緊接在有稿節次後的空節次，如關鍵時刻、0100 收播）：只用來結束前一節，不匯入不補掃。
    pub off_air: bool,
}

impl Slot {
    /// `other` 的開始時間，換算到這一節的時間軸上（一定在這一節之後）。
    pub fn later_start(&self, other: &Slot) -> i64 {
        self.nominal as i64 + forward_gap(self.nominal, other.nominal) + (other.start - other.nominal as i64)
    }

    /// 把一個當天秒數（或累積時間）拉到這一節的時間軸上。
    pub fn axis(&self, t: i64) -> i64 {
        unwrap_near(t, self.nominal as i64)
    }
}

/// 一節的有效範圍：開始 ～ 下一個有效節次的開始（不含）。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Window {
    pub slot: Slot,
    /// 下一個有效節次；None = 只有這一節，範圍到 24 小時後。
    pub next: Option<Slot>,
}

impl Window {
    pub fn start(&self) -> i64 {
        self.slot.start
    }

    pub fn end(&self) -> i64 {
        match &self.next {
            Some(n) => self.slot.later_start(n),
            None => self.slot.nominal as i64 + DAY,
        }
    }

    /// 抓新判斷「同一次播出」用的範圍：合併節次在被併入節次的整點切開（不看硬時間，避免平常多切）。
    pub fn show_range(&self, shows: &[String]) -> crate::doc_match::ShowRange {
        let len = self.next.as_ref().map(|n| forward_gap(self.slot.nominal, n.nominal)).unwrap_or(DAY);
        let base = self.slot.nominal as i64;
        let mut splits: Vec<i64> = shows
            .iter()
            .filter_map(|s| show_start(s))
            .map(|n| forward_gap(self.slot.nominal, n))
            .filter(|&g| g > 0 && g < len)
            .map(|g| base + g)
            .collect();
        splits.sort_unstable();
        splits.dedup();
        crate::doc_match::ShowRange {
            show: self.slot.show.clone(),
            nominal: self.slot.nominal,
            start: self.start(),
            end: self.end(),
            splits,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum SkipReason {
    /// 被某節的跨節設定蓋過（1200 → 1400 時的 1300）。
    Spanned(String),
    /// 沒有帶樣式的非 float 稿。
    Empty,
    /// 連續的空節次併入前面第一個停播節次（2300 併入 2200）。
    OffAir(String),
}

/// 這一輪選中的節次。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Plan {
    pub current: Window,
    /// 上一個有效節次（補掃、換節最後同步用）。
    pub previous: Option<Window>,
    /// 已過整點的最近一節還沒結束，但下一節已經開始，所以提前換過去了。
    pub switched_early: bool,
    /// 判斷過程中跳過的節次（只列有讀到的）。
    pub skipped: Vec<(String, SkipReason)>,
}

/// `plan_slots` 的工作狀態：排好的節次、讀過的 rundown 摘要、跨節設定、跳過紀錄。
struct Planner<'a> {
    shows: Vec<(String, u32)>,
    /// (起點 index, 起點到終點的距離)。
    spans: Vec<(usize, i64)>,
    lead_minutes: u32,
    off_air: bool,
    probes: HashMap<String, ShowProbe>,
    probe: &'a mut dyn FnMut(&str) -> ShowProbe,
    skipped: Vec<(String, SkipReason)>,
}

impl<'a> Planner<'a> {
    fn new(
        names: &[String],
        spans: &std::collections::BTreeMap<String, String>,
        lead_minutes: u32,
        off_air: bool,
        probe: &'a mut dyn FnMut(&str) -> ShowProbe,
    ) -> Option<Self> {
        let shows = sorted_shows(names);
        if shows.is_empty() {
            return None;
        }
        let span_list = spans
            .iter()
            .filter_map(|(from, to)| {
                let i = shows.iter().position(|(name, _)| name == from.trim())?;
                let to = show_start(to.trim())?;
                Some((i, forward_gap(shows[i].1, to)))
            })
            .collect();
        Some(Planner { shows, spans: span_list, lead_minutes, off_air, probes: HashMap::new(), probe, skipped: Vec::new() })
    }

    fn len(&self) -> usize {
        self.shows.len()
    }

    fn probe(&mut self, i: usize) -> ShowProbe {
        let name = self.shows[i].0.clone();
        if let Some(p) = self.probes.get(&name) {
            return *p;
        }
        let p = (self.probe)(&name);
        self.probes.insert(name, p);
        p
    }

    fn skip(&mut self, i: usize, reason: SkipReason) {
        let name = &self.shows[i].0;
        if !self.skipped.iter().any(|(s, _)| s == name) {
            self.skipped.push((name.clone(), reason));
        }
    }

    /// 蓋過這一節的跨節起點。跨節的起點那節本身是空的，就不蓋過後面的節次。
    fn spanned_by(&mut self, i: usize) -> Option<usize> {
        for k in 0..self.spans.len() {
            let (from, len) = self.spans[k];
            if from == i {
                continue;
            }
            if forward_gap(self.shows[from].1, self.shows[i].1) < len && self.probe(from).has_stories {
                return Some(from);
            }
        }
        None
    }

    /// 沒被跨節蓋過的空節次。
    fn is_empty(&mut self, i: usize) -> bool {
        self.spanned_by(i).is_none() && !self.probe(i).has_stories
    }

    /// 停播節次：空節次，而且前一節不是空節次（連續的空節次只算第一個）。
    fn is_off_air(&mut self, i: usize) -> bool {
        let n = self.len();
        self.off_air && n > 1 && self.is_empty(i) && !self.is_empty((i + n - 1) % n)
    }

    /// 有效節次：沒被跨節設定蓋過，而且有帶樣式的非 float 稿，或是停播節次。
    fn valid(&mut self, i: usize) -> bool {
        if let Some(from) = self.spanned_by(i) {
            let by = self.shows[from].0.clone();
            self.skip(i, SkipReason::Spanned(by));
            return false;
        }
        if self.probe(i).has_stories || self.is_off_air(i) {
            return true;
        }
        if self.off_air && self.len() > 1 {
            // 連續空節次：往前找到停播的那一節。
            let n = self.len();
            if let Some(j) = (1..n).map(|k| (i + n - k) % n).find(|&j| !self.is_empty(j)) {
                let first = (j + 1) % n;
                if first != i && self.is_off_air(first) {
                    let by = self.shows[first].0.clone();
                    self.skip(i, SkipReason::OffAir(by));
                    return false;
                }
            }
        }
        self.skip(i, SkipReason::Empty);
        false
    }

    fn slot(&mut self, i: usize) -> Slot {
        let (name, nominal) = self.shows[i].clone();
        let off_air = !self.probe(i).has_stories;
        let (mut start, mut source) = slot_start(nominal, self.probe(i).first_hard, self.lead_minutes);
        if off_air && source == StartSource::Fallback {
            (start, source) = (nominal as i64, StartSource::Nominal);
        }
        Slot { show: name, nominal, start, source, off_air }
    }

    /// 下一個有效節次：有跨節設定就從終點那節（或終點之後的第一節）開始找。
    fn next_valid(&mut self, i: usize) -> Option<usize> {
        let n = self.len();
        let span = self.spans.iter().find(|(from, _)| *from == i).map(|&(_, len)| len);
        let from_k = match span {
            Some(len) => {
                let k = (1..n).find(|&k| forward_gap(self.shows[i].1, self.shows[(i + k) % n].1) >= len)?;
                for m in 1..k {
                    let by = self.shows[i].0.clone();
                    self.skip((i + m) % n, SkipReason::Spanned(by));
                }
                k
            }
            None => 1,
        };
        (from_k..n).map(|k| (i + k) % n).find(|&j| self.valid(j))
    }

    fn prev_valid(&mut self, i: usize) -> Option<usize> {
        let n = self.len();
        (1..n).map(|k| (i + n - k) % n).find(|&j| self.valid(j))
    }

    fn window(&mut self, i: usize) -> Window {
        let next = self.next_valid(i).map(|j| self.slot(j));
        Window { slot: self.slot(i), next }
    }

    /// 目前節次的 index，以及是不是提前換過去的。
    fn current(&mut self, now: u32) -> (usize, bool) {
        let n = self.len();
        let base = self.shows.iter().rposition(|(_, s)| *s <= now).unwrap_or(n - 1);
        let mut cur = (0..n).map(|k| (base + n - k) % n).find(|&j| self.valid(j)).unwrap_or(base);
        let mut switched_early = false;
        for _ in 0..n {
            let Some(nx) = self.next_valid(cur) else { break };
            let (cur_slot, next_slot) = (self.slot(cur), self.slot(nx));
            if cur_slot.axis(now as i64) >= cur_slot.later_start(&next_slot) {
                cur = nx;
                switched_early = true;
            } else {
                break;
            }
        }
        (cur, switched_early)
    }
}

/// 定時複查：目前節次之前的有效節次，由近到遠，最多 `max` 節（繞一圈就停）。
pub fn earlier_windows(
    names: &[String],
    now: u32,
    spans: &std::collections::BTreeMap<String, String>,
    lead_minutes: u32,
    off_air: bool,
    probe: &mut dyn FnMut(&str) -> ShowProbe,
    max: usize,
) -> Vec<Window> {
    let Some(mut p) = Planner::new(names, spans, lead_minutes, off_air, probe) else { return Vec::new() };
    let (cur, _) = p.current(now);
    let mut out = Vec::new();
    let mut at = cur;
    while out.len() < max {
        match p.prev_valid(at) {
            Some(j) if j != cur && !out.iter().any(|w: &Window| w.slot.show == p.shows[j].0) => {
                out.push(p.window(j));
                at = j;
            }
            _ => break,
        }
    }
    out
}

/// 節次選擇（處理跨節、空節次、停播節次與提前換節）；`probe` 只呼叫需要判斷的節次。
pub fn plan_slots(
    names: &[String],
    now: u32,
    spans: &std::collections::BTreeMap<String, String>,
    lead_minutes: u32,
    off_air: bool,
    probe: &mut dyn FnMut(&str) -> ShowProbe,
) -> Option<Plan> {
    let mut p = Planner::new(names, spans, lead_minutes, off_air, probe)?;
    let (cur, switched_early) = p.current(now);

    let current = p.window(cur);
    let previous = p.prev_valid(cur).map(|j| p.window(j));
    let switched_early = switched_early && current.slot.axis(now as i64) < current.slot.nominal as i64;
    Some(Plan { current, previous, switched_early, skipped: p.skipped })
}

/// 延遲補掃：換節過 `delay_minutes` 分且本節未補掃過（`swept_for`）時回傳前一有效節次（停播節次略過）。
pub fn sweep_target<'a>(plan: &'a Plan, now: u32, delay_minutes: u32, swept_for: Option<&str>) -> Option<&'a Window> {
    let cur = &plan.current.slot;
    if swept_for == Some(cur.show.as_str()) {
        return None;
    }
    if cur.axis(now as i64) < cur.start + delay_minutes as i64 * 60 {
        return None;
    }
    plan.previous.as_ref().filter(|w| !w.slot.off_air)
}
