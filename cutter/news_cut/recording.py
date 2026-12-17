"""Access to the ch04 recording: 10-minute mp4 segments named with their start time."""
from __future__ import annotations

import os
import re
import subprocess
from dataclasses import dataclass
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


@dataclass(frozen=True)
class Segment:
    path: Path
    start: float  # seconds since midnight, as named by the file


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


def concat_list(segments: list[Segment], lead: float = 0.0) -> str:
    """Each file is cut where the next one starts (`outpoint`).

    12/08 measured: every 10-minute file holds 17,984 frames = 600.066 s, and its last 2 frames are the
    same picture as the next file's first 2. Joined whole, a clip crossing a seam showed 2 frames twice and
    everything after the seam came 2 frames early. The file's named start is right (start_time 0, the next
    file's first frame is the named time), so cutting at the next start keeps the joined timeline equal to
    the clock. The cut sits half a frame early: the first overlapping frame is stamped 599.9994 s (0.6 ms
    before the next file's start, the recorder's clock rounds), and it is the next file's frame 0.

    - `inpoint 0`: without it the joiner shifts every file 21.3 ms late (the AAC encoder's 1024-sample
      lead-in, which the single-file reader hides) — more than half a frame, so a cut took one frame early.
    - `duration`: the next file starts at the clock difference, not at the (half-frame-early) outpoint.
    Measured 12/08 frame by frame against each file read on its own: every frame in place across seams.

    `lead` (12/09): the first file is read from this second on (`inpoint`), so the joined timeline starts
    there. `-ss` on the joiner itself decodes the first file from its very start: 12:00:00–12:01:30 took
    37 s instead of 9 s, every story crossing a seam."""
    lines = ["ffconcat version 1.0\n"]
    for i, (s, nxt) in enumerate(zip(segments, segments[1:] + [None])):
        start = lead if i == 0 else 0.0
        lines.append("file '" + str(s.path).replace("\\", "/").replace("'", "'\\''") + f"'\ninpoint {start:.6f}\n")
        if nxt is not None:
            lines.append(f"outpoint {nxt.start - s.start - HALF_FRAME:.6f}\nduration {nxt.start - s.start - start:.6f}\n")
    return "".join(lines)


def keyframe_before(path: Path, t: float, ffmpeg: str = "") -> float:
    """Time of the last keyframe at or before `t` in one segment file (0 when none or unreadable).

    The joiner reads a file from the keyframe before its `inpoint` and counts time from there, so an
    inpoint between keyframes moved the whole clip by up to a GOP (12/09 measured 26 and 14 frames)."""
    if t <= 0:
        return 0.0
    # read at call time: auto.load_config fills it from config.json when the tool did not pass one
    ff = ffmpeg or os.environ.get("NEWS_CUT_FFMPEG", "") or DEFAULT_FFMPEG
    probe = "ffprobe" if ff == "ffmpeg" else str(Path(ff).with_name("ffprobe.exe"))
    try:
        r = subprocess.run([probe, "-v", "error", "-select_streams", "v:0", "-skip_frame", "nokey",
                            "-read_intervals", f"{max(t - 10, 0):.3f}%{t + 0.001:.3f}", "-show_entries", "frame=pts_time",
                            "-of", "csv=p=0", str(path)], capture_output=True, text=True, creationflags=NO_WINDOW)
    except OSError:
        return 0.0
    keys = [float(x) for raw in r.stdout.split() if (x := raw.strip(",")).replace(".", "", 1).isdigit() and float(x) <= t]
    return max(keys) if keys else 0.0


def frame_time(segments: list[Segment], t: float) -> float:
    """`t` moved onto the nearest recorded frame: the frame `open_range_args` starts a clip at.

    Each file restarts its frames at its named second, so the grid is the file's, not the day's.
    Across a seam the next file's grid is 0.6 ms off the previous one's (see `concat_list`), far below
    half a frame, so times past a seam may be counted on the first file's grid."""
    chosen = segments_between(segments, t, t + FRAME)
    if not chosen:
        return t
    return chosen[0].start + round(max(t - chosen[0].start, 0.0) / FRAME) * FRAME


def open_range_args(segments: list[Segment], start: float, end: float, work: Path,
                    skip_ahead: bool = False, ffmpeg: str = "") -> list[str]:
    """ffmpeg input args reading [start, end] (recording seconds), across segment files.

    Frame-exact (12/08): the clip starts at the recorded frame nearest `start` and holds
    round((end − start) / FRAME) frames. Both cuts sit half a frame before a frame, never on one:
    `-ss 3.000` against a frame stamped 3.0003 used to drop or keep it by rounding luck, so the
    same request could come out a frame early in one place and a frame late in another."""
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
    # Start the first file SEEK_LEAD s before the cut (whole seconds back to the file start), and seek the
    # rest exactly with -ss: the same frames as joining from 0, without decoding the minutes before.
    # The picture is identical frame for frame; audio sits within ~6-7 ms (0.2 frame, well within broadcast
    # lip-sync tolerance), saving 10-30 s of redundant decode whenever a clip crosses a 10-minute seam.
    lead = keyframe_before(chosen[0].path, seek - SEEK_LEAD, ffmpeg) if skip_ahead else 0.0
    listing.write_text(concat_list(chosen, lead), encoding="utf-8")
    return ["-f", "concat", "-safe", "0", "-ss", f"{seek - lead:.6f}", "-t", f"{length:.6f}", "-i", str(listing)]
