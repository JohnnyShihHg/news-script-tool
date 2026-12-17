use super::{format_clock, taipei_ymdhms};
use once_cell::sync::Lazy;
use regex::Regex;
use std::collections::HashMap;

/// 表頭 25 行：(標籤, NSML 欄位 id)，順序就是匯出檔的順序。
pub const HEADER_FIELDS: [(&str, &str); 25] = [
    ("序號", "page-number"),
    ("編輯備註", "v-editnote"),
    ("新聞名稱(標題)", "title"),
    ("樣式", "v-style"),
    ("稿頭", "audio-time"),
    ("帶長", "tape-time"),
    ("總長度", "total-time"),
    ("累積時間", "cume-time"),
    ("組", "v-group1"),
    ("文字攝影", "v-reporter"),
    ("註記", "v-affair"),
    ("影像編號", "video-id"),
    ("影像狀態", "event-status"),
    ("文稿狀態", "ready"),
    ("內容說明", "v-caution"),
    ("併稿-組.記者-1", "v-comx1"),
    ("併稿-組.記者-2", "v-comx2"),
    ("併稿-組.記者-3", "v-comx3"),
    ("併稿-組.記者-4", "v-comx4"),
    ("導播", "sng-directed"),
    ("撤收時間", "v-comx5"),
    ("撰稿人", "create-by"),
    ("撰稿時間", "create-date"),
    ("修改人", "modify-by"),
    ("修改時間", "modify-date"),
];

const DIVIDER_LEN: usize = 63;
const CRLF: &str = "\r\n";

/// NSML 欄位的元素型別，決定值要怎麼格式化。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FieldKind {
    String,
    Duration,
    Date,
    Boolean,
}

/// 一則 NSML 稿件解析後的樣子。欄位值已經 HTML decode 並 trim，但還沒格式化。
#[derive(Debug, Clone, Default, PartialEq)]
pub struct NsmlStory {
    pub fields: HashMap<String, (FieldKind, String)>,
    /// 匯出檔表頭分隔線以下的每一行（anchor 已展開），還沒用 CRLF 接起來。
    pub body_lines: Vec<String>,
}

impl NsmlStory {
    pub fn raw(&self, id: &str) -> &str {
        self.fields.get(id).map(|(_, v)| v.as_str()).unwrap_or("")
    }

    pub fn page_number(&self) -> &str {
        self.raw("page-number")
    }

    pub fn title(&self) -> &str {
        self.raw("title")
    }

    /// total-time 的秒數，空的或不是數字就當 0（不佔時間）。
    pub fn total_seconds(&self) -> u32 {
        self.raw("total-time").trim().parse().unwrap_or(0)
    }

    /// 手動設定的硬時間（cume-time 的 `＠秒數`），當天第幾秒。
    pub fn hard_time(&self) -> Option<u32> {
        parse_hard_time(self.raw("cume-time"))
    }
}

/// `＠26932` → 26932。全形／半形 @ 都接受；沒有數字就是 None。
pub fn parse_hard_time(value: &str) -> Option<u32> {
    let digits: String = value.chars().filter(|c| c.is_ascii_digit()).collect();
    if digits.is_empty() {
        None
    } else {
        digits.parse().ok()
    }
}

static TAG_RE: Lazy<Regex> = Lazy::new(|| Regex::new(r"<[^>]*>").unwrap());
static ENTITY_RE: Lazy<Regex> = Lazy::new(|| Regex::new(r"&(#[0-9]+|#[xX][0-9a-fA-F]+|[a-zA-Z]+);").unwrap());
static ID_ATTR_RE: Lazy<Regex> = Lazy::new(|| Regex::new(r#"\bid\s*=\s*"([^"]*)""#).unwrap());
static BODY_RE: Lazy<Regex> = Lazy::new(|| Regex::new(r"(?s)<body\b[^>]*>(.*?)</body>").unwrap());
static AESET_RE: Lazy<Regex> = Lazy::new(|| Regex::new(r"(?s)<aeset\b[^>]*>(.*?)</aeset>").unwrap());
static AE_RE: Lazy<Regex> = Lazy::new(|| Regex::new(r#"(?s)<ae\b([^>]*)>(.*?)</ae>"#).unwrap());
// `<p\b` 不會吃到 `<pi>`：p 跟 i 之間沒有字界。
static P_RE: Lazy<Regex> = Lazy::new(|| Regex::new(r"(?s)<p\b[^>]*?(?:/>|>(.*?)</p>)").unwrap());
static AP_RE: Lazy<Regex> = Lazy::new(|| Regex::new(r"(?s)<ap\b[^>]*?(?:/>|>(.*?)</ap>)").unwrap());
static ANCHOR_RE: Lazy<Regex> =
    Lazy::new(|| Regex::new(r#"<a\b[^>]*\bidref\s*=\s*"([^"]*)"[^>]*?(?:/>|>\s*</a>)"#).unwrap());

/// 四種欄位元素各一個 regex：regex crate 沒有 backreference，不能用 `</\1>`。
static FIELD_RES: Lazy<Vec<(FieldKind, Regex)>> = Lazy::new(|| {
    [
        (FieldKind::String, "string"),
        (FieldKind::Duration, "duration"),
        (FieldKind::Date, "date"),
        (FieldKind::Boolean, "boolean"),
    ]
    .into_iter()
    .map(|(kind, tag)| {
        let re = Regex::new(&format!(r"(?s)<{tag}\b([^>]*?)(?:/>|>(.*?)</{tag}>)")).unwrap();
        (kind, re)
    })
    .collect()
});

/// HTML entity decode：具名的常見五個加 `&nbsp;`，以及十進位／十六進位字元參照。認不得的保留原樣。
pub fn html_decode(s: &str) -> String {
    if !s.contains('&') {
        return s.to_string();
    }
    ENTITY_RE
        .replace_all(s, |caps: &regex::Captures| {
            let name = &caps[1];
            let decoded = if let Some(hex) = name.strip_prefix("#x").or_else(|| name.strip_prefix("#X")) {
                u32::from_str_radix(hex, 16).ok().and_then(char::from_u32).map(String::from)
            } else if let Some(dec) = name.strip_prefix('#') {
                dec.parse::<u32>().ok().and_then(char::from_u32).map(String::from)
            } else {
                match name {
                    "amp" => Some("&".into()),
                    "lt" => Some("<".into()),
                    "gt" => Some(">".into()),
                    "quot" => Some("\"".into()),
                    "apos" => Some("'".into()),
                    "nbsp" => Some("\u{a0}".into()),
                    _ => None,
                }
            };
            decoded.unwrap_or_else(|| caps[0].to_string())
        })
        .into_owned()
}

/// 去標籤再 decode（順序不能反：decode 出來的 `&lt;` 是字，不是標籤）。
fn text_of(fragment: &str) -> String {
    html_decode(&TAG_RE.replace_all(fragment, ""))
}

fn strip_newlines(s: &str) -> String {
    s.replace(['\r', '\n'], "")
}

/// 秒數 → `m:ss`（116 → `1:56`、0 → `0:00`）。不是數字就原樣回傳。
pub fn format_duration(value: &str) -> String {
    let v = value.trim();
    if v.is_empty() {
        return String::new();
    }
    match v.parse::<i64>() {
        Ok(secs) if secs >= 0 => format!("{}:{:02}", secs / 60, secs % 60),
        _ => v.to_string(),
    }
}

/// cume-time：`＠26932` → `07:28:52`；空的留空。
pub fn format_cume(value: &str) -> String {
    match parse_hard_time(value) {
        Some(secs) => format_clock(secs as i64),
        None => String::new(),
    }
}

/// Unix 秒 → 台北時間（UTC+8）`yyyy/M/d HH:mm:ss`。1775436877 → `2026/4/6 08:54:37`。
pub fn format_date(value: &str) -> String {
    let v = value.trim();
    if v.is_empty() {
        return String::new();
    }
    let Ok(unix) = v.parse::<i64>() else {
        return v.to_string();
    };
    let (y, m, d, hh, mm, ss) = taipei_ymdhms(unix);
    format!("{y}/{m}/{d} {hh:02}:{mm:02}:{ss:02}")
}

/// 一個欄位在匯出檔裡的樣子。
fn format_field(id: &str, kind: FieldKind, value: &str) -> String {
    if id == "cume-time" {
        return format_cume(value);
    }
    match kind {
        FieldKind::Duration => format_duration(value),
        FieldKind::Date => format_date(value),
        FieldKind::String | FieldKind::Boolean => value.to_string(),
    }
}

/// 解析 aeset：`<ae id="N">` → 每個 `<ap>` 一行。
fn parse_aeset(nsml: &str) -> HashMap<String, Vec<String>> {
    let mut map = HashMap::new();
    let Some(aeset) = AESET_RE.captures(nsml) else {
        return map;
    };
    for ae in AE_RE.captures_iter(&aeset[1]) {
        let Some(id) = ID_ATTR_RE.captures(&ae[1]).map(|c| c[1].to_string()) else {
            continue;
        };
        let lines = AP_RE
            .captures_iter(&ae[2])
            .map(|ap| text_of(&strip_newlines(ap.get(1).map_or("", |m| m.as_str()))))
            .collect();
        map.insert(id, lines);
    }
    map
}

fn push_anchor(lines: &mut Vec<String>, aeset: &HashMap<String, Vec<String>>, idref: &str) {
    lines.push("[<".into());
    if let Some(aps) = aeset.get(idref) {
        lines.extend(aps.iter().cloned());
    }
    lines.push(">]".into());
    lines.push(String::new());
}

/// `<body>` → 匯出檔分隔線以下的行。每個 `<p>` 一行；`<a idref>` 展開成製作區。
fn parse_body_lines(nsml: &str, aeset: &HashMap<String, Vec<String>>) -> Vec<String> {
    let Some(body) = BODY_RE.captures(nsml) else {
        return Vec::new();
    };
    let body = strip_newlines(&body[1]);
    let mut lines = Vec::new();
    for p in P_RE.captures_iter(&body) {
        let inner = p.get(1).map_or("", |m| m.as_str());
        if !ANCHOR_RE.is_match(inner) {
            lines.push(text_of(inner));
            continue;
        }
        let mut at = 0;
        for a in ANCHOR_RE.captures_iter(inner) {
            let m = a.get(0).unwrap();
            let before = text_of(&inner[at..m.start()]);
            if !before.trim().is_empty() {
                lines.push(before);
            }
            push_anchor(&mut lines, aeset, &a[1]);
            at = m.end();
        }
        let after = text_of(&inner[at..]);
        if !after.trim().is_empty() {
            lines.push(after);
        }
    }
    lines
}

pub fn parse_nsml(nsml: &str) -> NsmlStory {
    let mut fields = HashMap::new();
    // 只看 <fields> 區塊，避免 body/aeset 裡碰巧出現同名元素。找不到就看整份。
    let scope = match (nsml.find("<fields"), nsml.find("</fields>")) {
        (Some(a), Some(b)) if a < b => &nsml[a..b],
        _ => nsml,
    };
    for (kind, re) in FIELD_RES.iter() {
        for c in re.captures_iter(scope) {
            let Some(id) = ID_ATTR_RE.captures(&c[1]).map(|m| m[1].to_string()) else {
                continue;
            };
            let value = text_of(c.get(2).map_or("", |m| m.as_str())).trim().to_string();
            fields.entry(id).or_insert((*kind, value));
        }
    }
    let aeset = parse_aeset(nsml);
    NsmlStory { fields, body_lines: parse_body_lines(nsml, &aeset) }
}

/// 稿件 → 匯出檔文字。`cume_override` 只在 NSML 本身 cume-time 空時填入；None 則與手動匯出位元組完全相同。
pub fn story_to_text(story: &NsmlStory, cume_override: Option<&str>) -> String {
    let mut lines: Vec<String> = HEADER_FIELDS
        .iter()
        .map(|(label, id)| {
            let mut value = story
                .fields
                .get(*id)
                .map(|(kind, v)| format_field(id, *kind, v))
                .unwrap_or_default();
            if *id == "cume-time" && value.is_empty() {
                if let Some(c) = cume_override {
                    value = c.to_string();
                }
            }
            // 值是空的也保留冒號後面那個半形空格。
            format!("{label}: {value}")
        })
        .collect();
    lines.push("_".repeat(DIVIDER_LEN));
    lines.push(String::new());
    lines.extend(story.body_lines.iter().cloned());
    lines.join(CRLF)
}

/// NSML → 跟 iNEWS 「匯出延伸文稿」位元組完全相同的 txt（UTF-8 無 BOM、CRLF、結尾不補換行）。
pub fn nsml_to_text(nsml: &str) -> String {
    story_to_text(&parse_nsml(nsml), None)
}

// --- FTP LIST ------------------------------------------------------------------

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ListKind {
    Folder,
    Story,
}

/// LIST 的一行。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ListEntry {
    pub kind: ListKind,
    /// 第二個字元是 `f`：iNEWS 的 float 列。
    pub floated: bool,
    /// 日期後面的完整名稱。稿件用它 RETR（含 ID）；資料夾已去掉開頭的點。
    pub name: String,
}

impl ListEntry {
    /// 稿件名稱的第一段（`040CE84D:0044D4CD:6ADD2EE7`）。
    pub fn story_id(&self) -> &str {
        self.name.split_whitespace().next().unwrap_or("")
    }

    /// 同一則稿件跨修改不變的部分：ID 的前兩段。
    pub fn story_key(&self) -> String {
        let id = self.story_id();
        let parts: Vec<&str> = id.split(':').collect();
        if parts.len() >= 3 {
            format!("{}:{}", parts[0], parts[1])
        } else {
            id.to_string()
        }
    }

    /// ID 的第三段是修改時間戳，稿件一修改就變，拿來做單則變動偵測。
    pub fn version(&self) -> &str {
        self.story_id().rsplit(':').next().unwrap_or("")
    }

    /// ID 後面的 slug（畫面上的標題），只拿來顯示。
    pub fn slug(&self) -> &str {
        let id = self.story_id();
        self.name[self.name.find(id).map_or(0, |i| i + id.len())..].trim()
    }
}

/// 解析一行 LIST（台內伺服器實測格式）；名稱是第 7 個欄位（日期）之後的全部內容。
pub fn parse_list_line(line: &str) -> Option<ListEntry> {
    let line = line.trim_end_matches(['\r', '\n']);
    let mut rest = line;
    let mut perms = "";
    for i in 0..7 {
        let trimmed = rest.trim_start();
        let end = trimmed.find(char::is_whitespace)?;
        if i == 0 {
            perms = &trimmed[..end];
        }
        rest = &trimmed[end..];
    }
    let name = rest.trim_start();
    if name.is_empty() || perms.len() < 2 {
        return None;
    }
    let mut chars = perms.chars();
    let kind = match chars.next()? {
        'd' => ListKind::Folder,
        '-' => ListKind::Story,
        _ => return None,
    };
    let floated = chars.next() == Some('f');
    let name = match kind {
        ListKind::Folder => name.strip_prefix('.').unwrap_or(name).to_string(),
        ListKind::Story => name.to_string(),
    };
    Some(ListEntry { kind, floated, name })
}

/// 整份 LIST。認不得的行（`total 12` 之類）略過；順序就是 rundown 順序。
pub fn parse_list(text: &str) -> Vec<ListEntry> {
    text.lines().filter_map(parse_list_line).collect()
}
