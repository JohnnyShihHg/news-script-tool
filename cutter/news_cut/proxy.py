"""預覽檔（12/09 使用者定）：ch04 每個 10 分鐘檔錄完，就先轉一份小的（960×540、去交錯、每格都是關鍵格），
剪輯頁的預覽和縮圖改從這裡做，不用每次解 1080i 原檔（目標：像剪映點了就播）。
每格都是關鍵格：預覽直接從確切那一格剪接（-c copy），不用重新編碼。大小跟每 15 格一個關鍵格差不多（12/09 實測）。

使用者定的條件：
- 只轉當天 07:00–01:00（watch_from–watch_until）的錄影，而且從監看的起點（since）開始。
- 只有文稿工具開著（App 每 30 秒寫 root\\app-alive.json）而且剪輯功能開著（監看在跑）才轉。
- 只留一天：超過 KEEP_HOURS 的刪掉。

每格的時間跟原檔一樣（同樣格數、同樣時間戳），所以 recording.open_range_args 的逐格計算照用。
"""
from __future__ import annotations

import json
import os
import shutil
import subprocess
import threading
import time
import traceback
from datetime import date, datetime, timedelta
from pathlib import Path

from .recording import NO_WINDOW, Segment

PROXY_DIR = "proxy"
ALIVE_FILE = "app-alive.json"
ALIVE_SECONDS = 90          # App 每 30 秒寫一次；超過這麼久沒寫＝文稿工具關了
KEEP_HOURS = 20             # 「保留一天」：07:00–01:00 是 18 小時
MIN_FREE_GB = 20            # 磁碟剩不到這麼多就不轉（每格關鍵格，cq 32 約每分鐘 30 MB，整天約 33 GB）
SEGMENT_SECONDS = 600
VIDEO_FILTER = "bwdif=mode=send_frame:parity=tff,scale=960:540"


def proxy_path(root: Path, seg: Segment) -> Path:
    return Path(root) / PROXY_DIR / f"{seg.path.stem}.mp4"


def app_alive(root: Path, now: float | None = None) -> bool:
    """文稿工具開著（剪輯功能開著時每 30 秒寫一次 app-alive.json）。"""
    try:
        at = float(json.loads((Path(root) / ALIVE_FILE).read_text(encoding="utf-8"))["at"])
    except (OSError, ValueError, KeyError, TypeError):
        return False
    return (now if now is not None else time.time()) - at <= ALIVE_SECONDS


def _secs(hhmm: str) -> int:
    h, m = hhmm.split(":")[:2]
    return int(h) * 3600 + int(m) * 60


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


def make(seg: Segment, out: Path, ffmpeg: str, nvenc: bool, cq: int = 32) -> None:
    """一個 10 分鐘檔 → 預覽檔。先寫 .part，做完才改名：剪輯頁不會拿到做一半的。"""
    out.parent.mkdir(parents=True, exist_ok=True)
    part = out.with_name(out.stem + ".part.mp4")
    # p1：NVENC 只有這個速度檔接受 -g 1（每格關鍵格）；p4 會回「Gop Length should be greater than B frames + 1」
    video = (["-c:v", "h264_nvenc", "-preset", "p1", "-cq", str(cq)] if nvenc
             else ["-c:v", "libx264", "-preset", "veryfast", "-crf", str(cq - 4)])
    subprocess.run([ffmpeg, "-hide_banner", "-loglevel", "error", "-y", "-i", str(seg.path),
                    "-map", "0:v:0", "-map", "0:a:0", "-vf", VIDEO_FILTER, *video, "-g", "1",
                    "-fps_mode", "passthrough", "-c:a", "aac", "-b:a", "96k", "-movflags", "+faststart", str(part)],
                   check=True, creationflags=NO_WINDOW)
    os.replace(part, out)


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
