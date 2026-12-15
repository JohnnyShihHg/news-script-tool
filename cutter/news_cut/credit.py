"""On-demand reading of the reporter label at the lower right (`推播記者 傅詩涵`), without a reindex.

The index's credit crop (y 822, 48 high, whole width) misses this label. Here only the frames of
one story are read, with a tighter crop and a brightness threshold; Windows OCR reads that fine.
"""
from __future__ import annotations

import subprocess
import tempfile
from pathlib import Path

from .ocr import Ocr
from .recording import DEFAULT_FFMPEG, NO_WINDOW, Segment, open_range_args

LABEL_CROP = ("crop=520:90:1400:790,format=gray,lut=y='if(gt(val,205),0,255)',scale=iw*2:ih*2,"
              "pad=iw+160:ih+160:80:80:white")


def read_labels(rows, segments: list[Segment], a: float, b: float, ocr: Ocr, ffmpeg: str = DEFAULT_FFMPEG) -> list[tuple[float, str]]:
    """(time, text with spaces removed) for each keyframe in [a, b] (recording seconds); times from the index rows."""
    while any(abs(r.t - a) < 0.1 for r in rows):    # a seek point on a keyframe may or may not include it
        a -= 0.2
    with tempfile.TemporaryDirectory(prefix="newscut_") as td:
        work = Path(td)
        args = [ffmpeg, "-hide_banner", "-loglevel", "error", "-y", "-threads", "2", "-skip_frame", "nokey",
                *open_range_args(segments, a, b, work), "-map", "0:v:0", "-an", "-vf", LABEL_CROP,
                "-fps_mode", "passthrough", "-q:v", "2", str(work / "l%05d.jpg")]
        subprocess.run(args, check=True, creationflags=NO_WINDOW)
        files = sorted(work.glob("l*.jpg"))
        times = [r.t for r in rows if a <= r.t <= b]
        if abs(len(files) - len(times)) > 1:
            raise RuntimeError(f"keyframes {len(files)} != index rows {len(times)}")
        return [(t, "".join(ocr.read(f).split())) for t, f in zip(times, files)]


LABEL_END_AFTER = 0.0      # end at the last keyframe that shows the label (+1.0 gave +1.5 s on the one story that has a key; 0 gives +0.5; fitted on that one story)


def label_span(rows, segments, t0: float, t1: float, names: list[str], ocr: Ocr,
               ffmpeg: str = DEFAULT_FFMPEG) -> tuple[float, float, int, int] | tuple[None, str]:
    """First and last keyframe of the run that shows the 推播 label, inside [t0-3, t1+4] of the bar run.

    Returns (start, end, frames_with_label, frames_total), or (None, reason).
    """
    got = read_labels(rows, segments, t0 - 3.0, t1 + 4.0, ocr, ffmpeg)
    bigrams = {n[i:i + 2] for n in names for i in range(len(n) - 1)}
    hit = [t for t, x in got if "推播" in x and any(b in x for b in bigrams)]
    if len(hit) < 6:
        return None, "畫面上讀不到推播署名"
    inside = [t for t, _ in got if hit[0] <= t <= hit[-1]]
    if len(hit) < 0.6 * len(inside):
        return None, f"推播署名只在 {len(hit)}/{len(inside)} 張畫面讀到"
    return hit[0], hit[-1] + LABEL_END_AFTER, len(hit), len(inside)
