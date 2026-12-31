"""Cut-point detection algorithms for SOT (2B head match / headline bar), BS/SOBS, and LIVE/4G."""
from __future__ import annotations

import math
import re
import subprocess
import sys
import tempfile
from dataclasses import dataclass
from difflib import SequenceMatcher
from pathlib import Path

try:
    import numpy as np
except ImportError:
    np = None

from . import sources, vad
from .cut_config import DRAFT, Record
from .headmatch import choose, corr, decode, earlier_repeat, find_head, tail_head_places
from .index import Row
from .locate import END_BEFORE_DISSOLVE, scene_peaks
from .recording import NO_WINDOW, Segment, ffmpeg_timeout, format_clock, open_range_args
from .rundown import bar_score

CHANGE_W, CHANGE_H = 160, 72    # upper 800 lines of the picture: no bars, no ticker
CHANGE_FPS = 10
PIXEL_DELTA = 14                # gray levels

HEAD_CLEAN_W, HEAD_CLEAN_H = 64, 36
# Main picture area at 64x36: skip top bar/天標 (rows 0..2), location tag/bar/ticker (rows 26..35),
# morning L-frame sidebars (cols 0..7, 56..63), top-left corner card (x < 16, y < 10), and
# top-right logo/breaking column (x >= 46, y < 12), retaining 958 clean-center pixels.
HEAD_CLEAN_ROWS = range(3, 26)
HEAD_CLEAN_COLS = range(8, 56)
HEAD_CLEAN_MASK = tuple(
    y * HEAD_CLEAN_W + x
    for y in HEAD_CLEAN_ROWS
    for x in HEAD_CLEAN_COLS
    if not (x < 16 and y < 10) and not (x >= 46 and y < 12)
)


def _changes(segments: list[Segment], a: float, b: float, work: Path, ffmpeg: str) -> list[tuple[float, float]]:
    """(time, share of pixels changed since the previous frame) at CHANGE_FPS."""
    args = [ffmpeg, "-hide_banner", "-loglevel", "error", *open_range_args(segments, a, b, work, skip_ahead=True, ffmpeg=ffmpeg), "-map", "0:v:0", "-an",
            "-vf", f"bwdif=mode=send_frame:parity=tff,crop=1920:800:0:0,fps={CHANGE_FPS},scale={CHANGE_W}:{CHANGE_H},format=gray",
            "-f", "rawvideo", "-"]
    raw = subprocess.run(
        args, capture_output=True,
        timeout=ffmpeg_timeout(b - a, minimum=60.0, factor=2.0, overhead=30.0, maximum=1800.0),
        creationflags=NO_WINDOW,
    ).stdout
    size = CHANGE_W * CHANGE_H
    n_frames = len(raw) // size
    if n_frames < 2:
        return []
    if np is not None:
        arr = np.frombuffer(raw[:n_frames * size], dtype=np.uint8).reshape(n_frames, size).astype(np.int16)
        shares = (np.abs(arr[1:] - arr[:-1]) > PIXEL_DELTA).mean(axis=1)
        return [(a + i / CHANGE_FPS, float(shares[i - 1])) for i in range(1, n_frames)]
    out = []
    prev = raw[:size]
    for i in range(1, n_frames):
        cur = raw[i * size:(i + 1) * size]
        out.append((a + i / CHANGE_FPS, sum(abs(x - y) > PIXEL_DELTA for x, y in zip(cur, prev)) / size))
        prev = cur
    return out


def change_runs(changes, cfg: dict) -> list[tuple[float, float, bool]]:
    """(first frame, last frame, still picture before) of each whole-picture change."""
    window = int(cfg["quiet_seconds"] * CHANGE_FPS)
    out, i = [], 0
    while i < len(changes):
        if changes[i][1] < cfg["global_change"]:
            i += 1
            continue
        first = i
        while i + 1 < len(changes) and changes[i + 1][1] >= cfg["global_change"]:
            i += 1
        before = [c[1] for c in changes[max(first - window, 0):first]]
        quiet = len(before) >= window // 2 and sum(before) / len(before) < cfg["quiet"]
        out.append((changes[first][0], changes[i][0], quiet))
        i += 1
    return out


@dataclass
class Texts:
    bars: list[str]                     # headline bar lines (T2 of [BAR...])
    tops: list[str]                     # top-left titles (T2 of [天標...])


def row_score(t: Texts, r: Row, cfg: dict) -> float:
    """How much this keyframe's text says it is this story: the bar, or (weaker) the top-left title."""
    cands = [s for s in (r.text, r.bar, r.bar2) if s]
    sc = max((bar_score(t.bars, s) for s in cands), default=0.0)
    if t.tops and len(r.top) >= cfg["top_min_chars"]:
        top = bar_score(t.tops, r.top)
        if top >= cfg["top_match_min"]:
            sc = max(sc, cfg["match_min"] + (top - cfg["top_match_min"]))
    return sc


def bar_chains(rows: list[Row], texts: Texts, others: list[Texts], cfg: dict) -> list[list[Row]]:
    """Runs of keyframes whose headline bar is this story's (and not as much another written story's)."""
    hits = []
    for r in rows:
        if not (r.text or r.bar or r.bar2 or r.top):
            continue
        sc = row_score(texts, r, cfg)
        if sc < cfg["match_min"]:
            continue
        if any(row_score(ob, r, cfg) >= sc - cfg["match_margin"] for ob in others):
            continue
        hits.append(r)
    chains: list[list[Row]] = []
    for r in hits:
        if chains and r.t - chains[-1][-1].t <= cfg["chain_gap"]:
            chains[-1].append(r)
        else:
            chains.append([r])
    return chains


def title_rises(rows: list[Row], s: float, cfg: dict) -> bool:
    """The top-left title or the location tag comes up at s: on screen just after it, nowhere just before it."""
    before = [r for r in rows if s - cfg["rise_before"] <= r.t < s - 0.5]
    after = [r for r in rows if s - 0.5 <= r.t <= s + cfg["rise_after"]]
    if not after:
        return False
    top = lambda r: len(r.top) >= 3
    if any(map(top, after)) and not any(map(top, before)):
        return True
    return any(r.blue_tag for r in after) and not any(r.blue_tag for r in before)


EDGE_CELLS = [(x, y) for y in range(0, 14) for x in (0, 1, 30, 31)] + [(x, 0) for x in range(2, 30)]
_EDGE_IDX = tuple(y * 32 + x for x, y in EDGE_CELLS)
_EDGE_IDX_ARR = np.array(_EDGE_IDX, dtype=np.intp) if np is not None else None


def edge_change(rows: list[Row], s: float, cfg: dict) -> float | None:
    """Mean gray change of the picture's edges (32x18 thumb, above the bar) across a start; None when unknown."""
    before = [r for r in rows if s - 2.2 <= r.t <= s - 0.3 and r.thumb]
    after = [r for r in rows if s + 0.2 <= r.t <= s + cfg["edge_after"] and r.thumb]
    if not before or not after:
        return None
    pb = bytes.fromhex(before[-1].thumb)
    if np is not None:
        idx = _EDGE_IDX_ARR if _EDGE_IDX_ARR is not None else _EDGE_IDX
        pb_arr = np.frombuffer(pb, dtype=np.uint8)[idx].astype(np.int16)
        best = 0.0
        for r in after:
            pa_arr = np.frombuffer(bytes.fromhex(r.thumb), dtype=np.uint8)[idx].astype(np.int16)
            best = max(best, float(np.abs(pb_arr - pa_arr).mean()))
        return best
    best = 0.0
    for r in after:
        pa = bytes.fromhex(r.thumb)
        best = max(best, sum(abs(pb[i] - pa[i]) for i in _EDGE_IDX) / len(_EDGE_IDX))
    return best


def others_bar_after(rows: list[Row], s: float, texts: Texts, others: list[Texts], cfg: dict) -> bool:
    """Just after s the bar row is another story's: its headline, or a reporter's sign-off (SOTs have none)."""
    for r in rows:
        if not s + 0.3 <= r.t <= s + cfg["others_after"]:
            continue
        if any(w in r.text for w in cfg["credit_words"]):
            return True
        if len(r.text) >= cfg["others_min_chars"]:
            mine = bar_score(texts.bars, r.text) if texts.bars else 0.0
            if any(ob.bars and bar_score(ob.bars, r.text) >= max(cfg["match_min"], mine + cfg["match_margin"])
                   for ob in others):
                return True
    return False


def bar_support(rows: list[Row], texts: Texts, t: float, cfg: dict) -> int:
    """Keyframes showing this story's bar or 天標 in the half minute after t."""
    return sum(1 for r in rows if t - 2.0 <= r.t <= t + cfg["head_support_seconds"]
               and (r.text or r.top) and row_score(texts, r, cfg) >= cfg["match_min"])


def bar_starts(rows: list[Row], texts: Texts, a: float, b: float, cfg: dict) -> list[float]:
    """Where this story's bar (or 天標) comes up in [a, b]: the first keyframe of each run, at most three."""
    out: list[float] = []
    last = None
    for r in rows:
        if a <= r.t <= b and (r.text or r.top) and row_score(texts, r, cfg) >= cfg["match_min"]:
            if last is None or r.t - last > 10.0:
                out.append(r.t)
            last = r.t
    return out[:3]


def _resolve_find_head():
    # Honor mock.patch.object(auto, "find_head", ...) when news_cut.auto is loaded.
    auto_mod = sys.modules.get("news_cut.auto")
    return getattr(auto_mod, "find_head", find_head) if auto_mod is not None else find_head


def cut_by_head(rec: Record, rows: list[Row], segs: list[Segment], tape: sources.Tape, texts: Texts,
                hint_a: float, hint_b: float, claimed: dict[int, str], cfg: dict, early: bool = False) -> bool:
    """Start from where ch04 shows the tape's first clean frame (2B scan). True when that settled it."""
    find_head_fn = _resolve_find_head()

    def _retry_head(work: Path, found: list, m, why: str, hi_b: float, extra: list[float], note: str):
        if not extra:
            return found, m, why
        found = found + find_head_fn(rows, segs, hint_a, hi_b, tape.head, tape.head2, work, cfg["ffmpeg"], cfg, extra=extra)
        found.sort(key=lambda x: -(max(x.score, x.score2) + min(x.score, x.score2) if x.score2 > -1 else 2 * x.score))
        m2, _ = choose(found, tape.head2 is not None, lambda t: bar_support(rows, texts, t, cfg), cfg, rec.tape_seconds)
        if m2 is not None:
            rec.notes.append(note)
            return found, m2, ""
        return found, m, why

    with tempfile.TemporaryDirectory(prefix="autocut_") as td:
        work = Path(td)
        found = find_head_fn(rows, segs, hint_a, hint_b, tape.head, tape.head2, work, cfg["ffmpeg"], cfg)
        m, why = choose(found, tape.head2 is not None, lambda t: bar_support(rows, texts, t, cfg), cfg, rec.tape_seconds)
        if m is None and tape.tail is not None and tape.tail_offset is not None and tape.tail_offset > 0:
            # Opening shot missed ~1.5 s keyframes: back-project from steady reporter credit at tape tail.
            tail_extra = tail_head_places(rows, hint_a, hint_b, tape.tail, tape.tail2,
                                          tape.tail_offset, tape.head_offset, cfg)
            found, m, why = _retry_head(work, found, m, why, hint_b, tail_extra, "首幀由片尾幀反推找到")
        if m is None and cfg["head_bar_places"]:
            # First shot shorter than keyframe spacing: probe frame-by-frame after bar appears (up to lead_max).
            lead_span = max(20, min(int(cfg["lead_max"]), 60))
            offsets = tuple(float(k) for k in range(4, lead_span + 1, 8))
            max_t = min(hint_b, rows[-1].t) if (early and rows) else (hint_b if early else float("inf"))
            extra = [t + k for t in bar_starts(rows, texts, hint_a, hint_b, cfg) for k in offsets if t + k <= max_t]
            retry_hi = hint_b if early else hint_b + lead_span + 5.0
            found, m, why = _retry_head(work, found, m, why, retry_hi, extra, "首幀在標題條出現後找到")
        if m is not None and cfg["head_repeat"]:
            lo = max(hint_a, m.t - max(cfg["head_cluster"], rec.tape_seconds - 5.0))
            rep = earlier_repeat(segs, m.t, lo, tape.head, tape.head2, work, cfg["ffmpeg"], cfg)
            if rep is not None and bar_support(rows, texts, rep.t, cfg) >= cfg["head_support_min"]:
                rec.notes.append(f"帶子畫面重複播出，取第一次（原本 {format_clock(m.t)}）")
                m = rep
        if m is not None and early and bar_support(rows, texts, m.t, cfg) < cfg["head_support_min"]:
            return False
        if m is None:
            rec.notes.append(f"帶子首幀在寫入時間附近的 ch04 {why}，改用標題條判斷")
            return False
        start = m.t - tape.head_offset
        tail = cfg["tail_seconds"][0]
        end = start + rec.tape_seconds - tail
        rec.score = round(m.score, 3)
        rec.notes.append(f"起點用帶子首幀比對（相似 {m.score:.2f}，1 秒後 {m.score2:.2f}）")
        spans: list[tuple[float, float]] | None = None
        spans_fetched = False
        next_cuts: list[float] = []
        if cfg["end_snap"]:
            lo, hi = end - cfg["end_snap_before"], end + cfg["end_snap_after"]
            runs = change_runs(_changes(segs, lo - 1.2, hi + 0.2, work, cfg["ffmpeg"]), cfg)
            cuts = [first - cfg["end_before_change"] for first, _, _ in runs if lo <= first - cfg["end_before_change"] <= hi]
            if cuts:
                if len(cuts) > 1:
                    spans = vad.speech_segments(segs, min(cuts) - 2.0, max(cuts) + 2.0, cfg["ffmpeg"])
                    spans_fetched = True
                snapped = vad.pick_gap_cut(cuts, spans, target=end)
                rec.picture_end = round(snapped, 3)
                rec.notes.append(f"結尾對齊畫面切換（{snapped - end:+.1f} 秒）")
                end = snapped
            next_cuts = [first - cfg["end_before_change"] for first, _, _ in runs if first - cfg["end_before_change"] > end + 0.05]
        tape_cap = (start + rec.tape_seconds) if rec.tape_seconds > 0 else float("inf")
        hard_ceiling = min(next_cuts + [tape_cap, start + cfg["length_max"]])
        if not spans_fetched and segs:
            spans = vad.speech_segments(segs, end - 3.0, end + 3.0, cfg["ffmpeg"])
        new_end, delta = vad.guard_end_tail(end, spans, hard_ceiling=hard_ceiling)
        if delta > 0:
            end = new_end
            rec.notes.append(f"語音護欄微調 +{delta:.1f}s，避免削尾音")
    key = round(start)
    if not cfg["length_min"] <= end - start <= cfg["length_max"]:
        rec.reason = f"長度 {end - start:.0f} 秒不在合理範圍"
    elif key in claimed:
        rec.reason = f"這一段已經給了 {claimed[key]}"
    else:
        rec.start, rec.end, rec.tail = round(start, 3), round(end, 3), tail
        rec.start_clock, rec.end_clock = format_clock(start), format_clock(end)
        rec.package_t0 = key
        claimed[key] = rec.slug
    return True


def _decode_head_frames(
    segs: list[Segment], a: float, b: float, work: Path, ffmpeg: str
) -> list[tuple[float, bytes]]:
    """Decode ch04 frames in [a, b] with render-consistent TFF bwdif deinterlacing at 64x36 gray."""
    fps = 30000 / 1001
    args = [
        ffmpeg, "-hide_banner", "-loglevel", "error",
        *open_range_args(segs, a, b, work, skip_ahead=True, ffmpeg=ffmpeg),
        "-map", "0:v:0", "-an",
        "-fps_mode", "passthrough",
        "-vf", f"bwdif=mode=send_frame:parity=tff,scale={HEAD_CLEAN_W}:{HEAD_CLEAN_H}:flags=area,format=gray",
        "-f", "rawvideo", "-",
    ]
    raw = subprocess.run(
        args, capture_output=True,
        timeout=ffmpeg_timeout(b - a, minimum=60.0, factor=4.0, overhead=30.0, maximum=600.0),
        creationflags=NO_WINDOW,
    ).stdout
    size = HEAD_CLEAN_W * HEAD_CLEAN_H
    frames = [raw[i:i + size] for i in range(0, len(raw) - size + 1, size)]
    return [(a + i / fps, f) for i, f in enumerate(frames)]


def _extract_head_vec(frame: bytes) -> tuple[int, ...]:
    return tuple(frame[i] for i in HEAD_CLEAN_MASK)


def _vec_rms(a: tuple[int, ...], b: tuple[int, ...]) -> float:
    return math.sqrt(sum((x - y) ** 2 for x, y in zip(a, b)) / len(a))


def _vec_corr(a: tuple[int, ...], b: tuple[int, ...]) -> float:
    n = len(a)
    ma = sum(a) / n
    mb = sum(b) / n
    sxy = sxx = syy = 0.0
    for x, y in zip(a, b):
        dx = x - ma
        dy = y - mb
        sxy += dx * dy
        sxx += dx * dx
        syy += dy * dy
    if sxx < 1e-6 or syy < 1e-6:
        return 0.0
    return sxy / math.sqrt(sxx * syy)


def _dissolve_proj(
    f: tuple[int, ...], a: tuple[int, ...], b: tuple[int, ...]
) -> tuple[float, float, float]:
    """Project `f - b` onto `a - b`; returns `(w_a, orth_ratio, rms_ab)`."""
    n = len(a)
    dab2 = 0.0
    dot = 0.0
    for fi, ai, bi in zip(f, a, b):
        d = ai - bi
        v = fi - bi
        dab2 += d * d
        dot += v * d
    if dab2 < 1e-6:
        return 0.0, 1.0, 0.0
    w_a = dot / dab2
    res2 = sum(((fi - bi) - w_a * (ai - bi)) ** 2 for fi, ai, bi in zip(f, a, b))
    return w_a, math.sqrt(res2 / dab2), math.sqrt(dab2 / n)


def _find_dissolve_clean_offset(
    frames: list[bytes] | list[tuple[float, bytes]], i0: int, cfg: dict
) -> int:
    """Return frame offset (>= 0) from `i0` to the first frame free of dissolve/interlaced ghosting."""
    n = int(cfg.get("head_clean_max_frames", 6))
    if n <= 0 or not frames or i0 < 1 or i0 >= len(frames) - 1:
        return 0
    pic = [f[1] if isinstance(f, tuple) else f for f in frames]
    frame_size = HEAD_CLEAN_W * HEAD_CLEAN_H
    lo = max(0, i0 - 4)
    hi = min(len(pic), i0 + n + 4)
    if any(len(pic[idx]) < frame_size for idx in range(lo, hi)):
        return 0
    vecs = {idx: _extract_head_vec(pic[idx]) for idx in range(lo, hi)}

    alpha_min = float(cfg.get("head_clean_alpha_min", 0.08))
    orth_max = float(cfg.get("head_clean_orth_max", 0.35))
    min_diff = float(cfg.get("head_clean_min_diff", 12.0))
    max_ab_corr = float(cfg.get("head_clean_max_ab_corr", 0.80))
    step_eps = min(0.05, alpha_min * 0.65)
    max_ref = min(n, len(pic) - 1 - i0)
    if max_ref < 1:
        return 0

    best = 0
    for back in (1, 3, 4):
        if i0 - back < 0:
            continue
        a = vecs[i0 - back]
        # Find earliest post-cut frame `ref` distinct from A that is no longer dissolving away from A.
        ref = None
        for r in range(1, max_ref + 1):
            cand = vecs[i0 + r]
            if _vec_rms(a, cand) < min_diff or _vec_corr(a, cand) > max_ab_corr:
                continue
            still_dissolving = False
            if i0 + r + 1 < hi:
                w1, o1, rms1 = _dissolve_proj(cand, a, vecs[i0 + r + 1])
                if rms1 >= min_diff and w1 >= step_eps and o1 <= orth_max:
                    still_dissolving = True
            if not still_dissolving and i0 + r + 2 < hi:
                w2, o2, rms2 = _dissolve_proj(cand, a, vecs[i0 + r + 2])
                if rms2 >= min_diff and w2 >= alpha_min and o2 <= orth_max:
                    still_dissolving = True
            if not still_dissolving:
                ref = r
                break
        if ref is None:
            continue

        b = vecs[i0 + ref]
        rms_ab = _vec_rms(a, b)
        ws: list[float] = []
        orths: list[float] = []
        for k in range(ref + 1):
            wk, ok, _ = _dissolve_proj(vecs[i0 + k], a, b)
            ws.append(wk)
            orths.append(ok)
        if not (alpha_min <= ws[0] <= 1.15 and orths[0] <= orth_max):
            continue
        k_clean = next((k for k in range(1, ref + 1) if ws[k] < alpha_min), None)
        if k_clean is None or ws[k_clean] < -0.25 or orths[k_clean] > orth_max:
            continue
        valid_seq = True
        for k in range(k_clean):
            if not (alpha_min <= ws[k] <= 1.15 and orths[k] <= orth_max):
                valid_seq = False
                break
            if k > 0 and ws[k] > ws[k - 1] + 0.04:
                valid_seq = False
                break
        if not valid_seq:
            continue
        if i0 + k_clean + 1 < hi:
            f_clean = vecs[i0 + k_clean]
            f_next = vecs[i0 + k_clean + 1]
            # Reject continuous camera pans whose post-cut step stays large or keeps extrapolating past B.
            if _vec_rms(f_clean, f_next) / rms_ab > orth_max:
                continue
            wn, on, _ = _dissolve_proj(f_next, a, b)
            if on <= orth_max and (wn >= alpha_min or wn < -0.15):
                continue
        best = max(best, k_clean)
    return best


def skip_dissolve_head(rec: Record, segs: list[Segment], cfg: dict) -> None:
    """Shift rec.start forward past studio-to-tape dissolve ghosting (comparing ch04 frames only)."""
    if not cfg["head_clean"] or rec.start is None or rec.end is None:
        return
    fps = 30000 / 1001
    n = int(cfg["head_clean_max_frames"])
    s = rec.start
    with tempfile.TemporaryDirectory(prefix="autocut_") as td:
        frames = _decode_head_frames(segs, s - 5 / fps, s + (n + 6) / fps, Path(td), cfg["ffmpeg"])
    if not frames:
        return
    i0 = min(range(len(frames)), key=lambda i: abs(frames[i][0] - s))
    best = _find_dissolve_clean_offset(frames, i0, cfg)
    if best and i0 + best < len(frames):
        new_start = round(frames[i0 + best][0], 3)
        if new_start < rec.end:
            rec.start = new_start
            rec.start_clock = format_clock(rec.start)
            rec.notes.append(f"開頭 {best} 格還是前一個畫面（主播溶接殘影），起點往後 {best} 格")


def check_tail(rec: Record, segs: list[Segment], tape: sources.Tape, cfg: dict) -> None:
    """Verify the tape's tail frame appears on ch04 around `rec.start + tape.tail_offset`; sets rec.check."""
    if not cfg["tail_check"] or tape.tail is None or tape.tail_offset is None or rec.start is None:
        return
    exp = rec.start + tape.tail_offset
    w = cfg["tail_check_window"]
    try:
        with tempfile.TemporaryDirectory(prefix="autocut_") as td:
            frames = decode(segs, exp - w, exp + w, Path(td), cfg["ffmpeg"])
    except Exception:
        frames = []
    if not frames:
        rec.notes.append("片尾幀檢查：讀不到 ch04 畫面")
        return
    near = [(corr(f, tape.tail), t) for t, f in frames if abs(t - exp) <= cfg["tail_shift_max"]]
    good = [(s, t) for s, t in near if s >= cfg["tail_match_min"]]
    if good:
        s, t = min(good, key=lambda x: abs(x[1] - exp))
        rec.check = "對上"
        rec.notes.append(f"片尾幀對上（相似 {s:.2f}，偏 {t - exp:+.2f} 秒）")
        return
    s, t = max((corr(f, tape.tail), t) for t, f in frames)
    rec.check = "對不上"
    where = (f"最像的在 {t - exp:+.1f} 秒（{s:.2f}），起點可能偏了" if s >= cfg["tail_match_min"]
             else f"前後 {w:g} 秒都找不到（最像 {s:.2f}），可能被切短或起點錯")
    rec.notes.append(f"片尾幀對不上：{where}")


def credit_spans(rows: list[Row], segs: list[Segment], tops: list[str], length: float,
                 lo: float, hi: float, taken: list[tuple[float, float]], cfg: dict) -> list[tuple[float, float]]:
    """Candidate spans for packages with no headline bar, anchored by ending reporter credit cards."""
    runs: list[list[float]] = []
    for r in rows:
        if lo <= r.t <= hi and "報導" in r.bar + r.bar2 + r.credit:
            if runs and r.t - runs[-1][-1] <= 4.0:
                runs[-1].append(r.t)
            else:
                runs.append([r.t])
    ffmpeg = cfg["ffmpeg"]
    out = []
    with tempfile.TemporaryDirectory(prefix="autocut_") as td:
        work = Path(td)
        for run in runs:
            last = run[-1]
            cuts = [first - cfg["end_before_change"]
                    for first, _, _ in change_runs(_changes(segs, last - 1.0, last + 3.5, work, ffmpeg), cfg)
                    if first >= last - 0.2]
            end = cuts[0] if cuts else last + 0.3
            start = end - length
            if start < lo or any(min(b, end) - max(a, start) > 5.0 for a, b in taken):
                continue
            near = [abs(l + cfg["start_after_change"] - start)
                    for _, l, _ in change_runs(_changes(segs, start - 4.0, start + 4.0, work, ffmpeg), cfg)]
            if not near or min(near) > cfg["credit_start_agree"]:
                continue
            inside = [r for r in rows if start + 3.0 <= r.t <= end - 3.0]
            foreign = [r for r in inside if len(r.top) >= 3 and not (tops and bar_score(tops, r.top) >= cfg["top_match_min"])]
            if not inside or len(foreign) > cfg["credit_foreign_top_max"] * len(inside):
                continue
            out.append((round(start, 3), round(end, 3)))
    return out


def draft_points(rec: Record, hint: float, cfg: dict, span: tuple[float, float] | None = None) -> None:
    """Fallback draft cut from credit span, first bar candidate, or write time (never claims segment)."""
    start = rec.guess if rec.guess is not None else hint
    length = (rec.tape_seconds - cfg["tail_seconds"][0]) if rec.tape_seconds > 0 else cfg["draft_live_seconds"]
    if span is not None:
        start, length = span[0], span[1] - span[0]
    if length < 3.0:
        return
    why = rec.reason
    rec.start, rec.end = round(start, 3), round(start + length, 3)
    rec.start_clock, rec.end_clock = format_clock(rec.start), format_clock(rec.end)
    rec.check, rec.reason = DRAFT, ""
    src = "片尾記者字卡" if span is not None else ("標題條" if rec.guess is not None else "寫入時間")
    rec.notes.append(f"草稿：自動找不到切點（{why}），從{src}推 {rec.start_clock[:8]} 起剪 {length:.0f} 秒，請在剪輯頁校正")


def _pick_bar_chain(
    rec: Record, rows: list[Row], texts: Texts, others: list[Texts], hint_a: float, hint_b: float, cfg: dict
) -> list[Row] | None:
    """Pick the unique bar chain in [hint_a, hint_b], or set `rec.reason` and return None."""
    chains = [c for c in bar_chains(rows, texts, others, cfg)
              if hint_a <= c[0].t <= hint_b and c[-1].t - c[0].t >= cfg["chain_min"]]
    if not chains:
        any_hit = any(row_score(texts, r, cfg) >= cfg["match_min"] for r in rows)
        if any_hit:
            in_win_conflict = any(
                hint_a <= r.t <= hint_b
                and (sc := row_score(texts, r, cfg)) >= cfg["match_min"]
                and any(row_score(ob, r, cfg) >= sc - cfg["match_margin"] for ob in others)
                for r in rows
            )
            rec.reason = (
                "寫入時間附近的標題條和另一則寫入稿太像，分不出來"
                if in_win_conflict
                else "寫入時間附近的標題條出現太短或不在搜尋時間窗內"
            )
        else:
            rec.reason = "寫入時間附近的 ch04 畫面找不到這則的標題條"
        return None
    chains.sort(key=lambda c: -(c[-1].t - c[0].t))
    if len(chains) > 1 and chains[1][-1].t - chains[1][0].t >= 0.6 * (chains[0][-1].t - chains[0][0].t):
        rec.reason = "寫入時間附近有兩段都是這則的標題條（重複播出），分不出來"
        return None
    return chains[0]


def cut_points(rec: Record, rows: list[Row], segs: list[Segment], texts: Texts, others: list[Texts],
               hint_a: float, hint_b: float, claimed: dict[int, str], cfg: dict,
               tape: sources.Tape | None = None, early: bool = False) -> None:
    """Fill rec.start/end (by 2B first frame or headline bar + tape length), or rec.reason."""
    if tape is not None and tape.head is not None and cfg["head_match"]:
        if cut_by_head(rec, rows, segs, tape, texts, hint_a, hint_b, claimed, cfg, early):
            return
    if early:
        return
    chain = _pick_bar_chain(rec, rows, texts, others, hint_a, hint_b, cfg)
    if chain is None:
        return
    # 天標 lingers longer than the bar, so derive b0..b1 from bar hits when available.
    by_bar = [r for r in chain if r.text and bar_score(texts.bars, r.text) >= cfg["match_min"]]
    span = by_bar if len(by_bar) >= 2 else chain
    b0, b1 = span[0].t, span[-1].t
    rec.score = round(max(row_score(texts, r, cfg) for r in chain), 2)
    ffmpeg = cfg["ffmpeg"]
    rec.guess = b0

    with tempfile.TemporaryDirectory(prefix="autocut_") as td:
        work = Path(td)

        def try_lead(lead: float, slack: float = 0.0):
            lo = b0 - cfg["start_before_bar"]
            s_hi = min(b0 + lead, b1 + slack)
            hi = s_hi + rec.tape_seconds + 3.0
            runs = change_runs(_changes(segs, lo - 2.0, hi, work, ffmpeg), cfg)
            starts = [(last + cfg["start_after_change"], quiet) for first, last, quiet in runs if lo <= last <= s_hi]
            if cfg["start_quiet_only"]:
                starts = [s for s in starts if s[1]]
            starts = [(s, q) for s, q in starts if edge_change(rows, s, cfg) is None or edge_change(rows, s, cfg) >= cfg["edge_change_min"]]
            starts = [(s, q) for s, q in starts if not others_bar_after(rows, s, texts, others, cfg)]
            full_ends = [first - cfg["end_before_change"] for first, last, quiet in runs]
            pairs = []
            for tail in cfg["tail_seconds"]:
                length = rec.tape_seconds - tail
                for s, quiet in starts:
                    want = s + length
                    near = [e for e in full_ends if abs(e - want) <= cfg["end_agree"]]
                    if not near:
                        near = [t - END_BEFORE_DISSOLVE for t, _ in
                                scene_peaks(segs, want - cfg["end_agree"] - 0.2, want + cfg["end_agree"] + 0.2,
                                            "crop=1920:96:0:867", cfg["bar_peak"], work, ffmpeg)
                                if abs(t - END_BEFORE_DISSOLVE - want) <= cfg["end_agree"]]
                    if near:
                        if len(near) > 1:
                            gap_spans = vad.speech_segments(segs, min(near) - 2.0, max(near) + 2.0, ffmpeg)
                            e = vad.pick_gap_cut(near, gap_spans, target=want)
                        else:
                            e = near[0]
                        pairs.append((tail, s, e, quiet))
                if pairs:
                    break
            return starts, pairs, full_ends

        starts, pairs, full_ends = try_lead(cfg["lead_max"])
        if (not pairs or pairs[0][0] != cfg["tail_seconds"][0]) and cfg["bar_last_slack"] > 0:
            # Keyframes sample every 1.5 s: allow bar_last_slack past the last seen bar only if primary tail fits.
            slack_starts, slack_pairs, slack_ends = try_lead(cfg["lead_max"], cfg["bar_last_slack"])
            if slack_pairs and slack_pairs[0][0] == cfg["tail_seconds"][0]:
                starts, pairs, full_ends = slack_starts, slack_pairs, slack_ends
        wide = False
        if not pairs and cfg["draft_lead_max"] > cfg["lead_max"]:
            # Long studio lead-in fallback: accept match as a draft for human confirmation.
            wide_starts, wide_pairs, wide_ends = try_lead(cfg["draft_lead_max"])
            if wide_pairs:
                starts, pairs, full_ends, wide = wide_starts, wide_pairs, wide_ends, True
        relaxed_b1 = False
        relaxed_b1_draft = False
        b1_ends: list[float] = []
        if not pairs:
            # Intro bar only (e.g. 東森深度報導): allow non-quiet cut near b1 disappearance into the package.
            b1_runs = change_runs(
                _changes(segs, b1 - 6.0, b1 + 4.0 + rec.tape_seconds + 4.0, work, ffmpeg), cfg
            )
            b1_starts = [
                (last + cfg["start_after_change"], quiet)
                for first, last, quiet in b1_runs
                if b1 - 4.0 <= last <= b1 + 4.0
            ]
            b1_starts = [(s, q) for s, q in b1_starts if not others_bar_after(rows, s, texts, others, cfg)]
            edge_ok = [
                (s, q)
                for s, q in b1_starts
                if edge_change(rows, s, cfg) is None or edge_change(rows, s, cfg) >= cfg["edge_change_min"]
            ]
            if edge_ok:
                b1_starts = edge_ok
            b1_ends = [first - cfg["end_before_change"] for first, _, _ in b1_runs]

            def _pair_b1(agree: float) -> list[tuple[float, float, float, bool]]:
                out = []
                for tail in cfg["tail_seconds"]:
                    length = rec.tape_seconds - tail
                    for s, quiet in b1_starts:
                        want = s + length
                        near = [e for e in b1_ends if abs(e - want) <= agree]
                        if not near:
                            near = [
                                t - END_BEFORE_DISSOLVE
                                for t, _ in scene_peaks(
                                    segs,
                                    want - agree - 0.2,
                                    want + agree + 0.2,
                                    "crop=1920:96:0:867",
                                    cfg["bar_peak"],
                                    work,
                                    ffmpeg,
                                )
                                if abs(t - END_BEFORE_DISSOLVE - want) <= agree
                            ]
                        if near:
                            if len(near) > 1:
                                gap_spans = vad.speech_segments(segs, min(near) - 2.0, max(near) + 2.0, ffmpeg)
                                e = vad.pick_gap_cut(near, gap_spans, target=want)
                            else:
                                e = near[0]
                            out.append((tail, s, e, quiet))
                    if out:
                        break
                return out

            b1_pairs = _pair_b1(cfg["end_agree"])
            if not b1_pairs and max(cfg["end_agree"], 2.5) > cfg["end_agree"]:
                b1_pairs = _pair_b1(max(cfg["end_agree"], 2.5))
                if b1_pairs:
                    relaxed_b1_draft = True
            if b1_pairs:
                starts, pairs = b1_starts, b1_pairs
                relaxed_b1 = True
            elif b1_starts:
                starts = b1_starts
    if starts:
        rec.guess = starts[0][0]
    if not starts:
        rec.reason = f"標題條在 {format_clock(b0)[:8]} 出現，附近沒有從棚內鏡頭切出去的畫面"
        return
    if not pairs:
        rec.reason = (f"標題條在 {format_clock(b0)[:8]} 出現，但起點候選 {len(starts)} 個都找不到"
                      f"相隔帶長（{rec.tape_seconds:.1f}−安全秒）的結尾切換")
        return
    distinct = sorted({round(p[1], 1) for p in pairs})
    if distinct[-1] - distinct[0] > cfg["start_agree"] and cfg["rise_check"]:
        risen = [p for p in pairs if title_rises(rows, p[1], cfg)]
        if risen:
            first = min(p[1] for p in risen)
            pairs = [p for p in risen if p[1] - first <= cfg["start_agree"]]
            rec.notes.append(f"{len(distinct)} 組切換對得上帶長，用最早出現天標/地點標的那組")
            distinct = sorted({round(p[1], 1) for p in pairs})
    if distinct[-1] - distinct[0] > cfg["start_agree"]:
        rec.reason = "有好幾組畫面切換都對得上帶長：" + "、".join(format_clock(x)[:10] for x in distinct[:4])
        return
    tail, start, pic_end, quiet = min(pairs, key=lambda p: (not p[3], p[1]))
    end = start + rec.tape_seconds - tail if cfg["end_from"] == "tape" else pic_end
    shortened = False
    after_rows: list[Row] = []
    if not rec.tape_file and cfg["end_from"] == "tape" and pic_end < end:
        after_rows = sorted((r for r in rows if pic_end < r.t <= pic_end + 3.0), key=lambda r: r.t)
        if (
            after_rows
            and not any(_still_mine_after(r, texts, cfg) for r in after_rows)
            and (_is_blank_bar(after_rows[0], texts, cfg) or _other_row(after_rows[0], texts, cfg))
        ):
            tape_end = end
            end = pic_end
            shortened = True
            rec.notes.append(
                f"無 2B 採 iNEWS 帶長，{format_clock(pic_end)[:8]} 後已切回棚／換則，結尾改採畫面切換點（比帶長少 {tape_end - pic_end:.1f} 秒）"
            )
    if cfg["end_from"] != "tape" or shortened:
        end_pool = b1_ends if relaxed_b1 else full_ends
        next_cuts = [e for e in end_pool if e > end + 0.05]
        ceilings = next_cuts + ([after_rows[0].t] if shortened else []) + [start + cfg["length_max"]]
        hard_ceiling = min(ceilings)
        spans = vad.speech_segments(segs, end - 3.0, end + 3.0, ffmpeg) if segs else None
        new_end, delta = vad.guard_end_tail(end, spans, hard_ceiling=hard_ceiling)
        if delta > 0:
            end = new_end
            rec.notes.append(f"語音護欄微調 +{delta:.1f}s，避免削尾音")
    rec.picture_end = round(pic_end, 3)
    if tail != cfg["tail_seconds"][0]:
        rec.notes.append(f"帶子尾端安全秒用 {tail:g} 秒才對得上")
    if not quiet:
        rec.notes.append("起點前的畫面不是靜止的棚內鏡頭")
    if wide:
        rec.notes.append(f"主播導言超過 {cfg['lead_max']:g} 秒，放寬到 {cfg['draft_lead_max']:g} 秒才找到起點")
        rec.check = DRAFT
    if relaxed_b1:
        rec.notes.append(f"標題條結束後放寬靜止限制，從 {format_clock(start)[:8]} 切入正片")
        if relaxed_b1_draft:
            rec.check = DRAFT
    lead_win = cfg["draft_lead_max"] if wide else (max(cfg["lead_max"], (b1 - b0) + 10.0) if relaxed_b1 else cfg["lead_max"])
    inside = sum(start - lead_win <= r.t <= end + 2 for r in chain) / len(chain)
    key = round(start)
    if inside < 0.8:
        rec.reason = "標題條大多在剪輯範圍外，可能對錯段落"
    elif not cfg["length_min"] <= end - start <= cfg["length_max"]:
        rec.reason = f"長度 {end - start:.0f} 秒不在合理範圍"
    elif key in claimed:
        rec.reason = f"這一段已經給了 {claimed[key]}"
    else:
        rec.start, rec.end, rec.tail = round(start, 3), round(end, 3), tail
        rec.start_clock, rec.end_clock = format_clock(start), format_clock(end)
        rec.package_t0 = key
        claimed[key] = rec.slug


WEATHER_RE = re.compile(r"\d+\D{0,2}/\D{0,2}\d+")   # rotating temperature box in the bar row


def _same_live_credit(r: Row, credit_samples: tuple[str, ...] | list[str]) -> bool:
    """True when r.credit closely matches a reporter credit already seen in this live link."""
    cred = r.credit.strip()
    if not credit_samples or not cred:
        return False
    return any(SequenceMatcher(None, s, cred).ratio() >= 0.55 for s in credit_samples)


def _other_row(
    r: Row, texts: Texts, cfg: dict, *, credit_samples: tuple[str, ...] | list[str] = ()
) -> bool:
    """This keyframe's bar is clearly some other story's (not this one's, not the temperature box)."""
    if _same_live_credit(r, credit_samples):
        return False
    t = re.sub(r"[^\w]|_", "", WEATHER_RE.sub("", r.text))
    cjk = sum("一" <= c <= "鿿" for c in t)
    return (len(t) >= cfg["others_min_chars"] and cjk >= 0.6 * len(t)
            and row_score(texts, r, cfg) < cfg["match_min"])


def _is_blank_bar(r: Row, texts: Texts, cfg: dict) -> bool:
    """True when this keyframe has no headline bar, no location tag, no credit, and no other-story bar."""
    return (
        not r.has_bar
        and not r.blue_tag
        and not r.credit
        and row_score(texts, r, cfg) < cfg["match_min"]
        and all(len(WEATHER_RE.sub("", s)) < cfg["others_min_chars"] for s in (r.bar, r.bar2))
    )


def _still_mine_after(r: Row, texts: Texts, cfg: dict) -> bool:
    """True when r after pic_end still shows signs of belonging to this story."""
    return (
        "報導" in (r.bar + r.bar2 + r.credit)
        or row_score(texts, r, cfg) >= cfg["match_min"]
        or (r.blue_tag and not _other_row(r, texts, cfg))
        or (bool(r.credit) and any(w in r.credit for w in cfg["credit_words"]) and not _other_row(r, texts, cfg))
    )


def shorten_cut_short_tail(
    rec: Record,
    rows: list[Row],
    segs: list[Segment],
    texts: Texts,
    cfg: dict,
) -> bool:
    """Shorten a 2B clip whose tail check failed because broadcast cut back to studio early."""
    if not rec.tape_file or rec.check != "對不上" or rec.start is None or rec.end is None:
        return False
    mid = sorted((r for r in rows if rec.start + cfg["length_min"] < r.t < rec.end), key=lambda r: r.t)
    first_other: Row | None = None
    for i in range(len(mid) - 1):
        if (
            _other_row(mid[i], texts, cfg)
            and _other_row(mid[i + 1], texts, cfg)
            and SequenceMatcher(None, mid[i].text, mid[i + 1].text).ratio() >= 0.6
        ):
            first_other = mid[i]
            break
    if first_other is None:
        return False
    mine_rows = [r for r in rows if rec.start <= r.t < first_other.t and row_score(texts, r, cfg) >= cfg["match_min"]]
    if not mine_rows:
        return False
    prev_mine = max(mine_rows, key=lambda r: r.t)
    hi_candidates = sorted(
        (
            r for r in rows
            if prev_mine.t < r.t <= first_other.t
            and (_is_blank_bar(r, texts, cfg) or _other_row(r, texts, cfg))
        ),
        key=lambda r: r.t,
    )
    hi_row = hi_candidates[0] if hi_candidates else first_other
    hi = hi_row.t
    lo = max(rec.start, prev_mine.t - 1.6)
    with tempfile.TemporaryDirectory(prefix="autocut_") as td:
        cuts = _transitions(segs, lo, hi + 0.1, Path(td), cfg)
    if cuts:
        before_hi = [c for c in cuts if c[0] <= hi]
        pool = before_hi or cuts
        big = [c for c in pool if c[2] >= cfg["live_cut_big"]]
        new_end = (big or pool)[-1][0]
    else:
        new_end = min(hi, prev_mine.t + 1.0)
    if not (new_end < rec.end - 1.0 and cfg["length_min"] <= new_end - rec.start <= cfg["length_max"]):
        return False
    rec.end = round(new_end, 3)
    rec.end_clock = format_clock(rec.end)
    rec.notes.append(
        f"實播提前切回棚（{format_clock(first_other.t)[:8]} 出現他則標題條），結尾提前收至 {format_clock(rec.end)[:8]}，請確認"
    )
    return True


def cut_bs(rec: Record, rows: list[Row], segs: list[Segment], texts: Texts, hint_a: float, hint_b: float,
           cfg: dict) -> None:
    """Cut 專題/氣象 BS/SOBS (whole segment incl. anchor: cut after previous story -> cut before next bar)."""
    hits = [r for r in rows if hint_a <= r.t <= hint_b and row_score(texts, r, cfg) >= cfg["match_min"]]
    if not hits:
        rec.reason = "寫入時間附近的 ch04 畫面找不到這則的標題條"
        return
    # Require 3 consecutive similar other bars so SOBS subtitle rows changing every 1-2 keyframes do not trigger.
    other = set()
    for i in range(len(rows) - 2):
        w = rows[i:i + 3]
        if all(_other_row(q, texts, cfg) for q in w) and \
                all(SequenceMatcher(None, w[0].text, q.text).ratio() >= 0.6 for q in w[1:]):
            other.add(w[0].t)
    mid = (hint_a + hint_b) / 2
    first = last = min(hits, key=lambda r: abs(r.t - mid))
    for r in sorted(hits, key=lambda r: r.t):
        if r.t < first.t and not any(r.t < t < first.t for t in other):
            first = r
        if r.t > last.t and not any(last.t < t < r.t for t in other):
            last = r
    rec.guess = first.t
    rec.score = round(max(row_score(texts, r, cfg) for r in hits), 2)
    prev = [r for r in rows if first.t - cfg["bs_search"] <= r.t < first.t
            and (r.t in other or "報導" in r.bar + r.bar2 + r.credit)]
    after = [r for r in rows if last.t < r.t <= last.t + cfg["bs_search"]]
    nxt = [r for i, r in enumerate(after) if r.t in other
           or (not r.has_bar and i + 1 < len(after) and not after[i + 1].has_bar)]
    if not prev or not nxt:
        rec.reason = f"專題 BS：前後 {cfg['bs_search']:.0f} 秒內找不到{'上一則的結尾' if not prev else '下一則的標題條'}"
        return
    with tempfile.TemporaryDirectory(prefix="autocut_") as td:
        work = Path(td)
        lo = prev[-1].t
        cuts = _transitions(segs, lo, first.t + 0.1, work, cfg)
        start = cuts[0][1] + 1 / 29.97 if cuts else lo + 1.5
        hi = nxt[0].t
        before = max([r.t for r in rows if last.t <= r.t < hi] + [last.t])
        cuts = _transitions(segs, before, hi + 0.1, work, cfg)
        end = cuts[-1][0] - 1 / 29.97 if cuts else before
    if end - start < cfg["bs_min"]:
        rec.reason = f"專題 BS：算出來只有 {end - start:.0f} 秒"
        return
    rec.start, rec.end = round(start, 3), round(end, 3)
    rec.start_clock, rec.end_clock = format_clock(rec.start), format_clock(rec.end)
    rec.notes.append(f"上一則結尾 {format_clock(lo)[:8]} 後切回棚 → 下一則標題條 {format_clock(hi)[:8]} 前，"
                     f"{end - start:.0f} 秒" + ("" if cuts else "（結尾找不到切換，用最後一格）"))


def _transitions(
    segs: list[Segment],
    lo: float,
    hi: float,
    work: Path,
    cfg: dict,
    *,
    dissolve: str = "",
) -> list[tuple[float, float, float]]:
    """Cuts and short dissolves/wipes in [lo, hi], every frame: (first new frame, last changing frame, peak)."""
    if hi - lo < 0.1:
        return []
    frames = decode(segs, lo, hi, work, cfg["ffmpeg"])
    if len(frames) < 2:
        diffs = []
    elif np is not None:
        n_px = 32 * 14
        arr = np.frombuffer(b"".join(f[:n_px] for _, f in frames), dtype=np.uint8).reshape(len(frames), n_px).astype(np.int16)
        means = np.abs(arr[1:] - arr[:-1]).mean(axis=1)
        diffs = [(frames[i + 1][0], float(means[i])) for i in range(len(means))]
    else:
        diffs = [(t1, sum(abs(x - y) for x, y in zip(f0[:32 * 14], f1[:32 * 14])) / (32 * 14))
                 for (_, f0), (t1, f1) in zip(frames, frames[1:])]
    out, i = [], 0
    while i < len(diffs):
        if diffs[i][1] < cfg["live_move"]:
            i += 1
            continue
        j = i
        while j + 1 < len(diffs) and diffs[j + 1][1] >= cfg["live_move"]:
            j += 1
        run = diffs[i:j + 1]
        if len(run) <= cfg["live_cut_frames"] and max(d for _, d in run) >= cfg["live_cut_min"]:
            out.append((run[0][0], run[-1][0], max(d for _, d in run)))
        i = j + 1
    if dissolve == "include" or (dissolve == "fallback" and not out):
        extra, i = [], 0
        while i < len(diffs):
            if diffs[i][1] < 6.0:
                i += 1
                continue
            j = i
            while j + 1 < len(diffs) and diffs[j + 1][1] >= 6.0:
                j += 1
            run = diffs[i:j + 1]
            peak = max(d for _, d in run)
            total = sum(d for _, d in run)
            if 3 <= len(run) <= 12 and peak >= 8.5 and total >= 40.0:
                r0, r1 = run[0][0], run[-1][0]
                if not any(r0 <= e1 + 0.05 and r1 >= e0 - 0.05 for e0, e1, _ in out):
                    extra.append((r0, r1, peak))
            i = j + 1
        if extra:
            out = sorted(out + extra, key=lambda x: x[0])
    return out


def cut_live(rec: Record, rows: list[Row], segs: list[Segment], texts: Texts, others: list[Texts],
             hint_a: float, hint_b: float, claimed: dict[int, str], cfg: dict, early: bool = False) -> None:
    """Cut a LIVE/4G story by its bar chain (no tape): start at anchor/two-box exit, end before next bar."""
    chain = _pick_bar_chain(rec, rows, texts, others, hint_a, hint_b, cfg)
    if chain is None:
        return
    first, last = chain[0], chain[-1]
    rec.guess = first.t
    rec.score = round(max(row_score(texts, r, cfg) for r in chain), 2)
    credit_samples = [
        r.credit.strip()
        for r in rows
        if first.t <= r.t <= last.t
        and len(r.credit.strip()) >= 4
        and any(w in r.credit for w in cfg["live_credit_words"])
    ]
    orig_last_t = last.t
    if credit_samples:
        for r in sorted((r for r in rows if r.t > orig_last_t), key=lambda r: r.t):
            if r.t > last.t + cfg["live_tail_search"]:
                break
            if _same_live_credit(r, credit_samples):
                last = r
            elif _is_blank_bar(r, texts, cfg) or _other_row(r, texts, cfg, credit_samples=credit_samples):
                break
        if last.t > orig_last_t:
            rec.notes.append(f"連線記者署名延續至 {format_clock(last.t)[:8]}")
    # End: first other story's bar or genuinely empty bar row (ignore yellow bar misreads/weather box).
    after = [r for r in rows if last.t < r.t <= last.t + cfg["live_tail_search"]
             and not _same_live_credit(r, credit_samples)
             and (_other_row(r, texts, cfg, credit_samples=credit_samples)
                  or (not r.has_bar and not r.credit and row_score(texts, r, cfg) < cfg["match_min"]
                      and all(len(WEATHER_RE.sub("", s)) < cfg["others_min_chars"] for s in (r.bar, r.bar2))))]
    hi = after[0].t if after else last.t + 3.0
    if early:
        nxt = next((r for r in after if _other_row(r, texts, cfg, credit_samples=credit_samples)), None)
        by_other = (
            nxt is not None
            and bool(rows)
            and rows[-1].t >= nxt.t + cfg["live_early_confirm"]
            and not any(row_score(texts, r, cfg) >= cfg["match_min"] for r in rows if r.t > nxt.t)
        )
        # Commercial break / promo / sustained empty bar: once recording passes last.t + chain_gap
        # with no return to this story's bar, no later keyframe can extend this chain anyway.
        by_silence = (
            bool(rows)
            and rows[-1].t >= last.t + cfg["chain_gap"]
            and not any(row_score(texts, r, cfg) >= cfg["match_min"] for r in rows if r.t > last.t)
        )
        if not (by_other or by_silence):
            rec.reason = ""
            return
    with tempfile.TemporaryDirectory(prefix="autocut_") as td:
        work = Path(td)
        before = [r for r in rows if first.t - cfg["live_lead_search"] <= r.t < first.t and _other_row(r, texts, cfg)]
        lo = before[-1].t if before else first.t - cfg["live_lead_search"]
        cuts = _transitions(segs, lo, first.t + 0.1, work, cfg)
        cut = cuts[-1] if cuts else None
        start = cut[1] + 1 / 29.97 if cut else first.t
        if cut is None:
            rec.notes.append("找不到切進這則的畫面切換，起點用標題條第一次出現")
        if cfg["live_start"] == "full":
            new, why = None, ""
            cred = next((r for r in rows if start <= r.t <= start + 60.0
                         and any(w in r.credit for w in cfg["live_credit_words"])), None)
            if cred is not None:
                lead_before = [r for r in rows if start <= r.t < cred.t and (r.dual or r.credit.startswith("BR"))]
                search_lo = max(start + 1.0, lead_before[-1].t if lead_before else 0.0, cred.t - 4.6)
                search_hi = cred.t + 0.8
                cuts = (
                    _transitions(segs, search_lo, search_hi, work, cfg, dissolve="include")
                    if cred.t - start > 3.0 and search_hi > search_lo
                    else []
                )
                new = cuts[-1][1] + 1 / 29.97 if cuts else start
                why = f"記者署名在 {format_clock(cred.t)[:8]} 出現"
            else:
                lookback = cfg.get("live_dual_lookback", 60.0)
                o_before = [r.t for r in rows if first.t - lookback <= r.t < first.t and _other_row(r, texts, cfg)]
                o_after = [r.t for r in rows if first.t < r.t and _other_row(r, texts, cfg, credit_samples=credit_samples)]
                lead_lo = max(first.t - lookback, max(o_before) if o_before else -1e9)
                lim = min([first.t + 60.0] + o_after)
                lead = [r for r in rows if lead_lo < r.t <= lim and (r.credit.startswith("BR") or r.dual)]
                if lead:
                    cuts = _transitions(segs, lead[-1].t, lead[-1].t + 4.0, work, cfg, dissolve="include")
                    if cuts:
                        new = cuts[0][1] + 1 / 29.97
                        why = f"雙框到 {format_clock(lead[-1].t)[:8]}"
                    else:
                        # Smooth DVE/wipe exit from dual-box: fall back to first non-dual keyframe instead of failing.
                        after_lead = next((r for r in rows if r.t > lead[-1].t and not r.dual and not r.credit.startswith("BR")), None)
                        new = after_lead.t if (after_lead is not None and after_lead.t <= lead[-1].t + 4.0) else lead[-1].t + 1.5
                        why = f"雙框到 {format_clock(lead[-1].t)[:8]}（平滑切換）"
                else:
                    cuts = _transitions(segs, start + 2.0, start + 30.0, work, cfg)
                    if cuts:
                        new = cuts[0][1] + 1 / 29.97
                        why = "沒讀到雙框或署名，用開頭後第一個轉場，請留意"
                    else:
                        new = start
                        rec.notes.append("開頭未讀到雙框、署名或轉場，改從標題條起點開始，請留意")
            if new != start:
                rec.notes.append(f"跳過主播導言（{why}），從 {format_clock(new)[:8]} 開始")
            start = new
        # Start 1.6s before last.t because the bar may linger past the cut.
        cuts = _transitions(segs, last.t - 1.6, hi + 0.1, work, cfg, dissolve="fallback")
    big = [
        c for c in cuts
        if c[2] >= cfg["live_cut_big"] or (c[1] - c[0] >= 0.06 and c[2] >= cfg["live_cut_min"])
    ]
    pool = big or cuts
    after_last = [c for c in pool if c[0] >= last.t]
    pick_pool = after_last or pool
    pick_mode = "first" if after_last else "last"
    spans: list[tuple[float, float]] | None = None
    spans_fetched = False
    if pick_pool:
        cands = [c[0] for c in pick_pool]
        if len(cands) > 1:
            spans = vad.speech_segments(segs, min(cands) - 2.0, max(cands) + 2.0, cfg["ffmpeg"])
            spans_fetched = True
        end = vad.pick_gap_cut(cands, spans, pick=pick_mode)
        cut = next(c for c in (pick_pool if pick_mode == "first" else reversed(pick_pool)) if c[0] == end)
    else:
        cut = None
        end = last.t + 1.0
    if cut is None:
        rec.notes.append("找不到切出這則的畫面切換，終點用標題條最後一次出現")
    next_cuts = [c[0] for c in cuts if c[0] > end + 0.05]
    hard_ceiling = min([hi] + next_cuts + [start + cfg["live_max"]])
    if not spans_fetched and segs:
        spans = vad.speech_segments(segs, end - 3.0, end + 3.0, cfg["ffmpeg"])
    new_end, delta = vad.guard_end_tail(end, spans, hard_ceiling=hard_ceiling)
    if delta > 0:
        end = new_end
        rec.notes.append(f"語音護欄微調 +{delta:.1f}s，避免削尾音")
    rec.notes.append(f"連線：標題條 {format_clock(first.t)[:8]}–{format_clock(last.t)[:8]}")
    key = round(start)
    if not cfg["live_min"] <= end - start <= cfg["live_max"]:
        rec.reason = f"長度 {end - start:.0f} 秒不在合理範圍"
    elif key in claimed:
        rec.reason = f"這一段已經給了 {claimed[key]}"
    else:
        rec.start, rec.end, rec.tail = round(start, 3), round(end, 3), 0.0
        rec.start_clock, rec.end_clock = format_clock(start), format_clock(end)
        rec.package_t0 = key
        claimed[key] = rec.slug
