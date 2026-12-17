use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(default)]
pub struct FilterConfig {
    pub allowed_styles: Vec<String>,
    pub blocked_styles: Vec<String>,
    pub excluded_slug_suffixes: Vec<String>,
    pub flag_styles: Vec<String>,
    pub title_tag_pattern: String,
    /// Second-pass title-tag pattern, used only when `title_tag_pattern` matches
    /// nothing anywhere in the production block.
    ///
    /// Some scripts carry only plain `[BAR]` cards (weather rundowns) or only
    /// `[BAR_最新]` cards (some live stories), never a `[BAR_..大]`. Without a fallback
    /// those files parse to no title at all. The first such card's T2 is taken.
    /// Deliberately still BAR-family only, not "any T2 in the block" — `[雙框_記者右]`
    /// blocks carry a `T2主播姓名` line that must never be mistaken for a headline.
    #[serde(default = "default_title_tag_fallback_pattern")]
    pub title_tag_fallback_pattern: String,
    /// Terms that identify a style from the slug when 樣式 itself is blank.
    ///
    /// Some rundown rows carry no 樣式 at all and write the format into the slug
    /// instead. Without this the row looks like rundown structure and gets skipped,
    /// so a 推播 silently never reaches the output.
    ///
    /// Matched as a plain substring, anywhere in the slug — the term shows up in
    /// every position in practice (`XX14推播`, `欣怡推播14稿標`, `XX推播預錄`), so
    /// there is deliberately no position or shape rule to go stale.
    ///
    /// Whole terms only, never a single character: `推` alone would also match
    /// unrelated rows such as `鬼月撿便宜14推`.
    #[serde(default = "default_slug_style_terms")]
    pub slug_style_terms: Vec<String>,
    /// Substrings in 編輯備註 that send a story straight to 已濾除 whatever its style
    /// (`預告` marks a promo, not a story to publish). Still a default, not a verdict:
    /// the entry is fully parsed and can be ticked back on.
    #[serde(default = "default_blocked_note_terms")]
    pub blocked_note_terms: Vec<String>,
    /// slug 以這些字開頭（先去掉開頭的 `(寰)`、`【xx】` 這類括號標記）就一律通過，不管
    /// 樣式是什麼 —— 空白、未知、BS、乾稿都收。`專` 開頭 = 專題（v0.3.2，取代 v0.2.9
    /// 的 `slug_keep_terms`）。只看開頭不看「含有」，`專家`、`專案` 這類出現在中間的
    /// 不算。SOU 字尾和編輯備註「預告」仍然優先。
    #[serde(default = "default_force_pass_slug_prefixes")]
    pub force_pass_slug_prefixes: Vec<String>,
    /// 一個樣式可能代表兩種東西時，依 slug／編輯備註決定：`D` 可能是 DLIVE（延遲連線）
    /// 也可能是 DRY（乾稿）。slug 或編輯備註含 `live_terms` 任一 → `live_style`，否則
    /// → `else_style`，再照一般規則分類。
    #[serde(default = "default_ambiguous_styles")]
    pub ambiguous_styles: BTreeMap<String, AmbiguousStyle>,
    /// 樣式空白、slug 以時間標結尾（`北投強風垮1800`、`季瑩氣象2100(ok)`）而且有標題
    /// 和內文 → 視為正式新聞稿並通過，樣式留空。`=` 開頭或含 `==` 的是節目結構，不適用。
    #[serde(default = "default_true")]
    pub blank_style_timecode_pass: bool,
    /// 樣式空白、slug 含這些詞、而且有稿頭內文 → 視為新聞稿並通過，樣式留空（v0.3.9）。
    /// 氣象主播稿（`氣象主播-樺仙-二分`）沒有樣式、slug 沒有時間標、編輯備註也不是
    /// 樣式詞，原本會被當成節目結構放進解析失敗。沒有內文的不算，免得把空的佔位列收進來。
    #[serde(default = "default_blank_style_body_pass_terms")]
    pub blank_style_body_pass_terms: Vec<String>,
    /// slug 含這些詞的稿沒有稿頭內文也通過、照樣寫入（v0.3.11）。氣象稿常常只有字卡、
    /// 沒有稿頭（11/9 `叡叡氣象0900` 因此停在待補稿）。樣式被擋（BS 等）的照樣濾除、
    /// 樣式不認得的仍留給人判斷，但「專」開頭（`force_pass_slug_prefixes`）優先；製作區
    /// 完全是空的佔位列仍是解析失敗。
    #[serde(default = "default_no_body_pass_terms")]
    pub no_body_pass_terms: Vec<String>,
    /// `尾碼=樣式` pairs read off the last `-` segment of 影像編號, used only when 樣式
    /// is blank and the slug names no style. `X5` is the camera code for an SL fake
    /// live hit (`20261023-585-X5`), which producers often leave 樣式 blank on.
    #[serde(default = "default_video_id_styles")]
    pub video_id_styles: Vec<String>,
}

fn default_blank_style_body_pass_terms() -> Vec<String> {
    vec!["氣象".into()]
}

fn default_no_body_pass_terms() -> Vec<String> {
    vec!["氣象".into()]
}

fn default_video_id_styles() -> Vec<String> {
    vec!["X5=SL".into()]
}

fn default_force_pass_slug_prefixes() -> Vec<String> {
    vec!["專".into()]
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct AmbiguousStyle {
    pub live_terms: Vec<String>,
    pub live_style: String,
    pub else_style: String,
}

fn default_ambiguous_styles() -> BTreeMap<String, AmbiguousStyle> {
    let d = AmbiguousStyle {
        live_terms: ["DL", "DLIVE", "SL", "連線", "延遲"].iter().map(|s| s.to_string()).collect(),
        live_style: "DLIVE".into(),
        else_style: "DRY".into(),
    };
    [("D".to_string(), d)].into_iter().collect()
}

fn default_true() -> bool {
    true
}

fn default_blocked_note_terms() -> Vec<String> {
    vec!["預告".into()]
}

fn default_slug_style_terms() -> Vec<String> {
    // SLIVE before SL: the first match wins, and every SLIVE slug also contains SL.
    vec!["推播".into(), "推稿標=推播".into(), "SLIVE".into(), "SL".into(), "連線".into()]
}

/// The fallback shipped before v0.2.4, which only knew plain `[BAR]`.
const LEGACY_TITLE_TAG_FALLBACK_PATTERN: &str = r"^\[BAR\]$";

fn default_title_tag_fallback_pattern() -> String {
    r"^\[BAR(_[^\]]*)?\]$".into()
}

impl Default for FilterConfig {
    fn default() -> Self {
        Self {
            allowed_styles: vec![
                "SOT".into(), "短sot".into(), "LIVE".into(), "海神".into(),
                "閃電".into(), "旋風".into(), "4G".into(), "TEL".into(), "電連".into(),
                "SLIVE".into(), "SL".into(), "SNG".into(), "推播".into(), "連線".into(),
                "電聯".into(), "DL".into(), "DLIVE".into(), "直進".into(), "真連".into(),
            ],
            blocked_styles: [
                "BS", "SO", "乾稿", "乾", "DRY", "改BS", "SOBS", "PRO", "PROMO", "片頭",
            ]
            .iter()
            .map(|s| s.to_string())
            .collect(),
            excluded_slug_suffixes: vec!["SOU".into()],
            flag_styles: vec!["TEL".into(), "電連".into(), "電聯".into()],
            title_tag_pattern: r"^\[BAR_.*大\]$".into(),
            title_tag_fallback_pattern: default_title_tag_fallback_pattern(),
            slug_style_terms: default_slug_style_terms(),
            blocked_note_terms: default_blocked_note_terms(),
            force_pass_slug_prefixes: default_force_pass_slug_prefixes(),
            ambiguous_styles: default_ambiguous_styles(),
            blank_style_timecode_pass: true,
            blank_style_body_pass_terms: default_blank_style_body_pass_terms(),
            no_body_pass_terms: default_no_body_pass_terms(),
            video_id_styles: default_video_id_styles(),
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(default)]
pub struct CleanConfig {
    /// Strip iNews control runs at the start of a line (e.g. `.^_^`), `#` marks, and
    /// runs of two or more ASCII dots left behind by hand-typed notes.
    pub strip_marker_symbols: bool,
    /// Drop whole lines that carry no Chinese characters at all — standalone `##`,
    /// `..`, `OK`, `TEST` notes producers leave in the body.
    ///
    /// This is the most aggressive of the three, and the one that could plausibly
    /// eat real content (a line holding only a URL or only a date), so it is exposed
    /// as a switch rather than hardcoded.
    pub drop_non_cjk_lines: bool,
    /// Strip trailing ASCII symbols from the very end of the body (`##`, `..`),
    /// keeping CJK punctuation such as `。` intact.
    pub strip_trailing_symbols: bool,
}

impl Default for CleanConfig {
    fn default() -> Self {
        Self { strip_marker_symbols: true, drop_non_cjk_lines: true, strip_trailing_symbols: true }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(default)]
pub struct MarkersConfig {
    pub refresh_keywords: Vec<String>,
}

impl Default for MarkersConfig {
    fn default() -> Self {
        // BS（v0.3.19）：稿件本身看不出來、棚內臨時改成主播口述的，製作人在 slug 前面標
        // (BS)；下一節照常播 SOT 時要重抓，跟 (抓新) 一樣。
        Self { refresh_keywords: vec!["抓新".into(), "抓".into(), "BS".into()] }
    }
}

/// Producer notes in the 編輯備註 header field, normalised into a single marker that
/// gets prefixed onto the slug line at output time.
///
/// Matching is against these exact terms, never a single character: a real script
/// carried the note 「切勿黑畫面」, which a loose 「勿」 test would wrongly flag as
/// do-not-publish. 註記 is deliberately not consulted — in practice it holds a
/// camera operator's name.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(default)]
pub struct AnnotationsConfig {
    pub no_upload_terms: Vec<String>,
    pub no_upload_label: String,
    pub copyright_terms: Vec<String>,
    pub copyright_label: String,
    pub allowed_upload_terms: Vec<String>,
    pub allowed_upload_label: String,

    /// Substring in 編輯備註 that marks an exclusive (real notes look like `獨`,
    /// `C獨主`, `獨家 修標7千人`).
    pub exclusive_terms: Vec<String>,
    pub exclusive_prefix: String,
    /// Styles that make a story "breaking"; kept separate from `allowed_styles`
    /// because passing the filter and being time-critical are different questions.
    pub latest_styles: Vec<String>,
    pub latest_prefix: String,
}

impl Default for AnnotationsConfig {
    fn default() -> Self {
        Self {
            no_upload_terms: [
                "勿上網", "勿上YT", "勿YT", "不上YT", "不上網", "不po網", "版權勿上",
                "不要上網", "勿網", "網勿",
            ]
            .iter()
            .map(|s| s.to_string())
            .collect(),
            no_upload_label: "(勿上網)".into(),
            copyright_terms: ["未授權", "不授權", "版權問題"].iter().map(|s| s.to_string()).collect(),
            copyright_label: "(版權問題)".into(),
            allowed_upload_terms: ["已授權", "授權可上", "可上YT", "可上網"]
                .iter()
                .map(|s| s.to_string())
                .collect(),
            allowed_upload_label: "(可上網)".into(),

            exclusive_terms: vec!["獨".into()],
            exclusive_prefix: "獨家》".into(),
            latest_styles: [
                "live", "slive", "sl", "4G", "SNG", "推播", "連線", "旋風", "閃電", "海神",
                "DL", "DLIVE", "直進",
            ]
            .iter()
            .map(|s| s.to_string())
            .collect(),
            latest_prefix: "最新》".into(),
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(default)]
pub struct PunctuationConfig {
    pub quotes_to_corner: bool,
    /// 內文的 `.` 轉頓號（數字間除外）。
    pub dot_to_enumeration: bool,
    /// 標題的 `.` 轉頓號（v0.3.3 起預設關閉：公司標題一律保留 `.`）。舊設定檔沒有這個
    /// 欄位，serde 補成 false。
    #[serde(default)]
    pub title_dot_to_enumeration: bool,
    pub protect_urls: bool,
    pub map: BTreeMap<String, String>,
}

impl Default for PunctuationConfig {
    fn default() -> Self {
        let mut map = BTreeMap::new();
        map.insert(",".into(), "，".into());
        map.insert(":".into(), "：".into());
        map.insert(";".into(), "；".into());
        map.insert("?".into(), "？".into());
        map.insert("!".into(), "！".into());
        map.insert("(".into(), "（".into());
        map.insert(")".into(), "）".into());
        Self {
            quotes_to_corner: true,
            dot_to_enumeration: true,
            title_dot_to_enumeration: false,
            protect_urls: true,
            map,
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(default)]
pub struct OutputConfig {
    pub keyword_count: usize,
    pub keyword_separator: String,
    pub entry_blank_lines: usize,
    /// 關鍵字下面多一行逗號分隔、不帶 # 的版本（v0.3.34）：`#` 那行給手動剪輯上傳的人，
    /// 逗號那行給用公司另一套上傳系統的人。
    #[serde(default = "default_true")]
    pub keyword_csv_line: bool,
}

impl Default for OutputConfig {
    fn default() -> Self {
        Self { keyword_count: 4, keyword_separator: " ".into(), entry_blank_lines: 1, keyword_csv_line: true }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(default)]
pub struct GeminiSettingsConfig {
    pub model: String,
    /// How many entries one 產生關鍵字 run may send, so a half-hour batch of dozens of
    /// scripts does not walk straight into the free tier's per-minute request cap and
    /// come back as a screen of failed cards.
    ///
    /// The run stops at this many and reports how many are left; pressing the button
    /// again a minute later picks up exactly the remainder, because entries that
    /// already have keywords are never re-sent.
    #[serde(default = "default_keyword_max_per_run")]
    pub max_per_run: usize,
}

fn default_keyword_max_per_run() -> usize {
    15
}

impl Default for GeminiSettingsConfig {
    fn default() -> Self {
        Self { model: "gemini-3.5-flash-lite".into(), max_per_run: default_keyword_max_per_run() }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize, Default)]
#[serde(default)]
pub struct ImportConfig {
    /// Empty string means "no default set" — the user must pick a folder each time.
    pub default_folder: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(default)]
pub struct UiConfig {
    /// Colour theme id, matching a `[data-theme]` block in styles.css. Persisted here
    /// (not in browser storage) so a chosen theme survives restarts and stays put
    /// until someone explicitly saves a different one.
    pub theme: String,
    /// 開啟 App 時自動打開協作工具視窗（v0.3.28）。配合「開機自動啟動」，開機就準備好。
    #[serde(default)]
    pub open_collab_on_start: bool,
    /// 開啟 App 時自動打開「自動刷新」（v0.3.28）；會一併打開協作工具視窗。
    #[serde(default)]
    pub auto_refresh_on_start: bool,
}

impl Default for UiConfig {
    fn default() -> Self {
        Self { theme: "light".into(), open_collab_on_start: false, auto_refresh_on_start: false }
    }
}

/// 剪輯頁（自動剪輯程式的成品檢查、重新出片）。只有一個人在用，預設不顯示分頁。
/// 自動剪輯程式（news-cut）是另一個專案；這裡只記它的資料夾在哪。純新欄位，不用升版。
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct CutConfig {
    /// 顯示「剪輯」分頁。
    #[serde(default)]
    pub enabled: bool,
    /// 自動剪輯資料夾（裡面有 state\、review\、requests\、MMDD\ 成品）。
    #[serde(default = "default_cut_root")]
    pub root: String,
    /// 剪輯程式（news-cut）所在資料夾。空白＝App 內建的那份（0.4.3 起跟著 App 安裝、更新）。
    #[serde(default)]
    pub program_dir: String,
    /// 執行剪輯程式的 Python。空白＝App 下載的剪輯元件裡那份（App 私有，不動系統）。
    /// 舊版預設「python」也當空白：有些電腦 `python` 是 Microsoft Store 的空殼（12/09）。
    #[serde(default)]
    pub python: String,
    /// ffmpeg.exe。空白＝剪輯元件裡那份；內建剪輯程式也沒有時用自動剪輯資料夾 config.json 的值。
    #[serde(default)]
    pub ffmpeg: String,
    /// ch04 錄影的資料夾（網路路徑）。下面四個空白＝用自動剪輯資料夾 config.json 的值。
    /// 位址不寫在程式碼裡：程式碼公開（12/09）。
    #[serde(default)]
    pub recording_root: String,
    /// 2B 帶長掃描每日 txt 的資料夾。
    #[serde(default)]
    pub tape_dir: String,
    /// rundown XML 網址，`{d}` 換成 YYYYMMDD。
    #[serde(default)]
    pub rundown_url: String,
    /// 疊在成品上的 BAR 圖（png）。
    #[serde(default)]
    pub bar_png: String,
    /// 預覽片段、縮圖放哪；空白 = `%TEMP%\news-cut-preview`。
    #[serde(default)]
    pub preview_dir: String,
}

fn default_cut_root() -> String {
    r"E:\自動剪輯".into()
}

impl Default for CutConfig {
    fn default() -> Self {
        Self {
            enabled: false,
            root: default_cut_root(),
            program_dir: String::new(),
            python: String::new(),
            ffmpeg: String::new(),
            recording_root: String::new(),
            tape_dir: String::new(),
            rundown_url: String::new(),
            bar_png: String::new(),
            preview_dir: String::new(),
        }
    }
}

/// 晚報 (evening-bulletin) list settings.
///
/// Every field carries its own default so a config.toml written before this section
/// existed -- or one where someone deleted a single key -- still loads.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct EveningConfig {
    /// Anchors offered in the 主播 picker; the name lands in `【{name}晚報】`.
    #[serde(default = "default_evening_anchors")]
    pub anchors: Vec<String>,
    /// Prefixes in the shared doc that mean "this story did not go online".
    ///
    /// Deliberately *not* the everyday rule ("any prefix = drop"): there, `YH` / `00`
    /// / `UP` mean someone already uploaded it, which for the 晚報 list is exactly a
    /// story that *is* online. Only these markers keep a story off the list.
    #[serde(default = "default_no_online_markers")]
    pub no_online_markers: Vec<String>,
    /// Rundown styles (樣式) that never run in the 晚報 even though they went online
    /// or appeared in the evening rundown (`SL` + non-SOT styles such as `BS` / `改BS`
    /// / `SOBS` / `SO` / `DRY` / `乾` / `乾稿` / `PRO` / `PROMO` / `片頭`).
    #[serde(default = "default_evening_blocked_styles")]
    pub blocked_styles: Vec<String>,
    /// Terms that exclude a story from the 晚報 even when its style is SOT/LIVE
    /// (by default 專題 `專` and weather `氣象`). Single-character terms only match
    /// the start of the slug (or anywhere in 組); multi-character terms match anywhere
    /// in the slug or 組. Evening only: the everyday compare is untouched.
    #[serde(default = "default_evening_excluded_terms")]
    pub excluded_terms: Vec<String>,
    /// 「從紀錄抓」的播出時段（v0.3.30，`HH:MM`，兩端都算）：從 App 的本地紀錄挑這段時間
    /// 播出的稿當晚報候選，再照原本的規則比對。
    #[serde(default = "default_evening_window_start")]
    pub window_start: String,
    #[serde(default = "default_evening_window_end")]
    pub window_end: String,
    /// 「抓晚報稿」本地紀錄沒有時，直接讀 iNEWS 的哪一節（v0.3.50）。只用在今天的播出日：
    /// iNEWS 上的節次 rundown 每天沿用，過了那天就是別天的稿。
    #[serde(default = "default_evening_inews_show")]
    pub inews_show: String,
}

fn default_evening_inews_show() -> String {
    "1800".into()
}

fn default_evening_window_start() -> String {
    "18:30".into()
}

fn default_evening_window_end() -> String {
    "19:30".into()
}

fn default_evening_anchors() -> Vec<String> {
    vec!["吳宇舒".into(), "房業涵".into()]
}

fn default_no_online_markers() -> Vec<String> {
    // 抓新 has no brackets on purpose: any line with it in front of the slug is skipped.
    ["(勿上網)", "(不上網)", "(版權問題)", "(X)", "(國際)", "(偷拍)", "(官方要求下下)", "抓新"]
        .iter()
        .map(|s| s.to_string())
        .collect()
}

fn default_evening_blocked_styles() -> Vec<String> {
    [
        "SL", "BS", "改BS", "SOBS", "SO", "DRY", "乾", "乾稿", "PRO", "PROMO", "片頭",
    ]
    .iter()
    .map(|s| s.to_string())
    .collect()
}

fn default_evening_excluded_terms() -> Vec<String> {
    vec!["專".into(), "氣象".into()]
}

impl Default for EveningConfig {
    fn default() -> Self {
        Self {
            anchors: default_evening_anchors(),
            no_online_markers: default_no_online_markers(),
            blocked_styles: default_evening_blocked_styles(),
            excluded_terms: default_evening_excluded_terms(),
            window_start: default_evening_window_start(),
            window_end: default_evening_window_end(),
            inews_show: default_evening_inews_show(),
        }
    }
}

/// Where 節次分隔線 goes relative to the show it labels.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum DividerPosition {
    /// 節次結束後：換節時先寫一行標著剛播完那節的分隔線。
    After,
    /// 節次開始前：新的一節第一次寫入前，先寫一行標著這一節的分隔線。
    Before,
}

/// 從 iNEWS FTP 自動匯入（v0.3.0）。帳號密碼不在這裡 —— 跟 Gemini key 一樣存在系統
/// 憑證管理員，絕對不寫進設定檔。
///
/// Container-level `#[serde(default)]`: a config.toml with only some of these keys
/// (or none -- every file written before v0.3.0) still loads, missing keys taking
/// their defaults.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(default)]
pub struct InewsConfig {
    /// FTP 主機名稱或 IP（台內 `inews` = 10.3.125.1/.2）。
    pub server: String,
    pub port: u16,
    /// 節次資料夾所在的完整路徑，點號串接（`51新聞台.SHOWS`）。
    pub root: String,
    /// 每一節底下要讀的 queue。
    pub queue: String,
    /// 自動刷新間隔（秒）。
    pub poll_seconds: u32,
    /// 下一節 rundown 沒有硬時間時，整點前幾分鐘換節。
    pub lead_minutes: u32,
    /// float 列（版型、框、SOU）也輸出。
    pub include_floated: bool,
    /// 截止點：最後一則標題含這個詞的稿……
    pub cutoff_preview_keyword: String,
    /// ……之後第一個序號以這個開頭的列（廣告列），從它開始以下不處理。
    pub cutoff_page_prefix: String,
    /// 節次分隔線，`{hh}` = 節次小時（08），`{show}` = 資料夾名稱（0800）。
    pub divider_format: String,
    pub divider_position: DividerPosition,
    /// true = 產生關鍵字後直接寫入協作文件；false = 等使用者按確認（預設）。
    pub auto_write: bool,
    /// 僅刷新比對、不寫入（別台負責自動寫入、這台只跑自動剪輯時用）：定時讀 iNEWS、
    /// 更新本機 rundown／搜尋紀錄、比對協作文件並記 `[別台寫入]`，但不寫入文件、
    /// 不校正時間、不產生關鍵字、不跳未知樣式審查。
    pub observe_only: bool,
    /// NSML 的 cume-time 是空的時候，填入照 iNEWS 方式算出來的累積時間。
    /// 關掉就跟手動「匯出延伸文稿」位元組完全相同。
    pub fill_computed_time: bool,
    /// 跨節合併（v0.3.1）：`1200 = 1400` = 1200 的 rundown 一直用到 1400 開始，中間的
    /// 1300 跳過。
    pub slot_spans: BTreeMap<String, String>,
    /// 每個整點過幾分鐘，對上一個有效節次完整補掃一次（補抓換節瞬間漏掉、或播出後才
    /// 修改的稿）。該節的分隔線在補掃完成後才寫。
    pub sweep_delay_minutes: u32,
    /// v0.3.0 的標記式截止（預告後的廣告列以下不處理）。v0.3.1 起改用時間判斷，預設
    /// 關閉：跨節 rundown 中間有好幾個 CM，用標記會切在一半。
    pub cutoff_by_marker: bool,
    /// 播出日的分界（v0.3.2）：公司 02:00 回收 rundown，所以 00:00～01:59 播出的稿
    /// 還算前一天，比對協作文件時用前一天的日期段落。
    pub broadcast_day_start: String,
    /// 協作文件裡還沒有今天的日期分隔線時，第一次寫入前自動補上。
    pub auto_date_header: bool,
    /// 前一天段落裡同一個 slug 的稿，標題也相同才算重播（不再寫入）；標題不同就是新
    /// 內容。關掉 = 完全不看前一天。
    pub cross_day_title_match: bool,
    /// rundown 裡長度 0:00 的直進／LIVE 播出後，後面的稿先暫緩，等製作人重設硬時間。
    pub hold_after_open_live: bool,
    /// 暫緩上限：直進開始後幾分鐘仍沒有新的硬時間就恢復一般判定（並寫警告）。
    pub open_live_max_minutes: u32,
    /// 停播節次（v0.3.3）：緊接在有稿節次後面的空節次（平日 2200 關鍵時刻、0100
    /// 收播）當作停播，前一節在它的開始時間結束、補掃。關掉 = 空節次一律跳過。
    pub off_air_on_empty: bool,
    /// 停播節次的 slug 開頭 → 節目名稱（`關鍵KS` → 關鍵時刻）。對得到就在前一節的
    /// 分隔線之後再寫一條節目分隔線。
    pub programs: BTreeMap<String, String>,
    /// 節目分隔線，`{hh}` = 節次小時，`{name}` = 節目名稱。
    pub program_divider_format: String,
    /// 時間校正（v0.3.9）：協作文件裡已寫入的稿，時間跟著 rundown 改。
    pub correct_time: bool,
    /// 同一個新時間連續幾輪都一樣才改，避免排播調整到一半來回改。
    pub correct_time_stable_rounds: u32,
    /// 新舊時間差超過幾分鐘就不改（v0.3.10）。校正通常只差幾分鐘；編輯把播過的稿
    /// 直接挪到後面重播（17:43 播完拖到 19:05），時間會差幾十分鐘，那行是上一次的播出
    /// 紀錄，不能改。
    pub correct_time_max_delta_minutes: u32,
    /// 寫入確認（v0.3.11）：新稿要連續幾輪都判定已播出（累積時間沒有大跳）才寫入。
    /// 製作人搬稿、還沒重設硬時間的那一分鐘，還沒播的稿會被算成已播出（11/9 12:45）。
    pub write_stable_rounds: u32,
    /// rundown 異常門檻（v0.3.11，秒）：同一節內「最後納入」倒退、新播出的稿排到
    /// 已播出範圍之前、或已播出的稿同時大幅移動，超過這個秒數就算異常。
    pub anomaly_threshold_seconds: u32,
    /// 異常後連續幾輪穩定才恢復寫入與校正。
    pub anomaly_quiet_rounds: u32,
    /// 冷卻上限（分鐘）：超過就警告並恢復一般判定。可疑稿不受影響，照樣不寫。
    pub anomaly_max_cooldown_minutes: u32,
    /// 定時複查（v0.3.11，分鐘，0 = 關閉）：這個播出日已經結束、程式跟過的節次，
    /// 每隔這麼久重讀一次：時間校正，補掃後才出現的已播出稿寫到最下面。
    pub recheck_interval_minutes: u32,
    /// 未知樣式強制審查（v0.3.15）：自動刷新時新出現的未知樣式跳出審查視窗（寫入／略過），
    /// 處理完才關。
    pub unknown_review: bool,
    /// 審查視窗開著時的提示音（每 30 秒一次，直到處理）。
    pub unknown_review_sound: bool,
    /// 提示音的種類（v0.3.22）：`double` 雙響、`dingdong` 叮咚、`rising` 三連音、
    /// `alarm` 警示、`marimba` 木琴。前端用 Web Audio 合成，不用音檔。
    pub unknown_review_sound_kind: String,
    /// 提示音音量 0～100（v0.3.22）。
    pub unknown_review_volume: u32,
    /// 預列清單從哪個 queue 讀（v0.3.23）：今天的段落還是空的時候，第一次寫入前讀它最上面
    /// 那一段，寫成 `(X)slug<Tab>樣式`。空字串＝不補。
    pub prelist_queue: String,
    /// 每天開始寫入的時間（v0.3.26，`HH:MM`）：播出日分界到這個時間之前，自動流程只讀
    /// 不寫；時間到了只寫這個時間之後的節次。空字串＝不限制。
    pub write_start: String,
    /// 協作文件大量變動（v0.3.29）：兩次讀文件之間，今天段落扣掉工具自己寫的還增減這麼多行
    /// 以上，就暫停寫入和時間校正 `bulk_change_wait_seconds` 秒。
    pub bulk_change_lines: u32,
    /// 0 = 不偵測。
    pub bulk_change_wait_seconds: u64,
    /// 協作工具（小幫手）房間名稱（v0.4.36）：空字串＝使用預設房間（helper4-blank-room-20260724）。
    #[serde(default)]
    pub collab_room: String,
}

impl Default for InewsConfig {
    fn default() -> Self {
        Self {
            server: "inews".into(),
            port: 21,
            root: "51新聞台.SHOWS".into(),
            queue: "ONAIR".into(),
            poll_seconds: 10,
            lead_minutes: 5,
            include_floated: false,
            cutoff_preview_keyword: "預告".into(),
            cutoff_page_prefix: "=".into(),
            divider_format: "==== {hh} ====".into(),
            divider_position: DividerPosition::After,
            auto_write: false,
            observe_only: false,
            fill_computed_time: true,
            slot_spans: [("1200", "1400"), ("1800", "2000"), ("2000", "2200")]
                .into_iter()
                .map(|(a, b)| (a.to_string(), b.to_string()))
                .collect(),
            // 11/21 每次換節新一節的稿都要等滿 10 分鐘（0900、1000、1400 各卡約 10 分）才寫，改 5 分。
            // 補掃之後才出現的晚播稿交給定時複查補寫。
            sweep_delay_minutes: 5,
            cutoff_by_marker: false,
            broadcast_day_start: "02:00".into(),
            auto_date_header: true,
            cross_day_title_match: true,
            hold_after_open_live: true,
            open_live_max_minutes: 30,
            off_air_on_empty: true,
            programs: [("關鍵KS".to_string(), "關鍵時刻".to_string())].into_iter().collect(),
            program_divider_format: "==== {hh} {name} ====".into(),
            correct_time: true,
            correct_time_stable_rounds: 2,
            correct_time_max_delta_minutes: 10,
            write_stable_rounds: 2,
            anomaly_threshold_seconds: 120,
            anomaly_quiet_rounds: 3,
            anomaly_max_cooldown_minutes: 15,
            recheck_interval_minutes: 30,
            unknown_review: true,
            unknown_review_sound: true,
            unknown_review_sound_kind: "double".into(),
            unknown_review_volume: 60,
            prelist_queue: "51新聞台.STORIES.LOCAL.APPR".into(),
            write_start: "07:00".into(),
            bulk_change_lines: 20,
            bulk_change_wait_seconds: 60,
            collab_room: String::new(),
        }
    }
}

/// Bump whenever new entries are added to a list field that users already have on
/// disk. See `migrate`.
pub const CURRENT_CONFIG_VERSION: u32 = 18;

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct Config {
    /// 0 means "written before migrations existed".
    #[serde(default)]
    pub config_version: u32,
    #[serde(default)]
    pub filter: FilterConfig,
    #[serde(default)]
    pub clean: CleanConfig,
    #[serde(default)]
    pub markers: MarkersConfig,
    #[serde(default)]
    pub punctuation: PunctuationConfig,
    #[serde(default)]
    pub output: OutputConfig,
    #[serde(default)]
    pub gemini: GeminiSettingsConfig,
    #[serde(default)]
    pub import: ImportConfig,
    #[serde(default)]
    pub ui: UiConfig,
    #[serde(default)]
    pub annotations: AnnotationsConfig,
    #[serde(default)]
    pub evening: EveningConfig,
    #[serde(default)]
    pub inews: InewsConfig,
    #[serde(default)]
    pub cut: CutConfig,
}

/// Bring a config written by an older version up to date.
///
/// New *sections* need no help — `#[serde(default)]` fills them in. The problem is
/// new entries in an existing list: a saved `allowed_styles` shadows the default
/// completely, so shipping a wider default list would silently never reach anyone
/// who has ever opened the settings page. This unions the defaults back in.
///
/// Union, not replace: entries the user added stay. The trade-off is that an entry
/// they deliberately *deleted* comes back once, which is why this runs only when the
/// stored version is behind rather than on every load.
pub fn migrate(cfg: &mut Config) -> bool {
    if cfg.config_version >= CURRENT_CONFIG_VERSION {
        return false;
    }

    let defaults = Config::default();
    let union = |current: &mut Vec<String>, defaults: &[String]| {
        for d in defaults {
            if !current.iter().any(|c| c.eq_ignore_ascii_case(d)) {
                current.push(d.clone());
            }
        }
    };

    union(&mut cfg.filter.allowed_styles, &defaults.filter.allowed_styles);
    union(&mut cfg.markers.refresh_keywords, &defaults.markers.refresh_keywords);
    union(&mut cfg.filter.slug_style_terms, &defaults.filter.slug_style_terms);
    union(&mut cfg.filter.blocked_styles, &defaults.filter.blocked_styles);
    union(&mut cfg.filter.flag_styles, &defaults.filter.flag_styles);
    union(&mut cfg.annotations.latest_styles, &defaults.annotations.latest_styles);
    union(&mut cfg.filter.force_pass_slug_prefixes, &defaults.filter.force_pass_slug_prefixes);
    union(&mut cfg.filter.video_id_styles, &defaults.filter.video_id_styles);
    union(&mut cfg.filter.blank_style_body_pass_terms, &defaults.filter.blank_style_body_pass_terms);
    union(&mut cfg.filter.no_body_pass_terms, &defaults.filter.no_body_pass_terms);
    union(&mut cfg.evening.no_online_markers, &defaults.evening.no_online_markers);
    union(&mut cfg.evening.blocked_styles, &defaults.evening.blocked_styles);
    union(&mut cfg.evening.excluded_terms, &defaults.evening.excluded_terms);

    // v0.1.9 switched the slug-line markers from 【】 to half-width (). These are
    // scalar fields, so `union` cannot reach them: rewrite only a label still holding
    // the old default, which leaves a label the user typed themselves untouched.
    let retag = |current: &mut String, was: &str, now: &str| {
        if current.trim() == was {
            *current = now.to_string();
        }
    };
    retag(&mut cfg.annotations.no_upload_label, "【勿上網】", &defaults.annotations.no_upload_label);
    retag(&mut cfg.annotations.copyright_label, "【版權問題】", &defaults.annotations.copyright_label);
    retag(
        &mut cfg.annotations.allowed_upload_label,
        "【可上網】",
        &defaults.annotations.allowed_upload_label,
    );
    // v0.2.4 widened the title fallback from `[BAR]` to `[BAR]`/`[BAR_xxx]`.
    retag(
        &mut cfg.filter.title_tag_fallback_pattern,
        LEGACY_TITLE_TAG_FALLBACK_PATTERN,
        &defaults.filter.title_tag_fallback_pattern,
    );

    // v7 (v0.3.0) only added the [inews] section, which `#[serde(default)]` fills in;
    // there is no list to union, so nothing else to do for it here.
    // v8 (v0.3.2) widened allowed/blocked/flag/latest styles (unioned above); the new
    // scalar and map settings come from serde defaults.

    // v9 (v0.3.3): 2000 的 rundown 一路用到 2200。已存的跨節設定是 map，serde 不會補，
    // 只在 2000 沒有自訂過的時候加上。
    if cfg.config_version < 9 {
        cfg.inews.slot_spans.entry("2000".into()).or_insert_with(|| "2200".into());
    }

    // v10 (v0.3.8): slug_style_terms 加了 `推稿標=推播`（上面 union 補進去）。
    // v11 (v0.3.9): [inews] 加 correct_time / correct_time_stable_rounds，serde 預設補上；
    // filter.blank_style_body_pass_terms（氣象）上面 union 補進去。
    // v12 (v0.3.10): [inews] 加 correct_time_max_delta_minutes，serde 預設補上。
    // v13 (v0.3.11): [inews] 加 write_stable_rounds、anomaly_*、recheck_interval_minutes，
    // serde 預設補上。
    // v14 (v0.3.11): filter.no_body_pass_terms（氣象沒內文也寫入）上面 union 補進去。
    // v15 (v0.3.12): allowed_styles 加「真連」（上面 union 補進去）。沒有這一版，
    // 已經開過設定頁的人存下來的清單會蓋掉新預設，真連永遠不會被放行。

    // v16 (v0.3.15): [inews] 加 unknown_review / unknown_review_sound，serde 預設補上。
    // v17 (v0.3.19): refresh_keywords 加 BS（上面 union 補進去）。
    // v18: evening.blocked_styles 加 BS／改BS／SOBS／SO／DRY／乾／乾稿／PRO／PROMO／片頭，
    // evening.excluded_terms 加「氣象」（上面 union 補進去）。
    // v0.3.22: [inews] 加 unknown_review_sound_kind / unknown_review_volume，serde 預設補上
    // （純新欄位，不用升版）。

    cfg.config_version = CURRENT_CONFIG_VERSION;
    true
}

pub fn load_from_str(s: &str) -> Result<Config, toml::de::Error> {
    toml::from_str(s)
}

pub fn load_from_path(path: &std::path::Path) -> std::io::Result<Config> {
    let s = std::fs::read_to_string(path)?;
    load_from_str(&s).map_err(|e| std::io::Error::new(std::io::ErrorKind::InvalidData, e))
}

pub fn save_to_path(cfg: &Config, path: &std::path::Path) -> std::io::Result<()> {
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent)?;
    }
    let s = toml::to_string_pretty(cfg)
        .map_err(|e| std::io::Error::new(std::io::ErrorKind::InvalidData, e))?;
    // 原子寫檔：先寫同資料夾 .tmp 再 rename，避免寫到一半斷電／當機留下半截損毀的 config.toml。
    let tmp = path.with_extension("toml.tmp");
    std::fs::write(&tmp, s)?;
    std::fs::rename(&tmp, path)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn default_config_round_trips_through_toml() {
        let cfg = Config::default();
        let s = toml::to_string_pretty(&cfg).unwrap();
        let back: Config = load_from_str(&s).unwrap();
        assert_eq!(back.filter.allowed_styles, cfg.filter.allowed_styles);
        assert_eq!(back.gemini.model, cfg.gemini.model);
        assert_eq!(back.punctuation.map.get(","), Some(&"，".to_string()));
        assert_eq!(back.inews.collab_room, "");
    }

    #[test]
    fn collab_room_defaults_empty_and_round_trips() {
        let legacy = load_from_str("[inews]\npoll_seconds = 10\n").unwrap();
        assert_eq!(legacy.inews.collab_room, "");
        let mut cfg = Config::default();
        cfg.inews.collab_room = "helper4-20261217".into();
        let back: Config = load_from_str(&toml::to_string_pretty(&cfg).unwrap()).unwrap();
        assert_eq!(back.inews.collab_room, "helper4-20261217");
    }

    #[test]
    fn cut_section_defaults_hidden_and_keeps_saved_root() {
        // 舊設定檔沒有 [cut]：分頁預設不顯示，路徑有預設值。
        let cfg = load_from_str("[ui]\ntheme = \"warm\"\n").unwrap();
        assert!(!cfg.cut.enabled);
        assert_eq!(cfg.cut.root, r"E:\自動剪輯");
        // 程式、Python、ffmpeg、位址預設空白＝用內建剪輯程式、下載的剪輯元件、config.json 的值
        assert!(cfg.cut.python.is_empty() && cfg.cut.program_dir.is_empty() && cfg.cut.ffmpeg.is_empty());
        assert!(cfg.cut.recording_root.is_empty() && cfg.cut.tape_dir.is_empty());
        assert!(cfg.cut.preview_dir.is_empty());
        // 舊版存下來的值照用（這台 12/09 填了完整路徑的 Python、桌面的剪輯程式）
        let old = load_from_str("[cut]\nprogram_dir = 'C:\\x\\news-cut'\npython = 'C:\\py\\python.exe'\n").unwrap();
        assert_eq!(old.cut.program_dir, r"C:\x\news-cut");
        assert_eq!(old.cut.python, r"C:\py\python.exe");
        let mut cfg = Config::default();
        cfg.cut.enabled = true;
        cfg.cut.root = r"D:\cut".into();
        let back: Config = load_from_str(&toml::to_string_pretty(&cfg).unwrap()).unwrap();
        assert!(back.cut.enabled);
        assert_eq!(back.cut.root, r"D:\cut");
    }
}

#[cfg(test)]
mod migration_tests {
    use super::*;

    /// A config as written by v0.1.2: no version field, and list fields holding the
    /// older, narrower defaults.
    fn legacy_toml() -> &'static str {
        r#"
[filter]
allowed_styles = ["SOT", "短sot", "LIVE", "海神", "閃電", "旋風", "4G", "TEL", "電連"]
blocked_styles = ["BS", "SO"]
excluded_slug_suffixes = ["SOU"]
flag_styles = ["TEL", "電連"]
title_tag_pattern = '^\[BAR_.*大\]$'

[markers]
refresh_keywords = ["抓新"]

[import]
default_folder = 'G:\some\folder'

[ui]
theme = "warm"
"#
    }

    #[test]
    fn new_default_list_entries_reach_a_config_written_before_they_existed() {
        // Without migration a saved list shadows the default completely, so shipping
        // wider defaults would silently never reach anyone who has a config file.
        let mut cfg = load_from_str(legacy_toml()).unwrap();
        assert!(!cfg.filter.allowed_styles.iter().any(|s| s == "SNG"));
        assert!(!cfg.markers.refresh_keywords.iter().any(|s| s == "抓"));

        assert!(migrate(&mut cfg), "a legacy config needs migrating");

        for style in ["SNG", "推播", "連線", "SLIVE", "SL"] {
            assert!(cfg.filter.allowed_styles.iter().any(|s| s == style), "missing {style}");
        }
        assert!(cfg.markers.refresh_keywords.iter().any(|s| s == "抓"));
        assert!(cfg.filter.slug_style_terms.iter().any(|s| s == "推播"));
    }

    #[test]
    fn a_config_file_predating_slug_style_terms_still_loads() {
        // FilterConfig's fields are not individually `#[serde(default)]`, so a new
        // field without its own default would make every existing config.toml fail
        // to parse — the app would come up with factory settings.
        let cfg = load_from_str(legacy_toml()).unwrap();
        assert_eq!(
            cfg.filter.slug_style_terms,
            vec!["推播".to_string(), "推稿標=推播".to_string(), "SLIVE".to_string(), "SL".to_string(), "連線".to_string()]
        );
        assert_eq!(cfg.filter.blocked_note_terms, vec!["預告".to_string()]);
    }

    #[test]
    fn migration_preserves_the_users_own_settings_and_additions() {
        let mut cfg = load_from_str(legacy_toml()).unwrap();
        cfg.filter.allowed_styles.push("自訂樣式".into());
        migrate(&mut cfg);

        assert_eq!(cfg.ui.theme, "warm", "theme must survive");
        assert_eq!(cfg.import.default_folder, r"G:\some\folder", "folder must survive");
        assert!(cfg.filter.allowed_styles.iter().any(|s| s == "自訂樣式"), "user entry must survive");
        assert!(cfg.filter.allowed_styles.iter().any(|s| s == "SOT"), "original entry must survive");
    }

    #[test]
    fn migration_is_idempotent_and_does_not_run_twice() {
        let mut cfg = load_from_str(legacy_toml()).unwrap();
        assert!(migrate(&mut cfg));
        let after_first = cfg.filter.allowed_styles.clone();

        assert!(!migrate(&mut cfg), "already-current config must not migrate again");
        assert_eq!(cfg.filter.allowed_styles, after_first, "no duplicate entries");
    }

    #[test]
    fn a_saved_full_width_marker_label_is_rewritten_to_half_width() {
        // The labels are scalar strings, so nothing else in `migrate` can reach them:
        // without this, anyone who has opened the settings page keeps 【勿上網】.
        let mut cfg = load_from_str(legacy_toml()).unwrap();
        cfg.annotations.no_upload_label = "【勿上網】".into();
        cfg.annotations.copyright_label = "【版權問題】".into();
        cfg.annotations.allowed_upload_label = "【可上網】".into();
        migrate(&mut cfg);
        assert_eq!(cfg.annotations.no_upload_label, "(勿上網)");
        assert_eq!(cfg.annotations.copyright_label, "(版權問題)");
        assert_eq!(cfg.annotations.allowed_upload_label, "(可上網)");
    }

    #[test]
    fn the_old_bar_only_title_fallback_is_widened_but_a_custom_one_is_kept() {
        let mut cfg = load_from_str(legacy_toml()).unwrap();
        cfg.filter.title_tag_fallback_pattern = LEGACY_TITLE_TAG_FALLBACK_PATTERN.into();
        migrate(&mut cfg);
        assert_eq!(cfg.filter.title_tag_fallback_pattern, default_title_tag_fallback_pattern());

        let mut custom = load_from_str(legacy_toml()).unwrap();
        custom.filter.title_tag_fallback_pattern = r"^\[自訂\]$".into();
        migrate(&mut custom);
        assert_eq!(custom.filter.title_tag_fallback_pattern, r"^\[自訂\]$");
    }

    #[test]
    fn a_hand_typed_marker_label_survives_migration() {
        let mut cfg = load_from_str(legacy_toml()).unwrap();
        cfg.annotations.no_upload_label = "★禁上網★".into();
        migrate(&mut cfg);
        assert_eq!(cfg.annotations.no_upload_label, "★禁上網★");
    }

    #[test]
    fn a_freshly_defaulted_config_is_already_current() {
        let mut cfg = Config { config_version: CURRENT_CONFIG_VERSION, ..Default::default() };
        assert!(!migrate(&mut cfg));
    }

    #[test]
    fn a_config_file_predating_the_evening_section_gets_its_defaults() {
        let cfg = load_from_str(legacy_toml()).unwrap();
        assert_eq!(cfg.evening.anchors, vec!["吳宇舒".to_string(), "房業涵".to_string()]);
        assert!(cfg.evening.no_online_markers.iter().any(|m| m == "(勿上網)"));
    }

    /// A config as written by v0.2.9 (version 6), with some settings the user changed.
    fn v6_toml() -> String {
        let mut cfg = Config { config_version: 6, ..Default::default() };
        cfg.ui.theme = "dark".into();
        cfg.import.default_folder = r"D:\iNews".into();
        cfg.filter.allowed_styles.push("自訂樣式".into());
        cfg.gemini.max_per_run = 7;
        let mut s = toml::to_string_pretty(&cfg).unwrap();
        // v0.2.9 had no [inews] section at all.
        let at = s.find("[inews]").unwrap();
        s.truncate(at);
        s
    }

    #[test]
    fn a_version_6_config_loads_with_inews_defaults_and_keeps_its_settings() {
        let mut cfg = load_from_str(&v6_toml()).unwrap();
        assert_eq!(cfg.inews.server, "inews");
        assert_eq!(cfg.inews.root, "51新聞台.SHOWS");
        assert_eq!(cfg.inews.queue, "ONAIR");
        assert_eq!(cfg.inews.poll_seconds, 10);
        assert!(!cfg.inews.auto_write, "confirm mode is the default");
        assert_eq!(cfg.inews.divider_format, "==== {hh} ====");

        assert!(migrate(&mut cfg));
        assert_eq!(cfg.config_version, CURRENT_CONFIG_VERSION);
        assert_eq!(cfg.ui.theme, "dark");
        assert_eq!(cfg.import.default_folder, r"D:\iNews");
        assert_eq!(cfg.gemini.max_per_run, 7);
        assert!(cfg.filter.allowed_styles.iter().any(|s| s == "自訂樣式"));
        assert_eq!(cfg.filter.allowed_styles.iter().filter(|s| *s == "SOT").count(), 1);
    }

    #[test]
    fn a_partial_inews_section_keeps_what_is_there_and_defaults_the_rest() {
        let s = format!("{}\n[inews]\nserver = \"10.3.125.2\"\ndivider_position = \"before\"\n", v6_toml());
        let cfg = load_from_str(&s).unwrap();
        assert_eq!(cfg.inews.server, "10.3.125.2");
        assert_eq!(cfg.inews.divider_position, DividerPosition::Before);
        assert_eq!(cfg.inews.queue, "ONAIR");
        assert_eq!(cfg.inews.lead_minutes, 5);
    }

    #[test]
    fn a_v030_inews_section_keeps_its_values_and_gains_the_v031_settings() {
        // A full [inews] section as v0.3.0 saved it: none of the v0.3.1 keys.
        let s = format!(
            "{}\n[inews]\nserver = \"10.3.125.2\"\nport = 21\nroot = \"51新聞台.SHOWS\"\nqueue = \"ONAIR\"\n\
             poll_seconds = 15\nlead_minutes = 4\ninclude_floated = false\ncutoff_preview_keyword = \"預告\"\n\
             cutoff_page_prefix = \"=\"\ndivider_format = \"=== {{hh}} ===\"\ndivider_position = \"after\"\n\
             auto_write = true\nfill_computed_time = true\n",
            v6_toml()
        );
        let mut cfg = load_from_str(&s).unwrap();
        cfg.config_version = CURRENT_CONFIG_VERSION;
        assert!(!migrate(&mut cfg), "new keys come from serde defaults, no migration needed");
        assert_eq!(cfg.inews.poll_seconds, 15);
        assert_eq!(cfg.inews.lead_minutes, 4);
        assert_eq!(cfg.inews.divider_format, "=== {hh} ===");
        assert!(cfg.inews.auto_write);
        assert_eq!(cfg.inews.slot_spans.get("1200").map(String::as_str), Some("1400"));
        assert_eq!(cfg.inews.slot_spans.get("1800").map(String::as_str), Some("2000"));
        assert_eq!(cfg.inews.sweep_delay_minutes, 5, "沒寫的欄位用預設值（11/21 起 5 分鐘）");
        assert!(!cfg.inews.cutoff_by_marker);
        // And it round-trips with the new keys.
        let back = load_from_str(&toml::to_string(&cfg).unwrap()).unwrap();
        assert_eq!(back.inews.slot_spans, cfg.inews.slot_spans);
    }

    #[test]
    fn a_version_8_config_gains_the_2000_span_and_keeps_its_own_spans() {
        let mut old = Config { config_version: 8, ..Default::default() };
        old.inews.slot_spans = [("1200", "1400"), ("1800", "2000")]
            .into_iter()
            .map(|(a, b)| (a.to_string(), b.to_string()))
            .collect();
        old.punctuation.dot_to_enumeration = true;
        let text = toml::to_string(&old).unwrap().replace("title_dot_to_enumeration = false\n", "");
        assert!(!text.contains("title_dot_to_enumeration"));
        let mut cfg = load_from_str(&text).unwrap();
        assert!(migrate(&mut cfg));
        assert_eq!(cfg.inews.slot_spans.get("2000").map(String::as_str), Some("2200"));
        assert_eq!(cfg.inews.slot_spans.len(), 3);
        assert!(cfg.punctuation.dot_to_enumeration, "內文照舊轉頓號");
        assert!(!cfg.punctuation.title_dot_to_enumeration, "標題保留 .");
        assert!(cfg.inews.off_air_on_empty);
        assert_eq!(cfg.inews.programs.get("關鍵KS").map(String::as_str), Some("關鍵時刻"));

        // 使用者自己改過 2000 的跨節就不動。
        let mut custom = old.clone();
        custom.inews.slot_spans.insert("2000".into(), "2300".into());
        assert!(migrate(&mut custom));
        assert_eq!(custom.inews.slot_spans.get("2000").map(String::as_str), Some("2300"));
    }

    #[test]
    fn missing_sections_fall_back_to_defaults_without_migration() {
        // The legacy file has no [annotations] and no [clean]; serde fills them in.
        let cfg = load_from_str(legacy_toml()).unwrap();
        assert_eq!(cfg.annotations.no_upload_label, "(勿上網)");
        assert!(cfg.clean.strip_marker_symbols);
    }

    #[test]
    fn an_older_config_gains_the_real_live_style() {
        // 只有「開過設定頁、把清單存下來」的人會卡住：存下來的 allowed_styles 會整個
        // 蓋掉新預設，所以新樣式一定要靠 migrate 的 union 才進得去。
        let mut old = Config { config_version: CURRENT_CONFIG_VERSION - 1, ..Default::default() };
        old.filter.allowed_styles.retain(|s| s != "真連");
        old.filter.allowed_styles.push("自訂樣式".into());

        assert!(migrate(&mut old));
        assert!(old.filter.allowed_styles.iter().any(|s| s == "真連"), "真連 沒有被補進去");
        assert!(old.filter.allowed_styles.iter().any(|s| s == "自訂樣式"), "使用者自己加的要留著");
        assert_eq!(crate::clean::classify_style("真連", &old.filter), crate::model::StyleClass::Allowed);
        // 全形寫法、前後空白都要認得，跟其他樣式同一套折疊規則。
        assert_eq!(crate::clean::classify_style(" 真連 ", &old.filter), crate::model::StyleClass::Allowed);
    }

    #[test]
    fn a_version_7_config_gains_the_v032_styles_and_keeps_the_users_own() {
        // v0.3.1 as saved on disk: the old narrower lists, slug_keep_terms (removed in
        // v0.3.2), a style the user added themselves, and none of the new settings.
        let mut old = Config { config_version: 7, ..Default::default() };
        old.filter.allowed_styles.retain(|s| !["電聯", "DL", "DLIVE", "直進"].contains(&s.as_str()));
        old.filter.allowed_styles.push("自訂樣式".into());
        old.filter.blocked_styles = vec!["BS".into(), "SO".into(), "自訂擋掉".into()];
        old.filter.flag_styles = vec!["TEL".into(), "電連".into()];
        old.annotations.latest_styles.retain(|s| !["DL", "DLIVE", "直進"].contains(&s.as_str()));
        old.inews.poll_seconds = 20;
        let mut s = toml::to_string_pretty(&old).unwrap();
        for key in ["force_pass_slug_prefixes", "blank_style_timecode_pass", "broadcast_day_start", "auto_date_header",
            "cross_day_title_match", "hold_after_open_live", "open_live_max_minutes"]
        {
            s = s.lines().filter(|l| !l.starts_with(key)).collect::<Vec<_>>().join("\n");
        }
        s = s.replace("[filter]\n", "[filter]\nslug_keep_terms = [\"專\"]\n");
        // Drop the ambiguous_styles table entirely.
        let cut_from = s.find("[filter.ambiguous_styles").unwrap();
        let cut_to = s[cut_from..].find("\n[clean]").map(|i| cut_from + i).unwrap();
        s.replace_range(cut_from..cut_to, "");

        let mut cfg = load_from_str(&s).unwrap();
        assert!(cfg.filter.blank_style_timecode_pass);
        assert_eq!(cfg.filter.force_pass_slug_prefixes, vec!["專".to_string()]);
        assert_eq!(cfg.filter.ambiguous_styles["D"].live_style, "DLIVE");
        assert_eq!(cfg.inews.broadcast_day_start, "02:00");
        assert!(cfg.inews.auto_date_header && cfg.inews.cross_day_title_match && cfg.inews.hold_after_open_live);
        assert_eq!(cfg.inews.open_live_max_minutes, 30);

        assert!(migrate(&mut cfg));
        assert_eq!(cfg.config_version, CURRENT_CONFIG_VERSION);
        for style in ["電聯", "DL", "DLIVE", "直進", "自訂樣式"] {
            assert!(cfg.filter.allowed_styles.iter().any(|s| s == style), "allowed missing {style}");
        }
        for style in ["乾稿", "DRY", "改BS", "SOBS", "PROMO", "片頭", "自訂擋掉"] {
            assert!(cfg.filter.blocked_styles.iter().any(|s| s == style), "blocked missing {style}");
        }
        assert!(cfg.filter.flag_styles.iter().any(|s| s == "電聯"));
        for style in ["DL", "DLIVE", "直進"] {
            assert!(cfg.annotations.latest_styles.iter().any(|s| s == style), "latest missing {style}");
        }
        assert_eq!(cfg.inews.poll_seconds, 20);
        assert_eq!(cfg.filter.blocked_styles.iter().filter(|s| *s == "BS").count(), 1);
    }

    #[test]
    fn a_version_10_config_gains_time_correction_and_keeps_its_settings() {
        let mut old = Config { config_version: 10, ..Default::default() };
        old.inews.poll_seconds = 30;
        old.inews.server = "10.3.125.2".into();
        old.filter.slug_style_terms.push("自訂詞".into());
        let s: String = toml::to_string_pretty(&old)
            .unwrap()
            .lines()
            .filter(|l| !l.starts_with("correct_time"))
            .collect::<Vec<_>>()
            .join("\n");

        let mut cfg = load_from_str(&s).unwrap();
        assert!(cfg.inews.correct_time);
        assert_eq!(cfg.inews.correct_time_stable_rounds, 2);
        assert!(migrate(&mut cfg));
        assert_eq!(cfg.config_version, CURRENT_CONFIG_VERSION);
        assert_eq!(cfg.inews.poll_seconds, 30);
        assert_eq!(cfg.inews.server, "10.3.125.2");
        assert!(cfg.filter.slug_style_terms.iter().any(|t| t == "自訂詞"));
        assert_eq!(cfg.filter.blank_style_body_pass_terms, vec!["氣象".to_string()]);
        assert_eq!(cfg.inews.correct_time_max_delta_minutes, 10);
    }

    #[test]
    fn a_version_12_config_gains_the_rundown_guard_and_keeps_its_settings() {
        let mut old = Config { config_version: CURRENT_CONFIG_VERSION - 1, ..Default::default() };
        old.inews.poll_seconds = 30;
        old.inews.correct_time_max_delta_minutes = 7;
        let guard_keys = ["write_stable_rounds", "anomaly_", "recheck_interval_minutes"];
        let s: String = toml::to_string_pretty(&old)
            .unwrap()
            .lines()
            .filter(|l| !guard_keys.iter().any(|k| l.starts_with(k)))
            .collect::<Vec<_>>()
            .join("\n");

        let mut cfg = load_from_str(&s).unwrap();
        assert!(migrate(&mut cfg));
        assert_eq!(cfg.config_version, CURRENT_CONFIG_VERSION);
        assert_eq!(cfg.inews.poll_seconds, 30);
        assert_eq!(cfg.inews.correct_time_max_delta_minutes, 7);
        assert_eq!(cfg.inews.write_stable_rounds, 2);
        assert_eq!(cfg.inews.anomaly_threshold_seconds, 120);
        assert_eq!(cfg.inews.anomaly_quiet_rounds, 3);
        assert_eq!(cfg.inews.anomaly_max_cooldown_minutes, 15);
        assert_eq!(cfg.inews.recheck_interval_minutes, 30);
        assert!(cfg.inews.unknown_review && cfg.inews.unknown_review_sound);
    }

    #[test]
    fn a_version_17_config_gains_evening_weather_and_non_sot_exclusions() {
        let mut old = Config { config_version: 17, ..Default::default() };
        old.evening.blocked_styles = vec!["SL".into(), "自訂樣式".into()];
        old.evening.excluded_terms = vec!["專".into(), "自訂詞".into()];
        let s = toml::to_string_pretty(&old).unwrap();

        let mut cfg = load_from_str(&s).unwrap();
        assert!(migrate(&mut cfg));
        assert_eq!(cfg.config_version, CURRENT_CONFIG_VERSION);
        for style in ["SL", "BS", "改BS", "SOBS", "SO", "DRY", "乾", "乾稿", "PRO", "PROMO", "片頭", "自訂樣式"] {
            assert!(cfg.evening.blocked_styles.iter().any(|x| x == style), "missing blocked style {style}");
        }
        assert_eq!(cfg.evening.blocked_styles.iter().filter(|x| *x == "SL").count(), 1);
        for term in ["專", "氣象", "自訂詞"] {
            assert!(cfg.evening.excluded_terms.iter().any(|x| x == term), "missing excluded term {term}");
        }
        assert_eq!(cfg.evening.excluded_terms.iter().filter(|x| *x == "專").count(), 1);
        assert!(!migrate(&mut cfg), "migration is idempotent");
    }

    #[test]
    fn old_toml_without_observe_only_defaults_to_false() {
        let s = r#"
[inews]
auto_write = true
poll_seconds = 30
"#;
        let cfg = load_from_str(s).unwrap();
        assert!(cfg.inews.auto_write);
        assert!(!cfg.inews.observe_only);
    }
}
