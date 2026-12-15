"""Bottom-up cutting: split the rundown into stories first, then ask which doc entry each one is.

A package carries a blue location tag from start to finish; the studio lead-in does not.
So one run of tagged keyframes is one package, whatever its bars say. Stories with no
tag (live shots) are found afterwards from the headline bar, inside the doc-time window.
The doc title is only used to name a story, against every bar seen inside it.
"""
from __future__ import annotations

import subprocess
import tempfile
from dataclasses import dataclass, field
from pathlib import Path

from .index import Row
from .locate import END_BEFORE_DISSOLVE, END_PEAK, is_signoff, scene_peaks, similarity
from .recording import DEFAULT_FFMPEG, NO_WINDOW, Segment, open_range_args

W, H = 160, 72            # upper 800 lines of the picture: no bars, no ticker
FPS = 10
PIXEL_DELTA = 14          # gray levels
GLOBAL_CHANGE = 0.5       # share of pixels changing at once: a cut or dissolve
QUIET = 0.15              # share of pixels changing per frame in a still studio shot
QUIET_SECONDS = 1.0
LEAD_MAX = 60.0
LEAD_WINDOW = 75.0        # how far before the first tag the start search looks
START_AFTER_CHANGE = 0.65
TAG_GAP = 4.6             # a tag gone for longer than this ends the package
MIN_PACKAGE = 15.0
MATCH_MIN = 0.5
HINT_WINDOW = 900.0
LIVE_WINDOW = 420.0
LIVE_MAX = 400.0
LIVE_GAP = 6.0
BAR_PEAK = 0.4            # the bar appearing or going away, in the bar crop
LIVE_START_AFTER = 0.5
LIVE_END_BEFORE = 1.0


@dataclass
class Story:
    start: float
    end: float
    bars: list[str] = field(default_factory=list)
    kind: str = "package"
    dual: bool = False
    notes: list[str] = field(default_factory=list)

    def score(self, title: str) -> float:
        return max((similarity(title, b) for b in self.bars), default=0.0)


def _changes(segments: list[Segment], a: float, b: float, work: Path, ffmpeg: str) -> list[tuple[float, float]]:
    """(time, share of pixels changed since the previous frame) at FPS."""
    args = [ffmpeg, "-hide_banner", "-loglevel", "error", *open_range_args(segments, a, b, work), "-map", "0:v:0", "-an",
            "-vf", f"bwdif=mode=send_frame:parity=tff,crop=1920:800:0:0,fps={FPS},scale={W}:{H},format=gray",
            "-f", "rawvideo", "-"]
    raw = subprocess.run(args, capture_output=True, creationflags=NO_WINDOW).stdout
    size = W * H
    out = []
    prev = None
    for i in range(len(raw) // size):
        cur = raw[i * size:(i + 1) * size]
        if prev is not None:
            out.append((a + i / FPS, sum(abs(x - y) > PIXEL_DELTA for x, y in zip(cur, prev)) / size))
        prev = cur
    return out


def find_start(changes: list[tuple[float, float]]) -> float | None:
    """The first whole-picture change that follows a still studio shot."""
    window = int(QUIET_SECONDS * FPS)
    best = None
    i = 0
    while i < len(changes):
        if changes[i][1] < GLOBAL_CHANGE:
            i += 1
            continue
        first = i
        while i + 1 < len(changes) and changes[i + 1][1] >= GLOBAL_CHANGE:
            i += 1
        before = [c[1] for c in changes[max(first - window, 0):first]]
        if len(before) >= window // 2 and sum(before) / len(before) < QUIET:
            return changes[i][0]
        i += 1
    return best


def first_change(changes: list[tuple[float, float]]) -> float | None:
    return next((t for t, share in changes if share >= GLOBAL_CHANGE), None)


def package_runs(rows: list[Row]) -> list[tuple[int, int]]:
    runs: list[tuple[int, int]] = []
    start = last = None
    for i, r in enumerate(rows):
        if not r.blue_tag:
            continue
        if start is None:
            start = i
        elif r.t - rows[last].t > TAG_GAP or (is_signoff(rows[last].bar) and not is_signoff(r.bar)):
            runs.append((start, last))
            start = i
        last = i
    if start is not None:
        runs.append((start, last))
    return [(a, b) for a, b in runs if rows[b].t - rows[a].t >= MIN_PACKAGE]


def split_stories(rows: list[Row], segments: list[Segment], ffmpeg: str = DEFAULT_FFMPEG) -> list[Story]:
    stories: list[Story] = []
    previous_end = 0.0
    with tempfile.TemporaryDirectory(prefix="newscut_") as td:
        work = Path(td)
        for first, last in package_runs(rows):
            t0, t1 = rows[first].t, rows[last].t
            lead_from = max(previous_end, t0 - LEAD_MAX)
            # The studio lead-in begins when this story's bar comes up after the previous story.
            bar_up = next((r.t for r in rows[max(first - 40, 0):first] if r.t >= lead_from and r.has_bar), None)
            if bar_up is not None:
                lead_from = bar_up
            lead = [r.bar for r in rows[max(first - 40, 0):first] if r.t >= lead_from]
            story = Story(0.0, 0.0, bars=[b for b in lead + [r.bar for r in rows[first:last + 1]] if len(b) >= 5])
            start = find_start(_changes(segments, lead_from, t0 + 0.6, work, ffmpeg))
            if start is None:
                story.notes.append("找不到棚內轉場，起點用地名標籤時間")
                story.start = t0
            else:
                story.start = start + START_AFTER_CHANGE
            peaks = scene_peaks(segments, t1, t1 + 4.0, "crop=1920:96:0:867", END_PEAK, work, ffmpeg)
            story.end = (peaks[0][0] - END_BEFORE_DISSOLVE) if peaks else t1 + 1.0
            if not peaks:
                story.notes.append("結尾找不到轉場")
            if not any(is_signoff(r.bar) for r in rows[max(last - 4, first):last + 2]):
                story.notes.append("結尾沒看到報導字樣")
            previous_end = story.end
            stories.append(story)
    return stories


def match_story(stories: list[Story], title: str, hint: float | None, used: set[int]) -> tuple[int, float] | None:
    best = None
    for n, s in enumerate(stories):
        if n in used or (hint is not None and abs(s.start - hint) > HINT_WINDOW):
            continue
        sc = s.score(title)
        distance = abs(s.start - hint) if hint is not None else 0.0
        if sc >= MATCH_MIN and (best is None or (sc, -distance) > (best[1], best[2])):
            best = (n, sc, -distance)
    return (best[0], best[1]) if best else None


def _on_reporter(r: Row) -> bool:
    return r.dual or "記" in r.credit or "推播" in r.credit


def locate_live(rows: list[Row], segments: list[Segment], title: str, hint: float | None,
                ffmpeg: str = DEFAULT_FFMPEG) -> tuple[Story, float] | None:
    """A live shot: the run of credit line or dual box around the bar that matches the title."""
    hits = [(i, similarity(title, r.bar)) for i, r in enumerate(rows)
            if r.bar and (hint is None or abs(r.t - hint) <= LIVE_WINDOW)]
    strong = [h for h in hits if h[1] >= MATCH_MIN]
    if not strong:
        return None
    anchor = min(strong, key=lambda h: abs(rows[h[0]].t - hint))[0] if hint is not None else strong[0][0]
    near = [i for i in range(max(anchor - 40, 0), min(anchor + 40, len(rows))) if _on_reporter(rows[i])]
    if not near:
        return None
    seed = min(near, key=lambda i: abs(i - anchor))
    first = last = seed
    for i in range(seed - 1, -1, -1):
        if rows[first].t - rows[i].t > LIVE_GAP:
            break
        if _on_reporter(rows[i]):
            first = i
    for i in range(seed + 1, len(rows)):
        if rows[i].t - rows[last].t > LIVE_GAP or rows[i].t - rows[seed].t > LIVE_MAX:
            break
        if _on_reporter(rows[i]):
            last = i
    with tempfile.TemporaryDirectory(prefix="newscut_") as td:
        work = Path(td)
        t0, t1 = rows[first].t, rows[last].t
        story = Story(0.0, 0.0, bars=[r.bar for r in rows[first:last + 1] if len(r.bar) >= 5], kind="live")
        story.dual = any(r.dual for r in rows[first:min(first + 8, last + 1)])
        change = find_start(_changes(segments, t0 - 20, t0 + 0.6, work, ffmpeg))
        story.start = (change + START_AFTER_CHANGE) if change else t0
        if not change:
            story.notes.append("找不到轉場，起點用記者字樣時間")
        change = first_change(_changes(segments, t1, t1 + 6, work, ffmpeg))
        story.end = (change - END_BEFORE_DISSOLVE) if change else t1 + 1.0
        if not change:
            story.notes.append("結尾找不到轉場")
        return story, max(h[1] for h in strong)

def locate_chain(rows: list[Row], segments: list[Segment], bars: list[str], hint: float,
                 ffmpeg: str = DEFAULT_FFMPEG) -> tuple[Story | None, str]:
    """A live shot by the run of its headline bars (any of the rundown's bars for the story).

    The run may cross several bars, so OCR gaps in the credit line do not cut it short.
    Start: the picture change just before the first bar. End: the first change after the last bar.
    Returns (story, "") or (None, reason).
    """
    from .match import chains, choose_chain
    chain, why = choose_chain(rows, chains(rows, bars), hint)
    if chain is None:
        return None, why
    t0, t1 = rows[chain.first].t, rows[chain.last].t
    with tempfile.TemporaryDirectory(prefix="newscut_") as td:
        work = Path(td)
        story = Story(0.0, 0.0, bars=[r.bar for r in rows[chain.first:chain.last + 1] if len(r.bar) >= 5], kind="live")
        story.dual = any(r.dual for r in rows[max(chain.first - 4, 0):chain.first + 6])
        story.notes.append(f"標題條連續段 {t1 - t0:.0f} 秒，字卡 {chain.bars_hit} 種")
        # The bar comes up with the shot and goes away a little after the human's cut: both are strong
        # peaks in the bar crop. The two offsets were read off four stories (see 進度.md).
        bar_crop = "crop=1920:96:0:867"
        up = [p for p in scene_peaks(segments, t0 - 3.0, t0 + 0.4, bar_crop, BAR_PEAK, work, ffmpeg) if p[1] >= BAR_PEAK]
        down = [p for p in scene_peaks(segments, t1, t1 + 4.0, bar_crop, BAR_PEAK, work, ffmpeg) if p[1] >= BAR_PEAK]
        if up:
            story.start = up[-1][0] + LIVE_START_AFTER
        else:
            story.start = t0
            story.notes.append("起點附近沒有明顯轉場")
        if down:
            story.end = down[0][0] - LIVE_END_BEFORE
        else:
            story.end = t1 + 1.0
            story.notes.append("結尾找不到轉場")
        return story, ""


TAG_REACH = 8.0           # the start change must be this close before the location tag; a package whose tag comes later is not guessed
PRE_GAP = 8.0             # another still-studio exit this close before the chosen one: cannot tell which is the package start


def exits(changes: list[tuple[float, float]]) -> list[tuple[float, bool]]:
    """(time the change ends, quiet before it) for each whole-picture change run."""
    window = int(QUIET_SECONDS * FPS)
    out = []
    i = 0
    while i < len(changes):
        if changes[i][1] < GLOBAL_CHANGE:
            i += 1
            continue
        first = i
        while i + 1 < len(changes) and changes[i + 1][1] >= GLOBAL_CHANGE:
            i += 1
        before = [c[1] for c in changes[max(first - window, 0):first]]
        quiet = len(before) >= window // 2 and sum(before) / len(before) < QUIET
        out.append((changes[i][0], quiet))
        i += 1
    return out


def package_start(changes: list[tuple[float, float]], t0: float, allow_multi: bool = False, reach: float = TAG_REACH,
                  quiet_only: bool = True) -> tuple[float | None, str]:
    """The LAST change out of a still studio shot up to the first location-tag time `t0`.

    None with a reason when there is no such change, or when an earlier one lies within PRE_GAP
    (a package that opens with its own cuts looks the same as a studio with graphics).
    The three keyword arguments only exist to measure what relaxing each check would do.
    """
    quiet = [t for t, q in exits(changes) if (q or not quiet_only) and t0 - reach <= t <= t0 + 0.7]
    if not quiet:
        return None, "找不到棚內靜止畫面後的轉場"
    if len(quiet) > 1 and quiet[-1] - quiet[-2] < PRE_GAP and not allow_multi:
        return None, f"起點有多個候選轉場（相隔 {quiet[-1] - quiet[-2]:.1f} 秒）"
    return quiet[-1] + START_AFTER_CHANGE, ""


TAPE_SNAP = 3.0           # the change must be this close to (end - tape length)


def start_from_tape(changes: list[tuple[float, float]], end: float, tape: float) -> tuple[float | None, str]:
    """When the rundown has a tape length: the whole-picture change nearest to end - tape."""
    want = end - tape
    near = sorted(((abs(t + START_AFTER_CHANGE - want), t + START_AFTER_CHANGE) for t, _ in exits(changes)
                   if abs(t + START_AFTER_CHANGE - want) <= TAPE_SNAP))
    if not near:
        return None, "帶長推算的起點附近沒有轉場"
    if len(near) > 1 and near[1][0] - near[0][0] < 1.0:
        return None, "帶長推算的起點附近有兩個轉場分不出來"
    return near[0][1], ""
