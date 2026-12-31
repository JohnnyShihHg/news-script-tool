"""Inputs of the automatic SOT cutter, all read only.

- write events: the script tool's log lines `[寫入] 成功：N 則（slug、slug）` (a story was aired and written)
- tapes: the 2B scan's daily txt (file length of each tape, by slug)
"""
from __future__ import annotations

import json
import logging
import os
import re
from dataclasses import dataclass
from datetime import date, datetime, timedelta, timezone
from pathlib import Path

_LOGGER = logging.getLogger("news_cut.sources")
_TAIPEI_TZ = timezone(timedelta(hours=8))
_VALID_EVENT_SOURCES = {"local", "other", "dropped_in_doc"}

LOG_DIR = Path(os.environ.get("APPDATA", "")) / "ebc" / "news-script-tool" / "logs"
# 2B 帶長掃描的每日 txt 資料夾。位址不寫在程式裡（程式碼公開）：文稿工具設定用環境變數帶進來，
# 沒帶就用 config.json 的 tape_dir（auto.load_config）。
TAPE_DIR = os.environ.get("NEWS_CUT_TAPES", "")
PRELIST_RE = re.compile(r"^\d{4}-\d\d-\d\d \d\d:\d\d:\d\d \[預列\] 讀 [^：]*：\d+ 則（([^）]*)）")
# the morning's pre-listed stories: the tool writes them with (X) in front, i.e. not for the web
# 12/09: also the tool's "[別台寫入]" line -- another PC wrote the story first, this PC only found it in the doc.
# Without it a story written from the other PC was never cut here.
WRITE_RE = re.compile(
    r"^(\d{4}-\d\d-\d\d \d\d:\d\d:\d\d) "
    r"\[(?:寫入\] (?:成功|整批都已經在文件裡，沒有寫入)|別台寫入\] 已在文件、不是這台寫的)："
    r"(手動寫入 )?\d+ 則（([^）]*)）(?:.*?｜播出 ([^｜]*))?(?:.*?｜抓新 ([^｜]*))?"
)
REFRESH_LOG_RE = re.compile(
    r"^(\d{4}-\d\d-\d\d \d\d:\d\d:\d\d) (?:\[重播抓新\] ([^：]+)：|\[校正略過\] ([^：]+)：[^\n]*抓新)"
)
OTHER_REPEAT_WINDOW_MINUTES = 15   # 同一節次內重開 App 造成的重複 [別台寫入]（12/09 21:37→21:51）仍略過；跨節次或超過此間隔保留給 auto.py 判斷


@dataclass
class WriteEvent:
    when: datetime
    slug: str
    manual: bool
    aired: datetime | None = None   # 文稿工具寫入紀錄附的 rundown 播出時間（0.4.25 起，「｜播出 …」）
    quiet_since: datetime | None = None   # 寫入前 3 分鐘內剛結束一段 5 分鐘以上沒紀錄的空白：空白從這時開始
    refresh: bool = False                 # 文稿工具寫入紀錄標明「｜抓新 …」（0.4.27 起）
    other: bool = False                   # 來自 [別台寫入]
    show: str = ""                        # 依 log 內「｜範圍 …」對照播出時間判定的實際所屬節次（無範圍或無播出時間時為 ""）


@dataclass
class Tape:
    file: str
    seconds: float
    modified: datetime
    head_offset: float | None = None     # first clean frame's time in the tape (scan 2026-12-04 on)
    head: bytes | None = None            # its 32x18 gray thumbnail
    head2: bytes | None = None           # and the one a second later
    tail_offset: float | None = None     # time in the tape the clip ends at (file − tail safety; scan 2026-12-06 on)
    tail: bytes | None = None            # its 32x18 gray thumbnail
    tail2: bytes | None = None           # and the one a second before


STAMP_RE = re.compile(r"^\d{4}-\d\d-\d\d (\d\d:\d\d):\d\d ")
FULL_STAMP_RE = re.compile(r"^(\d{4}-\d\d-\d\d \d\d:\d\d:\d\d) ")
QUIET_GAP_SECONDS = 300      # 文稿工具平常 10 秒一輪，5 分鐘以上沒紀錄＝停擺
QUIET_AFTER_SECONDS = 180    # 停擺結束後這麼久內的寫入，算停擺期間播出的補寫
DEFAULT_DAY_START = "02:00"


def read_tool_config(config_path: Path | None = None) -> dict:
    """Read the script tool's config.toml safely; returns {} when missing or invalid."""
    import tomllib
    path = config_path or (TOOL_DIR / "config" / "config.toml")
    try:
        data = tomllib.loads(path.read_text(encoding="utf-8"))
        return data if isinstance(data, dict) else {}
    except (OSError, ValueError):
        return {}


def day_start(config_dir: Path | None = None) -> str:
    """播出日分界（"HH:MM"），跟文稿工具同一個設定（config.toml 的 inews.broadcast_day_start，預設 02:00）。"""
    cfg_path = (Path(config_dir) / "config.toml") if config_dir else None
    text = str(read_tool_config(cfg_path).get("inews", {}).get("broadcast_day_start", ""))
    return text if re.fullmatch(r"\d\d:\d\d", text) else DEFAULT_DAY_START


def broadcast_day(when: datetime, start: str = DEFAULT_DAY_START) -> date:
    """這個時間屬於哪個播出日：分界（02:00）以前算前一天（24 節 00:00–01:00 是前一天的節目）。"""
    return when.date() - timedelta(days=1) if f"{when:%H:%M}" < start else when.date()


def log_lines(day: date, log_dir: Path = LOG_DIR, start: str | None = None) -> list[str]:
    """Broadcast-day lines from `inews-day.log` (>= start) and `inews-(day+1).log` (< start; e.g. 24 節 after 00:00)."""
    start = start or day_start()
    out: list[str] = []
    for d, keep_before in ((day, False), (day + timedelta(days=1), True)):
        path = Path(log_dir) / f"inews-{d:%Y%m%d}.log"
        if not path.exists():
            continue
        inside = not keep_before
        for line in path.read_text(encoding="utf-8", errors="replace").splitlines():
            m = STAMP_RE.match(line)
            if m:
                inside = (m[1] < start) == keep_before
            if inside:
                out.append(line)
    return out


def _aired_at(text: str, when: datetime) -> datetime | None:
    """「13:22:16」→ 寫入前最近的那個時刻（跨午夜：00:02 寫入、23:58 播＝前一天）；讀不到或在寫入之後太多回 None。"""
    m = re.fullmatch(r"(\d{1,2}):(\d{2}):(\d{2})", text)
    if not m:
        return None
    t = datetime.combine(when.date(), datetime.min.time()) + timedelta(hours=int(m[1]), minutes=int(m[2]), seconds=int(m[3]))
    if t - when > timedelta(hours=12):
        t -= timedelta(days=1)
    elif when - t > timedelta(hours=12):
        t += timedelta(days=1)
    return t if t <= when + timedelta(minutes=10) else None


def _broadcast_clock_dt(day: date, hhmmss: str, start: str) -> datetime | None:
    """Broadcast-day clock string ('HH:MM:SS') -> datetime (times < `start` belong to `day + 1`, e.g. 24 節)."""
    m = re.fullmatch(r"(\d{1,2}):(\d{2}):(\d{2})", hhmmss)
    if not m:
        return None
    h, mi, se = int(m[1]), int(m[2]), int(m[3])
    d = day + timedelta(days=1) if f"{h:02d}:{mi:02d}" < start else day
    return datetime.combine(d, datetime.min.time()) + timedelta(hours=h, minutes=mi, seconds=se)


def _record_show_range(
    ranges: dict[str, tuple[datetime, datetime]],
    day: date,
    boundary: str,
    show: str,
    lo_text: str,
    hi_text: str,
) -> None:
    lo = _broadcast_clock_dt(day, lo_text, boundary)
    hi = _broadcast_clock_dt(day, hi_text, boundary)
    if lo is None or hi is None:
        return
    if hi <= lo:
        hi += timedelta(days=1)
    ranges[show] = (lo, hi)


def section_for_aired(ranges: dict[str, tuple[datetime, datetime]], aired: datetime) -> str:
    """Return the show whose logged broadcast range `[lo, hi)` contains `aired` (latest-starting show wins on overlap)."""
    matches = [(lo, show) for show, (lo, hi) in ranges.items() if lo <= aired < hi]
    return max(matches, key=lambda x: x[0])[1] if matches else ""


def _parse_jsonl_ts(value: object) -> datetime | None:
    """Parse JSONL `ts` ('YYYY-MM-DD HH:MM:SS' or ISO-8601); offset-aware values convert to UTC+8 naive."""
    if not isinstance(value, str):
        return None
    text = value.strip()
    if not text:
        return None
    try:
        return datetime.strptime(text, "%Y-%m-%d %H:%M:%S")
    except ValueError:
        pass
    try:
        dt = datetime.fromisoformat(text)
    except ValueError:
        return None
    if dt.tzinfo is not None:
        dt = dt.astimezone(_TAIPEI_TZ).replace(tzinfo=None)
    return dt


def _iter_jsonl_events(jsonl_path: Path) -> list[tuple[datetime, str, str, str, str, bool, bool]]:
    """Read and validate `aired-events/YYYYMMDD.jsonl` lines; warn and skip corrupt/invalid rows."""
    try:
        text = jsonl_path.read_text(encoding="utf-8-sig", errors="replace")
    except OSError as exc:
        _LOGGER.warning("讀取 aired-events 失敗（%s）：%s", jsonl_path, exc)
        return []
    rows: list[tuple[datetime, str, str, str, str, bool, bool]] = []
    for lineno, raw_line in enumerate(text.splitlines(), start=1):
        if not raw_line.strip():
            continue
        try:
            obj = json.loads(raw_line)
        except ValueError as exc:
            _LOGGER.warning("略過損毀的 aired-events 第 %d 行：JSON 解析失敗 (%s)", lineno, exc)
            continue
        if not isinstance(obj, dict):
            _LOGGER.warning("略過損毀的 aired-events 第 %d 行：非 JSON 物件", lineno)
            continue
        ver = obj.get("v")
        if isinstance(ver, bool) or ver != 1:
            _LOGGER.warning("略過損毀的 aired-events 第 %d 行：不支援的版本 v=%r", lineno, ver)
            continue
        slug_raw = obj.get("slug")
        if not isinstance(slug_raw, str) or not slug_raw.strip():
            _LOGGER.warning("略過損毀的 aired-events 第 %d 行：缺少有效 slug", lineno)
            continue
        when = _parse_jsonl_ts(obj.get("ts"))
        if when is None:
            _LOGGER.warning("略過損毀的 aired-events 第 %d 行：ts 無法解析 (%r)", lineno, obj.get("ts"))
            continue
        source = obj.get("source")
        if not isinstance(source, str) or source not in _VALID_EVENT_SOURCES:
            _LOGGER.warning("略過損毀的 aired-events 第 %d 行：無效 source=%r", lineno, source)
            continue
        show_raw = obj.get("show")
        show = show_raw.strip() if isinstance(show_raw, str) else ""
        aired_raw = obj.get("aired")
        aired_str = aired_raw.strip() if isinstance(aired_raw, str) else ""
        rows.append((
            when,
            slug_raw.strip(),
            show,
            aired_str,
            source,
            bool(obj.get("manual", False)),
            bool(obj.get("refresh", False)),
        ))
    return rows


def _quiet_for(when: datetime, quiet_gaps: list[tuple[datetime, datetime]]) -> datetime | None:
    for gap_start, gap_end in reversed(quiet_gaps):
        if 0 <= (when - gap_end).total_seconds() <= QUIET_AFTER_SECONDS:
            return gap_start
    return None


def write_events(
    day: date,
    log_dir: Path = LOG_DIR,
    start: str | None = None,
    events_dir: Path | None = None,
) -> list[WriteEvent]:
    """Every slug written on broadcast day `day`, in log order (one entry per write, repeats kept)."""
    boundary = start or day_start()
    show_ranges: dict[str, tuple[datetime, datetime]] = {}
    quiet_gaps: list[tuple[datetime, datetime]] = []
    raw_log_events: list[tuple[WriteEvent, str]] = []
    cur_show = ""
    last = gap_start = gap_end = None
    for line in log_lines(day, log_dir, boundary):
        st = FULL_STAMP_RE.match(line)
        if st:
            t = datetime.strptime(st[1], "%Y-%m-%d %H:%M:%S")
            if last is not None and (t - last).total_seconds() >= QUIET_GAP_SECONDS:
                # Tool pause >= QUIET_GAP_SECONDS: back-filled writes after resume search from gap_start.
                gap_start, gap_end = last, t
                quiet_gaps.append((gap_start, gap_end))
            last = t
        sm = SECTION_RE.match(line)
        if sm:
            cur_show = sm[2]
            rm = SECTION_RANGE_RE.match(line)
            if rm:
                _record_show_range(show_ranges, day, boundary, rm[2], rm[3], rm[4])
            for sw in SWEEP_RANGE_RE.finditer(line):
                _record_show_range(show_ranges, day, boundary, sw[1], sw[2], sw[3])
        m = WRITE_RE.match(line)
        if not m:
            continue
        other = "[別台寫入]" in line or "整批都已經在文件裡，沒有寫入" in line
        when = datetime.strptime(m[1], "%Y-%m-%d %H:%M:%S")
        times = [t.strip() for t in m[4].split("、")] if m[4] else []
        refreshed = {s.strip() for s in m[5].split("、") if s.strip()} if m[5] else set()
        for n, slug in enumerate(m[3].split("、")):
            slug = slug.strip()
            if not slug:
                continue
            aired = _aired_at(times[n] if n < len(times) else "", when)
            ev_show = section_for_aired(show_ranges, aired) if aired is not None else ""
            quiet = gap_start if gap_end is not None and (when - gap_end).total_seconds() <= QUIET_AFTER_SECONDS else None
            is_ref = slug in refreshed
            ev = WriteEvent(when, slug, bool(m[2]), aired, quiet, refresh=is_ref, other=other, show=ev_show)
            raw_log_events.append((ev, cur_show))

    ev_dir = Path(events_dir) if events_dir is not None else (Path(log_dir).parent / "aired-events")
    jsonl_path = ev_dir / f"{day:%Y%m%d}.jsonl"
    if not jsonl_path.is_file():
        merged = raw_log_events
    else:
        jsonl_items: list[tuple[WriteEvent, str]] = []
        for when, slug, show_from_json, aired_str, source, manual, refresh in _iter_jsonl_events(jsonl_path):
            aired = _aired_at(aired_str, when) if aired_str else None
            ev_show = show_from_json or (section_for_aired(show_ranges, aired) if aired is not None else "")
            quiet = _quiet_for(when, quiet_gaps) if aired is None else None
            ev = WriteEvent(
                when,
                slug,
                manual,
                aired,
                quiet,
                refresh=refresh,
                other=(source != "local"),
                show=ev_show,
            )
            jsonl_items.append((ev, ""))
        jsonl_first_ts = min((ev.when for ev, _ in jsonl_items), default=None)
        if jsonl_first_ts is None:
            merged = raw_log_events
        else:
            backfill = [
                (ev, fb)
                for ev, fb in raw_log_events
                if ev.when < jsonl_first_ts
                and not any(
                    abs((j_ev.when - ev.when).total_seconds()) <= 5
                    and j_ev.slug == ev.slug
                    and (not ev.show or not j_ev.show or ev.show == j_ev.show)
                    for j_ev, _ in jsonl_items
                )
            ]
            merged = sorted(backfill + jsonl_items, key=lambda pair: pair[0].when)

    out: list[WriteEvent] = []
    last_seen: dict[str, tuple[datetime, str]] = {}
    for ev, fallback_show in merged:
        effective_show = ev.show or fallback_show
        if ev.other and ev.slug in last_seen:
            prev_when, prev_show = last_seen[ev.slug]
            # 12/09 21:51 重裝重開後同節短時間內重複記成 [別台寫入] 的仍擋掉；
            # 跨節次（例 1200→1800）或間隔較久的別台抓新保留給 auto.py 判斷（0.4.27）。
            same_show = (not effective_show) or (not prev_show) or (effective_show == prev_show)
            if not ev.refresh and same_show and (ev.when - prev_when) < timedelta(minutes=OTHER_REPEAT_WINDOW_MINUTES):
                continue
        out.append(ev)
        last_seen[ev.slug] = (ev.when, effective_show)
    return out


def refresh_signals(
    day: date,
    log_dir: Path = LOG_DIR,
    start: str | None = None,
    events_dir: Path | None = None,
) -> dict[str, list[datetime]]:
    """slug -> timestamps where the script tool logged a 抓新 signal ([重播抓新]、[校正略過]…抓新、｜抓新, or JSONL refresh=True)."""
    out: dict[str, list[datetime]] = {}
    for line in log_lines(day, log_dir, start):
        m = REFRESH_LOG_RE.match(line)
        if m:
            when = datetime.strptime(m[1], "%Y-%m-%d %H:%M:%S")
            slug = (m[2] or m[3] or "").strip()
            if slug:
                out.setdefault(slug, []).append(when)
            continue
        wm = WRITE_RE.match(line)
        if wm and wm[5]:
            when = datetime.strptime(wm[1], "%Y-%m-%d %H:%M:%S")
            for slug in (s.strip() for s in wm[5].split("、") if s.strip()):
                out.setdefault(slug, []).append(when)
    ev_dir = Path(events_dir) if events_dir is not None else (Path(log_dir).parent / "aired-events")
    jsonl_path = ev_dir / f"{day:%Y%m%d}.jsonl"
    if jsonl_path.is_file():
        for when, slug, _, _, _, _, refresh in _iter_jsonl_events(jsonl_path):
            if refresh:
                times = out.setdefault(slug, [])
                if when not in times:
                    times.append(when)
    return out


def has_refresh_near(
    signals: dict[str, list[datetime]],
    slug: str,
    when: datetime,
    after: datetime | None = None,
    before_minutes: int = 15,
    after_minutes: int = 5,
) -> bool:
    """True when `slug` has a logged 抓新 signal near `when` (and strictly after `after` if given)."""
    lo = when - timedelta(minutes=before_minutes)
    hi = when + timedelta(minutes=after_minutes)
    for t in signals.get(slug, []):
        if lo <= t <= hi and (after is None or t > after):
            return True
    return False


def extra_writes(day: date, root: Path) -> list[WriteEvent]:
    """Manual extra slugs in `root/補剪/YYYYMMDD.txt` (`HH:MM:SS slug`, `#` comments)."""
    path = Path(root) / "補剪" / f"{day:%Y%m%d}.txt"
    if not path.exists():
        return []
    out = []
    for line in path.read_text(encoding="utf-8-sig", errors="replace").splitlines():
        parts = line.split("#", 1)[0].split(None, 1)
        if len(parts) == 2 and re.fullmatch(r"\d\d:\d\d:\d\d", parts[0]):
            h, mi, se = (int(x) for x in parts[0].split(":"))      # 24:05:00 = the next day's 00:05 (24 節)
            when = datetime.combine(day, datetime.min.time()) + timedelta(hours=h, minutes=mi, seconds=se)
            out.append(WriteEvent(when, parts[1].strip(), False))
    return out


def prelisted(day: date, log_dir: Path = LOG_DIR, start: str | None = None) -> set[str]:
    """Slugs on the day's pre-list (written as (X)slug: marked not for the web)."""
    out: set[str] = set()
    for line in log_lines(day, log_dir, start):
        m = PRELIST_RE.match(line)
        if m:
            out.update(s.strip() for s in m[1].split("、") if s.strip())
    return out


TOOL_DIR = LOG_DIR.parent
_NSML_FIELD = {
    k: re.compile(rf'<(?:string|date) id="{k}">([^<]*)</')
    for k in ("title", "v-editnote", "modify-date", "v-style", "video-id")
}
_story_cache: dict[str, tuple[float, str, str, int, str, str]] = {}  # file -> (mtime, slug, note, modified, headline, video_id)
_AP_RE = re.compile(r"<ap\b[^>]*?(?:/>|>(.*?)</ap>)", re.S)
_TAG_RE = re.compile(r"<[^>]*>")
_BIG_BAR = re.compile(r"(?i)^\[BAR_.*大\]$")
_ANY_BAR = re.compile(r"(?i)^\[BAR(_[^\]]*)?\]$")
_HALF_TO_FULL = {"!": "！", "(": "（", ")": "）", ",": "，", ":": "：", ";": "；", "?": "？"}
_DEFAULT_ALLOWED_STYLES = [
    "SOT", "短sot", "LIVE", "海神", "閃電", "旋風", "4G", "TEL", "電連",
    "SLIVE", "SL", "SNG", "推播", "連線", "電聯", "DL", "DLIVE", "直進", "真連",
]
_DEFAULT_BLOCKED_STYLES = [
    "BS", "SO", "乾稿", "乾", "DRY", "改BS", "SOBS", "PRO", "PROMO", "片頭",
]
_DEFAULT_FORCE_PASS_SLUG_PREFIXES = ["專"]
_DEFAULT_BLANK_STYLE_TIMECODE_PASS = True
_DEFAULT_BLANK_STYLE_BODY_PASS_TERMS = ["氣象"]
_DEFAULT_NO_BODY_PASS_TERMS = ["氣象"]
_DEFAULT_SLUG_STYLE_TERMS = ["推播", "推稿標=推播", "SLIVE", "SL", "連線"]
_DEFAULT_VIDEO_ID_STYLES = ["X5=SL"]
_DEFAULT_AMBIGUOUS_STYLES = {
    "D": {"live_terms": ["DL", "DLIVE", "SL", "連線", "延遲"], "live_style": "DLIVE", "else_style": "DRY"},
}
_TIMECODE_RE = re.compile(r"^(.*?\D)(\d{4})(?:\([^()]*\)|-\d{1,2})*$")


def _unescape(s: str) -> str:
    import html
    return html.unescape(_TAG_RE.sub("", s))


def _annotations() -> dict:
    a = read_tool_config().get("annotations", {})
    return a if isinstance(a, dict) else {}


def _fold(s: str) -> str:
    return "".join(
        " " if c == "\u3000" else (chr(ord(c) - 0xFEE0) if "\uff01" <= c <= "\uff5e" else c)
        for c in s.strip()
    ).lower()


def style_key(s: str) -> str:
    """Normalized style key matching core/src/clean.rs `style_key`."""
    return "".join(c for c in _fold(s) if c != "-" and not c.isspace())


_style_key = style_key


def _split_alias(entry: str) -> tuple[str, str] | None:
    norm = str(entry).replace("＝", "=")
    if "=" not in norm:
        return None
    left, right = norm.split("=", 1)
    return left.strip(), right.strip()


def strip_leading_tags(slug: str) -> str:
    """Strip consecutive leading bracketed tags matching core/src/clean.rs `strip_leading_tags`."""
    pairs = {"(": ")", "（": "）", "[": "]", "【": "】"}
    s = str(slug or "").lstrip()
    while s:
        close = pairs.get(s[0])
        if close is None:
            return s
        idx = s.find(close)
        if idx < 0:
            return s
        s = s[idx + 1:].lstrip()
    return s


def slug_timecode(slug: str) -> str | None:
    """Return trailing 4-digit timecode (0000..=2459) matching core/src/clean.rs `slug_timecode`."""
    s = _fold(str(slug or ""))
    if s.startswith("=") or "==" in s:
        return None
    m = _TIMECODE_RE.match(s)
    if not m or not m[1].strip():
        return None
    digits = m[2]
    hh, mm = int(digits[:2]), int(digits[2:])
    return digits if hh <= 24 and mm <= 59 else None


def filter_rules(config_path: Path | None = None) -> dict:
    """Style-inference and inclusion rules from the script tool's config.toml `[filter]` (same defaults as core/src/config/rules.rs)."""
    raw = read_tool_config(config_path).get("filter", {})
    if not isinstance(raw, dict):
        raw = {}
    allowed_styles = raw.get("allowed_styles")
    blocked_styles = raw.get("blocked_styles")
    slug_terms = raw.get("slug_style_terms")
    video_styles = raw.get("video_id_styles")
    ambiguous = raw.get("ambiguous_styles")
    force_prefixes = raw.get("force_pass_slug_prefixes")
    timecode_pass = raw.get("blank_style_timecode_pass")
    body_pass_terms = raw.get("blank_style_body_pass_terms")
    no_body_pass_terms = raw.get("no_body_pass_terms")
    return {
        "allowed_styles": list(allowed_styles) if isinstance(allowed_styles, list) else list(_DEFAULT_ALLOWED_STYLES),
        "blocked_styles": list(blocked_styles) if isinstance(blocked_styles, list) else list(_DEFAULT_BLOCKED_STYLES),
        "slug_style_terms": list(slug_terms) if isinstance(slug_terms, list) else list(_DEFAULT_SLUG_STYLE_TERMS),
        "video_id_styles": list(video_styles) if isinstance(video_styles, list) else list(_DEFAULT_VIDEO_ID_STYLES),
        "ambiguous_styles": dict(ambiguous) if isinstance(ambiguous, dict) else dict(_DEFAULT_AMBIGUOUS_STYLES),
        "force_pass_slug_prefixes": list(force_prefixes) if isinstance(force_prefixes, list) else list(_DEFAULT_FORCE_PASS_SLUG_PREFIXES),
        "blank_style_timecode_pass": timecode_pass if isinstance(timecode_pass, bool) else _DEFAULT_BLANK_STYLE_TIMECODE_PASS,
        "blank_style_body_pass_terms": list(body_pass_terms) if isinstance(body_pass_terms, list) else list(_DEFAULT_BLANK_STYLE_BODY_PASS_TERMS),
        "no_body_pass_terms": list(no_body_pass_terms) if isinstance(no_body_pass_terms, list) else list(_DEFAULT_NO_BODY_PASS_TERMS),
    }


def infer_style(
    style: str,
    slug: str,
    video_id: str = "",
    editor_note: str = "",
    rules: dict | None = None,
) -> tuple[str, str]:
    """Resolve ambiguous/blank rundown style using the same rules as core/src/lib.rs (`classify_text`).

    Returns `(effective_style, note)` where `note` is empty when `style` needed no inference.
    """
    cfg = rules if rules is not None else filter_rules()
    cur = str(style or "").strip()
    if cur:
        cur_key = _style_key(cur)
        for k, rule in (cfg.get("ambiguous_styles") or {}).items():
            if not isinstance(rule, dict) or _style_key(str(k)) != cur_key:
                continue
            hay = f"{_fold(slug)} {_fold(editor_note)}"
            live_terms = rule.get("live_terms") or []
            hit = next((t.strip() for t in live_terms if str(t).strip() and _fold(str(t)) in hay), None)
            chosen = str(rule.get("live_style" if hit is not None else "else_style") or "").strip()
            if not chosen:
                return cur, ""
            if hit is not None:
                return chosen, f"樣式「{cur}」，slug／編輯備註含「{hit}」，判定為「{chosen}」"
            return chosen, f"樣式「{cur}」，slug／編輯備註沒有連線類的詞，判定為「{chosen}」"
        return cur, ""

    folded_slug = _fold(slug)
    for entry in cfg.get("slug_style_terms") or []:
        pair = _split_alias(str(entry))
        if pair is not None:
            term, mapped = pair[0], (pair[1] or pair[0])
        else:
            term = str(entry).strip()
            mapped = term
        if term and _fold(term) in folded_slug:
            return mapped, f"rundown 類型空白，依 slug 判定為「{mapped}」"

    vid = str(video_id or "").strip()
    if vid:
        last = vid.rsplit("-", 1)[-1].strip()
        if last:
            for entry in cfg.get("video_id_styles") or []:
                pair = _split_alias(str(entry))
                if pair and pair[0] and pair[1] and pair[0].lower() == last.lower():
                    return pair[1], f"rundown 類型空白，依影像編號 {vid} 判定為「{pair[1]}」"

    return "", ""


def title_prefix(note: str, style: str, title: str) -> str:
    """獨家》 when the 編輯備註 marks an exclusive, else 最新》 for a breaking style; nothing when the
    title already starts with one (core/src/clean.rs title_prefix, with the tool's config)."""
    a = _annotations()
    ex_terms = a.get("exclusive_terms") or ["獨"]
    ex = a.get("exclusive_prefix") or "獨家》"
    latest = a.get("latest_prefix") or "最新》"
    styles = a.get("latest_styles") or ["live", "slive", "sl", "4G", "SNG", "推播", "連線", "旋風", "閃電", "海神",
                                         "DL", "DLIVE", "直進"]
    note = note.strip()
    if any(t and t in note for t in ex_terms):
        chosen = ex
    elif any(style_key(s) == style_key(style) for s in styles):
        chosen = latest
    else:
        return ""
    head = title.lstrip()
    return "" if head.startswith(chosen) or head.startswith(ex) or head.startswith(latest) else chosen


def headline(nsml: str) -> str:
    """The title the script tool writes for a story (core/src/parse.rs parse_body + punctuation.rs
    normalize_title, with the tool's config): the T2 line under the first [BAR_…大] card, or under the
    first [BAR…] card when there is no big one; straight quotes paired into 「」 and a few half-width
    marks made full-width; dots kept."""
    lines = [_unescape(m[1] or "").strip() for m in _AP_RE.finditer(nsml)]
    idx = next((i for i, l in enumerate(lines) if _BIG_BAR.match(l)), None)
    if idx is None:
        idx = next((i for i, l in enumerate(lines) if _ANY_BAR.match(l)), None)
    if idx is None:
        return ""
    title = ""
    for l in lines[idx + 1:]:
        if not l:
            continue
        if l.startswith("["):
            break
        if l[:2] in ("T2", "t2") and l[2:].strip():
            title = l[2:].strip()
            break
    out, opening = [], True
    for ch in title:
        if ch == '"':
            out.append("「" if opening else "」")
            opening = not opening
        else:
            out.append(_HALF_TO_FULL.get(ch, ch))
    return "".join(out)


def _note_terms() -> list[tuple[list[str], str]]:
    """The script tool's own 編輯備註 rules (its config.toml), blocked kinds only: 勿上網, 版權問題."""
    a = _annotations()
    return [(a.get("no_upload_terms") or ["勿上網", "勿上YT", "勿YT", "不上YT", "不上網", "不po網", "版權勿上",
                                         "不要上網", "勿網", "網勿"], a.get("no_upload_label") or "(勿上網)"),
            (a.get("copyright_terms") or ["未授權", "不授權", "版權問題"], a.get("copyright_label") or "(版權問題)")]


def _scan_stories(day: date) -> dict[str, tuple[int, str, str, str]]:
    """slug -> (modify-date, 編輯備註, tool headline, video-id) from newest local NSML copies."""
    folder = TOOL_DIR / "search" / f"{day:%Y%m%d}" / "stories"
    if not folder.exists():
        return {}
    rules = filter_rules()
    newest: dict[str, tuple[int, str, str, str]] = {}
    for f in folder.glob("*.nsml"):
        key = str(f)
        try:
            mt = f.stat().st_mtime
            c = _story_cache.get(key)
            if c is None or c[0] != mt:
                t = f.read_text(encoding="utf-8", errors="replace")
                g = {k: (_unescape(m[1]).strip() if (m := r.search(t)) else "") for k, r in _NSML_FIELD.items()}
                eff_style, _ = infer_style(g["v-style"], g["title"], g["video-id"], g["v-editnote"], rules=rules)
                h = headline(t)
                c = (
                    mt,
                    g["title"],
                    g["v-editnote"],
                    int(g["modify-date"] or 0),
                    title_prefix(g["v-editnote"], eff_style, h) + h,
                    g["video-id"],
                )
                _story_cache[key] = c
        except (OSError, ValueError):
            continue
        _, slug, note, mod, head, vid = c
        if slug and (slug not in newest or mod >= newest[slug][0]):
            newest[slug] = (mod, note, head, vid)
    return newest


def stories(day: date) -> dict[str, tuple[str, str]]:
    """slug -> (編輯備註, tool headline) from the newest local copy of each iNEWS story of the day
    (the script tool's own copies under search/YYYYMMDD/stories)."""
    return {s: (n, h) for s, (_, n, h, _) in _scan_stories(day).items()}


def story_video_ids(day: date) -> dict[str, str]:
    """slug -> 影像編號 (`video-id`) from the newest local NSML copy of each story of the day."""
    return {s: vid for s, (_, _, _, vid) in _scan_stories(day).items() if vid}


def blocked_by_note(day: date, found: dict[str, tuple[str, str]] | None = None) -> dict[str, str]:
    """slug -> "(勿上網) 編輯備註「…」" for stories whose newest iNEWS copy has a do-not-publish 編輯備註.

    Same rule as the script tool's slug marker (core/src/clean.rs slug_marker): a note containing any
    no-upload term is (勿上網), else a copyright term is (版權問題).
    """
    found = stories(day) if found is None else found
    rules = _note_terms()
    out = {}
    for slug, (note, _) in found.items():
        folded_note = _fold(note) if note else ""
        if not folded_note:
            continue
        for terms, label in rules:
            if any(t and _fold(t) in folded_note for t in terms):
                out[slug] = f"{label} 編輯備註「{note}」"
                break
    return out


SECTION_RE = re.compile(r"^(\d{4}-\d\d-\d\d \d\d:\d\d:\d\d) \[自動\] 節次 (\d{4})")
SECTION_RANGE_RE = re.compile(
    r"^(\d{4}-\d\d-\d\d \d\d:\d\d:\d\d) \[自動\] 節次 (\d{4})(?:（[^）]*）)?｜範圍 "
    r"(\d{2}:\d{2}:\d{2})（[^）]*）～ (\d{2}:\d{2}:\d{2})（"
)
SWEEP_RANGE_RE = re.compile(
    r"補掃 (\d{4})：範圍 (\d{2}:\d{2}:\d{2})（[^）]*）～ (\d{2}:\d{2}:\d{2})（"
)


def sections(day: date, log_dir: Path = LOG_DIR, start: str | None = None) -> list[tuple[datetime, str]]:
    """The tool's own show changes ("[自動] 節次 1200"), in log order: the show it writes into from then on.
    It changes show early when the next show's first story comes (1100 → 1200 at 11:40)."""
    out: list[tuple[datetime, str]] = []
    for line in log_lines(day, log_dir, start):
        m = SECTION_RE.match(line)
        if m and (not out or out[-1][1] != m[2]):
            out.append((datetime.strptime(m[1], "%Y-%m-%d %H:%M:%S"), m[2]))
    return out


def section_at(secs: list[tuple[datetime, str]], when: datetime) -> str:
    show = ""
    for t, s in secs:
        if t > when:
            break
        show = s
    return show


AIRED_RE = re.compile(r"^(\d{4}-\d\d-\d\d \d\d:\d\d:\d\d) \[(?:自動|手動)\] 節次 .*?最後納入 (\d\d:\d\d:\d\d) ([^｜]+?)｜")


def aired(day: date, log_dir: Path = LOG_DIR, start: str | None = None) -> dict[str, list[tuple[datetime, datetime]]]:
    """slug -> [(logged at, rundown time)] from the tool's "最後納入 06:54:01 slug": the rundown's time of the
    last story it took in as aired (the rundown runs up to a minute ahead of ch04)."""
    out: dict[str, list[tuple[datetime, datetime]]] = {}
    for line in log_lines(day, log_dir, start):
        m = AIRED_RE.match(line)
        if m:
            logged = datetime.strptime(m[1], "%Y-%m-%d %H:%M:%S")
            t = datetime.combine(logged.date(), datetime.strptime(m[2], "%H:%M:%S").time())
            if t > logged + timedelta(hours=1):
                t -= timedelta(days=1)                      # a time before midnight logged after it
            out.setdefault(m[3].strip(), []).append((logged, t))
    return out


def aired_before(airs: dict[str, list[tuple[datetime, datetime]]], slug: str, when: datetime) -> datetime | None:
    """The rundown time the tool last took this slug in as aired, by `when`."""
    got = [t for logged, t in airs.get(slug, []) if logged <= when and t <= when]
    return max(got) if got else None


RENEWED_RE =re.compile(r"^\S+ \S+ \[比對\] 前一天有同 slug，當新稿寫：([^｜]+)｜")


def renewed(day: date, log_dir: Path = LOG_DIR, start: str | None = None) -> set[str]:
    """Slugs the tool found were written yesterday too but are a new story today (title changed)."""
    out = set()
    for line in log_lines(day, log_dir, start):
        m = RENEWED_RE.match(line)
        if m:
            out.add(m[1].strip())
    return out


TAPE_LOOKBACK_DAYS = 14
_tape_file_cache: dict[str, tuple[float, int, list[tuple[str, Tape]]]] = {}
_TAPE_CACHE_MAX = 40


def _parse_tape_file(path: Path) -> list[tuple[str, Tape]]:
    rows: list[tuple[str, Tape]] = []
    for line in path.read_text(encoding="utf-8", errors="replace").splitlines():
        p = line.split("\t")
        if line.startswith("#") or len(p) < 10 or p[0] == "file":
            continue
        try:
            tape = Tape(p[0], float(p[4]), datetime.strptime(p[7], "%Y-%m-%d %H:%M:%S"))
            if len(p) >= 12 and p[10] and float(p[10]) >= 0 and len(p[11]) == 32 * 18 * 2:
                tape.head_offset, tape.head = float(p[10]), bytes.fromhex(p[11])
                if len(p) >= 13 and len(p[12]) == 32 * 18 * 2:
                    tape.head2 = bytes.fromhex(p[12])
            if len(p) >= 15 and p[13] and float(p[13]) >= 0 and len(p[14]) == 32 * 18 * 2:
                tape.tail_offset, tape.tail = float(p[13]), bytes.fromhex(p[14])
                if len(p) >= 16 and len(p[15]) == 32 * 18 * 2:
                    tape.tail2 = bytes.fromhex(p[15])
            rows.append((p[3], tape))
        except ValueError:
            continue
    return rows


def load_tapes(days: list[date], tape_dir: Path | str = TAPE_DIR) -> dict[str, list[Tape]]:
    out: dict[str, list[Tape]] = {}
    if not str(tape_dir).strip():
        return out                       # 沒設定 2B 資料夾：每則都當作沒有帶子
    active_keys: set[str] = set()
    for d in days:
        path = Path(tape_dir) / f"{d:%Y%m%d}.txt"
        key = str(path)
        try:
            st = path.stat()
        except OSError:
            continue
        active_keys.add(key)
        cached = _tape_file_cache.get(key)
        if cached is not None and cached[0] == st.st_mtime and cached[1] == st.st_size:
            rows = cached[2]
        else:
            try:
                rows = _parse_tape_file(path)
            except OSError:
                continue
            _tape_file_cache[key] = (st.st_mtime, st.st_size, rows)
        for slug, tape in rows:
            out.setdefault(slug, []).append(tape)
    if len(_tape_file_cache) > _TAPE_CACHE_MAX:
        for k in list(_tape_file_cache):
            if k not in active_keys:
                _tape_file_cache.pop(k, None)
    return out


def tape_for(tapes: dict[str, list[Tape]], slug: str, aired: datetime) -> Tape | None:
    """The newest tape of this slug made before it was aired (a re-made tape replaces the old one)."""
    cands = [t for t in tapes.get(slug, []) if t.modified <= aired + timedelta(minutes=2)]
    return max(cands, key=lambda t: t.modified) if cands else None


_HEADER_TIME_RE = re.compile(r"(?:^|\s)\d{1,2}:\d{2}:\d{2}(?:\s|$)")


def _fold_ws(s: str) -> str:
    """Fold fullwidth ASCII/space to halfwidth and collapse whitespace (mirrors core/src/text_fold.rs)."""
    folded = "".join(
        chr(ord(c) - 0xFEE0) if "\uff01" <= c <= "\uff5e" else (" " if c == "\u3000" else c)
        for c in s
    )
    return " ".join(folded.split())


def load_collab_titles(day: date, tool_dir: Path | None = None) -> list[dict]:
    """Read collab doc title snapshots written by the script tool (`collab-titles/YYYYMMDD.json`)."""
    import json
    path = (tool_dir or TOOL_DIR) / "collab-titles" / f"{day:%Y%m%d}.json"
    if not path.is_file():
        return []
    try:
        data = json.loads(path.read_text(encoding="utf-8-sig"))
    except (OSError, ValueError):
        return []
    entries = data.get("entries") if isinstance(data, dict) else None
    return [e for e in entries if isinstance(e, dict)] if isinstance(entries, list) else []


def collab_title_for(entries: list[dict], slug: str, show: str = "") -> tuple[str, float] | None:
    """Return `(latest_title, changed_at)` for `slug` from collab title entries, or None when absent.

    Matches `slug` at a token boundary before the header's `HH:MM:SS` timestamp, allowing human prefixes
    like `00` / `UP` / `(抓新)` without false-matching shorter substrings (e.g. `氣象` vs `氣象署預報1015`).
    """
    needle = _fold_ws(slug)
    if not needle or not entries:
        return None
    hits: list[dict] = []
    for e in entries:
        header = _fold_ws(str(e.get("header") or ""))
        title = str(e.get("title") or "").strip()
        if not header or not title:
            continue
        tm = _HEADER_TIME_RE.search(header)
        head_part = header[:tm.start()].rstrip() if tm else header
        start = 0
        matched = False
        while True:
            idx = head_part.find(needle, start)
            if idx < 0:
                break
            end = idx + len(needle)
            if end == len(head_part) or head_part[end] == " ":
                matched = True
                break
            start = idx + 1
        if matched:
            hits.append(e)
    if not hits:
        return None
    show_hour = show[:2] if len(show) == 4 and show.isdigit() else ""
    if show_hour:
        same_show = [e for e in hits if str(e.get("show_hour") or "") == show_hour]
        if same_show:
            hits = same_show
    chosen = hits[-1]
    try:
        changed_at = float(chosen.get("changed_at") or 0)
    except (TypeError, ValueError):
        changed_at = 0.0
    return str(chosen.get("title") or "").strip(), changed_at
