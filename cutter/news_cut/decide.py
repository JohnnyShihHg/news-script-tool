"""One doc entry in, either a clip (start, end) or the reason there is none out."""
from __future__ import annotations

import tempfile
from dataclasses import dataclass, field
from pathlib import Path

from .index import Row
from .locate import LIVE_STYLES
from dataclasses import replace

from .credit import label_span
from .reread import reread
from .match import (set_score, bar_score, BAR_HIT, names_of, match_by_location, LIVE_MAX, LIVE_MIN, SOT_MAX, SOT_MIN, TAPE_TOLERANCE, credit_hits, match_package, pick_version, story_bars)
from .recording import DEFAULT_FFMPEG, Segment
from .rundown import RundownStory
from .segment import LEAD_WINDOW, Story, _changes, locate_chain, package_runs, package_start, start_from_tape, TAG_REACH

REREAD_MIN = 8          # a second reading shorter than this is noise that matches anything
MISSING_SIGNAL = ("找不到棚內轉場", "結尾找不到轉場", "找不到轉場", "起點附近沒有明顯轉場")


def new_start(s: Story, n: int, rows: list[Row], segments: list[Segment], lead_cache: dict | None, ffmpeg: str,
              tape: int = 0, relax: frozenset = frozenset()) -> Story:
    """Replace the split story's start by the last-still-studio-exit rule (see segment.package_start)."""
    t0 = rows[package_runs(rows)[n][0]].t
    if lead_cache and n in lead_cache:
        changes = lead_cache[n]["changes"]
    else:
        with tempfile.TemporaryDirectory(prefix="newscut_") as td:
            changes = _changes(segments, t0 - LEAD_WINDOW, t0 + 1.2, Path(td), ffmpeg)
    start, why = package_start(changes, t0, "start_multi" in relax, 75.0 if "start_far" in relax else TAG_REACH,
                               "start_nonq" not in relax)
    tape_note = ""
    if start is None and tape:
        start, why2 = start_from_tape(changes, s.end, tape)
        why += "；" + why2 if why2 else ""
        tape_note = "起點用 終點-帶長 推算再對到轉場"
    if start is None and "start_missing" in relax:
        return Story(s.start, s.end, s.bars, s.kind, s.dual, [x for x in s.notes if "棚內轉場" not in x])
    out = Story(start or s.start, s.end, s.bars, s.kind, s.dual, [x for x in s.notes if "棚內轉場" not in x])
    if start is None:
        out.notes.append("找不到棚內轉場：" + why)
    elif tape_note:
        out.notes.append(tape_note)
    return out


def tag_break(rows: list[Row], start: float, end: float, gap_rows: int = 2) -> bool:
    """The location tag is gone for gap_rows keyframes or more inside a package: two packages run together."""
    run = 0
    for r in rows:
        if not start <= r.t <= end:
            continue
        run = 0 if r.blue_tag else run + 1
        if run >= gap_rows:
            return True
    return False


def _best(texts: list[str], bars: list[str]) -> str:
    return max(texts, key=lambda t: bar_score(bars, t))


def _reread_cached(cache, rows, segments, a, b, ocr, ffmpeg):
    key = (round(a), round(b))
    if cache is None:
        cache = {}
    if key not in cache:
        cache[key] = reread(rows, segments, a, b, ocr, ffmpeg)
    return cache[key]


def reread_rows(rows, segments, bars, a, b, ocr, ffmpeg, cache):
    """Rows with the bar text replaced, where a second reading matches the story's bars."""
    got = {t: _best([x for x in v if len(x) >= REREAD_MIN] or [""], bars) for t, v in _reread_cached(cache, rows, segments, a, b, ocr, ffmpeg)}
    return [replace(r, bar=got[r.t]) if r.t in got and bar_score(bars, got[r.t]) >= BAR_HIT else r for r in rows]


def reread_stories(stories, rows, segments, bars, hint, ocr, ffmpeg, cache):
    """Split stories near the doc time with extra bars from second readings of their span."""
    out = list(stories)
    for n, s in enumerate(stories):
        if abs(s.start - hint) > 900 or s.end - s.start < 15:
            continue
        got = _reread_cached(cache, rows, segments, s.start, s.end, ocr, ffmpeg)
        extra = [t for _, v in got for t in v if len(t) >= REREAD_MIN]
        out[n] = Story(s.start, s.end, s.bars + extra, s.kind, s.dual, s.notes)
    return out


@dataclass
class Decision:
    slug: str
    kind: str = ""
    clip: tuple[float, float] | None = None
    reason: str = ""                 # empty when there is a clip
    score: float = 0.0
    notes: list[str] = field(default_factory=list)
    story: int | None = None         # index into the split stories (packages)


def decide(slug: str, style: str, title: str, hint: float, shows: dict[str, list[RundownStory]], rows: list[Row],
           segments: list[Segment], stories: list[Story], others: list[list[str]], tape: int | None = None,
           claimed: set[int] | None = None, lead_cache: dict | None = None, ocr=None, reread_cache: dict | None = None,
           ffmpeg: str = DEFAULT_FFMPEG, relax: frozenset = frozenset()) -> Decision:
    """`tape` overrides the rundown's tape_seconds (what-if runs only).

    `relax` switches single checks off, only to measure what each one costs or saves
    (tests/eval_relax.py): ambiguous, start_multi, start_far, start_nonq, start_missing, end_missing,
    tag_break, dual, length, tape.
    """
    d = Decision(slug)
    r, notes = pick_version(shows, slug, hint)
    d.notes += notes
    bars = story_bars(r)
    if not bars:
        d.reason = "rundown 沒有這則的標題字卡，無法比對畫面"
        return d
    tape_s = tape if tape is not None else (r.tape_seconds if r else 0)
    live = style.strip().lower() in LIVE_STYLES
    d.kind = "live" if live else "package"
    if live:
        s, why = locate_chain(rows, segments, bars, hint, ffmpeg)
        if s is None and ocr is not None and why.startswith("畫面標題條"):
            rows2 = reread_rows(rows, segments, bars, hint - 300, hint + 600, ocr, ffmpeg, reread_cache)
            if rows2 is not None:
                s, why2 = locate_chain(rows2, segments, bars, hint, ffmpeg)
                if s is not None:
                    d.notes.append("標題條用藍色／綠色通道、反相重讀才讀到")
                    rows = rows2
        if s is None:
            d.reason = why
            return d
        d.score = 1.0
        if r and "推播" in r.credit and ocr is not None:
            # 推播: the label at the lower right comes up with the reporter shot and goes with it.
            from .match import choose_chain, chains
            ch, _ = choose_chain(rows, chains(rows, bars), hint)
            span = label_span(rows, segments, rows[ch.first].t, rows[ch.last].t, names_of(r.credit), ocr, ffmpeg)
            if span[0] is None:
                d.reason = span[1]
                return d
            s = Story(span[0], span[1], s.bars, "live", s.dual, s.notes + [f"推播署名在 {span[2]}/{span[3]} 張畫面讀到，起訖用署名出現到消失"])
            d.notes += s.notes
            d.clip = (s.start, s.end)
            length = s.end - s.start
            if not LIVE_MIN <= length <= LIVE_MAX:
                d.clip, d.reason = None, f"長度 {length:.0f} 秒不在合理範圍"
            elif tape_s and abs(length - tape_s) > TAPE_TOLERANCE:
                d.clip, d.reason = None, f"長度 {length:.0f} 秒和帶長 {tape_s} 秒差太多"
            return d
        if r and r.dual and not s.dual and "dual" not in relax:
            d.notes += s.notes
            d.reason = "文稿有雙框但畫面沒偵測到雙框，不知道起點該在雙框還是記者鏡頭"
            return d
    else:
        n, d.score, why = match_package(stories, bars, hint, others, "ambiguous" in relax)
        if n is None and ocr is not None and why.startswith("畫面標題條"):
            stories2 = reread_stories(stories, rows, segments, bars, hint, ocr, ffmpeg, reread_cache)
            n, d.score, why2 = match_package(stories2, bars, hint, others, "ambiguous" in relax)
            if n is not None:
                d.notes.append("標題條用藍色／綠色通道、反相重讀才讀到")
                stories = stories2
        if n is None and d.score < BAR_HIT and r and r.location:
            n, why2 = match_by_location(stories, rows, r.location, hint, claimed or set())
            if n is not None:
                d.notes.append("標題條讀不到，只憑地點字樣配對（證據弱）")
            else:
                why = why + "；地點配對：" + why2
        if n is None:
            d.reason = why
            return d
        s = stories[n]
        d.story = n
        tape_s = tape if tape is not None else (r.tape_seconds if r else 0)
        s = new_start(s, n, rows, segments, lead_cache, ffmpeg, tape_s, relax)
    if "end_missing" in relax:
        s.notes = [x for x in s.notes if "結尾找不到轉場" not in x]
    if live and "start_missing" in relax:
        s.notes = [x for x in s.notes if "起點附近沒有明顯轉場" not in x]
    d.notes += s.notes
    length = s.end - s.start
    lo, hi = (LIVE_MIN, LIVE_MAX) if live else (SOT_MIN, SOT_MAX)
    if any(m in note for note in s.notes for m in MISSING_SIGNAL):
        d.reason = "缺少轉場訊號：" + "；".join(n for n in s.notes if any(m in n for m in MISSING_SIGNAL))
    elif not live and "tag_break" not in relax and tag_break(rows, s.start, s.end):
        d.reason = "地名標籤在中間斷過，可能是兩則報導接在一起"
    elif "length" not in relax and not lo <= length <= hi:
        d.reason = f"長度 {length:.0f} 秒不在合理範圍"
    elif "tape" not in relax and tape_s and abs(length - tape_s) > TAPE_TOLERANCE:
        d.reason = f"長度 {length:.0f} 秒和帶長 {tape_s} 秒差太多"
    else:
        if r and r.credit:
            hits = credit_hits([x for x in rows if s.start <= x.t <= s.end], r.credit)
            d.notes.append(f"署名 {r.credit} 在畫面讀到 {hits} 次")
        d.clip = (s.start, s.end)
    return d
