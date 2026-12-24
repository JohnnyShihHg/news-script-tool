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

try:
    import numpy as np
except ImportError:
    np = None

from .ocr import Ocr, RapidOcr, create_ocr
from .recording import DEFAULT_FFMPEG, NO_WINDOW, Segment, covering, ffprobe_keyframes, read_json_dict, write_json

INDEX_VERSION = 9
INDEX_DECODE_TIMEOUT = 300.0  # 10 分鐘檔平常 45–50 秒，忙時放寬到 5 分鐘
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
# Raw color crops for RapidOcr (directly reads yellow-bg/blue-text, blue-bg/yellow-text, and red-bg/white-text).
# Credit is cropped to x=0..1050 so the right-side rotating temperature ticker never triggers spurious OCR reads.
RAW_CREDIT_CROP = "crop=1050:48:0:822"
RAW_BAR_CROP = "crop=1920:90:0:868"
RAW_TOP_CROP = "crop=1100:130:80:30"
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
        return self.bar or self.bar2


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
    with Image.open(path) as raw:
        img = raw.convert("RGB")
    if np is not None and img.size[0] >= SEAM_X + 9 and img.size[1] >= SEAM_ROWS[1]:
        arr = np.asarray(img, dtype=np.uint8)
        tag = arr[TAG_BOX[1]:TAG_BOX[3], TAG_BOX[0]:TAG_BOX[2]]
        left = arr[BAR_LEFT_BOX[1]:BAR_LEFT_BOX[3], BAR_LEFT_BOX[0]:BAR_LEFT_BOX[2]]
        wide = arr[220:240, 120:470]
        yellow = float(((wide[:, :, 0] > 170) & (wide[:, :, 1] > 150) & (wide[:, :, 2] < 110)).mean())
        blue = float(((wide[:, :, 2] > 150) & (wide[:, :, 0] < 70) & (wide[:, :, 1] < 70)).mean())
        has_bar = yellow > 0.3 and blue < 0.35
        tag_blue = float(((tag[:, :, 2] > 150) & (tag[:, :, 0] < 70) & (tag[:, :, 1] < 70)).mean())
        left_yellow = float(((left[:, :, 0] > 170) & (left[:, :, 1] > 150) & (left[:, :, 2] < 110)).mean())
        gray_arr = np.asarray(img.convert("L"), dtype=np.int16)
        ys = np.arange(SEAM_ROWS[0], SEAM_ROWS[1], 3)
        best = gray_arr[ys, SEAM_X - 3:SEAM_X + 4].max(axis=1)
        left_col = gray_arr[ys, SEAM_X - 8]
        right_col = gray_arr[ys, SEAM_X + 8]
        dual = bool(((best > 200) & (best - left_col > 25) & (best - right_col > 25)).mean() > 0.6)
        return {
            "blue_tag": tag_blue > 0.5,
            "left_tag": has_bar and left_yellow < 0.35,
            "has_bar": has_bar,
            "dual": dual,
        }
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
    with Image.open(path) as raw:
        g = raw.convert("L").resize((96, 8))
    return hashlib.md5(bytes(v // 24 for v in g.getdata())).hexdigest()


def _color_grad_sig(arr: np.ndarray, min_edges: int, thresh: int = 60) -> tuple[np.ndarray, np.ndarray] | None:
    """Color-gradient stroke signature (2x2 max-pooled) + 2x4 luma; None when no stroke edges exist."""
    dx = (np.maximum(arr[:, 1:, :], arr[:, :-1, :]) - np.minimum(arr[:, 1:, :], arr[:, :-1, :])).max(axis=2)
    dy = (np.maximum(arr[1:, :, :], arr[:-1, :, :]) - np.minimum(arr[1:, :, :], arr[:-1, :, :])).max(axis=2)
    edges = np.zeros(arr.shape[:2], dtype=bool)
    edges[:, 1:] |= dx > thresh
    edges[1:, :] |= dy > thresh
    if int(edges.sum()) < min_edges:
        return None
    h, w = edges.shape
    h2, w2 = (h // 2) * 2, (w // 2) * 2
    pooled_edges = edges[:h2, :w2].reshape(h2 // 2, 2, w2 // 2, 2).any(axis=(1, 3))
    luma = (arr[:, :, 0].astype(np.uint16) * 3 + arr[:, :, 1].astype(np.uint16) * 6 + arr[:, :, 2].astype(np.uint16)) // 10
    h4, w4 = (h // 2) * 2, (w // 4) * 4
    pooled_q = (luma[:h4, :w4].reshape(h4 // 2, 2, w4 // 4, 4).mean(axis=(1, 3)) // 16).astype(np.uint8)
    return pooled_edges, pooled_q


def _same_grad_sig(cur: tuple[np.ndarray, np.ndarray], last: tuple[np.ndarray, np.ndarray]) -> bool:
    """Compare two active-edge signatures by union-normalized overlap and active-region intensity."""
    cur_e, cur_q = cur
    last_e, last_q = last
    union = int((cur_e | last_e).sum())
    if union == 0:
        return True
    if int((cur_e ^ last_e).sum()) / union > 0.25:
        return False
    e_h = min(cur_q.shape[0], cur_e.shape[0])
    e_w = min(cur_q.shape[1], cur_e.shape[1] // 2)
    active = cur_e[:e_h, :e_w * 2].reshape(e_h, e_w, 2).any(axis=2) | last_e[:e_h, :e_w * 2].reshape(e_h, e_w, 2).any(axis=2)
    if int(active.sum()) == 0:
        return True
    q_diff = (np.maximum(cur_q[:e_h, :e_w], last_q[:e_h, :e_w]) - np.minimum(cur_q[:e_h, :e_w], last_q[:e_h, :e_w]))[active]
    return float((q_diff > 2).mean()) <= 0.20


def _color_crop_sigs(work: Path, n: int) -> tuple[tuple[bool, object], tuple[bool, object] | None, tuple[bool, object] | None]:
    """Compute lightweight dedup signatures and empty-text skips for b/c/t crops in parallel."""
    with Image.open(work / f"b{n:05d}.jpg") as im:
        bg = np.asarray(im.convert("L"), dtype=np.uint8)
    bh, bw = bg.shape
    b_sig = (True, bg[12:78, 420:1860][::2, ::4]) if (bw >= 800 and bh >= 80) else (False, None)

    with Image.open(work / f"c{n:05d}.jpg") as im:
        cw, ch = im.size
        c_arr = np.asarray(im.convert("RGB"), dtype=np.uint8) if (cw >= 400 and ch >= 24) else None
    if c_arr is not None:
        cs = _color_grad_sig(c_arr, min_edges=40)
        c_sig = (True, cs) if cs is not None else None
    else:
        c_sig = (False, None)

    with Image.open(work / f"t{n:05d}.jpg") as im:
        tw, th = im.size
        t_arr = np.asarray(im.convert("RGB"), dtype=np.uint8) if (tw >= 400 and th >= 60) else None
    if t_arr is not None:
        ts = _color_grad_sig(t_arr, min_edges=45)
        t_sig = (True, ts) if ts is not None else None
    else:
        t_sig = (False, None)
    return b_sig, c_sig, t_sig


def _prep_frame(args: tuple[Path, int, bool]) -> tuple[int, dict, str, tuple | None]:
    work, n, with_sigs = args
    small = work / f"s{n:05d}.jpg"
    f = features(small)
    with Image.open(small) as sm:
        thumb = bytes(sm.convert("L").resize(THUMB).getdata()).hex()
    sigs = _color_crop_sigs(work, n) if with_sigs else None
    return n, f, thumb, sigs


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
    """`ocr`: an Ocr/RapidOcr, or a thread-safe read(path) -> str; `threads` > 1 parallelizes OCR."""
    target = cache_path(cache, seg)
    size = seg.path.stat().st_size
    if target.exists():
        data = read_json_dict(target)
        ver = data.get("version")
        if ver == INDEX_VERSION and data.get("size") == size and isinstance(data.get("rows"), list):
            return [Row(**r) for r in data["rows"]]
        if ver in (7, 8) and data.get("size") == size and isinstance(data.get("rows"), list):
            rows = [Row(**r) for r in data["rows"]]
            if not any(r.has_bar and _effective_bar_len(r.bar) < 8 and not r.bar2 for r in rows):
                write_json(target, {"version": INDEX_VERSION, "size": size, "rows": [asdict(r) for r in rows]}, indent=None)
                return rows
        if ver == 6 and data.get("size") == size and isinstance(data.get("rows"), list):
            # Same frames/text; retimes fixed-GOP timestamps without re-OCRing.
            rows = [Row(**r) for r in data["rows"]]
            _retime(rows, seg, keyframe_times(seg.path, ffmpeg))
            write_json(target, {"version": INDEX_VERSION, "size": size, "rows": [asdict(r) for r in rows]}, indent=None)
            return rows
    handles_color = bool(getattr(ocr, "handles_color", False))
    reader = ocr.read if hasattr(ocr, "read") else ocr
    work = Path(tempfile.mkdtemp(prefix="newscut_"))
    with ThreadPoolExecutor(max(threads, 1)) as ex:
        times = ex.submit(keyframe_times, seg.path, ffmpeg)      # alongside the decode
        try:
            if handles_color:
                subprocess.run(
                    [ffmpeg, "-hide_banner", "-loglevel", "error", "-y", "-skip_frame", "nokey", "-i", str(seg.path),
                     "-filter_complex", f"[0:v:0]split=4[a][b][c][d];[a]{RAW_BAR_CROP}[bar];[b]scale={SMALL[0]}:{SMALL[1]}[small];"
                                        f"[c]{RAW_CREDIT_CROP}[credit];[d]{RAW_TOP_CROP}[top]",
                     "-map", "[bar]", "-fps_mode", "passthrough", "-q:v", "2", str(work / "b%05d.jpg"),
                     "-map", "[small]", "-fps_mode", "passthrough", "-q:v", "3", str(work / "s%05d.jpg"),
                     "-map", "[credit]", "-fps_mode", "passthrough", "-q:v", "2", str(work / "c%05d.jpg"),
                     "-map", "[top]", "-fps_mode", "passthrough", "-q:v", "2", str(work / "t%05d.jpg")],
                    check=True, timeout=INDEX_DECODE_TIMEOUT, creationflags=NO_WINDOW)
            else:
                subprocess.run(
                    [ffmpeg, "-hide_banner", "-loglevel", "error", "-y", "-skip_frame", "nokey", "-i", str(seg.path),
                     "-filter_complex", f"[0:v:0]split=5[a][b][c][d][e];[a]{BAR_CROP}[bar];[b]scale={SMALL[0]}:{SMALL[1]}[small];"
                                        f"[c]{CREDIT_CROP}[credit];[d]{WHITE_BAR_CROP}[bar2];[e]{TOP_CROP}[top]",
                     "-map", "[bar]", "-fps_mode", "passthrough", "-q:v", "2", str(work / "b%05d.jpg"),
                     "-map", "[small]", "-fps_mode", "passthrough", "-q:v", "3", str(work / "s%05d.jpg"),
                     "-map", "[credit]", "-fps_mode", "passthrough", "-q:v", "2", str(work / "c%05d.jpg"),
                     "-map", "[bar2]", "-fps_mode", "passthrough", "-q:v", "2", str(work / "w%05d.jpg"),
                     "-map", "[top]", "-fps_mode", "passthrough", "-q:v", "2", str(work / "t%05d.jpg")],
                    check=True, timeout=INDEX_DECODE_TIMEOUT, creationflags=NO_WINDOW)
            with_sigs = handles_color and np is not None
            frame_nums = [int(bar_file.stem[1:]) for bar_file in sorted(work.glob("b*.jpg"))]
            prepped = list(ex.map(_prep_frame, [(work, n, with_sigs) for n in frame_nums]))
            frames = [(n, f, thumb) for n, f, thumb, _ in prepped]
            # every crop to read, an unchanged one only once
            keys: dict[tuple[int, str], str] = {}
            todo: dict[str, Path] = {}
            if with_sigs:
                last_b = last_b_key = None
                last_c = last_c_key = None
                last_t = last_t_key = None
                for n, _f, _thumb, sigs in prepped:
                    b_sig, c_sig, t_sig = sigs
                    bp = work / f"b{n:05d}.jpg"
                    if b_sig[0]:
                        feat = b_sig[1]
                        if last_b is not None and float(((np.maximum(feat, last_b) - np.minimum(feat, last_b)) > 28).mean()) <= 0.006:
                            keys[(n, "b")] = last_b_key
                        else:
                            k = "b" + hashlib.md5((feat // 24).tobytes()).hexdigest()
                            keys[(n, "b")] = k
                            todo.setdefault(k, bp)
                            last_b, last_b_key = feat, k
                    else:
                        k = "b" + _bar_key(bp)
                        keys[(n, "b")] = k
                        todo.setdefault(k, bp)

                    cp = work / f"c{n:05d}.jpg"
                    if c_sig is None:
                        keys[(n, "c")] = ""
                    elif c_sig[0]:
                        feat = c_sig[1]
                        if last_c is not None and _same_grad_sig(feat, last_c):
                            keys[(n, "c")] = last_c_key
                        else:
                            k = f"c{n:05d}"
                            keys[(n, "c")] = k
                            todo[k] = cp
                            last_c, last_c_key = feat, k
                    else:
                        k = "c" + _bar_key(cp)
                        keys[(n, "c")] = k
                        todo.setdefault(k, cp)

                    tp = work / f"t{n:05d}.jpg"
                    if t_sig is None:
                        keys[(n, "t")] = ""
                    elif t_sig[0]:
                        feat = t_sig[1]
                        if last_t is not None and _same_grad_sig(feat, last_t):
                            keys[(n, "t")] = last_t_key
                        else:
                            k = f"t{n:05d}"
                            keys[(n, "t")] = k
                            todo[k] = tp
                            last_t, last_t_key = feat, k
                    else:
                        k = "t" + _bar_key(tp)
                        keys[(n, "t")] = k
                        todo.setdefault(k, tp)
            else:
                for n, f, _ in frames:
                    prefixes = ("b", "c", "t") if (handles_color or f["has_bar"]) else ("b", "c", "t", "w")
                    for prefix in prefixes:
                        path = work / f"{prefix}{n:05d}.jpg"
                        k = prefix + _bar_key(path)
                        keys[(n, prefix)] = k
                        todo.setdefault(k, path)
            texts = {"": ""}
            texts.update(zip(todo, ex.map(lambda path: "".join(reader(path).split()), todo.values())))
            if not handles_color:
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
    with create_ocr() as ocr:
        for i, seg in enumerate(segments):
            rows.extend(index_segment(seg, cache, ocr, ffmpeg))
            if progress:
                progress({"event": "indexed", "done": i + 1, "total": len(segments), "file": seg.path.name})
    return sorted(rows, key=lambda r: r.t)


class _LazyIndexOcr:
    """Lazy OCR proxy passed to `index_segment`, so cache hits never initialize OCR."""

    def __init__(self, owner: "Index") -> None:
        self._owner = owner

    @property
    def handles_color(self) -> bool:
        return self._owner._ensure_ocr_mode()

    def read(self, path) -> str:
        return self._owner.read(path)


class Index:
    """Picture index rows, built on demand per segment, shared by threads.
    Uses a lightweight pool of tuned RapidOcr workers when available, or Windows Ocr workers."""

    def __init__(self, cache: Path, ffmpeg: str, threads: int, log, ocr_workers: int = 6):
        self.cache, self.ffmpeg, self.threads, self.log = cache, ffmpeg, threads, log
        self.ocr_workers = max(1, ocr_workers)
        self.rows: dict[tuple[Path, float], list[Row]] = {}
        self.ocrs: list = []
        self.idle: queue.Queue = queue.Queue()
        self.lock = threading.Lock()
        self._cond = threading.Condition(self.lock)
        self._spawning = 0
        self._shared_ocr = None
        self._handles_color: bool | None = None

    def _ensure_ocr_mode(self) -> bool:
        with self._cond:
            if self._handles_color is None:
                o = create_ocr(self.log)
                hc = bool(getattr(o, "handles_color", False))
                self._handles_color = hc
                if hc and not isinstance(o, RapidOcr):
                    # Custom/mock color OCR object: share single instance.
                    self._shared_ocr = o
                else:
                    self.ocrs.append(o)
                    self.idle.put(o)
                    self._cond.notify()
            return self._handles_color

    def _acquire_worker(self, pool_cap: int):
        while True:
            with self._cond:
                try:
                    return self.idle.get_nowait()
                except queue.Empty:
                    pass
                if len(self.ocrs) + self._spawning < pool_cap:
                    self._spawning += 1
                    spawn = True
                else:
                    spawn = False
                    self._cond.wait()
            if spawn:
                try:
                    o = RapidOcr() if self._handles_color else Ocr()
                except Exception:
                    with self._cond:
                        self._spawning -= 1
                        self._cond.notify_all()
                    raise
                with self._cond:
                    self._spawning -= 1
                    self.ocrs.append(o)
                    return o

    def read(self, path) -> str:
        """OCR one picture on whichever RapidOcr or Windows Ocr worker is free."""
        if self._handles_color is None:
            self._ensure_ocr_mode()
        if self._shared_ocr is not None:
            return self._shared_ocr.read(path)
        pool_cap = min(self.ocr_workers, 6) if self._handles_color else self.ocr_workers
        o = self._acquire_worker(pool_cap)
        alive = True
        try:
            return o.read(path)
        except Exception:
            # Remove crashed OCR worker from pool and wake waiters so they can respawn or fail fast.
            alive = False
            with self._cond:
                if o in self.ocrs:
                    self.ocrs.remove(o)
                self._cond.notify_all()
            try:
                o.close()
            except Exception as close_err:
                self.log(f"[OCR] 關閉異常行程失敗：{close_err}")
            raise
        finally:
            if alive:
                with self._cond:
                    if o in self.ocrs:
                        self.idle.put(o)
                        self._cond.notify()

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
        rows = fn(base, self.cache, _LazyIndexOcr(self), self.ffmpeg, threads=self.ocr_workers)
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
        with self._cond:
            if self._shared_ocr is not None:
                self._shared_ocr.close()
                self._shared_ocr = None
            while not self.idle.empty():
                try:
                    self.idle.get_nowait()
                except queue.Empty:
                    break
            for o in self.ocrs:
                o.close()
            self.ocrs.clear()
            self._handles_color = None
            self._cond.notify_all()
