"""Per-show rundown data: for each story its slug, style, tape length and what the cards say.

Production source is the JSON that the script tool writes (`rundown/YYYYMMDD.json`, read only).
The card parsing follows `core/src/rundown.rs` in nst-dev, so both sources agree.
"""
from __future__ import annotations

import json
import os
import re
import time
from dataclasses import dataclass, field
from datetime import date, timedelta
from pathlib import Path

from .locate import normalize, similarity

BAR_CUE = re.compile(r"^\[bar(?:_[^\]]*)?\]", re.I)
SUPER_CUE = re.compile(r"^\[super[右大][^\]]*\]", re.I)
CREDIT_WORDS = ("記者", "推播")
FILLER = ("東森新聞APP", "東森新聞app")     # appended to every 推播, says nothing about the story
DEFAULT_DIR = Path(os.environ.get("APPDATA", "")) / "ebc" / "news-script-tool" / "rundown"


@dataclass
class RundownStory:
    slug: str
    style: str = ""
    tape_seconds: int = 0
    bars: list[str] = field(default_factory=list)
    credit: str = ""
    dual: bool = False
    location: str = ""
    show: str = ""          # show folder name, e.g. "1200"
    id: str = ""
    updated: str = ""
    video_id: str = ""
    tops: list[str] = field(default_factory=list)   # 天標 (top-left title), from the XML only


def _tag_text(line: str, tag: str) -> str | None:
    if line[:len(tag)].lower() == tag.lower():
        return line[len(tag):].strip()
    return None


def parse_script(lines: list[str]) -> dict:
    """bars, credit, dual, location from the card lines of one script."""
    lines = [l.strip() for l in lines]
    info = {"bars": [], "credit": "", "dual": any("[雙框" in l for l in lines), "location": "", "tops": []}
    for i, cue in enumerate(lines):
        is_bar, is_super, is_loc = bool(BAR_CUE.match(cue)), bool(SUPER_CUE.match(cue)), cue.startswith("[地點")
        is_top = cue.startswith("[天標")
        if not (is_bar or is_super or is_loc or is_top):
            continue
        block = []
        for l in lines[i + 1:]:
            if not l:
                if block:
                    break
                continue
            if l.startswith("[") or l == ">]":
                break
            block.append(l)
        if is_top:
            for l in block:
                t2 = _tag_text(l, "T2")
                if t2 and t2 not in info["tops"]:
                    info["tops"].append(t2)
        if is_bar:
            for l in block:
                t2 = _tag_text(l, "T2")
                if t2 and t2 not in info["bars"]:
                    info["bars"].append(t2)
        if is_super and not info["credit"]:
            for l in block:
                t1 = _tag_text(l, "T1")
                if t1 is not None and any(w in t1 for w in CREDIT_WORDS):
                    info["credit"] = t1
                    break
        if is_loc and not info["location"]:
            for l in block:
                t1 = _tag_text(l, "T1")
                if t1:
                    info["location"] = t1
                    break
    return info


def load_json(path: Path) -> dict[str, list[RundownStory]]:
    """show -> stories, from the script tool's file. Read only."""
    data = json.loads(Path(path).read_text(encoding="utf-8"))
    shows = {}
    for show, items in data.get("shows", {}).items():
        shows[show] = [RundownStory(slug=s.get("slug", ""), style=s.get("style", ""), tape_seconds=int(s.get("tape_seconds") or 0),
                                    bars=list(s.get("bars", [])), credit=s.get("credit", ""), dual=bool(s.get("dual")),
                                    location=s.get("location", ""), show=show, id=s.get("id", ""), updated=s.get("updated", ""),
                                    video_id=s.get("video_id", ""))
                       for s in items]
    return shows


def story_bars(r: RundownStory | None, extra: str = "") -> list[str]:
    out = [b for b in (r.bars if r else []) if not any(f in b for f in FILLER)]
    if extra and extra not in out:
        out.append(extra)
    return out


def bar_score(bars: list[str], text: str) -> float:
    return max((similarity(b, text) for b in bars), default=0.0)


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


def load_rundowns(day: date) -> dict[date, dict[str, list[RundownStory]]]:
    out = {}
    for d in (day - timedelta(days=1), day):
        path = DEFAULT_DIR / f"{d:%Y%m%d}.json"
        if path.exists():
            out[d] = load_json(path)
    return out


def load_tops(day: date, root: Path, refresh_minutes: float, log, url: str = "") -> dict[str, list[str]]:
    """slug -> 天標 lines, from the rundown XML of the day and the day before."""
    import urllib.request
    import xml.etree.ElementTree as ET
    out: dict[str, list[str]] = {}
    for d in (day - timedelta(days=1), day):
        path = root / "rundown_xml" / f"{d:%Y%m%d}RunDown.xml"
        stale = bool(url) and (not path.exists() or (d >= date.today() - timedelta(days=1) and
                 time.time() - path.stat().st_mtime > refresh_minutes * 60))
        if stale:
            try:
                path.parent.mkdir(parents=True, exist_ok=True)
                with urllib.request.urlopen(url.format(d=f"{d:%Y%m%d}"), timeout=60) as r:
                    data = r.read()
                path.write_bytes(data)
            except Exception as e:
                log(f"rundown XML {d} 讀取失敗：{e}")
        if not path.exists():
            continue
        try:
            root_el = ET.parse(path).getroot()
        except ET.ParseError as e:
            log(f"rundown XML {d} 格式錯誤：{e}")
            continue
        for rd in root_el.findall("RUNDOWN"):
            for n in rd.findall("NEWS"):
                slug = (n.findtext("TITLE") or "").strip()
                tops = parse_script((n.findtext("CONTENT") or "").splitlines())["tops"]
                if slug and tops:
                    out.setdefault(slug, [])
                    out[slug] += [t for t in tops if t not in out[slug]]
    return out


def find_story(rundowns, slug: str, day: date, hint: float) -> tuple[RundownStory | None, list[str]]:
    for d, shows in sorted(rundowns.items(), reverse=True):
        h = hint + (day - d).days * 86400
        r, notes = pick_version(shows, slug, h)
        if r is not None:
            return r, notes
    return None, ["rundown 找不到這個 slug"]
