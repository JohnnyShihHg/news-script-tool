/// Raw `key: value` header fields from the iNews txt, in file order, all preserved.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Header {
    pub fields: Vec<(String, String)>,
}

impl Header {
    pub fn get(&self, key: &str) -> Option<&str> {
        self.fields
            .iter()
            .find(|(k, _)| k == key)
            .map(|(_, v)| v.as_str())
    }
}

#[derive(Debug, Clone, Default, PartialEq)]
pub struct NewsEntry {
    pub file_name: String,
    pub header: Header,
    pub slug: String,
    pub style: String,
    pub time: String,
    pub group: String,
    pub title: String,
    /// Label for the slug line (e.g. `(勿上網)`), composed at output time. Kept out
    /// of `slug` itself because `slug` is what gets matched against the shared doc.
    pub slug_marker: String,
    /// 電連類稿件的 slug 行標記 `(TEL)`，跟 `slug_marker` 分開放：`slug_marker` 要整串等於
    /// `(勿上網)` 才算不上網，疊在一起會壞掉。輸出時放在最前面：`(TEL)(勿上網)slug`。
    pub tel_marker: String,
    pub body: String,
    pub raw_title: String,
    pub raw_body: String,
    pub keywords: Vec<String>,
    pub warnings: Vec<String>,
}

#[derive(Debug, Clone, PartialEq)]
pub enum StyleClass {
    Allowed,
    Blocked,
    Unknown,
}

#[derive(Debug, Clone, PartialEq)]
pub enum Outcome {
    /// Passed style filter, has title + body, ready for output.
    Passed(NewsEntry),
    /// Style is blocked (e.g. BS/SO) — kept with parsed fields so user can re-enable in UI.
    FilteredByStyle(NewsEntry),
    /// Style is neither on the allow list nor the block list — needs a human call.
    UnknownStyle(NewsEntry),
    /// TEL entry with no production block / no content — kept but needs manual script.
    NeedsManualContent(NewsEntry),
    /// Structurally broken or non-news placeholder; keeps partial entry + reason so nothing drops silently.
    ParseFailed { file_name: String, reason: String, entry: Box<NewsEntry> },
}
