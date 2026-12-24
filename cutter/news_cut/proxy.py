"""預覽檔（12/09 使用者定；12/18 改短 GOP 與 CUDA 管線）：ch04 每個 10 分鐘檔錄完，
就先轉一份小的（960×540、去交錯、每 15 格＝0.5 秒一個關鍵格、無 B-frame），
剪輯頁的預覽和縮圖改從這裡做，不用每次解 1080i 原檔（目標：像剪映點了就播）。
每 15 格關鍵格＋無 B-frame：單檔約 90–140 MB（比全關鍵格小 3–5 倍），
預覽時由 review.preview_copy 往前對齊到最近關鍵格直接 -c copy（最多多切 0.47 秒，0 格誤差），不用重新編碼。

使用者定的條件：
- 只轉當天 07:00–01:00（watch_from–watch_until）的錄影，而且從監看的起點（since）開始。
- 只有文稿工具開著（App 每 30 秒寫 root\\app-alive.json）而且剪輯功能開著（監看在跑）才轉。
- 只留一天：超過 KEEP_HOURS 的刪掉。

每格的時間跟原檔一樣（同樣格數、同樣時間戳），所以 recording.open_range_args 的逐格計算照用。
"""
from __future__ import annotations

import os
import shutil
import subprocess
import threading
import time
import traceback
from datetime import date, datetime
from pathlib import Path

from .recording import Segment, parse_clock, read_json_dict
from .render import CUDA_DEINT_FILTER, NVENC_PRESET, cuda_input_args, run_with_cuda_fallback

PROXY_DIR = "proxy"
ALIVE_FILE = "app-alive.json"
ALIVE_SECONDS = 90          # App 每 30 秒寫一次；超過這麼久沒寫＝文稿工具關了
KEEP_HOURS = 20             # 「保留一天」：07:00–01:00 是 18 小時
MIN_FREE_GB = 20            # 磁碟剩不到這麼多就不轉（-g 15 cq 32 約每 10 分鐘 130 MB，整天約 12–14 GB）
SEGMENT_SECONDS = 600
PROXY_MAKE_TIMEOUT = 600.0  # 轉一個 10 分鐘預覽檔的逾時（足夠 CPU/GPU 負載）
PROXY_GOP = 15              # 每 0.5 秒一個關鍵格，無 B-frame：兼顧體積、-c copy 預覽與逐格微調
VIDEO_FILTER = "bwdif=mode=send_frame:parity=tff,scale=960:540"
CUDA_VIDEO_FILTER = f"{CUDA_DEINT_FILTER},scale_cuda=960:540"


def proxy_path(root: Path, seg: Segment) -> Path:
    return Path(root) / PROXY_DIR / f"{seg.path.stem}.mp4"


def app_alive(root: Path, now: float | None = None) -> bool:
    """文稿工具開著（剪輯功能開著時每 30 秒寫一次 app-alive.json）。"""
    try:
        at = float(read_json_dict(Path(root) / ALIVE_FILE)["at"])
    except (ValueError, KeyError, TypeError):
        return False
    return (now if now is not None else time.time()) - at <= ALIVE_SECONDS


def _secs(hhmm: str) -> int:
    return int(parse_clock(hhmm))


def wanted(segs: list[Segment], root: Path, since: str, watch_from: str, watch_until: str,
           done: float, settle: float) -> list[Segment]:
    """還沒有預覽檔、已經錄完的段，新的在前（剛播的最可能被點開）。時間都從開始那天的午夜算：
    `done`＝現在；只要 [since, watch_until) 裡的段（watch_until 早於 watch_from＝隔天凌晨）。"""
    lo = max(_secs(since), _secs(watch_from)) if watch_from else _secs(since)
    hi = _secs(watch_until) if watch_until else 24 * 3600
    if watch_from and watch_until and hi <= _secs(watch_from):
        hi += 24 * 3600
    out = [s for s in segs
           if s.start + SEGMENT_SECONDS > lo and s.start < hi
           and s.start + SEGMENT_SECONDS + settle <= done
           and not proxy_path(root, s).exists()]
    return sorted(out, key=lambda s: -s.start)


def _build_make_cmd(
    seg: Segment,
    part: Path,
    ffmpeg: str,
    cq: int,
    use_nvenc: bool,
    use_cuda: bool,
) -> list[str]:
    in_args = cuda_input_args() if use_cuda else []
    vf = CUDA_VIDEO_FILTER if use_cuda else VIDEO_FILTER
    if use_nvenc:
        video = ["-c:v", "h264_nvenc", "-preset", NVENC_PRESET, "-bf", "0",
                 "-rc", "vbr", "-cq", str(cq), "-b:v", "0", "-g", str(PROXY_GOP)]
    else:
        video = ["-c:v", "libx264", "-preset", "veryfast", "-bf", "0",
                 "-crf", str(cq - 4), "-g", str(PROXY_GOP), "-keyint_min", str(PROXY_GOP)]
    return [
        ffmpeg, "-hide_banner", "-loglevel", "error", "-y", *in_args, "-i", str(seg.path),
        "-map", "0:v:0", "-map", "0:a:0", "-vf", vf, *video,
        "-fps_mode", "passthrough", "-c:a", "aac", "-b:a", "96k", "-movflags", "+faststart", str(part),
    ]


def make(
    seg: Segment,
    out: Path,
    ffmpeg: str,
    nvenc: bool | None = None,
    cq: int = 32,
    cuda: bool | None = None,
) -> None:
    """一個 10 分鐘檔 → 預覽檔。先寫 .part，做完才改名：剪輯頁不會拿到做一半的。"""
    out.parent.mkdir(parents=True, exist_ok=True)
    part = out.with_name(out.stem + ".part.mp4")
    try:
        run_with_cuda_fallback(
            lambda use_nvenc, use_cuda: _build_make_cmd(seg, part, ffmpeg, cq, use_nvenc, use_cuda),
            ffmpeg,
            nvenc=nvenc,
            cuda=cuda,
            run_fn=subprocess.run,
            timeout=PROXY_MAKE_TIMEOUT,
        )
        os.replace(part, out)
    except Exception:
        try:
            part.unlink()
        except OSError:
            pass
        raise


def cleanup(root: Path, now: float | None = None) -> int:
    """刪掉超過 KEEP_HOURS 的預覽檔和沒做完的 .part。回刪了幾個。"""
    folder = Path(root) / PROXY_DIR
    if not folder.is_dir():
        return 0
    limit = (now if now is not None else time.time()) - KEEP_HOURS * 3600
    n = 0
    for f in folder.iterdir():
        try:
            if f.name.endswith(".part.mp4") or f.stat().st_mtime < limit:
                f.unlink()
                n += 1
        except OSError:
            pass                      # 正在播：下次再刪
    return n


def swap(segs: list[Segment], root: Path, a: float, b: float) -> list[Segment] | None:
    """[a, b] 用到的段都有預覽檔就回換成預覽檔的段（時間一樣），缺一個就 None（照舊從原檔做）。"""
    from .recording import segments_between
    chosen = segments_between(segs, a, b)
    if not chosen:
        return None
    out = []
    for s in chosen:
        p = proxy_path(root, s)
        if not p.exists():
            return None
        out.append(Segment(p, s.start))
    return out


class Worker(threading.Thread):
    """監看裡的背景執行緒：每 20 秒看一次，有錄完、還沒轉的段就轉一個（新的先）。"""

    def __init__(self, root: Path, day0: date, since: str, load_config, day_segments, has_nvenc, log):
        super().__init__(name="proxy", daemon=True)
        self.root, self.day0, self.since = Path(root), day0, since
        self.load_config, self.day_segments, self.has_nvenc, self.log = load_config, day_segments, has_nvenc, log
        self.stop = threading.Event()
        self.paused = False
        self.full = False

    def run(self) -> None:
        cleanup(self.root)
        while not self.stop.wait(20):
            try:
                self.step()
            except Exception:  # noqa: BLE001 — logged; the watch goes on without previews
                self.log(f"預覽檔失敗\n{traceback.format_exc()}")
                self.stop.wait(120)

    def step(self) -> None:
        cfg = self.load_config(self.root)
        if not cfg.get("proxy", True):
            return
        if not app_alive(self.root):
            if not self.paused:
                self.log("預覽檔暫停：文稿工具沒開（或剪輯功能關了）")
                self.paused = True
            return
        if self.paused:
            self.log("預覽檔繼續：文稿工具開著")
            self.paused = False
        if datetime.now().minute == 30:
            cleanup(self.root)
        free = shutil.disk_usage(self.root).free / 1e9
        if free < MIN_FREE_GB:
            if not self.full:
                self.log(f"預覽檔暫停：{self.root} 只剩 {free:.0f} GB")
                self.full = True
            return
        self.full = False
        segs = self.day_segments(self.day0, cfg["recording_root"])
        done = (datetime.now() - datetime.combine(self.day0, datetime.min.time())).total_seconds()
        todo = wanted(segs, self.root, self.since, cfg["watch_from"], cfg["watch_until"], done,
                      cfg["recording_settle_seconds"])
        if not todo:
            return
        seg = todo[0]
        t = time.time()
        make(seg, proxy_path(self.root, seg), cfg["ffmpeg"], self.has_nvenc(cfg["ffmpeg"]), int(cfg.get("proxy_cq", 32)))
        self.log(f"預覽檔 {seg.path.name}（{time.time() - t:.0f} 秒，還有 {len(todo) - 1} 段）")
