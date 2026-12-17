use once_cell::sync::Lazy;
use regex::Regex;
use serde::Deserialize;
use std::time::Duration;

#[derive(Debug, Clone)]
pub struct GeminiConfig {
    pub api_key: String,
    pub model: String,
}

#[derive(Debug, Clone, PartialEq)]
pub enum GeminiError {
    /// Network-level failure (timeout, DNS, connection refused, ...).
    Transport(String),
    /// The API responded with a non-2xx status after retries were exhausted.
    Api { status: u16, body: String },
    /// The response didn't parse as the expected JSON keyword array.
    Parse(String),
}

impl GeminiError {
    /// True when the request failed because the per-minute quota was exhausted, so
    /// callers can tell "wait and retry" apart from errors that retrying won't fix.
    pub fn is_rate_limited(&self) -> bool {
        matches!(self, GeminiError::Api { status: 429, .. })
    }
}

impl std::fmt::Display for GeminiError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            GeminiError::Transport(e) => write!(f, "連線失敗：{e}"),
            // 429 is the one users hit routinely (the free tier caps requests per
            // minute), so it gets an actionable message instead of a raw status dump.
            GeminiError::Api { status: 429, .. } => write!(
                f,
                "已達 Gemini 每分鐘請求上限（429）。請等約一分鐘後再產生關鍵字。"
            ),
            GeminiError::Api { status, body } => write!(f, "Gemini API 錯誤（{status}）：{body}"),
            GeminiError::Parse(e) => write!(f, "回應格式錯誤：{e}"),
        }
    }
}

#[derive(Deserialize)]
struct GeminiResponse {
    candidates: Option<Vec<Candidate>>,
}
#[derive(Deserialize)]
struct Candidate {
    content: Option<Content>,
}
#[derive(Deserialize)]
struct Content {
    parts: Option<Vec<Part>>,
}
#[derive(Deserialize)]
struct Part {
    text: Option<String>,
}

impl GeminiResponse {
    fn first_text(&self) -> Option<String> {
        self.candidates.as_ref()?.first()?.content.as_ref()?.parts.as_ref()?.first()?.text.clone()
    }
}

fn keyword_prompt(title: &str, body: &str, count: usize) -> String {
    format!(
        "你是新聞編輯，請根據以下新聞標題與內文，產生正好 {count} 個繁體中文關鍵字，\n\
         用途是給讀者搜尋、歸類這則新聞用的標籤。\n\n\
         規則：\n\
         1. 只能使用稿件中明確提到的人事時地物，不可杜撰、不可超譯、不可加入稿件未提及的資訊。\n\
         2. 優先選：人名、地名（縣市/行政區/路名）、機構或店家名稱、案件或事件類型（例如竊盜、鬥毆、詐騙）。\n\
         3. 避免選：金額、數量、時間點、門號、案發時刻這類純數字資訊 —— 這些幾乎每則社會新聞都有，\n\
            當關鍵字沒有辨識度，除非那個數字本身就是新聞的重點（例如「reward」懸賞金額創新高的新聞）。\n\
         4. 記者、連線記者、主播、攝影的姓名一律不可當關鍵字（例如「連線記者王小明」的「王小明」）——\n\
            那是播報的人，不是新聞內容；受訪者、當事人、官員等新聞人物的姓名仍然可以選。\n\
         5. 可包含英文或數字（不含前述第 3 點排除的情況）；每個關鍵字精簡（通常 2-6 字）。\n\
         6. 依重要性由高到低排列。\n\
         7. 直接輸出 JSON 字串陣列，不要加任何說明文字或 markdown 標記。\n\n\
         範例（不是這則稿件的內容，只示範選擇標準）：\n\
         好：[\"台中西區\", \"明禮街\", \"竊盜\", \"監視器\"]\n\
         差：[\"1萬1千元\", \"4分鐘\", \"230支\", \"18:04\"] （純數字資訊，沒有辨識度）\n\n\
         標題：{title}\n內文：{body}"
    )
}

fn keyword_response_schema(count: usize) -> serde_json::Value {
    serde_json::json!({
        "type": "ARRAY",
        "items": { "type": "STRING" },
        "minItems": count,
        "maxItems": count
    })
}

/// Extra keywords requested beyond `count`, so dropping a reporter's name still
/// leaves enough. Same single request, so it costs no extra quota.
const SPARE_KEYWORDS: usize = 2;

/// Whatever follows `記者` / `連線記者` in the script: the start of a reporter's name
/// plus possibly a trailing word (`王明報導`). Names run 2-3 characters and nothing
/// marks where they end, so the span is kept loose and matched by prefix instead.
static REPORTER_SPAN: Lazy<Regex> =
    Lazy::new(|| Regex::new(r"記者[\s\u{3000}:：]*([\p{Han}]{2,4})").unwrap());

fn reporter_spans(text: &str) -> Vec<String> {
    REPORTER_SPAN
        .captures_iter(text)
        .map(|c| c[1].to_string())
        // 記者會 is a press conference, not a byline.
        .filter(|span| !span.starts_with('會'))
        .collect()
}

/// Safety net behind the prompt rule: the model still picks the reporter's name
/// sometimes, and one stray #王小明 makes the whole tag line look wrong.
fn drop_reporter_names(words: Vec<String>, source: &str, count: usize) -> Vec<String> {
    let spans = reporter_spans(source);
    words
        .into_iter()
        .filter(|w| {
            let k = w.trim_start_matches('#');
            let is_name = k.chars().count() >= 2 && spans.iter().any(|s| s.starts_with(k) || k.starts_with(s.as_str()));
            !is_name && !k.contains("記者")
        })
        .take(count)
        .collect()
}

fn normalize_keyword(raw: &str) -> String {
    let trimmed = raw.trim().trim_start_matches('#').trim();
    format!("#{trimmed}")
}

/// Parse the model's JSON-array response text into `#`-prefixed keywords.
/// Pulled out as a pure function so it's testable without a live API call.
pub fn parse_keywords_json(text: &str) -> Result<Vec<String>, GeminiError> {
    // Models sometimes wrap JSON in a ```json fence despite instructions not to;
    // strip that defensively even though responseMimeType=application/json should prevent it.
    let cleaned = text
        .trim()
        .trim_start_matches("```json")
        .trim_start_matches("```")
        .trim_end_matches("```")
        .trim();

    let words: Vec<String> =
        serde_json::from_str(cleaned).map_err(|e| GeminiError::Parse(format!("{e}：{cleaned}")))?;
    if words.is_empty() {
        return Err(GeminiError::Parse("關鍵字陣列為空".to_string()));
    }
    Ok(words.iter().map(|w| normalize_keyword(w)).collect())
}

/// Ask Gemini for `count` keywords for one entry. Retries 429/5xx up to 3 times
/// with exponential backoff; other errors return immediately so a single failed
/// entry doesn't stall a batch (the caller decides how to continue the batch).
pub async fn generate_keywords(
    client: &reqwest::Client,
    cfg: &GeminiConfig,
    title: &str,
    body: &str,
    count: usize,
) -> Result<Vec<String>, GeminiError> {
    let text = request_json_text(
        client,
        cfg,
        &keyword_prompt(title, body, count + SPARE_KEYWORDS),
        keyword_response_schema(count + SPARE_KEYWORDS),
    )
    .await?;
    let words = parse_keywords_json(&text)?;
    let words = drop_reporter_names(words, &format!("{title}\n{body}"), count);
    if words.is_empty() {
        return Err(GeminiError::Parse("產生的關鍵字都是記者姓名，請重試".to_string()));
    }
    Ok(words)
}

fn group_keyword_prompt(header: &str, titles: &[String], count: usize) -> String {
    let list: String = titles.iter().map(|t| format!("{t}\n")).collect();
    let n = titles.len();
    format!(
        "你是新聞編輯。以下是一節晚報的標題清單，共 {n} 則。\n\
         請替這整組清單產生正好 {count} 個繁體中文關鍵字，會放在清單最後一行當作這組的 hashtag。\n\n\
         規則：\n\
         1. 正好 {count} 個，代表這組裡最重要、最有辨識度的新聞；盡量取自不同則，不要 {count} 個都出自同一則。\n\
         2. 每個關鍵字必須是標題裡原本就有的連續文字，例如「烏龜翻」「牛肉麵」「西勢水庫」「闖泳池」；不可改寫、不可杜撰。\n\
         3. 避免純數字、金額、時間，也避免「獨家」「最新」這類標題前綴，以及主播、記者姓名。\n\
         4. 每個關鍵字精簡（通常 2-5 字），不要加 # 號。\n\
         5. 依清單中出現的順序排列。\n\
         6. 直接輸出 JSON 字串陣列，不要加任何說明文字或 markdown 標記。\n\n\
         {header}\n\n{list}"
    )
}

/// `count` keywords for a whole 晚報 group -- its hashtag line -- in a single
/// request, however many stories the group holds.
pub async fn generate_group_keywords(
    client: &reqwest::Client,
    cfg: &GeminiConfig,
    header: &str,
    titles: &[String],
    count: usize,
) -> Result<Vec<String>, GeminiError> {
    if titles.is_empty() {
        return Ok(Vec::new());
    }
    let text = request_json_text(
        client,
        cfg,
        &group_keyword_prompt(header, titles, count),
        keyword_response_schema(count),
    )
    .await?;
    Ok(parse_keywords_json(&text)?.into_iter().take(count).collect())
}

static KEY_REDACT_RE: Lazy<Regex> = Lazy::new(|| Regex::new(r"(?i)(key=)[A-Za-z0-9_\-]{4,}").unwrap());

/// 防呆：將錯誤訊息中可能出現的 `key=…` 遮蔽為 `key=***`，避免暴露金鑰。
pub fn redact_key(msg: &str) -> String {
    KEY_REDACT_RE.replace_all(msg, "${1}***").into_owned()
}

/// POST one prompt expecting a JSON response and return the model's text. Retries
/// 429/5xx up to 3 times with exponential backoff; other errors return immediately.
async fn request_json_text(
    client: &reqwest::Client,
    cfg: &GeminiConfig,
    prompt: &str,
    schema: serde_json::Value,
) -> Result<String, GeminiError> {
    // 金鑰走標頭不進 URL，避免 reqwest 連線錯誤將含金鑰的完整網址顯示在 UI 上。
    let url = format!(
        "https://generativelanguage.googleapis.com/v1beta/models/{}:generateContent",
        cfg.model
    );
    let payload = serde_json::json!({
        "contents": [{ "parts": [{ "text": prompt }] }],
        "generationConfig": {
            "responseMimeType": "application/json",
            "responseSchema": schema,
        }
    });

    let max_attempts = 3;
    let mut last_err = None;
    for attempt in 0..max_attempts {
        if attempt > 0 {
            let backoff_ms = 500u64 * 2u64.pow(attempt as u32 - 1);
            tokio::time::sleep(Duration::from_millis(backoff_ms)).await;
        }

        let resp = match client
            .post(&url)
            .header("x-goog-api-key", &cfg.api_key)
            .json(&payload)
            .send()
            .await
        {
            Ok(r) => r,
            Err(e) => {
                last_err = Some(GeminiError::Transport(redact_key(&e.to_string())));
                continue;
            }
        };

        let status = resp.status();
        if status.is_success() {
            let parsed: GeminiResponse = match resp.json().await {
                Ok(p) => p,
                Err(e) => return Err(GeminiError::Parse(redact_key(&e.to_string()))),
            };
            return parsed
                .first_text()
                .ok_or_else(|| GeminiError::Parse("回應中沒有內容".to_string()));
        }

        let retryable = status.as_u16() == 429 || status.is_server_error();
        let body_text = resp.text().await.unwrap_or_default();
        last_err = Some(GeminiError::Api { status: status.as_u16(), body: redact_key(&body_text) });
        if !retryable {
            break;
        }
    }

    Err(last_err.unwrap_or_else(|| GeminiError::Transport("未知錯誤".to_string())))
}

/// Read the API key from `GEMINI_API_KEY`. OS-keyring storage is a Tauri-layer
/// concern (needs the `keyring` crate + a settings UI); this pure-core fallback
/// keeps the core crate testable and lets the key be supplied without a UI yet.
pub fn api_key_from_env() -> Option<String> {
    std::env::var("GEMINI_API_KEY").ok().filter(|k| !k.trim().is_empty())
}

#[cfg(test)]
#[path = "../tests/unit/gemini.rs"]
mod tests;

#[cfg(test)]
#[path = "../tests/unit/gemini_key_safety.rs"]
mod key_safety_tests;
