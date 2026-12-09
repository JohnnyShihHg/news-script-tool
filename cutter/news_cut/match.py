"""Pick the story for a doc entry by comparing the screen's headline bars with ALL the bars the
rundown lists for that story, then decide whether to output a clip at all.

A story is "found" only when the evidence is clear. Anything unclear returns a reason, not a guess.
"""
from __future__ import annotations

import re
from dataclasses import dataclass, field

from .index import Row
from .locate import normalize, similarity
from .rundown import RundownStory

FILLER_TEXT = "下載東森新聞APP 掌握最新資訊"
FILLER = ("東森新聞APP", "東森新聞app")     # appended to every 推播, says nothing about the story
BAR_HIT = 0.6                # a keyframe's bar counts as this story's bar
MARGIN = 0.15                # best entry must beat the next entry by this much
CHAIN_GAP = 15.0             # seconds without a bar hit that still belong to one live run
HINT_WINDOW = 900.0          # doc time is only a hint: use it to choose between airings, not to find them
LIVE_MIN, LIVE_MAX = 20.0, 400.0
SOT_MIN, SOT_MAX = 25.0, 330.0
TAPE_TOLERANCE = 6.0         # seconds: output length vs rundown tape length
NAME_SPLIT = re.compile(r"[、.．,/／&＆\s]+")


def story_bars(r: RundownStory | None, extra: str = "") -> list[str]:
    out = [b for b in (r.bars if r else []) if not any(f in b for f in FILLER)]
    if extra and extra not in out:
        out.append(extra)
    return out


def bar_score(bars: list[str], text: str) -> float:
    return max((similarity(b, text) for b in bars), default=0.0)


def set_score(bars: list[str], seen: list[str]) -> float:
    """Best match between any rundown bar and any bar read from the screen."""
    return max((bar_score(bars, t) for t in seen), default=0.0)


def pick_version(shows: dict[str, list[RundownStory]], slug: str, hint: float) -> tuple[RundownStory | None, list[str]]:
    """The entry of the show that was on at the doc time; if it has no bars, borrow from the same slug elsewhere."""
    notes: list[str] = []
    key = normalize(slug)
    found = [x for v in shows.values() for x in v if normalize(x.slug) == key]
    if not found:
        return None, ["rundown 找不到這個 slug"]

    def start(x: RundownStory) -> float:
        return int(x.show[:2]) * 3600 + int(x.show[2:]) * 60 if x.show.isdigit() and len(x.show) == 4 else 1e9

    before = [x for x in found if start(x) <= hint + 600]
    primary = max(before, key=start) if before else min(found, key=start)
    if primary.bars:
        return primary, notes
    donors = [x for x in found if x.bars]
    if not donors:
        return primary, ["rundown 這則沒有任何標題字卡"]
    merged = RundownStory(**{**primary.__dict__, "bars": donors[0].bars})
    for d in donors[1:]:
        merged.bars = merged.bars + [b for b in d.bars if b not in merged.bars]
    merged.credit = merged.credit or donors[0].credit
    notes.append(f"{primary.show} 節沒有標題字卡，用其他節同 slug 的")
    return merged, notes


def names_of(credit: str) -> list[str]:
    """`東森新聞記者 楊絜安`, `記者:劉瀚元.楊欣怡/台北` -> ['楊絜安'] / ['劉瀚元', '楊欣怡']."""
    t = re.sub(r"^.*?(記者|推播記者|推播)[:：\s]*", "", credit)
    t = t.split("/")[0].split("／")[0]
    return [n for n in NAME_SPLIT.split(t) if len(n) >= 2]


def credit_hits(rows: list[Row], credit: str) -> int:
    """Rows whose OCR credit text holds a bigram of an expected reporter name. Weak, supporting evidence."""
    pairs = {n[i:i + 2] for n in names_of(credit) for i in range(len(n) - 1)}
    return sum(any(p in r.credit for p in pairs) for r in rows) if pairs else 0


@dataclass
class Chain:
    first: int                  # row indexes
    last: int
    bars_hit: int               # distinct rundown bars seen
    best: float
    notes: list[str] = field(default_factory=list)


def chains(rows: list[Row], bars: list[str]) -> list[Chain]:
    """Runs of keyframes whose bar is one of the story's bars, across changing bars."""
    out: list[Chain] = []
    seen: list[set[int]] = []
    for i, r in enumerate(rows):
        if not r.bar:
            continue
        scores = [similarity(b, r.bar) for b in bars]
        top = max(scores, default=0.0)
        if top < BAR_HIT:
            continue
        which = scores.index(top)
        if out and r.t - rows[out[-1].last].t <= CHAIN_GAP:
            c = out[-1]
            c.last, c.best = i, max(c.best, top)
            seen[-1].add(which)
        else:
            out.append(Chain(i, i, 0, top))
            seen.append({which})
        out[-1].bars_hit = len(seen[-1])
    return out


def extend_with_filler(rows: list[Row], c: Chain) -> None:
    """推播 ends with the 下載東森新聞APP card, which is not in `bars` but belongs to the run."""
    i = c.last
    while i + 1 < len(rows) and rows[i + 1].t - rows[i].t <= CHAIN_GAP:
        i += 1
        if similarity(FILLER_TEXT, rows[i].bar) >= BAR_HIT:
            c.last = i
        elif rows[i].t - rows[c.last].t > CHAIN_GAP:
            break


def choose_chain(rows: list[Row], cands: list[Chain], hint: float) -> tuple[Chain | None, str]:
    """The chain near the doc time; two comparable chains near it is ambiguous."""
    near = [c for c in cands if abs(rows[c.first].t - hint) <= HINT_WINDOW and rows[c.last].t - rows[c.first].t >= 6]
    if not near:
        return None, "畫面標題條在文稿時間附近找不到這則"
    near.sort(key=lambda c: -(rows[c.last].t - rows[c.first].t))
    if len(near) > 1 and (rows[near[1].last].t - rows[near[1].first].t) >= 0.6 * (rows[near[0].last].t - rows[near[0].first].t):
        return None, "文稿時間附近有兩段都像這則（重複播出），分不出來"
    extend_with_filler(rows, near[0])
    return near[0], ""


def match_package(stories, bars: list[str], hint: float, others: list[list[str]] | None = None, pick_best: bool = False) -> tuple[int | None, float, str]:
    """Index of the split story (segment.Story) that carries this entry's bars, or (None, score, reason)."""
    scored = [(set_score(bars, s.bars), n) for n, s in enumerate(stories)]
    near = [(sc, n) for sc, n in scored if sc >= BAR_HIT and abs(stories[n].start - hint) <= HINT_WINDOW]
    if not near:
        anywhere = max((sc for sc, _ in scored), default=0.0)
        return None, anywhere, ("畫面標題條在文稿時間附近找不到這則" if anywhere < BAR_HIT else "標題條對得上但離文稿時間太遠")
    near.sort(reverse=True)
    best_sc, best_n = near[0]
    rivals = [n for sc, n in near[1:] if sc >= best_sc - MARGIN]
    if rivals and not pick_best:
        return None, best_sc, "文稿時間附近有兩段都像這則，分不出來"
    for ob in [] if pick_best else (others or []):
        if set_score(ob, stories[best_n].bars) >= best_sc - MARGIN:
            return None, best_sc, "這一段同樣符合文稿裡另一則的標題條，分不出來"
    return best_n, best_sc, ""


def match_by_location(stories, rows: list[Row], location: str, hint: float, claimed: set[int]) -> tuple[int | None, str]:
    """Last resort for a package whose headline bar cannot be read at all (no yellow bar, or unreadable).

    Only a split story with no yellow headline bar on screen, near the doc time, whose location tag text has the
    rundown's location, and only when exactly one story fits. Weak evidence, so ambiguity means none.
    """
    place = "".join(location.split())
    if len(place) < 2:
        return None, "rundown 沒有地點"
    fits = []
    for n, s in enumerate(stories):
        if n in claimed or abs(s.start - hint) > HINT_WINDOW:
            continue
        span = [r for r in rows if s.start <= r.t <= s.end]
        if not span or sum(r.has_bar for r in span) > 0.25 * len(span):
            continue            # a yellow bar is on screen: its text should have matched something
        hits = sum(place in "".join(r.credit.split()) for r in span)
        if hits >= 4:
            fits.append(n)
    if len(fits) == 1:
        return fits[0], ""
    return None, ("沒有標題條可讀的一段符合地點" if not fits else "好幾段沒有標題條的都符合地點，分不出來")
