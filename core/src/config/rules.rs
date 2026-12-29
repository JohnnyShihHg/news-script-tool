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
    /// Second-pass title-tag pattern when `title_tag_pattern` matches nowhere (BAR-family only so `[雙框_記者右]` T2 never becomes a title).
    #[serde(default = "default_title_tag_fallback_pattern")]
    pub title_tag_fallback_pattern: String,
    /// Terms identifying a style from slug when 樣式 is blank (substring match; whole terms only so `推` won't match `14推`).
    #[serde(default = "default_slug_style_terms")]
    pub slug_style_terms: Vec<String>,
    /// Substrings in 編輯備註 that filter a story to 已濾除 regardless of style (e.g. `預告`).
    #[serde(default = "default_blocked_note_terms")]
    pub blocked_note_terms: Vec<String>,
    /// Slug prefixes (after stripping leading brackets) that force-pass regardless of style (`專`, prefix-only; SOU/blocked_note still override).
    #[serde(default = "default_force_pass_slug_prefixes")]
    pub force_pass_slug_prefixes: Vec<String>,
    /// Ambiguous style resolution (`D` → `DLIVE` if slug/編輯備註 has `live_terms`, else `DRY`).
    #[serde(default = "default_ambiguous_styles")]
    pub ambiguous_styles: BTreeMap<String, AmbiguousStyle>,
    /// Blank 樣式 + trailing 4-digit timecode (`合成強風倒樹1800`, excluding `=`) passes as news with blank style.
    #[serde(default = "default_true")]
    pub blank_style_timecode_pass: bool,
    /// Blank 樣式 + slug term (`氣象`) + non-empty body passes as news (empty placeholders stay ParseFailed).
    #[serde(default = "default_blank_style_body_pass_terms")]
    pub blank_style_body_pass_terms: Vec<String>,
    /// Slug terms (`氣象`) that pass without script body (blocked styles still filtered unless force-passed).
    #[serde(default = "default_no_body_pass_terms")]
    pub no_body_pass_terms: Vec<String>,
    /// `尾碼=樣式` pairs off last `-` segment of 影像編號 when 樣式 and slug have no style (`X5=SL`).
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

pub(super) fn default_title_tag_fallback_pattern() -> String {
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
            excluded_slug_suffixes: vec!["SOU".into(), "點頭".into()],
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
    /// Strip iNews control runs at line start (`.^_^`), `#`, and `..` notes.
    pub strip_marker_symbols: bool,
    /// Drop lines with no CJK characters (`##`, `OK`); exposed as a switch since it can catch non-CJK lines.
    pub drop_non_cjk_lines: bool,
    /// Strip trailing ASCII symbols (`##`, `..`), keeping CJK punctuation (`。`).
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
        Self { refresh_keywords: vec!["抓新".into(), "抓".into(), "BS".into()] }
    }
}

/// Producer notes in 編輯備註 normalised into slug/title annotations.
/// Matches exact terms (not single chars, e.g. `切勿黑畫面` != `勿`); 註記 is deliberately unread.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(default)]
pub struct AnnotationsConfig {
    pub no_upload_terms: Vec<String>,
    pub no_upload_label: String,
    pub copyright_terms: Vec<String>,
    pub copyright_label: String,
    pub allowed_upload_terms: Vec<String>,
    pub allowed_upload_label: String,
    pub exclusive_terms: Vec<String>,
    pub exclusive_prefix: String,
    pub latest_styles: Vec<String>,
    pub latest_prefix: String,
    #[serde(default = "default_slug_title_prefixes")]
    pub slug_title_prefixes: Vec<String>,
}

fn default_slug_title_prefixes() -> Vec<String> {
    vec!["淑麗=【淑麗氣象】".into()]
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
            slug_title_prefixes: default_slug_title_prefixes(),
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(default)]
pub struct PunctuationConfig {
    pub quotes_to_corner: bool,
    /// 內文的 `.` 轉頓號（數字間除外）。
    pub dot_to_enumeration: bool,
    /// 標題的 `.` 轉頓號（預設關閉：標題保留 `.`）。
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
    #[serde(default = "default_true")]
    pub keyword_csv_line: bool,
}

impl Default for OutputConfig {
    fn default() -> Self {
        Self { keyword_count: 4, keyword_separator: " ".into(), entry_blank_lines: 1, keyword_csv_line: true }
    }
}

/// 晚報 (evening-bulletin) list settings; per-field serde defaults keep partial configs valid.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct EveningConfig {
    #[serde(default = "default_evening_anchors")]
    pub anchors: Vec<String>,
    /// Prefixes that mean "not online" (unlike everyday compare, bare `YH`/`00`/`UP` stay selectable for reruns).
    #[serde(default = "default_no_online_markers")]
    pub no_online_markers: Vec<String>,
    #[serde(default = "default_evening_blocked_styles")]
    pub blocked_styles: Vec<String>,
    /// Terms excluding stories from evening list (1-char = slug prefix or anywhere in 組; multi-char = anywhere).
    #[serde(default = "default_evening_excluded_terms")]
    pub excluded_terms: Vec<String>,
    #[serde(default = "default_evening_window_start")]
    pub window_start: String,
    #[serde(default = "default_evening_window_end")]
    pub window_end: String,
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
