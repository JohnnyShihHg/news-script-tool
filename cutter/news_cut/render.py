"""Cut a range out of the recording, cover the bottom bars and encode the clip."""
from __future__ import annotations

import functools
import os
import re
import shutil
import subprocess
import tempfile
from pathlib import Path

from .recording import DEFAULT_FFMPEG, NO_WINDOW, Segment, archive_old_clip, ffmpeg_timeout, open_range_args

PROBE_TIMEOUT = 30.0

ILLEGAL = re.compile(r'[\\/:*?"<>|]')
OUTPUT_FPS = "30000/1001"   # 12/08: same as ch04, frame for frame (30 added a repeated frame every ~33 s)
NVENC_PRESET = "p3"         # 12/15 Pascal benchmark: p4/p5 contend with CUDA filters (slower); p3 hits 11.6x
NVENC_CQ = "21"
# scale_cuda BEFORE bwdif_cuda is mandatory: NVDEC surfaces are 16-aligned (1920x1088);
# running bwdif_cuda first leaks the 1088 hw_frames_ctx height through overlay_cuda, producing
# 1920x1088 (DAR 30:17) clips with 8 black bottom rows that YouTube rejects when attaching end screens.
CUDA_DEINT_FILTER = "scale_cuda=format=yuv420p,bwdif_cuda=mode=send_frame:parity=tff"


def safe_name(title: str) -> str:
    return ILLEGAL.sub("_", title).strip().rstrip(".") or "untitled"


@functools.lru_cache(maxsize=8)
def has_nvenc(ffmpeg: str) -> bool:
    try:
        probe = subprocess.run(
            [ffmpeg, "-hide_banner", "-loglevel", "error", "-f", "lavfi", "-i", "color=c=black:s=1920x1080:d=0.1",
             "-c:v", "h264_nvenc", "-f", "null", "-"],
            capture_output=True, timeout=PROBE_TIMEOUT, creationflags=NO_WINDOW)
        return probe.returncode == 0
    except (OSError, subprocess.SubprocessError):
        return False


@functools.lru_cache(maxsize=8)
def has_cuda_pipeline(ffmpeg: str) -> bool:
    """True when this ffmpeg + GPU driver supports full zero-copy CUDA decode/deinterlace/overlay + NVENC p3."""
    try:
        probe = subprocess.run(
            [ffmpeg, "-hide_banner", "-loglevel", "error",
             "-f", "lavfi", "-i", "color=c=black:s=64x64:d=0.04",
             "-f", "lavfi", "-i", "color=c=black:s=64x64:d=0.04",
             "-filter_complex",
             f"[0:v]format=nv12,hwupload_cuda,{CUDA_DEINT_FILTER}[v];"
             "[1:v]format=yuva420p,hwupload_cuda[b];"
             "[v][b]overlay_cuda=eof_action=repeat[o]",
             "-map", "[o]", "-c:v", "h264_nvenc", "-preset", NVENC_PRESET, "-frames:v", "1", "-f", "null", "-"],
            capture_output=True, timeout=PROBE_TIMEOUT, creationflags=NO_WINDOW)
        return probe.returncode == 0
    except (OSError, subprocess.SubprocessError):
        return False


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


def bar_overlay_filter(v_in: str, bar_idx: int, use_cuda: bool) -> tuple[list[str], list[str]]:
    """Return `(filter_parts, pix_args)` for scaling and overlaying the BAR PNG onto `v_in`."""
    if use_cuda:
        return [
            f"[{bar_idx}:v]scale=1920:1080,format=yuva420p,hwupload_cuda[b]",
            f"{v_in}[b]overlay_cuda=eof_action=repeat[o]",
        ], []
    # Keep BAR in yuva420p and blend in yuv420 to avoid full-frame RGB conversion overhead.
    return [
        f"[{bar_idx}:v]scale=1920:1080,format=yuva420p[b]",
        f"{v_in}[b]overlay=eof_action=repeat:format=yuv420[o]",
    ], ["-pix_fmt", "yuv420p"]


def run_with_cuda_fallback(
    build_cmd,
    ffmpeg: str,
    nvenc: bool | None = None,
    cuda: bool | None = None,
    run_fn=None,
    timeout: float = 300.0,
) -> None:
    """Run `build_cmd(use_nvenc, use_cuda)` and automatically fall back to CPU filters if CUDA fails or hangs."""
    runner = run_fn or subprocess.run
    use_nvenc, use_cuda = resolve_accel(ffmpeg, nvenc=nvenc, cuda=cuda)
    cmd = build_cmd(use_nvenc, use_cuda)
    try:
        runner(cmd, check=True, timeout=timeout, creationflags=NO_WINDOW)
    except (subprocess.CalledProcessError, subprocess.TimeoutExpired):
        if not use_cuda or cuda is True:
            raise
        fallback_nvenc, _ = resolve_accel(ffmpeg, nvenc=nvenc, cuda=False)
        runner(build_cmd(fallback_nvenc, False), check=True, timeout=timeout, creationflags=NO_WINDOW)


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
        v_part = f"[0:v:0]{CUDA_DEINT_FILTER},setpts=PTS-STARTPTS,fps={OUTPUT_FPS}[v]"
        input_prefix = cuda_input_args()
    else:
        # setpts before fps avoids half-frame seam jitter creating duplicate frames.
        v_part = f"[0:v:0]bwdif=mode=send_frame:parity=tff,setpts=PTS-STARTPTS,fps={OUTPUT_FPS}[v]"
        input_prefix = []
    bar_parts, pix_args = bar_overlay_filter("[v]", 1, use_cuda)
    graph = ";".join([v_part, *bar_parts])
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
    timeout = ffmpeg_timeout(end - start, minimum=90.0, factor=1.5, overhead=60.0)
    try:
        run_with_cuda_fallback(
            lambda un, uc: _build_render_cmd(segments, start, end, bar_png, out, work, ffmpeg, audio_track, un, uc),
            ffmpeg, nvenc=nvenc, cuda=cuda, run_fn=subprocess.run, timeout=timeout,
        )
        return out
    finally:
        shutil.rmtree(work, ignore_errors=True)


def _unlink_quiet(path: Path) -> None:
    try:
        path.unlink()
    except OSError:
        pass


def render_atomic(
    segments: list[Segment],
    start: float,
    end: float,
    bar_png: str,
    out: Path,
    ffmpeg: str = DEFAULT_FFMPEG,
    *,
    day_dir: Path | None = None,
    archive_paths: tuple[Path | None, ...] = (),
    render_fn=None,
    archive_fn=archive_old_clip,
    log=None,
) -> list[Path]:
    """Render into a sibling `.new.mp4` temp file, archive any prior clip(s), and swap into `out` atomically.

    - If rendering fails, the temp file is removed and existing clip(s) are untouched.
    - If archiving or replacing `out` fails (e.g. target locked), every archived clip is rolled back to its
      original path and the temp file is removed so neither old nor new is lost.
    - If rolling back an archived clip also fails, its current path in `舊版/` is logged and included in the raised error.
    """
    fn = render_fn or render
    out.parent.mkdir(parents=True, exist_ok=True)
    tmp_out = out.with_name(f"{out.stem}.new{out.suffix or '.mp4'}")
    _unlink_quiet(tmp_out)
    archived_pairs: list[tuple[Path, Path]] = []
    try:
        fn(segments, start, end, bar_png, tmp_out, ffmpeg)
        if day_dir is not None:
            seen: set[str] = set()
            for cand in (*archive_paths, out):
                if cand is None or not cand.exists():
                    continue
                norm = str(cand.resolve())
                if norm in seen:
                    continue
                seen.add(norm)
                moved = archive_fn(day_dir, cand)
                if moved is not None:
                    archived_pairs.append((cand, moved))
        os.replace(tmp_out, out)
    except BaseException as exc:
        rollback_failed: list[tuple[Path, Path, OSError]] = []
        for orig_path, moved_path in reversed(archived_pairs):
            if moved_path.exists() and not orig_path.exists():
                try:
                    os.replace(moved_path, orig_path)
                except OSError as rb_err:
                    rollback_failed.append((orig_path, moved_path, rb_err))
        _unlink_quiet(tmp_out)
        if rollback_failed:
            locs = "、".join(f"{moved}（原 {orig.name}：{rb_err}）" for orig, moved, rb_err in rollback_failed)
            msg = f"換上新片失敗（{exc}），且舊片無法還原回原位，舊片目前仍在：{locs}"
            if log is not None:
                log(msg)
            raise RuntimeError(msg) from exc
        raise
    return [moved for _, moved in archived_pairs]
