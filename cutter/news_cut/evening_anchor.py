"""Anchor lead-in start detection and previous-SOT blue-bar tail avoidance for evening cutting."""
from __future__ import annotations

import shutil
import subprocess
import tempfile
from difflib import SequenceMatcher
from pathlib import Path

from PIL import Image

from .cut_config import load_config  # noqa: F401
from .cutting import Texts, _other_row, _transitions, row_score
from .index import TAG_BOX, Row, _ratio
from .locate import is_signoff
from .recording import DEFAULT_FFMPEG, FRAME, NO_WINDOW, Segment, format_clock, open_range_args

ANCHOR_SEARCH_MAX = 75.0       # 往前找主播導讀最多這麼遠（秒）
ANCHOR_MIN_LEAD = 1.5          # 主播導讀短於這個視為無導讀或需檢查
AD_MIN_NO_BAR_ROWS = 8         # 連續無標題條達這麼多格（約 12 秒）才視為廣告/片頭（避開 3-6 秒棚內動畫）
WEATHER_CREDIT_WORDS = ("氣象", "預報", "天氣")
WEATHER_BAR_WORDS = ("冷氣團", "氣象", "天氣提醒", "降雨")


def _is_signoff_or_weather(r: Row) -> bool:
    txt = r.bar + r.bar2 + r.credit
    return (
        is_signoff(txt)
        or any(w in r.credit for w in WEATHER_CREDIT_WORDS)
        or any(w in r.bar for w in WEATHER_BAR_WORDS)
    )


def _is_my_anchor_lead(r: Row, texts: Texts, cfg: dict) -> bool:
    """True when this keyframe clearly shows THIS story's own headline during studio lead-in
    (including 獨家》 stories whose blue EXCLUSIVE badge triggers `blue_tag=True` in the studio)."""
    if is_signoff(r.bar + r.bar2 + r.credit):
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
    """Skip leftover blue location tag and dissolve ghosting when frame 0 is >= dirty_min (< clean_max for 2 frames)."""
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
    """Advance frame by frame past any leftover previous-SOT blue location tag at `anchor_t`."""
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
            check=True, timeout=60.0, creationflags=NO_WINDOW,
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
    barrier_kind: str,
    first_my_bar_t: float | None,
) -> tuple[float | None, str]:
    """Pick the frame-exact cut entering the anchor lead-in from candidate transitions."""
    if not cuts:
        return None, "找不到切鏡"
    if barrier_kind in ("package", "signoff"):
        _, last_chg, _ = cuts[0]
        return round(last_chg + FRAME, 3), f"上一則切回棚 ({format_clock(last_chg + FRAME)[:11]})"
    if barrier_kind == "ad":
        target = first_my_bar_t if first_my_bar_t is not None else cuts[-1][1]
        before = [c for c in cuts if c[1] <= target + 0.6]
        chosen = before[-1] if before else cuts[0]
        return round(chosen[1] + FRAME, 3), f"廣告/片頭後切進棚內 ({format_clock(chosen[1] + FRAME)[:11]})"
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
    """Find the exact start of the anchor lead-in immediately preceding `sot_start`."""
    notes: list[str] = []
    search_lo = sot_start - ANCHOR_SEARCH_MAX
    if prev_sot_end is not None and search_lo < prev_sot_end < sot_start - 0.5:
        search_lo = prev_sot_end - 1.5

    pre = [r for r in rows if search_lo <= r.t < sot_start - 0.15]
    if not pre:
        notes.append("SOT 前無索引格，起點暫用 SOT 起點")
        return sot_start, "無前序索引", notes

    steady_other: set[float] = set()
    for i in range(len(pre) - 1):
        a, b = pre[i], pre[i + 1]
        if _other_row(a, texts, cfg) and _other_row(b, texts, cfg):
            if SequenceMatcher(None, a.text, b.text).ratio() >= 0.6:
                steady_other.add(a.t)
                steady_other.add(b.t)

    barrier_idx: int | None = None
    barrier_kind = ""
    barrier_desc = ""
    no_bar_run = 0
    for i in range(len(pre) - 1, -1, -1):
        r = pre[i]
        # Own headline (incl. 獨家》 with blue_tag=True) means still inside this story's lead-in.
        if _is_my_anchor_lead(r, texts, cfg):
            no_bar_run = 0
            continue

        if _is_no_bar(r) and not r.blue_tag:
            no_bar_run += 1
            if no_bar_run >= AD_MIN_NO_BAR_ROWS:
                end_i = i + no_bar_run - 1
                barrier_idx = end_i
                barrier_kind = "ad"
                barrier_desc = f"廣告/片頭無標題條結束於 {format_clock(pre[end_i].t)[:8]}"
                break
            continue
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
        if prev_sot_end is not None and barrier_t <= prev_sot_end + 2.0 and sot_start - prev_sot_end <= ANCHOR_SEARCH_MAX:
            if barrier_kind in ("package", "signoff", "other_bar") and prev_sot_end >= barrier_t - 0.8:
                barrier_t = prev_sot_end - 0.15
                barrier_kind = "package"
                barrier_desc = f"上一則晚報結尾 {format_clock(prev_sot_end)[:8]}"
                snapped_prev_end = True

    after_barrier = [r for r in pre if r.t > barrier_t]
    my_bars = [r.t for r in after_barrier if row_score(texts, r, cfg) >= 0.45]
    first_my_bar_t = my_bars[0] if my_bars else None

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

    anchor_t, cut_note = _choose_studio_cut(cuts, barrier_kind, first_my_bar_t)
    if anchor_t is None:
        if snapped_prev_end and prev_sot_end is not None:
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
