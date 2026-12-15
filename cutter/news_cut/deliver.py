"""Copy checked clips to the upload folders people already use (12/10).

A clip goes out once a person has vouched for it: marked 「對」 on the 剪輯 page, or re-cut by hand.
Where it goes depends on when it aired (seconds from the day's midnight):
  07:00–14:00            → <deliver_root>\\MMDD晚播 of that day
  14:00–01:00 next day   → <deliver_root>\\MMDD早播 of the next day
`deliver_root` is empty by default (the address lives in E:\\自動剪輯\\config.json, not in the repo).

Never overwrites a file it did not put there: people drop their own cuts in the same folders under the
same title. What was copied is kept in delivered\\YYYYMMDD.json so a re-cut replaces our earlier copy.
"""
from __future__ import annotations

import json
import os
import shutil
from datetime import date, timedelta
from pathlib import Path

from .review import HUMAN, write_json

SPLIT = 14 * 3600          # 14:00: before → that day's 晚播, after → next day's 早播
DONE = "已剪輯"
_MISSING: set[str] = set()


def target_folder(base: Path, day: date, start: float) -> Path:
    if start < SPLIT:
        return base / f"{day:%m%d}晚播"
    return base / f"{day + timedelta(days=1):%m%d}早播"


def vouched(rec: dict, review: dict | None) -> str:
    """Why a person stands behind this clip ("" = not yet)."""
    if rec.get("status") != DONE or not rec.get("output") or rec.get("start") is None:
        return ""
    if rec.get("check") == HUMAN:
        return "人工重剪"
    if (review or {}).get("verdict") == "對":
        return "審查對"
    return ""


def plan(recs: dict[str, dict], reviews: dict[str, dict], ledger: dict[str, dict], base: Path, day: date,
         stamp_of) -> list[dict]:
    """What to copy this round. `stamp_of(path)` → a string that changes when the file is rewritten
    ("" when it is missing). A clip already copied with the same stamp is skipped."""
    out = []
    for slug, rec in recs.items():
        why = vouched(rec, reviews.get(slug))
        if not why:
            continue
        stamp = stamp_of(rec["output"])
        if not stamp or ledger.get(slug, {}).get("stamp") == stamp:
            continue
        dest = target_folder(base, day, float(rec["start"])) / Path(rec["output"]).name
        prev_entry = ledger.get(slug, {})
        out.append({"slug": slug, "src": rec["output"], "dest": str(dest), "stamp": stamp, "why": why,
                    "ours": prev_entry.get("dest") == str(dest) and not prev_entry.get("skipped")})
    return out


def _stamp(path: str) -> str:
    try:
        st = os.stat(path)
    except OSError:
        return ""
    return f"{st.st_size}:{int(st.st_mtime)}"


def run(root: Path, day: date, recs: dict[str, dict], reviews: dict[str, dict], base_dir: str, log) -> int:
    """Copy what `plan` asks for. Returns how many were copied."""
    if not base_dir:
        return 0
    base = Path(base_dir)
    path = root / "delivered" / f"{day:%Y%m%d}.json"
    try:
        ledger = json.loads(path.read_text(encoding="utf-8"))
    except FileNotFoundError:
        ledger = {}
    copied = 0
    for job in plan(recs, reviews, ledger, base, day, _stamp):
        dest = Path(job["dest"])
        entry = {"src": job["src"], "dest": job["dest"], "stamp": job["stamp"], "why": job["why"]}
        if dest.exists() and not job["ours"]:
            # someone already put a clip with this title there: theirs wins, say so once
            entry["skipped"] = "資料夾裡已有同名檔（不是自動剪輯放的），不覆蓋"
            log(f"沒有複製到上傳資料夾 {job['slug']}：{dest.parent.name} 已有同名檔，不覆蓋")
        else:
            if not dest.parent.is_dir():
                if str(dest.parent) not in _MISSING:          # said once; tried again every round
                    _MISSING.add(str(dest.parent))
                    log(f"沒有複製到上傳資料夾 {job['slug']}：{dest.parent} 不存在（資料夾由人建立，建好後自動補）")
                continue
            tmp = dest.with_name(dest.name + ".part")
            shutil.copyfile(job["src"], tmp)
            os.replace(tmp, dest)
            copied += 1
            log(f"已複製到上傳資料夾 {job['slug']}（{job['why']}）→ {dest}")
        ledger[job["slug"]] = entry
        write_json(path, ledger)
    return copied
