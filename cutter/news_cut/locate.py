"""Find a story's airing in the index and its exact cut points.

The doc time is only a hint: position comes from the headline bar, cut points from
the picture. Rules, measured on finished clips (see README):
  start  SOT: the dissolve out of the studio, plus START_AFTER_DISSOLVE
         live styles: the same dissolve, into the dual-box shot if there is one
  end    the dissolve after the "XX 報導" bar, minus END_BEFORE_DISSOLVE
"""
from __future__ import annotations

import re
import shutil
import subprocess
import tempfile
import unicodedata
from dataclasses import dataclass, field
from pathlib import Path

from .index import Row
from .recording import DEFAULT_FFMPEG, NO_WINDOW, Segment, open_range_args

LIVE_STYLES = {"live", "slive", "sl", "4g", "sng", "推播", "推稿標", "連線", "旋風", "閃電", "海神", "dl", "dlive", "直進", "tel", "電連", "電聯", "d"}
TITLE_HIT = 0.6            # bigram overlap for a confident match (same as the 關鍵 tool)
TITLE_WEAK = 0.45
OCCURRENCE_GAP = 180.0     # hits further apart than this are separate airings
LEAD_WINDOW = 45.0         # how far before the first title hit the anchor may begin
MAX_STORY = 420.0
START_PEAK = 0.20
END_PEAK = 0.06
START_AFTER_DISSOLVE = 0.33
END_BEFORE_DISSOLVE = 0.10
NOISE = re.compile(r"[^\w]|_")
PREFIX = re.compile(r"^(最新|獨家|快訊)》")


def normalize(text: str) -> str:
    t = unicodedata.normalize("NFKC", text)
    return NOISE.sub("", PREFIX.sub("", t)).lower()


def bigrams(text: str) -> set[str]:
    return {text[i:i + 2] for i in range(len(text) - 1)}


def similarity(title: str, bar: str) -> float:
    """Share of the bar's bigrams found in the title, or the reverse, whichever is higher.

    Bars are often shorter than the doc title, and OCR can drop characters.
    """
    a, b = bigrams(normalize(title)), bigrams(normalize(bar))
    if len(a) < 2 or len(b) < 3:
        return 0.0
    common = len(a & b)
    return max(common / len(a), common / len(b))


@dataclass
class Located:
    found: bool
    start: float = 0.0
    end: float = 0.0
    confidence: str = "none"       # high / medium / low / none
    airings: int = 0
    title_score: float = 0.0
    dual: bool = False
    notes: list[str] = field(default_factory=list)


def scene_peaks(segments: list[Segment], a: float, b: float, crop: str, threshold: float,
                work: Path, ffmpeg: str = DEFAULT_FFMPEG) -> list[tuple[float, float]]:
    """(time, score) of picture changes in [a, b], at full frame rate."""
    args = [ffmpeg, "-hide_banner", "-nostats", *open_range_args(segments, a, b, work, skip_ahead=True, ffmpeg=ffmpeg), "-map", "0:v:0", "-an",
            "-vf", f"bwdif,{crop},scale=320:-2,select='gt(scene,{threshold})',metadata=print:file=-", "-f", "null", "-"]
    out = subprocess.run(args, capture_output=True, encoding="utf-8", errors="replace",
                         creationflags=NO_WINDOW).stdout
    times = re.findall(r"pts_time:([\d.]+)", out)
    scores = re.findall(r"scene_score=([\d.]+)", out)
    return [(a + float(t), float(s)) for t, s in zip(times, scores)]


def _airings(rows: list[Row], title: str) -> list[tuple[int, float]]:
    """Index of the first title hit of each airing, with its best score."""
    hits = [(i, similarity(title, r.bar)) for i, r in enumerate(rows) if r.bar]
    strong = [h for h in hits if h[1] >= TITLE_HIT] or [h for h in hits if h[1] >= TITLE_WEAK]
    result: list[tuple[int, float]] = []
    last_t = -1e9
    for i, s in strong:
        if rows[i].t - last_t > OCCURRENCE_GAP:
            result.append((i, s))
        else:
            result[-1] = (result[-1][0], max(result[-1][1], s))
        last_t = rows[i].t
    return result


def is_signoff(bar: str) -> bool:
    return "報導" in bar or "報尊" in bar or "報專" in bar


def locate(rows: list[Row], segments: list[Segment], title: str, style: str = "", hint: float | None = None,
           ffmpeg: str = DEFAULT_FFMPEG) -> Located:
    airings = _airings(rows, title)
    if not airings:
        return Located(False, notes=["畫面標題條找不到這則"])
    if hint is not None:
        airings.sort(key=lambda a: abs(rows[a[0]].t - hint))
    first, score = airings[0]
    result = Located(True, airings=len(airings), title_score=round(score, 2))
    if len(airings) > 1:
        result.notes.append(f"畫面上出現 {len(airings)} 次，取{'最接近文稿時間' if hint is not None else '第一次'}的那次")
    live = style.strip().lower() in LIVE_STYLES
    with tempfile.TemporaryDirectory(prefix="newscut_") as td:
        work = Path(td)
        t_hit = rows[first].t

        # Evidence that we are out of the studio: a location tag, the bar's tag gone, or a dual box.
        i = first
        evidence = None
        dual_at = None
        while i < len(rows) and rows[i].t < t_hit + 60:
            r = rows[i]
            if r.dual and dual_at is None:
                dual_at = r.t
            if r.blue_tag or (rows[first].left_tag and not r.left_tag and r.has_bar):
                evidence = r.t
                break
            i += 1
        if live and dual_at is not None and (evidence is None or dual_at <= evidence):
            evidence = dual_at
            result.dual = True
        if evidence is None:
            evidence = t_hit + 6
            result.notes.append("找不到離開棚內的畫面證據，起點可信度低")

        peaks = scene_peaks(segments, max(t_hit - LEAD_WINDOW, evidence - 60), evidence + 0.5,
                            "crop=1920:800:0:0", START_PEAK, work, ffmpeg)
        if peaks:
            # A dissolve spans several frames: take the start of the last run of frames.
            last = peaks[-1][0]
            result.start = last + START_AFTER_DISSOLVE
        else:
            result.start = evidence
            result.notes.append("附近沒有明顯轉場，起點用畫面證據的時間")

        # End: the sign-off bar, then the dissolve back to the studio.
        signoff = None
        j = first
        while j < len(rows) and rows[j].t < result.start + MAX_STORY:
            if rows[j].t > result.start and is_signoff(rows[j].bar):
                signoff = j
                k = j
                while k + 1 < len(rows) and is_signoff(rows[k + 1].bar):
                    k += 1
                signoff = k
                break
            j += 1
        if signoff is not None:
            a, b = rows[signoff].t, rows[signoff].t + 4.0
            bar_peaks = scene_peaks(segments, a, b, "crop=1920:96:0:867", END_PEAK, work, ffmpeg)
            if bar_peaks:
                result.end = bar_peaks[0][0] - END_BEFORE_DISSOLVE
            else:
                result.end = a + 1.5
                result.notes.append("報導字樣後找不到轉場")
            result.confidence = "high"
        else:
            # No sign-off (usual for live shots): follow the bar until it stops being on this story.
            k = first
            last_on = first
            gap = 0
            while k + 1 < len(rows) and rows[k + 1].t < t_hit + MAX_STORY and gap < 6:
                k += 1
                same_block = rows[k].has_bar and not rows[k].dual and rows[k].blue_tag == rows[last_on].blue_tag
                if rows[k].has_bar and (similarity(title, rows[k].bar) >= TITLE_WEAK or same_block):
                    last_on = k
                    gap = 0
                else:
                    gap += 1
            a = rows[last_on].t
            full = scene_peaks(segments, a, a + 6.0, "crop=1920:800:0:0", START_PEAK, work, ffmpeg)
            result.end = (full[0][0] - END_BEFORE_DISSOLVE) if full else a + 1.5
            result.confidence = "low"
            result.notes.append("沒有報導字樣，終點只靠標題條推算")
    if result.end - result.start < 8 or result.end - result.start > MAX_STORY:
        result.confidence = "low"
        result.notes.append(f"長度異常（{result.end - result.start:.1f} 秒）")
    elif score < TITLE_HIT and result.confidence == "high":
        result.confidence = "medium"
        result.notes.append(f"標題相似度只有 {score:.2f}")
    return result
