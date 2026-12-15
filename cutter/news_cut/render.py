"""Cut a range out of the recording, cover the bottom bars and encode the clip."""
from __future__ import annotations

import functools
import re
import shutil
import subprocess
import tempfile
from pathlib import Path

from .recording import DEFAULT_FFMPEG, NO_WINDOW, Segment, open_range_args

ILLEGAL = re.compile(r'[\\/:*?"<>|]')
OUTPUT_FPS = "30000/1001"   # 12/08: same as ch04, frame for frame (30 added a repeated frame every ~33 s)
NVENC_PRESET = "p3"         # 12/15 Pascal benchmark: p4/p5 contend with CUDA filters (slower); p3 hits 11.6x
NVENC_CQ = "21"


def safe_name(title: str) -> str:
    return ILLEGAL.sub("_", title).strip().rstrip(".") or "untitled"


@functools.lru_cache(maxsize=8)
def has_nvenc(ffmpeg: str) -> bool:
    probe = subprocess.run(
        [ffmpeg, "-hide_banner", "-loglevel", "error", "-f", "lavfi", "-i", "color=c=black:s=1920x1080:d=0.1",
         "-c:v", "h264_nvenc", "-f", "null", "-"],
        capture_output=True, creationflags=NO_WINDOW)
    return probe.returncode == 0


@functools.lru_cache(maxsize=8)
def has_cuda_pipeline(ffmpeg: str) -> bool:
    """True when this ffmpeg + GPU driver supports full zero-copy CUDA decode/deinterlace/overlay + NVENC p3."""
    probe = subprocess.run(
        [ffmpeg, "-hide_banner", "-loglevel", "error",
         "-f", "lavfi", "-i", "color=c=black:s=64x64:d=0.04",
         "-f", "lavfi", "-i", "color=c=black:s=64x64:d=0.04",
         "-filter_complex",
         "[0:v]format=nv12,hwupload_cuda,bwdif_cuda=mode=send_frame:parity=tff,scale_cuda=format=yuv420p[v];"
         "[1:v]format=yuva420p,hwupload_cuda[b];"
         "[v][b]overlay_cuda=eof_action=repeat[o]",
         "-map", "[o]", "-c:v", "h264_nvenc", "-preset", NVENC_PRESET, "-frames:v", "1", "-f", "null", "-"],
        capture_output=True, creationflags=NO_WINDOW)
    return probe.returncode == 0


def cuda_input_args() -> list[str]:
    return ["-hwaccel", "cuda", "-hwaccel_output_format", "cuda"]


def video_codec_args(use_nvenc: bool) -> list[str]:
    if use_nvenc:
        return ["-c:v", "h264_nvenc", "-preset", NVENC_PRESET, "-rc", "vbr", "-cq", NVENC_CQ, "-b:v", "0"]
    return ["-c:v", "libx264", "-preset", "medium", "-crf", "20"]


def resolve_accel(ffmpeg: str, nvenc: bool | None = None, cuda: bool | None = None) -> tuple[bool, bool]:
    """Return `(use_nvenc, use_cuda)` without running redundant probes."""
    if nvenc is False:
        return False, False
    if cuda is not None:
        use_cuda = bool(cuda)
        use_nvenc = True if use_cuda else (has_nvenc(ffmpeg) if nvenc is None else bool(nvenc))
        return use_nvenc, use_cuda
    if has_cuda_pipeline(ffmpeg):
        return True, True
    return (has_nvenc(ffmpeg) if nvenc is None else bool(nvenc)), False


def _build_render_cmd(
    segments: list[Segment],
    start: float,
    end: float,
    bar_png: str,
    out: Path,
    work: Path,
    ffmpeg: str,
    audio_track: int,
    use_nvenc: bool,
    use_cuda: bool,
) -> list[str]:
    in_args = open_range_args(segments, start, end, work, skip_ahead=True, ffmpeg=ffmpeg)
    video = video_codec_args(use_nvenc)
    if use_cuda:
        # Zero-copy VRAM pipeline (12/15): NVDEC -> bwdif_cuda -> scale_cuda(yuv420p) -> overlay_cuda -> NVENC p3
        # Measured on Quadro P5000 (120 s 1080i): 17.88 s -> 10.37 s (11.6x realtime), BAR diff 0.03/255 vs CPU.
        graph = (f"[0:v:0]bwdif_cuda=mode=send_frame:parity=tff,scale_cuda=format=yuv420p,"
                 f"setpts=PTS-STARTPTS,fps={OUTPUT_FPS}[v];"
                 "[1:v]scale=1920:1080,format=yuva420p,hwupload_cuda[b];"
                 "[v][b]overlay_cuda=eof_action=repeat[o]")
        input_prefix = cuda_input_args()
        pix_args: list[str] = []
    else:
        # setpts before fps (12/08): the read starts half a frame early, so frames sat exactly halfway between
        # output slots and a seam (next file 0.018 frame later) tipped one into the next slot: a repeated frame.
        graph = (f"[0:v:0]bwdif=mode=send_frame:parity=tff,setpts=PTS-STARTPTS,fps={OUTPUT_FPS}[v];"
                 # BAR in YUV with alpha, blended in yuv420 (12/09): with an RGBA bar format=auto turned every frame
                 # into RGB and back, 3/4 of the render time (90 s clip: 59 s -> 17 s; bottom strip differs 0.8/255)
                 "[1:v]scale=1920:1080,format=yuva420p[b];"
                 "[v][b]overlay=eof_action=repeat:format=yuv420[o]")
        input_prefix = []
        pix_args = ["-pix_fmt", "yuv420p"]
    return [
        ffmpeg, "-hide_banner", "-loglevel", "error", "-y",
        *input_prefix, *in_args,
        "-i", bar_png, "-filter_complex", graph, "-map", "[o]", "-map", f"0:a:{audio_track}",
        *video, *pix_args, "-c:a", "aac", "-b:a", "192k", "-af", "aresample=async=1:first_pts=0",
        "-movflags", "+faststart", str(out),
    ]


def render(segments: list[Segment], start: float, end: float, bar_png: str, out: Path,
           ffmpeg: str = DEFAULT_FFMPEG, audio_track: int = 0,
           nvenc: bool | None = None, cuda: bool | None = None) -> Path:
    out.parent.mkdir(parents=True, exist_ok=True)
    work = Path(tempfile.mkdtemp(prefix="newscut_"))
    try:
        use_nvenc, use_cuda = resolve_accel(ffmpeg, nvenc=nvenc, cuda=cuda)
        cmd = _build_render_cmd(segments, start, end, bar_png, out, work, ffmpeg, audio_track, use_nvenc, use_cuda)
        try:
            subprocess.run(cmd, check=True, creationflags=NO_WINDOW)
        except subprocess.CalledProcessError:
            if not use_cuda or cuda is True:
                raise
            # Fallback to CPU deinterlace + overlay if an unusual stream fails CUDA decode/filter
            fallback_nvenc = has_nvenc(ffmpeg) if nvenc is None else bool(nvenc)
            fallback_cmd = _build_render_cmd(
                segments, start, end, bar_png, out, work, ffmpeg, audio_track, fallback_nvenc, False)
            subprocess.run(fallback_cmd, check=True, creationflags=NO_WINDOW)
        return out
    finally:
        shutil.rmtree(work, ignore_errors=True)
