"""Per-show rundown data: for each story its slug, style, tape length and what the cards say.

Production source is the JSON that the script tool writes (`rundown/YYYYMMDD.json`, read only).
`rundown_xml.py` gives the same records from the newsorder XML, for testing past days only.
The card parsing follows `core/src/rundown.rs` in nst-dev, so both sources agree.
"""
from __future__ import annotations

import json
import os
import re
from dataclasses import dataclass, field
from pathlib import Path

BAR_CUE = re.compile(r"^\[bar(?:_[^\]]*)?\]", re.I)
SUPER_CUE = re.compile(r"^\[super[右大][^\]]*\]", re.I)
CREDIT_WORDS = ("記者", "推播")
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
            if not l or l.startswith("[") or l == ">]":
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
                                    location=s.get("location", ""), show=show, id=s.get("id", ""), updated=s.get("updated", ""))
                       for s in items]
    return shows


def load_day(date: str, folder: Path = DEFAULT_DIR) -> dict[str, list[RundownStory]]:
    """`date` is YYYY-MM-DD."""
    return load_json(Path(folder) / (date.replace("-", "") + ".json"))


def stories_near(shows: dict[str, list[RundownStory]], hint_seconds: float, hours: float = 1.5) -> list[RundownStory]:
    """Stories of the shows whose name (HHMM) is within `hours` of the time, plus nothing else."""
    out = []
    for show, items in shows.items():
        if not show.isdigit() or len(show) != 4:
            continue
        t = int(show[:2]) * 3600 + int(show[2:]) * 60
        if abs(t - hint_seconds) <= hours * 3600:
            out += items
    return out
