"""TEST ONLY: the newsorder XML of a past day, converted to the same records as `rundown.py`.

Production reads the script tool's JSON and never needs this. The XML has no tape length
(tape_seconds is 0). One GET per day, kept under cache/rundown.
"""
from __future__ import annotations

import os
import urllib.request
import xml.etree.ElementTree as ET
from pathlib import Path

from .rundown import RundownStory, parse_script

# 網址不寫在程式裡（程式碼公開）：文稿工具設定用環境變數帶進來；{d}＝YYYYMMDD
URL = os.environ.get("NEWS_CUT_RUNDOWN_URL", "")
DEFAULT_ROOT = Path(__file__).resolve().parent.parent / "cache" / "rundown"


def fetch(date: str, cache: Path = DEFAULT_ROOT) -> Path:
    """`date` is YYYY-MM-DD. Downloads once; later calls use the local file."""
    d = date.replace("-", "")
    target = Path(cache) / f"{d}RunDown.xml"
    if not target.exists():
        target.parent.mkdir(parents=True, exist_ok=True)
        with urllib.request.urlopen(URL.format(d=d), timeout=60) as r:
            target.write_bytes(r.read())
    return target


def load_xml(path: Path) -> dict[str, list[RundownStory]]:
    shows: dict[str, list[RundownStory]] = {}
    for rd in ET.parse(path).getroot().findall("RUNDOWN"):
        name = (rd.findtext("NAME") or "").strip()
        items = []
        for n in rd.findall("NEWS"):
            slug = (n.findtext("TITLE") or "").strip()
            if not slug:
                continue
            info = parse_script((n.findtext("CONTENT") or "").splitlines())
            items.append(RundownStory(slug=slug, style=(n.findtext("V-STYLE") or "").strip(), show=name,
                                      id=(n.findtext("ID") or "").strip(), updated=(n.findtext("PUBDATE") or "").strip(), **info))
        shows[name] = items
    return shows


def load_day(date: str, cache: Path = DEFAULT_ROOT) -> dict[str, list[RundownStory]]:
    return load_xml(fetch(date, cache))
