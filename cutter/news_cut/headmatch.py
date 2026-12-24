"""Find where a tape starts in ch04 from the tape's first clean frame.

The 2B scan writes, for each tape, the time of its first clean (not black, not flat) frame and a 32x18 gray
thumbnail of it and of the frame one second later. Here those are looked for in ch04:

1. coarse: the keyframe index already has a 32x18 thumbnail every ~1.5 s, so the keyframes that look like
   either thumbnail give a few places to look;
2. fine: around each place every frame is decoded at 32x18 and the frame that looks most like the first
   thumbnail is found; the frame one second later must look like the second thumbnail.

ch04 has graphics the tape does not (the bar and ticker at the bottom, the 天標 and logo at the top), so only
the middle rows are compared, by correlation so that small level differences do not matter.
"""
from __future__ import annotations

import math
import subprocess
from dataclasses import dataclass
from pathlib import Path

try:
    import numpy as np
except ImportError:
    np = None

from .index import Row
from .recording import NO_WINDOW, Segment, ffmpeg_timeout, open_range_args

W, H = 32, 18
# The middle of the picture only: ch04 adds the 天標 and logo at the top, the location tag, bar and ticker at
# the bottom, and in the morning show's L-frame a QR code on the left and a 最新 column on the right.
# Also exclude the top-left corner graphic card zone (x < 8, y < 5) and top-right logo/breaking column
# (x >= 23, y < 6), retaining 164 clean-center pixels.
COLS = range(4, 27)
ROWS = range(3, 11)
MASK = [
    y * W + x
    for y in ROWS
    for x in COLS
    if not (x < 8 and y < 5) and not (x >= 23 and y < 6)
]
_MASK_ARR = np.array(MASK, dtype=np.intp) if np is not None else None
CH04_FPS = 30000 / 1001


def corr(a: bytes, b: bytes) -> float:
    """Pearson correlation of two 32x18 gray pictures over the clean center of the picture."""
    if np is not None:
        idx = _MASK_ARR if _MASK_ARR is not None else MASK
        xs = np.frombuffer(a, dtype=np.uint8)[idx].astype(np.float64)
        ys = np.frombuffer(b, dtype=np.uint8)[idx].astype(np.float64)
        dx = xs - xs.mean()
        dy = ys - ys.mean()
        sxx = float(np.dot(dx, dx))
        syy = float(np.dot(dy, dy))
        if sxx < 1e-6 or syy < 1e-6:
            return 0.0
        return float(np.dot(dx, dy) / math.sqrt(sxx * syy))
    xs = [a[i] for i in MASK]
    ys = [b[i] for i in MASK]
    n = len(xs)
    mx, my = sum(xs) / n, sum(ys) / n
    sxy = sxx = syy = 0.0
    for x, y in zip(xs, ys):
        dx, dy = x - mx, y - my
        sxy += dx * dy
        sxx += dx * dx
        syy += dy * dy
    if sxx < 1e-6 or syy < 1e-6:
        return 0.0
    return sxy / math.sqrt(sxx * syy)


def decode_gray(args: list[str], ffmpeg: str, timeout: float = 120.0) -> list[bytes]:
    """Decode ffmpeg input `args` to 32x18 gray frames."""
    raw = subprocess.run(
        [ffmpeg, "-hide_banner", "-loglevel", "error", *args, "-map", "0:v:0", "-an",
         "-fps_mode", "passthrough", "-vf", f"scale={W}:{H}:flags=area,format=gray", "-f", "rawvideo", "-"],
        capture_output=True, timeout=timeout, creationflags=NO_WINDOW,
    ).stdout
    size = W * H
    return [raw[i:i + size] for i in range(0, len(raw) - size + 1, size)]


def decode(segs: list[Segment], a: float, b: float, work: Path, ffmpeg: str) -> list[tuple[float, bytes]]:
    """Every frame of ch04 in [a, b] as 32x18 gray, scaled the same way the scan scales the tape."""
    timeout = ffmpeg_timeout(b - a, minimum=60.0, factor=2.0, overhead=30.0, maximum=600.0)
    frames = decode_gray(open_range_args(segs, a, b, work, skip_ahead=True, ffmpeg=ffmpeg), ffmpeg, timeout=timeout)
    return [(a + i / CH04_FPS, f) for i, f in enumerate(frames)]


def _coarse_places(
    rows: list[Row], lo: float, hi: float, ref1: bytes, ref2: bytes | None, cfg: dict, shift: float = 0.0
) -> list[float]:
    """Top keyframe times in [lo, hi] matching ref1/ref2, shifted by `shift` and deduplicated within 4 s."""
    coarse = []
    for r in rows:
        if lo <= r.t <= hi and r.thumb:
            th = bytes.fromhex(r.thumb)
            sc = max(corr(th, ref1), corr(th, ref2) if ref2 else -1.0)
            if sc >= cfg["head_coarse_min"]:
                coarse.append((sc, r.t))
    coarse.sort(reverse=True)
    places: list[float] = []
    for _, t in coarse:
        cand = t + shift
        if all(abs(cand - p) > 4.0 for p in places):
            places.append(cand)
        if len(places) >= cfg["head_places"]:
            break
    return places


@dataclass
class HeadMatch:
    t: float                # ch04 time of the tape's first clean frame
    score: float            # correlation with the first thumbnail
    score2: float           # correlation of the frame a second later with the second thumbnail (-1: none)
    runner_up: float        # best score found elsewhere (another place), for telling how sure it is


def find_head(rows: list[Row], segs: list[Segment], a: float, b: float, head: bytes, head2: bytes | None,
              work: Path, ffmpeg: str, cfg: dict, extra: list[float] | None = None) -> list[HeadMatch]:
    """Every place in [a, b] that may show the tape's first clean frame, most alike first.

    `extra`: search these specific places (when a short first shot falls between ~1.5 s keyframes).
    """
    places = _coarse_places(rows, a, b, head, head2, cfg) if extra is None else []
    for t in extra or []:
        if all(abs(t - p) > 4.0 for p in places):
            places.append(t)
    found: list[HeadMatch] = []
    step = round(CH04_FPS)                   # the second thumbnail is this many frames after the first
    for p in places:
        frames = decode(segs, p - 4.5, p + 4.5, work, ffmpeg)   # room for either thumbnail a second off
        if not frames:
            continue
        s1 = [corr(f, head) for _, f in frames]
        s2 = [corr(f, head2) for _, f in frames] if head2 else None
        cands = []
        # Earliest frame of a held first shot; also check 2nd thumbnail in case frame 0 sits in a dissolve.
        best = max(s1)
        i = next(k for k, v in enumerate(s1) if v >= best - cfg["head_hold"])
        cands.append((i, False))
        if s2:
            best2 = max(s2)
            j = next(k for k, v in enumerate(s2) if v >= best2 - cfg["head_hold"])
            cands.append((j - step, True))
        for i, by2 in cands:
            t = frames[0][0] + i / CH04_FPS
            if not (0 <= i < len(frames)) or (s2 and not (0 <= i + step < len(frames))):
                # Re-decode locally if the paired thumbnail fell just outside the ±4.5 s window.
                more = decode(segs, t - 1.5, t + 2.5, work, ffmpeg)
                if more:
                    if by2:
                        m2 = [corr(f, head2) for _, f in more]
                        best2 = max(m2)
                        k2 = next(k for k, v in enumerate(m2) if v >= best2 - cfg["head_hold"])
                        t = more[k2][0] - step / CH04_FPS
                        near = [corr(f, head) for ft, f in more if abs(ft - t) <= 0.05]
                        found.append(HeadMatch(t, max(near, default=-1.0), m2[k2], -1.0))
                        continue
                    m1 = [corr(f, head) for _, f in more]
                    best = max(m1)
                    k = next(k for k, v in enumerate(m1) if v >= best - cfg["head_hold"])
                    t = more[k][0]
                    sc2 = -1.0
                    if head2:
                        # Held first picture may push the 2nd thumbnail slightly past t + 1 s.
                        near = [corr(f, head2) for ft, f in more if -0.1 <= ft - (t + step / CH04_FPS) <= 0.3]
                        sc2 = max(near, default=-1.0)
                    found.append(HeadMatch(t, m1[k], sc2, -1.0))
                    continue
            sc1 = s1[i] if 0 <= i < len(frames) else -1.0
            sc2 = s2[i + step] if s2 and 0 <= i + step < len(frames) else -1.0
            found.append(HeadMatch(t, sc1, sc2, -1.0))
    found.sort(key=lambda m: -(max(m.score, m.score2) + min(m.score, m.score2) if m.score2 > -1 else 2 * m.score))
    return found


def tail_head_places(rows: list[Row], a: float, b: float, tail: bytes, tail2: bytes | None,
                     tail_offset: float, head_offset: float, cfg: dict) -> list[float]:
    """Candidate head times back-projected by `(tail_offset - head_offset)` from ch04 keyframes matching the 2B tail."""
    delta = tail_offset - head_offset
    if delta <= 0:
        return []
    return _coarse_places(rows, a + delta - 5.0, b + delta + 5.0, tail, tail2, cfg, shift=-delta)


def earlier_repeat(segs: list[Segment], t: float, lo: float, head: bytes, head2: bytes | None, work: Path,
                   ffmpeg: str, cfg: dict) -> HeadMatch | None:
    """Earliest occurrence in [lo, t - 2 s) matching both thumbnails (for looped tapes missed by keyframes)."""
    if t - lo < 3.0:
        return None
    frames = decode(segs, lo, t, work, ffmpeg)
    step = round(CH04_FPS)
    i = 0
    while i + step + 10 < len(frames) and frames[i][0] < t - 2.0:
        if corr(frames[i][1], head) < cfg["head_match_min"]:
            i += 1
            continue
        s1 = [corr(f, head) for _, f in frames[i:i + 10]]
        best = max(s1)
        k = i + next(n for n, v in enumerate(s1) if v >= best - cfg["head_hold"])
        sc2 = -1.0
        if head2 is not None:
            sc2 = max(corr(f, head2) for _, f in frames[k + step - 3:k + step + 10])
            if sc2 < cfg["head_match_min"]:
                i += 10
                continue
        return HeadMatch(frames[k][0], s1[k - i], sc2, -1.0)
    return _repeat_by_second(frames, t, head, head2, step, cfg)


def _repeat_by_second(frames, t: float, head: bytes, head2: bytes | None, step: int, cfg: dict) -> HeadMatch | None:
    """Match an earlier repeat via the 2nd thumbnail when frame 0 is still under a studio dissolve."""
    if head2 is None:
        return None
    for j in range(step, len(frames)):
        if frames[j][0] >= t - 2.0 + step / CH04_FPS:
            break
        if corr(frames[j][1], head2) < cfg["head2_alone_min"]:
            continue
        near = range(max(j - step - 3, 0), min(j - step + 4, len(frames)))
        s1 = max(corr(frames[n][1], head) for n in near)
        if s1 < cfg["head_dissolve_min"]:
            continue
        return HeadMatch(frames[j][0] - step / CH04_FPS, s1, corr(frames[j][1], head2), -1.0)
    return None


def good(m: HeadMatch, has_head2: bool, cfg: dict) -> bool:
    """One of the two thumbnails clearly there, the other at least fairly (it may be in a dissolve)."""
    if not has_head2:
        return m.score >= cfg["head_match_min"]
    return max(m.score, m.score2) >= cfg["head_match_min"] and min(m.score, m.score2) >= cfg["head2_match_min"]


def choose(found: list[HeadMatch], has_head2: bool, support, cfg: dict, tape_seconds: float = 0.0) -> tuple[HeadMatch | None, str]:
    """The one place the tape starts, or (None, why).

    Alike places closer together than the tape is long are one airing (a held picture, or the same shot
    coming back later in the story): the earliest is the start. Places further apart (the headlines at
    the top of the show, another story using the same footage): the one this story's bar follows.
    """
    cluster = max(cfg["head_cluster"], tape_seconds - 5.0)
    ok = [m for m in found if good(m, has_head2, cfg)]
    if not ok and has_head2:
        # Fallback: strong 2nd thumbnail when frame 0 is masked by a fade/wipe.
        ok = []
        for m in found:
            if m.score2 < cfg.get("head2_alone_min", 2.0):
                continue
            if m.score < cfg["head2_match_min"]:
                # Studio wipe covered frame 0: prefer the 1st thumbnail's own match within 1 s after.
                near = [n for n in found if 0 < n.t - m.t <= 1.0 and n.score >= cfg.get("head_near_min", 0.5)]
                if near:
                    m = max(near, key=lambda n: n.score)
            ok.append(m)
    if not ok:
        best = found[0] if found else None
        return None, "找不到" + ("" if best is None else f"（最像 {best.score:.2f}／1 秒後 {best.score2:.2f}）")
    # a held picture matches at several points close together: one place, starting at the earliest
    places: list[HeadMatch] = []
    for m in sorted(ok, key=lambda m: m.t):
        if places and m.t - places[-1].t <= cluster:
            continue
        places.append(m)
    if len(places) > 1:
        sup = sorted(((support(m.t), m) for m in places), key=lambda x: -x[0])
        if sup[0][0] >= cfg["head_support_min"] and sup[0][0] >= 2 * sup[1][0]:
            top = sup[0][1]
            top.runner_up = max(m.score for m in places if m is not top)
            return top, ""
        return None, f"有 {len(places)} 處都像，標題條也分不出來（" + "、".join(str(n) for n, _ in sup) + "）"
    top = places[0]
    others = [m for m in found if abs(m.t - top.t) > 2.0]
    top.runner_up = max((m.score for m in others), default=-1.0)
    return top, ""
