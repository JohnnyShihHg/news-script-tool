"""Evening bulletin (晚報) automatic cutting: locate anchor lead-in + SOT for each selected story,
skip commercials and excluded stories, merge back-to-back stories seamlessly, and splice into
grouped videos under `<output_root>/<MMDD>/晚報/`.

CLI:
  python -m news_cut evening [YYYY-MM-DD] [--no-render] [--evening PATH] [--groups N]
"""
from __future__ import annotations

import base64
import json
import math
import os
import re
import shutil
import subprocess
import tempfile
import tomllib
import urllib.error
import urllib.request
from concurrent.futures import ThreadPoolExecutor
from dataclasses import asdict, dataclass, field
from datetime import date, datetime, timedelta
from difflib import SequenceMatcher
from pathlib import Path

from PIL import Image, ImageDraw

from . import sources
from .auto import (
    DEFAULTS,
    Index,
    Record,
    Texts,
    _other_row,
    _transitions,
    check_tail,
    covering,
    cut_points,
    day_segments,
    find_story,
    load_config,
    load_rundowns,
    load_tops,
    row_score,
    skip_dissolve_head,
)
from .index import TAG_BOX, Row, _ratio
from .match import bar_score, story_bars
from .recording import DEFAULT_FFMPEG, FRAME, NO_WINDOW, Segment, format_clock, open_range_args, parse_clock
from .render import OUTPUT_FPS, cuda_input_args, resolve_accel, safe_name, video_codec_args

EVENING_FOLDER = "晚報"
EVENING_RENDER_THREADS = 2     # 晚報兩支並行壓縮：P5000 雙 NVENC 接近 2 倍速，P2000 單 NVENC 仍填滿 I/O 空檔且 VRAM < 1.2 GB
DEFAULT_BLOCKED_STYLES = ("SL", "BS", "改BS", "SOBS", "SO", "DRY", "乾", "乾稿", "PRO", "PROMO", "片頭")
DEFAULT_EXCLUDED_TERMS = ("專", "氣象")
LEADING_TAG_RE = re.compile(r"^(?:[（(][^）)\s]{1,6}[）)]|【[^】\s]{1,6}】|\[[^\]\s]{1,6}\])+\s*")

ANCHOR_SEARCH_MAX = 75.0       # 往前找主播導讀最多這麼遠（秒）
ANCHOR_MIN_LEAD = 1.5          # 主播導讀短於這個視為無導讀或需檢查
AD_MIN_NO_BAR_ROWS = 8         # 連續無標題條達這麼多格（約 12 秒）才視為廣告/片頭（避開 3-6 秒棚內虛擬字卡/頭條焦點動畫）
MERGE_GAP_MAX = 2.5            # 相鄰兩則（上一則 SOT 結束到下一則主播開始）間隔小於此值則直接合併連續截出
SPLICE_FADE_SEC = 0.015        # 跳段拼接處的微淡入淡出（15ms）避免音訊爆音
WEATHER_CREDIT_WORDS = ("氣象", "預報", "天氣")
WEATHER_BAR_WORDS = ("冷氣團", "氣象", "天氣提醒", "降雨")
SIGNOFF_WORDS = ("報導", "報尊", "報專")
PREFIX_RE = re.compile(r"^(最新|獨家|快訊)》")


def fold_style(text: str) -> str:
    return "".join(
        chr(ord(c) - 0xFEE0) if "\uff01" <= c <= "\uff5e" else c
        for c in str(text or "")
    ).strip().upper()


def load_evening_rules(config_path: Path | None = None) -> dict:
    """Read `[evening]` and `[annotations]` prefix rules from the script tool's config.toml."""
    path = config_path or (sources.TOOL_DIR / "config" / "config.toml")
    raw: dict = {}
    try:
        raw = tomllib.loads(path.read_text(encoding="utf-8"))
    except (OSError, ValueError):
        pass
    ev = raw.get("evening", {}) if isinstance(raw, dict) else {}
    ann = raw.get("annotations", {}) if isinstance(raw, dict) else {}
    blocked = list(ev["blocked_styles"]) if "blocked_styles" in ev and isinstance(ev["blocked_styles"], list) else list(DEFAULT_BLOCKED_STYLES)
    excluded = list(ev["excluded_terms"]) if "excluded_terms" in ev and isinstance(ev["excluded_terms"], list) else list(DEFAULT_EXCLUDED_TERMS)
    return {
        "blocked_styles": blocked,
        "excluded_terms": excluded,
        "window_start": str(ev.get("window_start") or "18:30"),
        "window_end": str(ev.get("window_end") or "19:30"),
        "inews_show": str(ev.get("inews_show") or "1800"),
        "exclusive_prefix": str(ann.get("exclusive_prefix") if "exclusive_prefix" in ann else "獨家》"),
        "latest_prefix": str(ann.get("latest_prefix") if "latest_prefix" in ann else "最新》"),
    }


def is_evening_style_allowed(style: str, blocked_styles: list[str]) -> bool:
    s = fold_style(style)
    if not s:
        return True
    return not any(fold_style(b) == s for b in blocked_styles)


def is_evening_excluded(slug: str, group: str, excluded_terms: list[str]) -> bool:
    """Single-char terms (e.g. '專') match slug prefix (ignoring leading (寰)/【二】 tags) or group substring;
    multi-char terms (e.g. '氣象') match anywhere in slug or group."""
    s = fold_style(slug)
    s_stripped = LEADING_TAG_RE.sub("", s)
    g = fold_style(group)
    for raw in excluded_terms:
        t = fold_style(raw)
        if not t:
            continue
        if len(t) == 1:
            if s.startswith(t) or s_stripped.startswith(t) or t in g:
                return True
        else:
            if t in s or t in g:
                return True
    return False


def evening_group_sizes(n: int, forced_groups: int | None = None) -> list[int]:
    """Same grouping rule as app/src/logic.js eveningGroupSizes (extra items go to later groups)."""
    if n <= 0:
        return []
    if forced_groups is not None and forced_groups >= 1:
        groups = min(forced_groups, n)
    elif n <= 8:
        return [n]
    else:
        groups = max(2, math.ceil(n / 10))
    base = n // groups
    extra = n % groups
    return [base + (1 if g >= groups - extra else 0) for g in range(groups)]


def split_groups(items: list, forced_groups: int | None = None) -> list[list]:
    out = []
    at = 0
    for size in evening_group_sizes(len(items), forced_groups):
        out.append(items[at:at + size])
        at += size
    return out


def load_evening_items(
    evening_path: Path | None = None,
    rules: dict | None = None,
    day: date | None = None,
) -> tuple[date, str, list[dict], list[dict]]:
    """Load evening.json and return (day, anchor, kept_items, dropped_items)."""
    path = evening_path or (sources.TOOL_DIR / "config" / "evening.json")
    data = json.loads(path.read_text(encoding="utf-8-sig"))
    ev_day = date.fromisoformat(data.get("date") or data.get("itemsDate") or date.today().isoformat())
    if day is not None and ev_day != day:
        raise ValueError(f"evening.json 日期是 {ev_day.isoformat()}，與指定日期 {day.isoformat()} 不符")
    anchor = str(data.get("anchor") or "").strip()
    rules = rules or load_evening_rules()
    kept, dropped = [], []
    for item in data.get("items", []):
        slug = str(item.get("slug") or "").strip()
        style = str(item.get("style") or "").strip()
        group = str(item.get("group") or "").strip()
        if not item.get("included"):
            dropped.append({**item, "drop_reason": "未勾選"})
            continue
        if not is_evening_style_allowed(style, rules["blocked_styles"]):
            dropped.append({**item, "drop_reason": f"樣式排除（{style}）"})
            continue
        if is_evening_excluded(slug, group, rules["excluded_terms"]):
            dropped.append({**item, "drop_reason": "關鍵詞排除（氣象/專題）"})
            continue
        kept.append(item)
    def _time_sort_key(item: dict) -> tuple[int, str]:
        raw = str(item.get("time") or "").strip()
        if not raw:
            return (1, "")
        m = re.match(r"^(\d{1,2}):(\d{2})(?::(\d{2}))?", raw.replace("：", ":"))
        if m:
            return (0, f"{int(m[1]):02d}:{m[2]}:{m[3] or '00'}")
        return (0, raw)

    kept.sort(key=_time_sort_key)
    return ev_day, anchor, kept, dropped


@dataclass
class EveningClip:
    slug: str
    title: str
    style: str
    air_time: str
    group_index: int
    anchor_start: float | None = None
    sot_start: float | None = None
    sot_end: float | None = None
    anchor_clock: str = ""
    sot_start_clock: str = ""
    sot_end_clock: str = ""
    lead_seconds: float = 0.0
    total_seconds: float = 0.0
    check: str = ""
    reason: str = ""
    barrier: str = ""
    notes: list[str] = field(default_factory=list)


@dataclass
class RenderSpan:
    start: float
    end: float
    start_clock: str
    end_clock: str
    slugs: list[str] = field(default_factory=list)


def _is_signoff_or_weather(r: Row) -> bool:
    txt = r.bar + r.bar2 + r.credit
    return (
        any(w in txt for w in SIGNOFF_WORDS)
        or any(w in r.credit for w in WEATHER_CREDIT_WORDS)
        or any(w in r.bar for w in WEATHER_BAR_WORDS)
    )


def _is_my_anchor_lead(r: Row, texts: Texts, cfg: dict) -> bool:
    """True when this keyframe clearly shows THIS story's own headline during studio lead-in
    (including 獨家》 stories whose blue EXCLUSIVE badge triggers `blue_tag=True` in the studio)."""
    if any(w in (r.bar + r.bar2 + r.credit) for w in SIGNOFF_WORDS):
        return False
    return row_score(texts, r, cfg) >= 0.45


def _matches_other_story(r: Row, texts: Texts, others: list[Texts], cfg: dict) -> bool:
    if len(r.text) < 8 and len(r.top) < 4:
        return False
    mine = row_score(texts, r, cfg)
    for ob in others:
        sc = row_score(ob, r, cfg)
        if sc >= max(0.55, mine + 0.12):
            return True
    return False


def _is_no_bar(r: Row) -> bool:
    return (not r.has_bar) and len(r.bar2.strip()) < 4


def _is_soft_blue(p: tuple[int, int, int]) -> bool:
    """Detect saturated or partially-dissolved blue SOT location badge pixels (480x270)."""
    return p[2] > 95 and p[2] - max(p[0], p[1]) > 35


def _first_clean_frame_index(tag_ratios: list[float], dirty_min: float = 0.35, clean_max: float = 0.20) -> int:
    """When frame 0 still carries the previous SOT's blue location tag (>= dirty_min), return the index
    of the first cleanly studio frame (< clean_max for 2 consecutive frames) to skip any leftover tail
    and dissolve ghosting. Returns 0 when frame 0 is already clean or no clean frame is found."""
    if not tag_ratios or tag_ratios[0] < dirty_min:
        return 0
    for i, r in enumerate(tag_ratios):
        if r < clean_max:
            if i + 1 >= len(tag_ratios) or tag_ratios[i + 1] < clean_max:
                return i
    return 0


def _advance_past_package_tail(
    segs: list[Segment],
    anchor_t: float,
    max_t: float,
    cfg: dict,
    scan_max: float = 3.5,
) -> tuple[float, int]:
    """If `anchor_t` still lands inside the previous SOT's tail or dissolve (e.g. `_transitions` fired
    on fast motion inside the previous package before the actual cut back to studio), advance frame by
    frame until the previous package's blue location tag has completely disappeared."""
    hi = min(anchor_t + scan_max, max_t)
    if hi <= anchor_t + FRAME * 2:
        return anchor_t, 0
    work = Path(tempfile.mkdtemp(prefix="evtail_"))
    try:
        ffmpeg = cfg.get("ffmpeg") or DEFAULT_FFMPEG
        subprocess.run(
            [ffmpeg, "-hide_banner", "-loglevel", "error", "-y",
             *open_range_args(segs, anchor_t, hi, work, skip_ahead=True, ffmpeg=ffmpeg),
             "-vf", "bwdif=mode=send_frame:parity=tff,scale=480:270",
             "-fps_mode", "passthrough", "-q:v", "3", str(work / "f%04d.jpg")],
            check=True, creationflags=NO_WINDOW,
        )
        ratios: list[float] = []
        for f in sorted(work.glob("f*.jpg")):
            with Image.open(f) as im:
                crop = im.convert("RGB").crop(TAG_BOX)
                pixels = list(getattr(crop, "get_flattened_data", crop.getdata)())
                ratios.append(_ratio(pixels, _is_soft_blue))
        adv = _first_clean_frame_index(ratios)
        if adv > 0:
            return round(anchor_t + adv * FRAME, 3), adv
        return anchor_t, 0
    except (OSError, subprocess.SubprocessError):
        return anchor_t, 0
    finally:
        shutil.rmtree(work, ignore_errors=True)


def _choose_studio_cut(
    cuts: list[tuple[float, float, float]],
    segs: list[Segment],
    barrier_kind: str,
    barrier_t: float,
    first_my_bar_t: float | None,
    work: Path,
    cfg: dict,
) -> tuple[float | None, str]:
    """Pick the frame-exact cut entering the anchor lead-in from candidate transitions."""
    if not cuts:
        return None, "找不到切鏡"
    if barrier_kind in ("package", "signoff"):
        # Previous story ended and cut back to the studio: the first cut after barrier is the return to anchor.
        first_new, last_chg, _ = cuts[0]
        return round(last_chg + FRAME, 3), f"上一則切回棚 ({format_clock(last_chg + FRAME)[:11]})"
    if barrier_kind == "ad":
        # Commercial / bumper may have several fast cuts before landing on the quiet studio shot.
        # Prefer the cut closest before (or just around) our story's bar coming up, entering a steady shot.
        target = first_my_bar_t if first_my_bar_t is not None else cuts[-1][1]
        before = [c for c in cuts if c[1] <= target + 0.6]
        chosen = before[-1] if before else cuts[0]
        return round(chosen[1] + FRAME, 3), f"廣告/片頭後切進棚內 ({format_clock(chosen[1] + FRAME)[:11]})"
    # Other story's bar (e.g. previous studio DRY/BS or weather): take cut closest before our bar appears.
    if first_my_bar_t is not None:
        before = [c for c in cuts if c[1] <= first_my_bar_t + 0.6]
        if before:
            chosen = before[-1]
            return round(chosen[1] + FRAME, 3), f"別則後切鏡 ({format_clock(chosen[1] + FRAME)[:11]})"
    chosen = cuts[0]
    return round(chosen[1] + FRAME, 3), f"切鏡 ({format_clock(chosen[1] + FRAME)[:11]})"


def find_anchor_start(
    sot_start: float,
    rows: list[Row],
    segs: list[Segment],
    texts: Texts,
    others: list[Texts],
    cfg: dict,
    prev_sot_end: float | None = None,
) -> tuple[float, str, list[str]]:
    """Find the exact start of the anchor lead-in immediately preceding `sot_start`.

    Walks backwards from `sot_start` through the keyframe index to locate the nearest left barrier:
      1. Previous SOT package (`blue_tag`) or reporter sign-off / weather credit.
      2. Commercial break / bumper / promo (2+ consecutive keyframes without a headline bar).
      3. Another story's headline bar (known rundown story or steady non-matching Chinese bar).
    Then finds the frame-exact cut into the studio between that barrier and this story's first bar.
    """
    notes: list[str] = []
    search_lo = sot_start - ANCHOR_SEARCH_MAX
    if prev_sot_end is not None and search_lo < prev_sot_end < sot_start - 0.5:
        # Never cross into the already-located previous evening story's SOT (only when it aired before this one)
        search_lo = prev_sot_end - 1.5

    pre = [r for r in rows if search_lo <= r.t < sot_start - 0.15]
    if not pre:
        notes.append("SOT 前無索引格，起點暫用 SOT 起點")
        return sot_start, "無前序索引", notes

    # Precompute steady non-matching Chinese bar rows (like cut_bs: 2 consecutive similar other bars)
    steady_other: set[float] = set()
    for i in range(len(pre) - 1):
        a, b = pre[i], pre[i + 1]
        if _other_row(a, texts, cfg) and _other_row(b, texts, cfg):
            if SequenceMatcher(None, a.text, b.text).ratio() >= 0.6:
                steady_other.add(a.t)
                steady_other.add(b.t)

    # Walk backwards from sot_start to find the nearest left barrier.
    barrier_idx: int | None = None
    barrier_kind = ""
    barrier_desc = ""
    no_bar_run = 0
    for i in range(len(pre) - 1, -1, -1):
        r = pre[i]
        # If this keyframe already shows THIS story's own headline (e.g. 獨家》 with blue EXC badge),
        # we are still inside THIS story's anchor lead-in — never stop here as a previous-SOT or ad barrier.
        if _is_my_anchor_lead(r, texts, cfg):
            no_bar_run = 0
            continue

        # Track consecutive no-bar frames: only a long run (>= ~12s) is a commercial break / bumper;
        # short 2-6s gaps are normal studio bar fade-ins or virtual-title animations (e.g. 頭條焦點 / 飛出大字).
        if _is_no_bar(r) and not r.blue_tag:
            no_bar_run += 1
            if no_bar_run >= AD_MIN_NO_BAR_ROWS:
                end_i = i + no_bar_run - 1
                barrier_idx = end_i
                barrier_kind = "ad"
                barrier_desc = f"廣告/片頭無標題條結束於 {format_clock(pre[end_i].t)[:8]}"
                break
            continue
        else:
            no_bar_run = 0

        if r.blue_tag:
            barrier_idx = i
            barrier_kind = "package"
            barrier_desc = f"上一則帶子(地名標) {format_clock(r.t)[:8]}"
            break
        if _is_signoff_or_weather(r):
            barrier_idx = i
            barrier_kind = "signoff"
            barrier_desc = f"上一則結尾/氣象 {format_clock(r.t)[:8]}"
            break
        if _matches_other_story(r, texts, others, cfg) or r.t in steady_other:
            barrier_idx = i
            barrier_kind = "other_bar"
            barrier_desc = f"別則標題條({r.text[:10]}) {format_clock(r.t)[:8]}"
            break

    snapped_prev_end = False
    if barrier_idx is None:
        # No barrier inside ANCHOR_SEARCH_MAX: check if previous evening story ended nearby
        if prev_sot_end is not None and sot_start - prev_sot_end <= ANCHOR_SEARCH_MAX:
            barrier_t = prev_sot_end
            barrier_kind = "package"
            barrier_desc = f"接續上一則晚報結尾 {format_clock(prev_sot_end)[:8]}"
            snapped_prev_end = True
        else:
            my_bars = [r.t for r in pre if row_score(texts, r, cfg) >= 0.45]
            fallback = max(search_lo, (my_bars[0] - 2.0) if my_bars else (sot_start - 15.0))
            notes.append(f"往前 {ANCHOR_SEARCH_MAX:.0f} 秒內找不到明確邊界，從 {format_clock(fallback)[:8]} 推算")
            return round(fallback, 3), "無明確邊界(推算)", notes
    else:
        barrier_t = pre[barrier_idx].t
        # If the immediately preceding located evening story ended right around this barrier,
        # tighten the left bound to its exact sot_end so we don't accidentally pick an internal cut of prev SOT.
        if prev_sot_end is not None and barrier_t <= prev_sot_end + 2.0 and sot_start - prev_sot_end <= ANCHOR_SEARCH_MAX:
            if barrier_kind in ("package", "signoff", "other_bar") and prev_sot_end >= barrier_t - 0.8:
                barrier_t = prev_sot_end - 0.15
                barrier_kind = "package"
                barrier_desc = f"上一則晚報結尾 {format_clock(prev_sot_end)[:8]}"
                snapped_prev_end = True

    # Find first keyframe after barrier showing this story's own bar or top-left title
    after_barrier = [r for r in pre if r.t > barrier_t]
    my_bars = [r.t for r in after_barrier if row_score(texts, r, cfg) >= 0.45]
    first_my_bar_t = my_bars[0] if my_bars else None

    # Search for frame-exact transitions right after the barrier.
    # For package/signoff boundaries the cut back to the studio happens immediately (within ~3s of the barrier),
    # not later when a headline bar pops up or virtual graphic animates.
    cut_lo = max(barrier_t, search_lo)
    if snapped_prev_end and prev_sot_end is not None:
        cut_hi = min(prev_sot_end + 1.5, sot_start - 0.4)
    elif barrier_kind in ("package", "signoff"):
        cut_hi = min(barrier_t + 3.5, sot_start - 0.4)
    else:
        cut_hi = min((first_my_bar_t + 1.5) if first_my_bar_t is not None else (sot_start - 0.4), sot_start - 0.4)
    if cut_hi <= cut_lo + 0.15:
        if sot_start - barrier_t < ANCHOR_MIN_LEAD:
            notes.append(f"與前界僅差 {sot_start - barrier_t:.1f} 秒，視為無主播導讀")
            return sot_start, barrier_desc, notes
        cut_hi = sot_start - 0.3

    work = Path(tempfile.mkdtemp(prefix="evcut_"))
    try:
        cuts = _transitions(segs, cut_lo, cut_hi, work, cfg)
    finally:
        shutil.rmtree(work, ignore_errors=True)

    anchor_t, cut_note = _choose_studio_cut(cuts, segs, barrier_kind, barrier_t, first_my_bar_t, work, cfg)
    if anchor_t is None:
        if snapped_prev_end and prev_sot_end is not None:
            # Exact cut back to studio was already aligned by prev_sot_end's end_snap
            anchor_t = round(prev_sot_end + 0.15, 3)
            notes.append(f"{barrier_desc} → 緊接上一則結尾回棚 ({format_clock(anchor_t)[:11]})")
        elif first_my_bar_t is not None:
            anchor_t = round(max(barrier_t + 0.5, first_my_bar_t - 0.8), 3)
            notes.append(f"{barrier_desc}；無明顯切鏡，以本則標題條出現前推算 ({format_clock(anchor_t)[:11]})")
        else:
            anchor_t = round(min(sot_start, barrier_t + 1.0), 3)
            notes.append(f"{barrier_desc}；無切鏡且無前導標題條，取邊界後 1 秒")
    else:
        notes.append(f"{barrier_desc} → {cut_note}")

    if barrier_kind in ("package", "signoff") and anchor_t < sot_start - 0.5:
        clean_t, adv = _advance_past_package_tail(segs, anchor_t, sot_start - 0.4, cfg)
        if adv > 0:
            anchor_t = clean_t
            notes.append(f"避開前則收尾藍條（後移 +{adv} 格 → {format_clock(anchor_t)[:11]}）")

    if sot_start - anchor_t < ANCHOR_MIN_LEAD:
        notes.append(f"導讀過短 ({sot_start - anchor_t:.1f}s)")
    return anchor_t, barrier_desc, notes


def merge_spans(clips: list[EveningClip], gap_max: float = MERGE_GAP_MAX) -> list[RenderSpan]:
    """Merge contiguous located clips that aired back-to-back without commercials or skipped stories."""
    valid = [c for c in clips if c.anchor_start is not None and c.sot_end is not None and c.sot_end > c.anchor_start]
    valid.sort(key=lambda c: c.anchor_start)
    spans: list[RenderSpan] = []
    for c in valid:
        a, b = c.anchor_start, c.sot_end
        if spans and a - spans[-1].end <= gap_max:
            spans[-1].end = max(spans[-1].end, b)
            spans[-1].end_clock = format_clock(spans[-1].end)
            spans[-1].slugs.append(c.slug)
        else:
            spans.append(RenderSpan(a, b, format_clock(a), format_clock(b), [c.slug]))
    return spans


def _build_render_spans_cmd(
    segs: list[Segment],
    spans: list[RenderSpan],
    bar_png: str,
    out: Path,
    work: Path,
    ffmpeg: str,
    audio_track: int,
    use_nvenc: bool,
    use_cuda: bool,
) -> list[str]:
    video = video_codec_args(use_nvenc)
    cmd = [ffmpeg, "-hide_banner", "-loglevel", "error", "-y"]
    v_filters = []
    a_filters = []
    concat_inputs = []
    n = len(spans)
    for i, sp in enumerate(spans):
        in_args = open_range_args(segs, sp.start, sp.end, work, skip_ahead=True, ffmpeg=ffmpeg)
        if use_cuda:
            cmd += [*cuda_input_args(), *in_args]
            v_filters.append(
                f"[{i}:v:0]bwdif_cuda=mode=send_frame:parity=tff,scale_cuda=format=yuv420p,"
                f"setpts=PTS-STARTPTS,fps={OUTPUT_FPS}[v{i}]"
            )
        else:
            cmd += in_args
            v_filters.append(f"[{i}:v:0]bwdif=mode=send_frame:parity=tff,setpts=PTS-STARTPTS,fps={OUTPUT_FPS}[v{i}]")
        dur = max(round((sp.end - sp.start) / FRAME), 1) * FRAME
        af = ["aresample=async=1:first_pts=0"]
        if i > 0 and dur > 0.2:
            af.append(f"afade=t=in:st=0:d={SPLICE_FADE_SEC:.3f}")
        if i < n - 1 and dur > 0.2:
            af.append(f"afade=t=out:st={max(0.0, dur - SPLICE_FADE_SEC - 0.005):.3f}:d={SPLICE_FADE_SEC:.3f}")
        a_filters.append(f"[{i}:a:{audio_track}]{','.join(af)}[a{i}]")
        concat_inputs.append(f"[v{i}][a{i}]")
    cmd += ["-i", bar_png]
    bar_idx = n
    parts = v_filters + a_filters
    if n > 1:
        parts.append(f"{''.join(concat_inputs)}concat=n={n}:v=1:a=1[vc][ac]")
        v_out, a_out = "[vc]", "[ac]"
    else:
        v_out, a_out = "[v0]", "[a0]"
    if use_cuda:
        parts.append(f"[{bar_idx}:v]scale=1920:1080,format=yuva420p,hwupload_cuda[b]")
        parts.append(f"{v_out}[b]overlay_cuda=eof_action=repeat[o]")
        pix_args: list[str] = []
    else:
        parts.append(f"[{bar_idx}:v]scale=1920:1080,format=yuva420p[b]")
        parts.append(f"{v_out}[b]overlay=eof_action=repeat:format=yuv420[o]")
        pix_args = ["-pix_fmt", "yuv420p"]
    graph = ";".join(parts)
    cmd += [
        "-filter_complex", graph,
        "-map", "[o]", "-map", a_out,
        *video, *pix_args,
        "-c:a", "aac", "-b:a", "192k",
        "-movflags", "+faststart",
        str(out),
    ]
    return cmd


def render_spans(
    segs: list[Segment],
    spans: list[RenderSpan],
    bar_png: str,
    out: Path,
    ffmpeg: str = DEFAULT_FFMPEG,
    audio_track: int = 0,
    nvenc: bool | None = None,
    cuda: bool | None = None,
) -> Path:
    """Render one or more continuous spans into a single BAR-overlaid mp4 with direct splice concat."""
    if not spans:
        raise ValueError("沒有可輸出的影片區段")
    out.parent.mkdir(parents=True, exist_ok=True)
    work = Path(tempfile.mkdtemp(prefix="evrender_"))
    try:
        use_nvenc, use_cuda = resolve_accel(ffmpeg, nvenc=nvenc, cuda=cuda)
        cmd = _build_render_spans_cmd(
            segs, spans, bar_png, out, work, ffmpeg, audio_track, use_nvenc, use_cuda
        )
        try:
            subprocess.run(cmd, check=True, creationflags=NO_WINDOW)
        except subprocess.CalledProcessError:
            if not use_cuda or cuda is True:
                raise
            fallback_nvenc, _ = resolve_accel(ffmpeg, nvenc=nvenc, cuda=False)
            fallback_cmd = _build_render_spans_cmd(
                segs, spans, bar_png, out, work, ffmpeg, audio_track, fallback_nvenc, False
            )
            subprocess.run(fallback_cmd, check=True, creationflags=NO_WINDOW)
        return out
    finally:
        shutil.rmtree(work, ignore_errors=True)


def evening_output_dir(root: Path, day: date) -> Path:
    """Hardcoded output directory: `<output_root>/<MMDD>/晚報/`."""
    return Path(root) / f"{day:%m%d}" / EVENING_FOLDER


def evening_filename(day: date, anchor: str, group_num: int) -> str:
    prefix = f"{day:%m%d}_{safe_name(anchor)}晚報" if anchor else f"{day:%m%d}晚報"
    return f"{prefix}_{group_num}.mp4"


def evening_thumb_filename(day: date, anchor: str, group_num: int) -> str:
    prefix = f"{day:%m%d}_{safe_name(anchor)}晚報" if anchor else f"{day:%m%d}晚報"
    return f"{prefix}_{group_num}.jpg"


def pick_headline_clip(
    clips: list[EveningClip],
    exclusive_prefix: str = "獨家》",
    latest_prefix: str = "最新》",
) -> EveningClip | None:
    """Same headline priority as app/src/logic.js pickHeadline: 獨家》 -> 最新》 -> first clip."""
    located = [c for c in clips if c.anchor_start is not None and c.sot_start is not None]
    if not located:
        return None
    for prefix in (exclusive_prefix, latest_prefix):
        if prefix:
            hit = next((c for c in located if (c.title or "").strip().startswith(prefix)), None)
            if hit is not None:
                return hit
    return located[0]


def clip_offset_in_rendered(spans: list[RenderSpan], clip: EveningClip) -> tuple[float, float] | None:
    """Return (anchor_offset_sec, sot_offset_sec) of `clip` inside the concatenated group mp4."""
    if clip.anchor_start is None or clip.sot_start is None:
        return None
    acc = 0.0
    for sp in spans:
        if clip.slug in sp.slugs:
            return acc + max(0.0, clip.anchor_start - sp.start), acc + max(0.0, clip.sot_start - sp.start)
        acc += max(0.0, sp.end - sp.start)
    return None


def load_gemini_settings(config_path: Path | None = None) -> tuple[str, str]:
    """Return (api_key, model) from env + config.toml `[gemini]`."""
    api_key = (os.environ.get("NEWS_CUT_GEMINI_KEY") or os.environ.get("GEMINI_API_KEY") or "").strip()
    model = "gemini-3.5-flash-lite"
    path = config_path or (sources.TOOL_DIR / "config" / "config.toml")
    try:
        m = str(tomllib.loads(path.read_text(encoding="utf-8")).get("gemini", {}).get("model") or "").strip()
        if m:
            model = m
    except (OSError, ValueError):
        pass
    return api_key, model


def parse_gemini_frame_pick(text: str, count: int) -> tuple[int | None, str]:
    """Parse Gemini's JSON or plain-text frame choice (1..count) into (0-based index, reason)."""
    raw = str(text or "").strip()
    if raw.startswith("```"):
        raw = re.sub(r"^```[a-zA-Z]*\s*|\s*```$", "", raw).strip()
    try:
        obj = json.loads(raw)
        if isinstance(obj, dict) and "pick" in obj:
            n = int(obj["pick"])
            if 1 <= n <= count:
                return n - 1, str(obj.get("reason") or "").strip()
    except (ValueError, TypeError):
        pass
    m = re.search(r"\b(\d{1,2})\b", raw)
    if m:
        n = int(m.group(1))
        if 1 <= n <= count:
            return n - 1, raw[:120]
    return None, f"無法解析 Gemini 回覆：{raw[:100]}"


def pick_best_frame_gemini(
    sheet_path: Path,
    count: int,
    api_key: str,
    model: str = "gemini-3.5-flash-lite",
    timeout: int = 30,
) -> tuple[int, str]:
    """Ask Gemini Vision to pick the best anchor thumbnail frame (1..count) from a numbered contact sheet."""
    if not api_key:
        raise ValueError("未提供 Gemini API key（請設 NEWS_CUT_GEMINI_KEY 或 GEMINI_API_KEY）")
    b64 = base64.b64encode(sheet_path.read_bytes()).decode("ascii")
    prompt = (
        f"這是一張包含 #{1} 到 #{count} 編號的新聞主播導讀截圖網格，要做為 YouTube 晚報影片封面。\n"
        "請選出「最棒的一張」編號，評選標準（依重要性排序）：\n"
        "1. 主播雙眼清楚睜開、眼神自然看鏡頭（絕對不可選閉眼、半閉眼或眨眼）；\n"
        "2. 嘴型與表情自然端莊（優先選閉口微笑或自然神情，避開張大嘴、咧嘴或說話歪嘴）；\n"
        "3. 背景已經完整出現新聞主圖與底部標題條（避開剛進場、過場動畫或還沒上標題條的畫面）；\n"
        "4. 畫面清晰無動態模糊。\n"
        f"請只回傳 JSON：{{\"pick\": 1到{count}之間的整數, \"reason\": \"20字內簡述原因\"}}。"
    )
    payload = {
        "contents": [{
            "parts": [
                {"text": prompt},
                {"inline_data": {"mime_type": "image/jpeg", "data": b64}},
            ]
        }],
        "generationConfig": {
            "temperature": 0.1,
            "responseMimeType": "application/json",
        },
    }
    url = f"https://generativelanguage.googleapis.com/v1beta/models/{model}:generateContent"
    req = urllib.request.Request(
        url,
        data=json.dumps(payload).encode("utf-8"),
        headers={"Content-Type": "application/json", "x-goog-api-key": api_key},
        method="POST",
    )
    with urllib.request.urlopen(req, timeout=timeout) as resp:
        data = json.loads(resp.read().decode("utf-8"))
    cands = data.get("candidates")
    if not isinstance(cands, list) or not cands:
        raise ValueError("Gemini 未回傳候選結果（可能被安全過濾）")
    parts = (cands[0] or {}).get("content", {}).get("parts", [])
    text = "".join(p.get("text", "") for p in parts if isinstance(p, dict))
    idx, reason = parse_gemini_frame_pick(text, count)
    if idx is None:
        raise ValueError(reason)
    return idx, reason


def generate_evening_thumbnail(
    mp4_path: Path,
    spans: list[RenderSpan],
    clips: list[EveningClip],
    out_jpg: Path,
    ffmpeg: str = DEFAULT_FFMPEG,
    api_key: str = "",
    model: str = "gemini-3.5-flash-lite",
    count: int = 12,
    exclusive_prefix: str = "獨家》",
    latest_prefix: str = "最新》",
    log=lambda m: print(m, flush=True),
) -> dict | None:
    """Extract BAR-overlaid anchor frames from the group's headline clip and pick the best cover via Gemini."""
    head = pick_headline_clip(clips, exclusive_prefix=exclusive_prefix, latest_prefix=latest_prefix)
    if head is None:
        return None
    offsets = clip_offset_in_rendered(spans, head)
    if offsets is None:
        return None
    a, b = offsets
    span_len = b - a
    if span_len <= 0.5:
        times = [max(0.0, a)]
    else:
        lo = a + min(1.2, span_len * 0.15)
        hi = max(lo, b - min(0.8, span_len * 0.1))
        n = max(1, min(count, int(max(span_len * 1.5, 1))))
        times = [lo + (hi - lo) * i / max(n - 1, 1) for i in range(n)] if n > 1 else [(lo + hi) / 2]

    work = Path(tempfile.mkdtemp(prefix="evthumb_"))
    try:
        frames: list[Path] = []
        w, h, pad = 480, 270, 24
        cols = 3
        rows_n = math.ceil(len(times) / cols)
        sheet = Image.new("RGB", (cols * w, rows_n * (h + pad)), (15, 15, 15))
        draw = ImageDraw.Draw(sheet)
        for idx, t in enumerate(times):
            jpg = work / f"cand_{idx + 1:02d}.jpg"
            subprocess.run(
                [ffmpeg, "-hide_banner", "-loglevel", "error", "-y", "-ss", f"{t:.3f}",
                 "-i", str(mp4_path), "-frames:v", "1", "-q:v", "2", str(jpg)],
                check=True, creationflags=NO_WINDOW,
            )
            frames.append(jpg)
            im = Image.open(jpg).resize((w, h))
            r_i, c_i = divmod(idx, cols)
            x, y = c_i * w, r_i * (h + pad)
            sheet.paste(im, (x, y + pad))
            draw.text((x + 8, y + 4), f"#{idx + 1}  t={t:.2f}s", fill=(255, 255, 80))
        sheet_path = work / "sheet.jpg"
        sheet.save(sheet_path, quality=92)

        picked_idx = len(frames) * 2 // 3
        method = "fallback"
        reason = ""
        if api_key and len(frames) > 1:
            try:
                picked_idx, reason = pick_best_frame_gemini(sheet_path, len(frames), api_key, model)
                method = f"gemini:{model}"
            except (urllib.error.URLError, TimeoutError, ValueError, KeyError, OSError) as e:
                reason = f"Gemini 挑圖失敗，改用後段預設格（{e}）"
                log(f"[晚報] 封面挑圖警告：{reason}")
        elif not api_key:
            reason = "未設 Gemini API key，改用後段預設格"
            log(f"[晚報] 封面挑圖提示：{reason}")

        out_jpg.parent.mkdir(parents=True, exist_ok=True)
        shutil.copyfile(frames[picked_idx], out_jpg)
        log(f"[晚報] 封面已輸出：{out_jpg.name}（主標 {head.slug}，選 #{picked_idx + 1}/{len(frames)}，{method}）")
        return {
            "output": str(out_jpg),
            "headline_slug": head.slug,
            "headline_title": head.title,
            "picked": picked_idx + 1,
            "candidates": len(frames),
            "offset_seconds": round(times[picked_idx], 3),
            "method": method,
            "reason": reason,
        }
    finally:
        shutil.rmtree(work, ignore_errors=True)


def default_output_root(config_path: Path | None = None) -> Path:
    """Resolve `<cut.root>` from NEWS_CUT_ROOT, else the script tool's config.toml `[cut].root`, else DEFAULTS."""
    env = os.environ.get("NEWS_CUT_ROOT", "").strip()
    if env:
        return Path(env)
    path = config_path or (sources.TOOL_DIR / "config" / "config.toml")
    try:
        cut_root = str(tomllib.loads(path.read_text(encoding="utf-8")).get("cut", {}).get("root") or "").strip()
        if cut_root:
            return Path(cut_root)
    except (OSError, ValueError):
        pass
    return Path(DEFAULTS["output_root"])


def run_evening(
    day: date | None = None,
    do_render: bool = True,
    do_thumb: bool = True,
    evening_path: Path | None = None,
    forced_groups: int | None = None,
    only_group: int | None = None,
    root: Path | None = None,
    log=lambda m: print(m, flush=True),
) -> dict:
    """Run the full evening bulletin pipeline: filter -> locate SOT + anchor -> merge -> render."""
    root = Path(root) if root is not None else default_output_root()
    cfg = load_config(root)
    rules = load_evening_rules()
    ev_day, anchor, kept, dropped = load_evening_items(evening_path, rules, day)
    out_dir = evening_output_dir(root, ev_day)
    out_dir.mkdir(parents=True, exist_ok=True)
    log(f"[晚報] 日期 {ev_day} 主播「{anchor or '未指定'}」：保留 {len(kept)} 則，排除 {len(dropped)} 則，輸出 {out_dir}")

    groups = split_groups(kept, forced_groups)
    segs = day_segments(ev_day, cfg["recording_root"])
    win_lo = parse_clock(rules["window_start"]) - 600.0
    win_hi = parse_clock(rules["window_end"]) + 600.0
    cov = covering(segs, win_lo, win_hi)
    pool = Index(root / "cache", cfg["ffmpeg"], cfg["index_threads"], log, cfg["ocr_workers"])
    try:
        pool.ensure(cov)
        rows = pool.rows_between(segs, win_lo, win_hi)
    finally:
        pool.close()

    rundowns = load_rundowns(ev_day)
    tapes = sources.load_tapes([ev_day - timedelta(days=1), ev_day], cfg["tape_dir"])
    tops = load_tops(ev_day, root, cfg["xml_refresh_minutes"], log, cfg["rundown_url"])

    # Build `others` pool from ALL 1800 rundown stories + ALL evening.json items (including excluded ones)
    all_texts: list[tuple[str, Texts]] = []
    seen_slugs: set[str] = set()
    for r in rundowns.get(ev_day, {}).get(rules["inews_show"], []):
        if r.slug and r.slug not in seen_slugs:
            bs = story_bars(r)
            ts = tops.get(r.slug, [])
            if bs or ts:
                all_texts.append((r.slug, Texts(bs, ts)))
                seen_slugs.add(r.slug)
    for item in kept + dropped:
        sl = str(item.get("slug") or "").strip()
        if sl and sl not in seen_slugs:
            t_clean = PREFIX_RE.sub("", str(item.get("title") or "").strip())
            if t_clean:
                all_texts.append((sl, Texts([t_clean], tops.get(sl, []))))
                seen_slugs.add(sl)

    claimed: dict[int, str] = {}
    all_clips: list[EveningClip] = []
    group_reports: list[dict] = []
    prev_sot_end: float | None = None

    for g_idx, g_items in enumerate(groups, start=1):
        g_clips: list[EveningClip] = []
        for item in g_items:
            slug = str(item["slug"]).strip()
            title = str(item.get("title") or "").strip()
            style = str(item.get("style") or "").strip()
            air_time = str(item.get("time") or "").strip()
            hint = parse_clock(air_time)
            when_dt = datetime.combine(ev_day, datetime.min.time()) + timedelta(seconds=hint)

            clip = EveningClip(slug=slug, title=title, style=style, air_time=air_time, group_index=g_idx)
            r, r_notes = find_story(rundowns, slug, ev_day, hint)
            clip.notes += r_notes
            bars = story_bars(r) if r is not None else []
            if not bars and title:
                bars = [PREFIX_RE.sub("", title)]
            texts = Texts(bars, tops.get(slug, []))

            tp = sources.tape_for(tapes, slug, when_dt)
            if tp is None and r is not None and r.tape_seconds > 0:
                tp = sources.Tape("", r.tape_seconds + cfg["tail_seconds"][0], when_dt)
                clip.notes.append(f"無 2B，用 iNEWS 帶長 {r.tape_seconds} 秒")

            rec = Record(slug=slug, written=air_time, show=rules["inews_show"], style=style, title=title)
            if tp is not None:
                rec.tape_file, rec.tape_seconds = tp.file, tp.seconds
            else:
                clip.reason = "找不到 2B 帶子也無 iNEWS 帶長"
                g_clips.append(clip)
                continue

            hint_a = max(win_lo, hint - 420.0)
            hint_b = min(win_hi, hint + 420.0)
            others = [t for s_other, t in all_texts if s_other != slug]
            sub_rows = [row for row in rows if hint_a - 60 <= row.t <= hint_b + 360]

            cut_points(rec, sub_rows, segs, texts, others, hint_a, hint_b, claimed, cfg, tape=tp)
            if rec.start is not None and rec.end is not None:
                skip_dissolve_head(rec, segs, cfg)
                check_tail(rec, segs, tp, cfg)
                clip.sot_start = rec.start
                clip.sot_end = rec.end
                clip.sot_start_clock = format_clock(rec.start)
                clip.sot_end_clock = format_clock(rec.end)
                clip.check = rec.check
                clip.notes += rec.notes

                anchor_t, barrier_desc, a_notes = find_anchor_start(
                    rec.start, rows, segs, texts, others, cfg, prev_sot_end=prev_sot_end
                )
                clip.anchor_start = anchor_t
                clip.anchor_clock = format_clock(anchor_t)
                clip.barrier = barrier_desc
                clip.lead_seconds = round(rec.start - anchor_t, 2)
                clip.total_seconds = round(rec.end - anchor_t, 2)
                clip.notes += a_notes
                prev_sot_end = rec.end
                log(
                    f"  [G{g_idx}] {slug} ({air_time}) -> 主播 {clip.anchor_clock[:8]} | "
                    f"SOT {clip.sot_start_clock[:8]}~{clip.sot_end_clock[:8]} "
                    f"(導讀 {clip.lead_seconds:.1f}s, 全長 {clip.total_seconds:.1f}s, {clip.check or '未檢'})"
                )
            else:
                clip.reason = rec.reason or "找不到 SOT 切點"
                clip.notes += rec.notes
                log(f"  [G{g_idx}] {slug} ({air_time}) -> 失敗：{clip.reason}")
            g_clips.append(clip)

        all_clips.extend(g_clips)
        spans = merge_spans(g_clips)
        out_path = out_dir / evening_filename(ev_day, anchor, g_idx)
        thumb_path = out_dir / evening_thumb_filename(ev_day, anchor, g_idx)
        group_reports.append({
            "group": g_idx,
            "output": str(out_path),
            "rendered": False,
            "thumbnail": None,
            "story_count": len(g_clips),
            "located_count": sum(1 for c in g_clips if c.anchor_start is not None),
            "total_seconds": round(sum(sp.end - sp.start for sp in spans), 2),
            "spans": [asdict(sp) for sp in spans],
            "clips": [asdict(c) for c in g_clips],
            "_job": (g_idx, spans, g_clips, out_path, thumb_path),
        })

    jobs = [
        rep for rep in group_reports
        if do_render and (only_group is None or only_group == rep["group"]) and rep["_job"][1]
    ]
    if jobs:
        # Warm the accel probe cache once before spawning worker threads (keeps automatic CPU fallback active)
        resolve_accel(cfg["ffmpeg"])
        api_key, gemini_model = load_gemini_settings() if do_thumb else ("", "")

        def _run_group(rep: dict) -> None:
            g_idx, spans, g_clips, out_path, thumb_path = rep["_job"]
            log(f"[晚報] 開始輸出第 {g_idx} 支（{len(spans)} 段連續區間，共 {sum(sp.end - sp.start for sp in spans):.0f} 秒）→ {out_path.name}")
            render_spans(segs, spans, cfg["bar_png"], out_path, cfg["ffmpeg"])
            rep["rendered"] = True
            log(f"[晚報] 完成輸出：{out_path}")
            if do_thumb:
                rep["thumbnail"] = generate_evening_thumbnail(
                    out_path, spans, g_clips, thumb_path, cfg["ffmpeg"],
                    api_key=api_key, model=gemini_model,
                    exclusive_prefix=rules["exclusive_prefix"],
                    latest_prefix=rules["latest_prefix"],
                    log=log,
                )

        workers = min(EVENING_RENDER_THREADS, len(jobs))
        if workers > 1:
            with ThreadPoolExecutor(max_workers=workers) as ex:
                list(ex.map(_run_group, jobs))
        else:
            _run_group(jobs[0])

    for rep in group_reports:
        rep.pop("_job", None)

    report = {
        "date": ev_day.isoformat(),
        "anchor": anchor,
        "output_dir": str(out_dir),
        "kept_count": len(kept),
        "dropped": [{"slug": d.get("slug"), "style": d.get("style"), "time": d.get("time"), "reason": d.get("drop_reason")} for d in dropped],
        "groups": group_reports,
    }
    plan_path = out_dir / "evening_plan.json"
    tmp_plan = plan_path.with_name(f"{plan_path.name}.{os.getpid()}.tmp")
    tmp_plan.write_text(json.dumps(report, ensure_ascii=False, indent=2), encoding="utf-8")
    os.replace(tmp_plan, plan_path)
    return report
