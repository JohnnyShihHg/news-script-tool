"""Access to the ch04 recording: 10-minute mp4 segments named with their start time."""
from __future__ import annotations

import json
import os
import re
import subprocess
import threading
from dataclasses import dataclass
from datetime import date, datetime, timedelta
from pathlib import Path

# 位址不寫在程式裡（程式碼跟文稿工具一起公開）：由文稿工具「設定 → 剪輯」用環境變數帶進來，
# 沒帶就用自動剪輯資料夾 config.json 裡的值（auto.load_config）。
DEFAULT_ROOT = os.environ.get("NEWS_CUT_RECORDINGS", "")
DEFAULT_FFMPEG = os.environ.get("NEWS_CUT_FFMPEG", "") or "ffmpeg"
SEGMENT_RE = re.compile(r"---(\d{4})_(\d\d)_(\d\d)---(\d\d)_(\d\d)_(\d\d)---")
NO_WINDOW = subprocess.CREATE_NO_WINDOW
FRAME = 1001 / 30000          # ch04 is constant 29.97 (12/08: every frame exactly this far apart)
HALF_FRAME = FRAME / 2
SEEK_LEAD = 3.0               # joined reads start this far before the cut; more than one keyframe gap
FFMPEG_MAX_TIMEOUT = 7200.0   # 上限 2 小時，避免任何外部程式永久卡住
FFPROBE_TIMEOUT = 180.0


def ffmpeg_timeout(
    duration: float,
    *,
    minimum: float = 60.0,
    factor: float = 1.5,
    overhead: float = 45.0,
    maximum: float = FFMPEG_MAX_TIMEOUT,
) -> float:
    """Compute a bounded subprocess timeout (seconds) scaled to footage duration."""
    return min(max(minimum, max(duration, 0.0) * factor + overhead), maximum)


@dataclass(frozen=True)
class Segment:
    path: Path
    start: float  # seconds since midnight, as named by the file


def read_json_dict(path: Path) -> dict:
    """Read a JSON object from `path` (UTF-8 / BOM tolerant); return {} if missing or invalid."""
    try:
        obj = json.loads(path.read_text(encoding="utf-8-sig"))
        return obj if isinstance(obj, dict) else {}
    except (OSError, ValueError):
        return {}


def write_json(path: Path, obj, indent: int | None = 1) -> None:
    """Write JSON atomically so readers never see a partial file."""
    path.parent.mkdir(parents=True, exist_ok=True)
    tmp = path.with_name(f"{path.name}.{os.getpid()}.{threading.get_ident()}.tmp")
    tmp.write_text(json.dumps(obj, ensure_ascii=False, indent=indent), encoding="utf-8")
    os.replace(tmp, path)


def parse_clock(text: str) -> float:
    parts = text.replace("：", ":").split(":")
    return int(parts[0]) * 3600 + int(parts[1]) * 60 + float(parts[2] if len(parts) > 2 else 0)


def format_clock(seconds: float) -> str:
    s = max(seconds, 0)
    return f"{int(s // 3600):02d}:{int(s % 3600 // 60):02d}:{s % 60:06.3f}"


def list_segments(date: str, root: str = DEFAULT_ROOT) -> list[Segment]:
    """`date` is YYYY-MM-DD."""
    folder = Path(root) / date.replace("-", "_")
    found = []
    for path in folder.glob("*.mp4"):
        m = SEGMENT_RE.search(path.name)
        if m:
            found.append(Segment(path, int(m[4]) * 3600 + int(m[5]) * 60 + int(m[6])))
    return sorted(found, key=lambda s: s.start)


def segments_between(segments: list[Segment], start: float, end: float, length: float = 600.0) -> list[Segment]:
    return [s for s in segments if s.start < end and s.start + length > start]


def day_segments(day: date, root: str) -> list[Segment]:
    """Segments of the day before, the day and the day after, timed from `day`'s midnight."""
    out = []
    for k in (-1, 0, 1):
        d = day + timedelta(days=k)
        out += [Segment(s.path, s.start + 86400 * k) for s in list_segments(d.isoformat(), root)]
    return sorted(out, key=lambda s: s.start)


def covering(segs: list[Segment], a: float, b: float) -> list[Segment]:
    return [s for s in segs if s.start < b and s.start + 600 > a]


def recording_ready(segs: list[Segment], a: float, b: float, day: date, now: datetime, settle: float) -> bool:
    """Every second of [a, b] is in a finished segment file."""
    chosen = covering(segs, a, b)
    if not chosen or chosen[0].start > a or chosen[-1].start + 600 < b:
        return False
    midnight = datetime.combine(day, datetime.min.time())
    return now >= midnight + timedelta(seconds=chosen[-1].start + 600 + settle)


def ready_until(segs: list[Segment], a: float, day: date, now: datetime, settle: float) -> float | None:
    """How far the recording is finished, without a gap, from a on; None when a itself is not yet."""
    done = (now - datetime.combine(day, datetime.min.time())).total_seconds() - settle
    end = None
    later = sorted((s for s in segs if s.start + 600 > a), key=lambda s: s.start)
    for i, s in enumerate(later):
        if (end is None and s.start > a) or (end is not None and s.start > end + 1.0) or s.start + 600 > done:
            break
        end = s.start + 600
        # Segments may overlap/start slightly early (e.g. 16:51:02 -> 17:01:00); cap at next start to avoid indexing a live file.
        if i + 1 < len(later) and later[i + 1].start < end:
            end = later[i + 1].start
    return end


def archive_old_clip(day_dir: Path, old_path: Path) -> Path | None:
    """Move an existing clip into `<day_dir>/舊版/` with collision-safe timestamp suffix."""
    if not old_path.exists():
        return None
    keep = day_dir / "舊版"
    keep.mkdir(parents=True, exist_ok=True)
    stamp = f"{datetime.now():%H%M%S}"
    dest = keep / f"{old_path.stem}_{stamp}{old_path.suffix}"
    n = 1
    while dest.exists():
        dest = keep / f"{old_path.stem}_{stamp}_{n}{old_path.suffix}"
        n += 1
    os.replace(old_path, dest)
    return dest


def concat_list(segments: list[Segment], lead: float = 0.0) -> str:
    """Cut each 10-min segment at the next file's start (overlap of 2 frames at seams).

    - `outpoint` sits HALF_FRAME early so the seam stays on the clock grid.
    - `inpoint 0` prevents the 21.3 ms (1024-sample AAC lead-in) shift per segment.
    - `lead` starts decoding the first segment from that offset instead of from 0.
    """
    lines = ["ffconcat version 1.0\n"]
    for i, (s, nxt) in enumerate(zip(segments, segments[1:] + [None])):
        start = lead if i == 0 else 0.0
        lines.append("file '" + str(s.path).replace("\\", "/").replace("'", "'\\''") + f"'\ninpoint {start:.6f}\n")
        if nxt is not None:
            lines.append(f"outpoint {nxt.start - s.start - HALF_FRAME:.6f}\nduration {nxt.start - s.start - start:.6f}\n")
    return "".join(lines)


def ffprobe_keyframes(
    path: Path,
    ffmpeg: str = "",
    read_intervals: str = "",
    *,
    check: bool = False,
    timeout: float = FFPROBE_TIMEOUT,
) -> list[float]:
    """Return keyframe pts_time values for `path` using the sibling ffprobe binary."""
    # read at call time: auto.load_config fills it from config.json when the tool did not pass one
    ff = ffmpeg or os.environ.get("NEWS_CUT_FFMPEG", "") or DEFAULT_FFMPEG
    probe = "ffprobe" if ff == "ffmpeg" else str(Path(ff).with_name("ffprobe.exe"))
    cmd = [probe, "-v", "error", "-select_streams", "v:0", "-skip_frame", "nokey"]
    if read_intervals:
        cmd += ["-read_intervals", read_intervals]
    cmd += ["-show_entries", "frame=pts_time", "-of", "csv=p=0", str(path)]
    r = subprocess.run(cmd, capture_output=True, text=True, check=check, timeout=timeout, creationflags=NO_WINDOW)
    return [float(x) for raw in r.stdout.split() if (x := raw.strip(",")).replace(".", "", 1).isdigit()]


def keyframe_before(path: Path, t: float, ffmpeg: str = "") -> float:
    """Time of the last keyframe at or before `t` in one segment file (0 when none or unreadable).

    Joiner reads from the keyframe before `inpoint`, so mid-GOP inpoints shift the clip by up to a GOP.
    """
    if t <= 0:
        return 0.0
    try:
        keys = [p for p in ffprobe_keyframes(path, ffmpeg, f"{max(t - 10, 0):.3f}%{t + 0.001:.3f}") if p <= t]
    except (OSError, subprocess.SubprocessError):
        return 0.0
    return max(keys) if keys else 0.0


def frame_time(segments: list[Segment], t: float) -> float:
    """`t` snapped onto the nearest recorded frame in the segment's own grid."""
    chosen = segments_between(segments, t, t + FRAME)
    if not chosen:
        return t
    return chosen[0].start + round(max(t - chosen[0].start, 0.0) / FRAME) * FRAME


def open_range_args(segments: list[Segment], start: float, end: float, work: Path,
                    skip_ahead: bool = False, ffmpeg: str = "") -> list[str]:
    """ffmpeg input args reading [start, end] (recording seconds) frame-exactly across segment files.

    Both cuts sit HALF_FRAME before a frame so rounding jitter never drops or adds a boundary frame.
    """
    chosen = segments_between(segments, start, end)
    if not chosen:
        raise FileNotFoundError(f"no recording covers {format_clock(start)}-{format_clock(end)}")
    first = round(max(start - chosen[0].start, 0.0) / FRAME)       # frame number in the first file
    count = max(round((end - start) / FRAME), 1)
    seek = max(first * FRAME - HALF_FRAME, 0.0)
    length = (first * FRAME + count * FRAME - HALF_FRAME) - seek
    if len(chosen) == 1:
        return ["-ss", f"{seek:.6f}", "-t", f"{length:.6f}", "-i", str(chosen[0].path)]
    work.mkdir(parents=True, exist_ok=True)
    listing = work / f"range_{int(start * 1000)}.ffconcat"
    # Start SEEK_LEAD s before cut (aligned to keyframe) to avoid decoding earlier minutes across seams.
    lead = keyframe_before(chosen[0].path, seek - SEEK_LEAD, ffmpeg) if skip_ahead else 0.0
    listing.write_text(concat_list(chosen, lead), encoding="utf-8")
    return ["-f", "concat", "-safe", "0", "-ss", f"{seek - lead:.6f}", "-t", f"{length:.6f}", "-i", str(listing)]
