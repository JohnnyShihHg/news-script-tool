"""Cut a range out of the recording, cover the bottom bars and encode the clip."""
from __future__ import annotations

import re
import subprocess
import tempfile
from pathlib import Path

from .recording import DEFAULT_FFMPEG, NO_WINDOW, Segment, open_range_args

ILLEGAL = re.compile(r'[\\/:*?"<>|]')
OUTPUT_FPS = "30000/1001"   # 12/08: same as ch04, frame for frame (30 added a repeated frame every ~33 s)


def safe_name(title: str) -> str:
    return ILLEGAL.sub("_", title).strip().rstrip(".") or "untitled"


def has_nvenc(ffmpeg: str) -> bool:
    probe = subprocess.run(
        [ffmpeg, "-hide_banner", "-loglevel", "error", "-f", "lavfi", "-i", "color=c=black:s=1920x1080:d=0.1",
         "-c:v", "h264_nvenc", "-f", "null", "-"],
        capture_output=True, creationflags=NO_WINDOW)
    return probe.returncode == 0


def render(segments: list[Segment], start: float, end: float, bar_png: str, out: Path,
           ffmpeg: str = DEFAULT_FFMPEG, audio_track: int = 0, nvenc: bool | None = None) -> Path:
    out.parent.mkdir(parents=True, exist_ok=True)
    work = Path(tempfile.mkdtemp(prefix="newscut_"))
    use_nvenc = has_nvenc(ffmpeg) if nvenc is None else nvenc
    video = (["-c:v", "h264_nvenc", "-preset", "p5", "-rc", "vbr", "-cq", "21", "-b:v", "0"] if use_nvenc
             else ["-c:v", "libx264", "-preset", "medium", "-crf", "20"])
    # setpts before fps (12/08): the read starts half a frame early, so frames sat exactly halfway between
    # output slots and a seam (next file 0.018 frame later) tipped one into the next slot: a repeated frame.
    graph = (f"[0:v:0]bwdif=mode=send_frame:parity=tff,setpts=PTS-STARTPTS,fps={OUTPUT_FPS}[v];"
             # BAR in YUV with alpha, blended in yuv420 (12/09): with an RGBA bar format=auto turned every frame
             # into RGB and back, 3/4 of the render time (90 s clip: 59 s -> 17 s; bottom strip differs 0.8/255)
             "[1:v]scale=1920:1080,format=yuva420p[b];"
             "[v][b]overlay=eof_action=repeat:format=yuv420[o]")
    subprocess.run(
        [ffmpeg, "-hide_banner", "-loglevel", "error", "-y", *open_range_args(segments, start, end, work),
         "-i", bar_png, "-filter_complex", graph, "-map", "[o]", "-map", f"0:a:{audio_track}",
         *video, "-pix_fmt", "yuv420p", "-c:a", "aac", "-b:a", "192k", "-af", "aresample=async=1:first_pts=0",
         "-movflags", "+faststart", str(out)],
        check=True, creationflags=NO_WINDOW)
    return out
