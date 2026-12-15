"""Second reading of headline bars, for stretches where the index could not read them.

The index reads the red channel of the bar. Bars with a different colour scheme (a teal strip,
cyan text) come out empty or as noise there. Here the blue channel, the green channel and the
inverted gray picture are read instead, only for one stretch, every STEP-th keyframe, so no
reindex is needed. Slower than the index per frame (3 readings), so only used after a miss.
"""
from __future__ import annotations

import subprocess
import tempfile
from pathlib import Path

from .ocr import Ocr
from .recording import DEFAULT_FFMPEG, NO_WINDOW, Segment, open_range_args

STEP = 2
_PAD = "pad=iw+240:ih+160:120:80:white"
_CROP = "crop=1920:90:0:868"
FILTER = (f"split=3[a][b][c];[a]{_CROP},format=gbrp,extractplanes=b,{_PAD}[v0];"
          f"[b]{_CROP},format=gbrp,extractplanes=g,{_PAD}[v1];[c]{_CROP},format=gray,negate,{_PAD}[v2]")


def reread(rows, segments: list[Segment], a: float, b: float, ocr: Ocr, ffmpeg: str = DEFAULT_FFMPEG) -> list[tuple[float, list[str]]]:
    """(keyframe time, three readings) for every STEP-th keyframe in [a, b]."""
    while any(abs(r.t - a) < 0.1 for r in rows):
        a -= 0.2
    with tempfile.TemporaryDirectory(prefix="newscut_") as td:
        work = Path(td)
        args = [ffmpeg, "-hide_banner", "-loglevel", "error", "-y", "-threads", "2", "-skip_frame", "nokey",
                *open_range_args(segments, a, b, work), "-filter_complex", FILTER]
        for k in range(3):
            args += ["-map", f"[v{k}]", "-fps_mode", "passthrough", "-q:v", "2", str(work / f"v{k}_%05d.jpg")]
        subprocess.run(args, check=True, creationflags=NO_WINDOW)
        times = [r.t for r in rows if a <= r.t <= b]
        out = []
        for n, t in enumerate(times, start=1):
            if n % STEP:
                continue
            files = [work / f"v{k}_{n:05d}.jpg" for k in range(3)]
            if all(f.exists() for f in files):
                out.append((t, ["".join(ocr.read(f).split()) for f in files]))
        return out
