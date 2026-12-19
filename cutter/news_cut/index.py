"""Per-segment picture index: one row per keyframe, with OCR of the headline bar.

Results are cached as JSON beside each other, so re-running only touches new files.
"""
from __future__ import annotations

import hashlib
import queue
import re
import shutil
import subprocess
import sys
import tempfile
import threading
import time
from concurrent.futures import ThreadPoolExecutor
from dataclasses import asdict, dataclass
from pathlib import Path

from PIL import Image

from .ocr import Ocr
from .recording import DEFAULT_FFMPEG, NO_WINDOW, Segment, covering, ffprobe_keyframes, read_json_dict, write_json

INDEX_VERSION = 8
KEYFRAME_SECONDS = 1.5015  # ch04 GOP: 45 frames at 29.97, but the encoder adds keyframes at some scene cuts
_WEATHER_NOISE_RE = re.compile(
    r"\d+\D{0,2}/\D{0,2}\d+"
    r"|\d+\s*(?:%|％|°[CFcf]?|℃)"
    r"|(?:%|％|°[CFcf]?|℃)"
    r"|(?:台北|臺北|新北|桃園|台中|臺中|台南|臺南|高雄|基隆|新竹|嘉義)市"
    r"|(?:新竹|苗栗|彰化|南投|雲林|嘉義|屏東|宜蘭|花蓮|台東|臺東|澎湖|金門|連江)縣"
    r"|(?:降雨機率|晴時多雲|多雲時晴|陰時多雲|多雲時陰|短暫陣雨|短暫雨)"
)


def _effective_bar_len(text: str) -> int:
    """Count meaningful headline characters after stripping weather/temperature noise and punctuation."""
    cleaned = _WEATHER_NOISE_RE.sub("", text)
    return len(re.sub(r"[^\w]|_", "", cleaned))
# White credit line above the bar (記者 X/地點): keep bright pixels, black on white.
CREDIT_CROP = "crop=1920:48:0:822,format=gray,lut=y='if(gt(val,200),0,255)',pad=iw+240:ih+160:120:80:white"
SMALL = (480, 270)
# Regions in the 480x270 analysis frame (1920x1080 divided by 4).
TAG_BOX = (2, 206, 28, 214)         # saturated blue location tag above the bar, left of its text
BAR_LEFT_BOX = (20, 222, 70, 238)   # left end of the bar's top edge: yellow, or a 獨家/最新 tag
SEAM_X = 241                        # gap between the two boxes of a dual-box shot
SEAM_ROWS = (40, 195)
# Red channel makes blue-on-yellow black-on-white; without the white margin the engine drops most of the line.
BAR_CROP = "crop=1920:90:0:868,format=gbrp,extractplanes=r,pad=iw+240:ih+160:120:80:white"
# Bars that are not yellow (the morning show's red bar, the evening show's short red/blue box): white text.
WHITE_BAR_CROP = "crop=1920:90:0:868,format=gray,lut=y='if(gt(val,190),0,255)',pad=iw+240:ih+160:120:80:white"
# The big title at the top left (天標), white or yellow text on a coloured box.
TOP_CROP = "crop=1100:130:80:30,format=gray,lut=y='if(gt(val,190),0,255)',pad=iw+240:ih+160:120:80:white"
THUMB = (32, 18)


@dataclass
class Row:
    t: float            # recording seconds
    bar: str            # OCR text of the headline bar, spaces removed
    blue_tag: bool      # location tag visible (package, not studio)
    left_tag: bool      # 獨家/最新/東森新聞 tag at the bar's left end
    has_bar: bool       # a yellow headline bar is on screen
    dual: bool          # two-box shot (anchor + reporter)
    credit: str = ""     # OCR of the credit line above the bar
    bar2: str = ""       # white-text reading of the bar row, when the bar is not yellow
    top: str = ""        # OCR of the top-left title (天標)
    thumb: str = ""      # 32x18 gray picture, hex, for telling recurring studio shots

    @property
    def text(self) -> str:
        """The bar text, whichever reading applies."""
        if self.bar and self.bar2:
            if not self.has_bar:
                return self.bar2
            return self.bar2 if _effective_bar_len(self.bar2) > _effective_bar_len(self.bar) else self.bar
        return self.bar if self.has_bar or not self.bar2 else self.bar2


def _ratio(pixels, test) -> float:
    return sum(1 for p in pixels if test(p)) / max(len(pixels), 1)


def _is_blue(p) -> bool:
    return p[2] > 150 and p[0] < 70 and p[1] < 70


def _is_yellow(p) -> bool:
    return p[0] > 170 and p[1] > 150 and p[2] < 110


def is_dual(img: Image.Image) -> bool:
    """A seam: a bright column with darker columns either side, on most rows."""
    gray = img.convert("L")
    x = SEAM_X
    hits = total = 0
    for y in range(SEAM_ROWS[0], SEAM_ROWS[1], 3):
        total += 1
        best = max(gray.getpixel((c, y)) for c in range(x - 3, x + 4))
        left = gray.getpixel((x - 8, y))
        right = gray.getpixel((x + 8, y))
        if best > 200 and best - left > 25 and best - right > 25:
            hits += 1
    return hits / total > 0.6


def features(path: Path) -> dict:
    img = Image.open(path).convert("RGB")
    tag = list(img.crop(TAG_BOX).getdata())
    left = list(img.crop(BAR_LEFT_BOX).getdata())
    wide = list(img.crop((120, 220, 470, 240)).getdata())
    yellow = _ratio(wide, _is_yellow)
    blue = _ratio(wide, _is_blue)
    has_bar = yellow > 0.3 and blue < 0.35
    return {
        "blue_tag": _ratio(tag, _is_blue) > 0.5,
        "left_tag": has_bar and _ratio(left, _is_yellow) < 0.35,
        "has_bar": has_bar,
        "dual": is_dual(img),
    }


def _bar_key(path: Path) -> str:
    """Near-duplicate key, so an unchanged bar is only read once."""
    g = Image.open(path).convert("L").resize((96, 8))
    return hashlib.md5(bytes(v // 24 for v in g.getdata())).hexdigest()


def keyframe_times(path: Path, ffmpeg: str = DEFAULT_FFMPEG) -> list[float]:
    """Real keyframe times from the file start (the GOP is not always 45 frames)."""
    pts = ffprobe_keyframes(path, ffmpeg, check=True)
    return [round(p - pts[0], 3) for p in pts] if pts else []


def _retime(rows: list[Row], seg: Segment, times: list[float]) -> bool:
    """Put real keyframe times on rows made one per keyframe; False when the counts disagree."""
    if len(times) != len(rows):
        return False
    for r, k in zip(rows, times):
        r.t = round(seg.start + k, 3)
    return True


def cache_path(cache: Path, seg: Segment) -> Path:
    return cache / (seg.path.stem.replace(" ", "_").replace("#", "") + ".json")


def index_segment(seg: Segment, cache: Path, ocr, ffmpeg: str = DEFAULT_FFMPEG, threads: int = 1) -> list[Row]:
    """`ocr`: an Ocr, or a thread-safe read(path) -> str; `threads` > 1 parallelizes OCR."""
    target = cache_path(cache, seg)
    size = seg.path.stat().st_size
    if target.exists():
        data = read_json_dict(target)
        if data.get("version") == INDEX_VERSION and data.get("size") == size:
            return [Row(**r) for r in data["rows"]]
        if data.get("version") == 7 and data.get("size") == size:
            rows = [Row(**r) for r in data["rows"]]
            if not any(r.has_bar and _effective_bar_len(r.bar) < 8 and not r.bar2 for r in rows):
                write_json(target, {"version": INDEX_VERSION, "size": size, "rows": [asdict(r) for r in rows]}, indent=None)
                return rows
        if data.get("version") == 6 and data.get("size") == size:
            # Same frames/text; retimes fixed-GOP timestamps without re-OCRing.
            rows = [Row(**r) for r in data["rows"]]
            _retime(rows, seg, keyframe_times(seg.path, ffmpeg))
            write_json(target, {"version": INDEX_VERSION, "size": size, "rows": [asdict(r) for r in rows]}, indent=None)
            return rows
    reader = ocr.read if hasattr(ocr, "read") else ocr
    work = Path(tempfile.mkdtemp(prefix="newscut_"))
    with ThreadPoolExecutor(max(threads, 1)) as ex:
        times = ex.submit(keyframe_times, seg.path, ffmpeg)      # alongside the decode
        try:
            subprocess.run(
                [ffmpeg, "-hide_banner", "-loglevel", "error", "-y", "-skip_frame", "nokey", "-i", str(seg.path),
                 "-filter_complex", f"[0:v:0]split=5[a][b][c][d][e];[a]{BAR_CROP}[bar];[b]scale={SMALL[0]}:{SMALL[1]}[small];"
                                    f"[c]{CREDIT_CROP}[credit];[d]{WHITE_BAR_CROP}[bar2];[e]{TOP_CROP}[top]",
                 "-map", "[bar]", "-fps_mode", "passthrough", "-q:v", "2", str(work / "b%05d.jpg"),
                 "-map", "[small]", "-fps_mode", "passthrough", "-q:v", "3", str(work / "s%05d.jpg"),
                 "-map", "[credit]", "-fps_mode", "passthrough", "-q:v", "2", str(work / "c%05d.jpg"),
                 "-map", "[bar2]", "-fps_mode", "passthrough", "-q:v", "2", str(work / "w%05d.jpg"),
                 "-map", "[top]", "-fps_mode", "passthrough", "-q:v", "2", str(work / "t%05d.jpg")],
                check=True, creationflags=NO_WINDOW)
            frames = []
            for bar_file in sorted(work.glob("b*.jpg")):
                n = int(bar_file.stem[1:])
                small = work / f"s{n:05d}.jpg"
                f = features(small)
                thumb = bytes(Image.open(small).convert("L").resize(THUMB).getdata()).hex()
                frames.append((n, f, thumb))
            # every crop to read, an unchanged one only once
            keys: dict[tuple[int, str], str] = {}
            todo: dict[str, Path] = {}
            for n, f, _ in frames:
                for prefix in ("b", "c", "t") + (() if f["has_bar"] else ("w",)):
                    path = work / f"{prefix}{n:05d}.jpg"
                    k = prefix + _bar_key(path)
                    keys[(n, prefix)] = k
                    todo.setdefault(k, path)
            texts = dict(zip(todo, ex.map(lambda path: "".join(reader(path).split()), todo.values())))
            w_todo: dict[str, Path] = {}
            for n, f, _ in frames:
                if f["has_bar"] and _effective_bar_len(texts[keys[(n, "b")]]) < 8:
                    path = work / f"w{n:05d}.jpg"
                    k = "w" + _bar_key(path)
                    keys[(n, "w")] = k
                    if k not in texts:
                        w_todo.setdefault(k, path)
            if w_todo:
                texts.update(dict(zip(w_todo, ex.map(lambda path: "".join(reader(path).split()), w_todo.values()))))
            rows = [Row(t=round(seg.start + (n - 1) * KEYFRAME_SECONDS, 3), bar=texts[keys[(n, "b")]],
                        credit=texts[keys[(n, "c")]],
                        bar2=texts[keys[(n, "w")]] if (n, "w") in keys else "",
                        top=texts[keys[(n, "t")]], thumb=thumb, **f)
                    for n, f, thumb in frames]
        finally:
            shutil.rmtree(work, ignore_errors=True)
        _retime(rows, seg, times.result())
    write_json(target, {"version": INDEX_VERSION, "size": size, "rows": [asdict(r) for r in rows]}, indent=None)
    return rows


def load_index(segments: list[Segment], cache: Path, ffmpeg: str = DEFAULT_FFMPEG, progress=None) -> list[Row]:
    rows: list[Row] = []
    with Ocr() as ocr:
        for i, seg in enumerate(segments):
            rows.extend(index_segment(seg, cache, ocr, ffmpeg))
            if progress:
                progress({"event": "indexed", "done": i + 1, "total": len(segments), "file": seg.path.name})
    return sorted(rows, key=lambda r: r.t)


class Index:
    """Picture index rows, built on demand per segment, shared by threads. OCR workers (PowerShell processes)
    are a shared pool: one new segment uses all of them at once."""

    def __init__(self, cache: Path, ffmpeg: str, threads: int, log, ocr_workers: int = 6):
        self.cache, self.ffmpeg, self.threads, self.log = cache, ffmpeg, threads, log
        self.ocr_workers = max(1, ocr_workers)
        self.rows: dict[tuple[Path, float], list[Row]] = {}
        self.ocrs: list[Ocr] = []
        self.idle: queue.Queue[Ocr] = queue.Queue()
        self.lock = threading.Lock()

    def read(self, path) -> str:
        """OCR one picture on whichever worker is free (started on first need, up to ocr_workers)."""
        with self.lock:
            if self.idle.empty() and len(self.ocrs) < self.ocr_workers:
                o = Ocr()
                self.ocrs.append(o)
                self.idle.put(o)
        o = self.idle.get()
        alive = True
        try:
            return o.read(path)
        except Exception:
            # Remove crashed OCR worker from pool so next request spawns a fresh one.
            alive = False
            with self.lock:
                if o in self.ocrs:
                    self.ocrs.remove(o)
            try:
                o.close()
            except Exception:
                pass
            raise
        finally:
            if alive:
                self.idle.put(o)

    def _one(self, seg: Segment, offset: float) -> None:
        cache_key = (seg.path, offset)
        if cache_key in self.rows:
            return
        cached = cache_path(self.cache, seg).exists()
        base = Segment(seg.path, seg.start - offset)          # index rows in the file's own day
        t0 = time.time()
        # Honor mock.patch.object(auto, "index_segment", ...) when news_cut.auto is loaded.
        auto_mod = sys.modules.get("news_cut.auto")
        fn = getattr(auto_mod, "index_segment", index_segment) if auto_mod is not None else index_segment
        rows = fn(base, self.cache, self.read, self.ffmpeg, threads=self.ocr_workers)
        self.rows[cache_key] = [Row(**{**asdict(r), "t": r.t + offset}) for r in rows]
        if not cached:
            self.log(f"索引 {seg.path.name}（{time.time() - t0:.0f} 秒）")

    def ensure(self, segs: list[Segment]) -> None:
        jobs = [(s, (s.start // 86400) * 86400.0) for s in segs
                if (s.path, (s.start // 86400) * 86400.0) not in self.rows]
        if not jobs:
            return
        with ThreadPoolExecutor(self.threads) as ex:
            list(ex.map(lambda j: self._one(*j), jobs))

    def rows_between(self, segs: list[Segment], a: float, b: float) -> list[Row]:
        out = []
        for s in covering(segs, a, b):
            offset = (s.start // 86400) * 86400.0
            out += [r for r in self.rows.get((s.path, offset), []) if a <= r.t <= b]
        return sorted(out, key=lambda r: r.t)

    def close(self) -> None:
        for o in self.ocrs:
            o.close()
