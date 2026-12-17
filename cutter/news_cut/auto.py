"""Automatic SOT cutter.

A story is cut only when all of these hold:
  1. the script tool wrote it (it was aired) — first write of the slug, repeats are re-airs
  2. its rundown style is a SOT style
  3. the 2B scan has its tape (file length)
Start: the picture rule of segment.package_start. End: start + tape file length - tail safety,
checked against the picture change after the last location tag. Anything unclear: no clip, with a reason.

Everything tunable is in config.json under the output root; the code only holds defaults.
"""
from __future__ import annotations

import csv
from difflib import SequenceMatcher
import json
import os
import queue
import re
import shutil
import tempfile
import threading
import time
import traceback
from concurrent.futures import ThreadPoolExecutor
from dataclasses import asdict, dataclass, field
from datetime import date, datetime, timedelta
from pathlib import Path

from . import sources
from .headmatch import choose, corr, decode, earlier_repeat, find_head, tail_head_places
from .index import Row, index_segment, cache_path
from .locate import END_BEFORE_DISSOLVE, END_PEAK, scene_peaks
from .match import bar_score, set_score, story_bars, pick_version
from .ocr import Ocr
from .recording import DEFAULT_FFMPEG, DEFAULT_ROOT, Segment, format_clock, list_segments
from .render import render, safe_name
from .review import HUMAN, apply_requests, cleanup, load_reviews, promote_confirmed, write_json
from .rundown import DEFAULT_DIR as RUNDOWN_DIR, RundownStory, load_json
from .segment import LEAD_MAX, MIN_PACKAGE, TAG_GAP, _changes, exits
from .locate import is_signoff

DEFAULTS = {
    "output_root": os.environ.get("NEWS_CUT_ROOT", "") or r"E:\自動剪輯",
    # 下面幾個位址：文稿工具設定有填就用（環境變數，見 ENV_KEYS），沒填用 config.json，都沒有就空著。
    # 程式碼公開，不寫死公司內部位址（12/09）。
    "recording_root": DEFAULT_ROOT,
    "ffmpeg": DEFAULT_FFMPEG,
    "bar_png": "",
    "tape_dir": "",                       # 2B 帶長掃描的每日 txt 資料夾
    "rundown_url": "",                    # rundown XML 網址，{d}＝YYYYMMDD
    "sot_styles": ["sot", "短sot", "sl", "dl", "slive"],
    # slug 開頭是這些字的一律照 SOT 剪，不看類型（12/11 使用者：專題「專」字頭的 BS 也要剪）
    "always_cut_prefixes": ["專"],
    # slug 含這些關鍵字的一律剪，不看類型（12/17 使用者：氣象主播「預錄」或空白類型也要抓來剪）
    "always_cut_terms": ["氣象"],
    "bs_whole": True,                     # 上面字頭的 BS／SOBS：剪上一則回棚到下一則開始前整段（含主播，12/11）
    "bs_search": 240.0,                   # 往前／往後找上一則結尾、下一則標題條最多這麼遠
    "bs_min": 5.0,                        # 算出來短於這個就不出片
    # live links (no tape): the airing is the run of this story's bars, from the cut into it to the cut out
    "live_styles": ["live", "4g"],
    "live_start": "full",                # "full": from the cut out of the anchor two-box; "story": from the story's first cut
    "live_window_after": 900,            # a live may run long: how far after the write the end may be
    "live_min": 20.0,
    "live_max": 600.0,
    "live_credit_words": ["記", "者:", "氣象", "預報", "主播"],
    "live_lead_search": 8.0,             # how far before the first bar the cut into the story may be
    "live_early": True,                   # LIVE 看到下一則標題條站穩就剪，不等滿 live_window_after（12/10）
    "live_early_confirm": 20.0,           # 下一則標題條出現後，再錄這麼久都沒回到這則才算播完
    "live_tail_search": 40.0,            # how far after the last bar another story's bar may come
    "live_move": 8.0,                    # mean gray change (0-255) between frames that counts as changing
    "live_cut_min": 12.0,                # a cut or dissolve: at least this much at its peak ...
    "live_cut_frames": 8,
    "live_cut_big": 25.0,                # a cut to another scene, as opposed to movement in the picture                # ... over at most this many frames (a moving camera goes on longer)
    "tail_seconds": [5.0, 0.0],          # tape file = aired part + this tail; tried in order
    "window_before": 300,                 # seconds before the write time the airing may start
    "window_after": 120,
    "window_after_wide": 300,             # 正常範圍找不到時，放寬到寫入後這麼多秒再找一次（節目比 rundown 晚，12/10）
    "window_back_to_show": True,          # 還找不到：往前放寬到寫入那一節的開頭（晚寫入的稿，12/11）
    "show_lead_seconds": 600,             # 節開頭再往前這麼多秒（整理工具會提早換節）
    "window_back_max": 3600,              # 往前最多放寬這麼多秒
    "cut_reairs": True,                   # 文稿怎貼怎剪：同一天在別節又寫一次（抓新）另剪一支（12/11）
    "prev_day_draft": True,               # 前一天寫過又抓新：只給草稿不出片，按「對」才出片（False＝當重播跳過）
    "window_back_near": 600,              # 節次開頭超過上面那麼遠：改從正常範圍再往前這麼多秒（寫入前共 15 分，12/11）
    "manual_window_before": 7200,         # manual writes are made later, in batches
    "manual_window_after": 300,
    "match_min": 0.6,
    "match_margin": 0.15,                 # another written story's bar this close: the keyframe is not counted
    "others_window": 900,                 # other written stories this close in time are told apart from this one
    "chain_gap": 60.0,                   # seconds without this story's bar that still belong to one airing
    "chain_min": 6.0,
    "start_before_bar": 8.0,              # the start change may come this long before the first bar seen
    "end_after_bar": 12.0,                # the end change may come this long after the last bar seen
    "lead_max": 75.0,                     # the bar may show this long before the start (studio lead-in)
    "draft_lead_max": 180.0,              # 找不到時放寬導言再找一次（找到的當草稿）；0＝不放寬
    "draft": True,                        # 切不出來的也從最接近播出的地方剪一份草稿，放待確認、手動校正（12/10）
    "draft_live_seconds": 120.0,          # 沒有帶長（LIVE）的草稿長度
    "draft_credit": True,                 # 沒標題條的草稿：用片尾「…報導」字卡找播出位置（12/10 專題）
    "bar_last_slack": 1.5,                # 起點最晚可到最後一格標題條之後幾秒（取格間隔）
    "credit_start_agree": 0.6,            # 字卡往前推帶長的起點，離畫面切換不能超過這麼多秒
    "credit_foreign_top_max": 0.2,        # 範圍內別則天標的畫面比例上限
    "global_change": 0.5,                 # share of pixels changing at once: a cut
    "quiet": 0.15,
    "quiet_seconds": 1.0,
    "start_quiet_only": True,
    "end_before_change": 0.1,
    "bar_peak": 0.4,
    "start_agree": 0.5,                   # all start candidates that fit the tape must lie within this
    "end_from": "tape",                   # "tape": start + tape - tail; "picture": the change found there
    "start_reach": 8.0,                   # start change must be this close before the first location tag
    "start_pre_gap": 8.0,                 # another studio exit this close before: ambiguous start
    "start_after_change": 0.2,
    "end_agree": 1.0,                     # tape end vs picture end, seconds
    "end_without_picture": False,         # output when the picture end is missing
    "end_without_picture_range": [-1.5, 6.0],   # tape end allowed vs last tag time, when picture end is missing
    "start_from_end": True,               # no start change: start = picture end - tape length, snapped to a change
    "start_snap": 1.0,
    "length_min": 20.0,
    "length_max": 330.0,
    "tape_wait_minutes": 180,             # give up waiting for the 2B scan after this
    "recording_settle_seconds": 20,       # a segment is complete this long after its 10 minutes end (closes at +1 s)
    "poll_seconds": 20,
    "proxy": True,                        # 錄影錄完就轉預覽檔，剪輯頁點了就播（proxy.py，12/09）
    "deliver_root": "",                   # 上傳資料夾（底下是 MMDD早播／MMDD晚播）；空的＝不複製。位址只放 E: 的 config.json
    "proxy_cq": 32,                      # 預覽檔的壓縮值（越大越小越糊；28 約每天 45 GB、32 約 33 GB）
    "index_threads": 3,
    "ocr_workers": 6,
    "clip_keep_days": 3,                  # 成品日期資料夾（MMDD）保留幾天，0＝不刪
    "old_keep_days": 7,                   # 舊版\ keeps replaced clips this many days (user, 12/08)
    "render_threads": 3,                  # clips rendered at the same time                     # OCR processes shared by the index (one 10-min file: 115 s with 1)
    "top_min_chars": 4,                   # a top-left title reading shorter than this is ignored
    "top_match_min": 0.5,                 # top-left titles are read worse than bars
    "rise_check": True,                   # several starts fit: keep those where the 天標/location tag comes up
    "rise_before": 4.5,                   # look this far before a start for the title already on screen
    "rise_after": 4.0,
    "others_after": 3.5,
    "credit_words": ["報導"],
    "others_min_chars": 10,
    "end_snap": True,                     # head-matched stories: end at the picture cut near tape − safety seconds
    "end_snap_before": 0.8,               # look this far before tape − safety
    "end_snap_after": 1.6,                # and this far after (hand-made clips end 0.1-0.9 s after it)
    "early_cut": True,                    # cut as soon as the 2B first frame is found and the story is recorded
    "head_match": True,                   # use the tape's first clean frame from the 2B scan when it has one
    "head_coarse_min": 0.5,               # keyframes this alike are places to look closer
    "head_places": 6,
    "head_support_seconds": 30.0,
    "head_support_min": 3,
    "head_cluster": 20.0,                 # alike points this close are one held picture: the earliest is the start         # several places alike: the one this story's bar follows within this
    "head_match_min": 0.9,                # one of the two thumbnails this alike (correlation, middle of picture)
    "head2_match_min": 0.7,               # and the other at least this (it may fall in a dissolve)
    "head2_alone_min": 0.97,              # or the second this alike alone (the first frame a fade)
    "head_repeat": True,                  # a looped tape: start at the first round of its first shot
    "head_dissolve_min": 0.6,             # 同上，首幀前後幾格至少這麼像（半透明疊著）
    "head_bar_places": True,              # nothing found: look frame by frame after this story's bar comes up
    "late_write_seconds": 240,            # written this much after the tool took it in as aired: look from then
    "late_write_max_seconds": 1800,
    "head_clean": True,                   # 開頭幾格還疊著主播（溶接）：起點往後移到乾淨格（12/11）
    "start_trim_frames": 1,               # 自動剪的起點一律再往後收這麼多格（12/14：開頭還常夾一格主播）
    "head_clean_max_frames": 6,           # 最多往後移這麼多格（0.2 秒）
    "head_clean_prev": 0.5,               # 第 0 格跟起點前的畫面（主播）至少這麼像，才算還疊著主播
    "head_clean_drop": 0.3,               # 乾淨格跟主播的相似度比第 0 格低這麼多（主播淡掉了；慢慢搖鏡掉不了這麼快）
    "head_clean_drop_same": 0.15,         # 第 0 格整格就是主播時，掉這麼多就算切過去了
    "head_clean_dissolve_frames": 3,      # 疊著主播的溶接最多這麼多格（第 0 格整格是主播時看到 max_frames）
    "head_clean_sudden": 0.92,            # 乾淨格跟 2 格前低於這個：是突然換的畫面，不是鏡頭在動
    "head_clean_steady": 0.95,            # 乾淨格跟下一格至少這麼像（不是還在溶）
    "head_hold": 0.01,                    # a held picture: take the first frame this close to the best
    "edge_change_min": 20.0,              # a start must change the picture's edges this much (0-255 gray)
    "edge_after": 2.0,                  # a start whose bar is still another story's this long after is dropped                    # and this far after it for the title coming up
    "xml_refresh_minutes": 10,            # the rundown XML (for 天標) is fetched again after this
    "render": True,
    "watch_from": "07:00",
    "watch_until": "01:00",                   # sync run: writes from this time of day on are left out; "" = no end
    "watch_grace_minutes": 40,            # after watch_until, keep going this long for stories still waiting
    "inews_length": True,            # no 2B tape: cut with iNEWS's tape length and the bar
    "tail_check": True,                   # 2B tail frame (scan 12/06 on): the clip's end must show it, else 待確認
    "tail_check_window": 3.0,             # look this far either side of start + tail_offset
    "tail_match_min": 0.9,
    "tail_shift_max": 1.0,                # found this close to where the start puts it (12/05-06: 147 of 150 within 0.8 s; the 3 not were real problems)
    "inews_length_after_minutes": 5,  # after waiting this long for the 2B scan           # sync run: only writes from this time of day on
}

WAIT = "等待中"
DONE = "已剪輯"
SKIP = "不處理"
NOCLIP = "不出片"
DRAFT = "草稿"                  # Record.check: cut points are a guess, the clip waits for a person
NOT_SEEN = "畫面上找不到這則（可能沒播）"   # NOCLIP reason: no bar, first frame or credit seen at all
CUTTABLE = "可剪"          # decided, render pending / disabled


# 每台自己的設定（路徑、位址、這台電腦跑得動幾條）：改版不動
LOCAL_KEYS = {"output_root", "recording_root", "ffmpeg", "bar_png", "tape_dir", "rundown_url", "deliver_root",
              "index_threads", "ocr_workers", "render_threads"}
# 剪輯規則跟著程式發佈（12/14 使用者：兩台設定不同，要剪哪些類型這種直接推上去）。規則改了就 +1，
# 每台的 config.json 版本較舊時，LOCAL_KEYS 以外的值一律換成程式的預設，舊的不認得的鍵刪掉
CONFIG_VERSION = 1      # 12/14：版本 1 起（含 start_trim_frames）


def load_config(root: Path) -> dict:
    # 寫進 config.json 的預設值不要把本次啟動的環境變數（如 NEWS_CUT_FFMPEG）固化進去；
    # 環境變數只在記憶體中覆蓋，且不回寫 os.environ["NEWS_CUT_FFMPEG"] 避免破壞 config.json 熱重載。
    cfg = dict(DEFAULTS)
    path = root / "config.json"
    try:
        saved = json.loads(path.read_text(encoding="utf-8-sig")) if path.exists() else {}
    except (OSError, ValueError):
        saved = {}
    stale = saved.get("config_version", 0) < CONFIG_VERSION
    if stale:
        saved = {k: v for k, v in saved.items() if k in LOCAL_KEYS}
    cfg.update(saved)
    cfg["config_version"] = CONFIG_VERSION
    if stale or set(DEFAULTS) - set(saved):        # new settings show up in the file with their defaults
        root.mkdir(parents=True, exist_ok=True)
        tmp = path.with_name(f"{path.name}.{os.getpid()}.tmp")
        tmp.write_text(json.dumps(cfg, ensure_ascii=False, indent=2), encoding="utf-8")
        os.replace(tmp, path)
    for key, env in ENV_KEYS.items():              # 文稿工具設定填了就以它為準（不寫回 config.json）
        if os.environ.get(env, "").strip():
            cfg[key] = os.environ[env].strip()
    return cfg


# 文稿工具「設定 → 剪輯」帶進來的位址（12/09：剪輯程式跟著文稿工具發佈，程式碼公開，位址不能寫死）
ENV_KEYS = {
    "output_root": "NEWS_CUT_ROOT",
    "recording_root": "NEWS_CUT_RECORDINGS",
    "ffmpeg": "NEWS_CUT_FFMPEG",
    "bar_png": "NEWS_CUT_BAR",
    "tape_dir": "NEWS_CUT_TAPES",
    "rundown_url": "NEWS_CUT_RUNDOWN_URL",
}


@dataclass
class Record:
    slug: str
    written: str                     # write time
    manual: bool = False
    status: str = WAIT
    reason: str = ""
    show: str = ""
    style: str = ""
    title: str = ""
    tape_file: str = ""
    tape_seconds: float = 0.0
    tape_modified: str = ""          # 2B 帶子修改時間（YYYY-MM-DD HH:MM:SS），判斷同節次抓新有沒有新帶子（0.4.27）
    start: float | None = None      # seconds from the day's midnight
    end: float | None = None
    start_clock: str = ""
    end_clock: str = ""
    tail: float | None = None
    picture_end: float | None = None
    guess: float | None = None       # where the airing probably starts, when no cut points were found
    package_t0: int | None = None
    score: float = 0.0
    notes: list[str] = field(default_factory=list)
    output: str = ""
    updated: str = ""
    finished: str = ""            # when the clip was written to E: (or when it was given up on)
    check: str = ""               # 2B tail frame check: "對上" / "對不上" / "" (not checked)
    hold: bool = False            # 前一天寫過又抓新：只算起訖不出片，剪輯頁按「對」才出片（12/11）
    replace_old: str = ""         # 同節次抓新跨 WAIT 輪次保留的舊成品路徑，成功出片時歸檔進 舊版\ 並清空


class Logger:
    def __init__(self, root: Path):
        self.dir = root / "logs"
        self.dir.mkdir(parents=True, exist_ok=True)
        self.lock = threading.Lock()

    def __call__(self, msg: str) -> None:
        now = datetime.now()
        line = f"{now:%Y-%m-%d %H:%M:%S} {msg}"
        with self.lock:
            with open(self.dir / f"auto-{now:%Y%m%d}.log", "a", encoding="utf-8") as f:
                f.write(line + "\n")
            print(line, flush=True)


# ---------------------------------------------------------------- recording and index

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
        # 檔案不一定剛好 10 分鐘一檔（16:51:02 那檔、下一檔 17:01:00 開始）：只算到下一檔開頭，
        # 不然範圍碰到還在錄的下一檔，索引它會失敗、整輪出錯（12/10 17:02–17:10 每輪都失敗）
        if i + 1 < len(later) and later[i + 1].start < end:
            end = later[i + 1].start
    return end


class Index:
    """Picture index rows, built on demand per segment, shared by threads. OCR workers (PowerShell processes)
    are a shared pool: one new segment uses all of them at once."""

    def __init__(self, cache: Path, ffmpeg: str, threads: int, log, ocr_workers: int = 6):
        self.cache, self.ffmpeg, self.threads, self.log = cache, ffmpeg, threads, log
        self.ocr_workers = max(1, ocr_workers)
        self.rows: dict[tuple[Path, float], list[Row]] = {}
        self.ocrs: list[Ocr] = []
        self.idle: queue.Queue[Ocr] = queue.Queue()
        self.lock = threading.Lock()

    def read(self, path) -> str:
        """OCR one picture on whichever worker is free (started on first need, up to ocr_workers)."""
        with self.lock:
            if self.idle.empty() and len(self.ocrs) < self.ocr_workers:
                o = Ocr()
                self.ocrs.append(o)
                self.idle.put(o)
        o = self.idle.get()
        alive = True
        try:
            return o.read(path)
        except Exception:
            # OCR worker 崩潰或退出時移出池子並關閉，下次請求自然重開新的 worker，避免壞 worker 永久卡池。
            alive = False
            with self.lock:
                if o in self.ocrs:
                    self.ocrs.remove(o)
            try:
                o.close()
            except Exception:
                pass
            raise
        finally:
            if alive:
                self.idle.put(o)

    def _one(self, seg: Segment, offset: float) -> None:
        cache_key = (seg.path, offset)
        if cache_key in self.rows:
            return
        cached = cache_path(self.cache, seg).exists()
        base = Segment(seg.path, seg.start - offset)          # index rows in the file's own day
        t0 = time.time()
        rows = index_segment(base, self.cache, self.read, self.ffmpeg, threads=self.ocr_workers)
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
        for o in self.ocrs:
            o.close()


# ---------------------------------------------------------------- one story

@dataclass
class Package:
    first: int
    last: int
    t0: float
    t1: float
    bars: list[str]


def packages(rows: list[Row]) -> list[Package]:
    """Runs of the blue location tag (see segment.package_runs), with the bars seen in and before each."""
    runs, start, last = [], None, None
    for i, r in enumerate(rows):
        if not r.blue_tag:
            continue
        if start is None:
            start = i
        elif r.t - rows[last].t > TAG_GAP or (is_signoff(rows[last].bar) and not is_signoff(r.bar)):
            runs.append((start, last))
            start = i
        last = i
    if start is not None:
        runs.append((start, last))
    out, prev_end = [], -1e9
    for a, b in runs:
        if rows[b].t - rows[a].t < MIN_PACKAGE:
            continue
        lead_from = max(prev_end, rows[a].t - LEAD_MAX)
        lead = [r.bar for r in rows[max(a - 40, 0):a] if r.t >= lead_from]
        bars = [x for x in lead + [r.bar for r in rows[a:b + 1]] if len(x) >= 5]
        out.append(Package(a, b, rows[a].t, rows[b].t, bars))
        prev_end = rows[b].t
    return out


def package_start(changes, t0: float, cfg: dict) -> tuple[float | None, str]:
    quiet = [t for t, q in exits(changes) if q and t0 - cfg["start_reach"] <= t <= t0 + 0.7]
    if not quiet:
        return None, "找不到棚內靜止畫面後的轉場"
    if len(quiet) > 1 and quiet[-1] - quiet[-2] < cfg["start_pre_gap"]:
        return None, f"起點有多個候選轉場（相隔 {quiet[-1] - quiet[-2]:.1f} 秒）"
    return quiet[-1] + cfg["start_after_change"], ""


def start_from_end(changes, end: float, length: float, cfg: dict) -> float | None:
    want = end - length
    near = sorted((abs(t + cfg["start_after_change"] - want), t + cfg["start_after_change"]) for t, _ in exits(changes))
    near = [n for n in near if n[0] <= cfg["start_snap"]]
    if not near or (len(near) > 1 and near[1][0] - near[0][0] < 0.5):
        return None
    return near[0][1]


def tag_break(rows: list[Row], start: float, end: float) -> bool:
    run = 0
    for r in rows:
        if start <= r.t <= end:
            run = 0 if r.blue_tag else run + 1
            if run >= 2:
                return True
    return False


def change_runs(changes, cfg: dict) -> list[tuple[float, float, bool]]:
    """(first frame, last frame, still picture before) of each whole-picture change."""
    window = int(cfg["quiet_seconds"] * 10)
    out, i = [], 0
    while i < len(changes):
        if changes[i][1] < cfg["global_change"]:
            i += 1
            continue
        first = i
        while i + 1 < len(changes) and changes[i + 1][1] >= cfg["global_change"]:
            i += 1
        before = [c[1] for c in changes[max(first - window, 0):first]]
        quiet = len(before) >= window // 2 and sum(before) / len(before) < cfg["quiet"]
        out.append((changes[first][0], changes[i][0], quiet))
        i += 1
    return out


@dataclass
class Texts:
    bars: list[str]                     # headline bar lines (T2 of [BAR...])
    tops: list[str]                     # top-left titles (T2 of [天標...])


def row_score(t: Texts, r: Row, cfg: dict) -> float:
    """How much this keyframe's text says it is this story: the bar, or (weaker) the top-left title."""
    sc = bar_score(t.bars, r.text) if r.text else 0.0
    if t.tops and len(r.top) >= cfg["top_min_chars"]:
        top = bar_score(t.tops, r.top)
        if top >= cfg["top_match_min"]:
            sc = max(sc, cfg["match_min"] + (top - cfg["top_match_min"]))
    return sc


def bar_chains(rows: list[Row], texts: Texts, others: list[Texts], cfg: dict) -> list[list[Row]]:
    """Runs of keyframes whose headline bar is this story's (and not as much another written story's)."""
    hits = []
    for r in rows:
        if not (r.text or r.top):
            continue
        sc = row_score(texts, r, cfg)
        if sc < cfg["match_min"]:
            continue
        if any(row_score(ob, r, cfg) >= sc - cfg["match_margin"] for ob in others):
            continue
        hits.append(r)
    chains: list[list[Row]] = []
    for r in hits:
        if chains and r.t - chains[-1][-1].t <= cfg["chain_gap"]:
            chains[-1].append(r)
        else:
            chains.append([r])
    return chains


def title_rises(rows: list[Row], s: float, cfg: dict) -> bool:
    """The top-left title or the location tag comes up at s: on screen just after it, nowhere just before it."""
    before = [r for r in rows if s - cfg["rise_before"] <= r.t < s - 0.5]
    after = [r for r in rows if s - 0.5 <= r.t <= s + cfg["rise_after"]]
    if not after:
        return False
    top = lambda r: len(r.top) >= 3
    if any(map(top, after)) and not any(map(top, before)):
        return True
    return any(r.blue_tag for r in after) and not any(r.blue_tag for r in before)


EDGE_CELLS = [(x, y) for y in range(0, 14) for x in (0, 1, 30, 31)] + [(x, 0) for x in range(2, 30)]


def edge_change(rows: list[Row], s: float, cfg: dict) -> float | None:
    """Mean gray change of the picture's edges (32x18 thumb, above the bar) across a start; None when unknown."""
    before = [r for r in rows if s - 2.2 <= r.t <= s - 0.3 and r.thumb]
    after = [r for r in rows if s + 0.2 <= r.t <= s + cfg["edge_after"] and r.thumb]
    if not before or not after:
        return None
    pb = bytes.fromhex(before[-1].thumb)
    best = 0.0
    for r in after:
        pa = bytes.fromhex(r.thumb)
        best = max(best, sum(abs(pb[y * 32 + x] - pa[y * 32 + x]) for x, y in EDGE_CELLS) / len(EDGE_CELLS))
    return best


def others_bar_after(rows: list[Row], s: float, texts: Texts, others: list[Texts], cfg: dict) -> bool:
    """Just after s the bar row is another story's: its headline, or a reporter's sign-off (SOTs have none)."""
    for r in rows:
        if not s + 0.3 <= r.t <= s + cfg["others_after"]:
            continue
        if any(w in r.text for w in cfg["credit_words"]):
            return True                   # a reporter's sign-off card: the end of a package, not a SOT's start
        if len(r.text) >= cfg["others_min_chars"]:     # not the short rotating box of other headlines (1800)
            mine = bar_score(texts.bars, r.text) if texts.bars else 0.0
            if any(ob.bars and bar_score(ob.bars, r.text) >= max(cfg["match_min"], mine + cfg["match_margin"])
                   for ob in others):
                return True
    return False


def bar_support(rows: list[Row], texts: Texts, t: float, cfg: dict) -> int:
    """Keyframes showing this story's bar or 天標 in the half minute after t."""
    return sum(1 for r in rows if t - 2.0 <= r.t <= t + cfg["head_support_seconds"]
               and (r.text or r.top) and row_score(texts, r, cfg) >= cfg["match_min"])


def bar_starts(rows: list[Row], texts: Texts, a: float, b: float, cfg: dict) -> list[float]:
    """Where this story's bar (or 天標) comes up in [a, b]: the first keyframe of each run, at most three."""
    out: list[float] = []
    last = None
    for r in rows:
        if a <= r.t <= b and (r.text or r.top) and row_score(texts, r, cfg) >= cfg["match_min"]:
            if last is None or r.t - last > 10.0:
                out.append(r.t)
            last = r.t
    return out[:3]


def cut_by_head(rec: Record, rows: list[Row], segs: list[Segment], tape: sources.Tape, texts: Texts,
                hint_a: float, hint_b: float, claimed: dict[int, str], cfg: dict, early: bool = False) -> bool:
    """Start from where ch04 shows the tape's first clean frame (2B scan). True when that settled it.

    `early`: only part of the search range is recorded yet; the match also needs this story's bar right
    after it (a headline teaser earlier in the show may use the same footage)."""
    with tempfile.TemporaryDirectory(prefix="autocut_") as td:
        work = Path(td)
        found = find_head(rows, segs, hint_a, hint_b, tape.head, tape.head2, work, cfg["ffmpeg"], cfg)
        m, why = choose(found, tape.head2 is not None, lambda t: bar_support(rows, texts, t, cfg), cfg, rec.tape_seconds)
        if m is None and tape.tail is not None and tape.tail_offset is not None and tape.tail_offset > 0:
            # 開頭鏡頭移動太快／太短卡在 1.5 秒關鍵影格縫隙時，片尾記者字卡畫面穩定幾乎必中關鍵影格；
            # 用片尾幀反推起點再逐格比對首幀（12/17 槍殺遭棄屍1800：導言 32.7 秒、開頭晃動，片尾 0.99 反推首幀 1.00）。
            tail_extra = tail_head_places(rows, hint_a, hint_b, tape.tail, tape.tail2,
                                          tape.tail_offset, tape.head_offset, cfg)
            if tail_extra:
                found = found + find_head(rows, segs, hint_a, hint_b, tape.head, tape.head2, work, cfg["ffmpeg"],
                                          cfg, extra=tail_extra)
                found.sort(key=lambda m: -(max(m.score, m.score2) + min(m.score, m.score2) if m.score2 > -1 else 2 * m.score))
                m2, why2 = choose(found, tape.head2 is not None, lambda t: bar_support(rows, texts, t, cfg), cfg,
                                  rec.tape_seconds)
                if m2 is not None:
                    m, why = m2, ""
                    rec.notes.append("首幀由片尾幀反推找到")
        if m is None and cfg["head_bar_places"]:
            # No keyframe looked like the first frames (a first shot shorter than the keyframe spacing): look
            # every frame through after this story's bar comes up (covers longer anchor lead-ins up to lead_max).
            lead_span = max(20, min(int(cfg["lead_max"]), 60))
            offsets = tuple(float(k) for k in range(4, lead_span + 1, 8))
            max_t = rows[-1].t if (early and rows) else float("inf")
            extra = [t + k for t in bar_starts(rows, texts, hint_a, hint_b, cfg) for k in offsets if t + k <= max_t]
            if extra:
                found = found + find_head(rows, segs, hint_a, hint_b + lead_span + 5.0, tape.head, tape.head2, work,
                                          cfg["ffmpeg"], cfg, extra=extra)
                found.sort(key=lambda m: -(max(m.score, m.score2) + min(m.score, m.score2) if m.score2 > -1 else 2 * m.score))
                m2, why2 = choose(found, tape.head2 is not None, lambda t: bar_support(rows, texts, t, cfg), cfg,
                                  rec.tape_seconds)
                if m2 is not None:
                    m, why = m2, ""
                    rec.notes.append("首幀在標題條出現後找到")
        if m is not None and cfg["head_repeat"]:
            # the same first shot shown earlier within the tape's length, under this story's bar: a looped tape
            # whose first rounds no keyframe caught; the airing starts at the first round
            lo = max(hint_a, m.t - max(cfg["head_cluster"], rec.tape_seconds - 5.0))
            rep = earlier_repeat(segs, m.t, lo, tape.head, tape.head2, work, cfg["ffmpeg"], cfg)
            if rep is not None and bar_support(rows, texts, rep.t, cfg) >= cfg["head_support_min"]:
                rec.notes.append(f"帶子畫面重複播出，取第一次（原本 {format_clock(m.t)}）")
                m = rep
        if m is not None and early and bar_support(rows, texts, m.t, cfg) < cfg["head_support_min"]:
            return False
        if m is None:
            rec.notes.append(f"帶子首幀在寫入時間附近的 ch04 {why}，改用標題條判斷")
            return False
        start = m.t - tape.head_offset
        tail = cfg["tail_seconds"][0]
        end = start + rec.tape_seconds - tail
        rec.score = round(m.score, 3)
        rec.notes.append(f"起點用帶子首幀比對（相似 {m.score:.2f}，1 秒後 {m.score2:.2f}）")
        if cfg["end_snap"]:
            # the story ends where the picture cuts back to the studio, a little after tape − safety seconds
            lo, hi = end - cfg["end_snap_before"], end + cfg["end_snap_after"]
            runs = change_runs(_changes(segs, lo - 1.2, hi + 0.2, work, cfg["ffmpeg"]), cfg)
            cuts = [first - cfg["end_before_change"] for first, _, _ in runs if lo <= first - cfg["end_before_change"] <= hi]
            if cuts:
                snapped = min(cuts, key=lambda e: abs(e - end))
                rec.picture_end = round(snapped, 3)
                rec.notes.append(f"結尾對齊畫面切換（{snapped - end:+.1f} 秒）")
                end = snapped
    key = round(start)
    if not cfg["length_min"] <= end - start <= cfg["length_max"]:
        rec.reason = f"長度 {end - start:.0f} 秒不在合理範圍"
    elif key in claimed:
        rec.reason = f"這一段已經給了 {claimed[key]}"
    else:
        rec.start, rec.end, rec.tail = round(start, 3), round(end, 3), tail
        rec.start_clock, rec.end_clock = format_clock(start), format_clock(end)
        rec.package_t0 = key
        claimed[key] = rec.slug
    return True


def skip_dissolve_head(rec: Record, segs: list[Segment], cfg: dict) -> None:
    """開頭幾格還疊著前一個畫面（主播棚溶接進帶子，半透明）：起點往後移到乾淨的那格，結尾不動。

    12/11 使用者：成品第一格常夾到半透明的主播收尾。看過圖的例子（12/09 追債當街擄、12/10 當選被爆打、
    12/09 美加不軍演）：帶子第 0 格播出時導播正從主播溶進來，開頭 1–2 格是兩個畫面疊在一起。
    只用 ch04 自己的格比（帶子首幀縮圖跟 ch04 的亮度、字卡不同，拿它比會把乾淨的格也當成溶接）。
    起點前的畫面當「主播」：第 0 格要明顯還像它（head_clean_prev），才往後 6 格內找跟主播的相似度掉了
    head_clean_drop、下一格也站穩的那格。慢慢搖鏡（12/09 鯖魚變奢侈，6 格只掉 0.17）、跟主播本來就不像的
    乾淨開頭（威秀、狗吠、阿婆）不會動；12/09 藍再逼宮 開頭 2 格是上一個鏡頭，移 2 格。"""
    if not cfg["head_clean"] or rec.start is None or rec.end is None:
        return
    from .headmatch import corr, decode
    fps = 30000 / 1001
    n = int(cfg["head_clean_max_frames"])
    s = rec.start
    with tempfile.TemporaryDirectory(prefix="autocut_") as td:
        frames = decode(segs, s - 5 / fps, s + (n + 6) / fps, Path(td), cfg["ffmpeg"])
    if not frames:
        return
    i0 = min(range(len(frames)), key=lambda i: abs(frames[i][0] - s))     # 成品第 0 格
    if i0 < 3 or i0 + n + 3 >= len(frames):
        return
    pic = [f for _, f in frames]
    f0 = pic[i0]
    best = None
    for back in (1, 3):                          # 起點前 1 格、3 格當「前一個畫面」（溶接可能比起點早開始）
        a = pic[i0 - back]
        a0 = corr(f0, a)
        if a0 < cfg["head_clean_prev"]:
            continue                             # 第 0 格裡看不出前一個畫面：乾淨的
        # 第 0 格就是前一個畫面本身（起點早了幾格，12/09 追窄路輾斃 開頭 4 格整格是主播）：掉一點就算換了
        same = a0 >= 0.97
        drop = cfg["head_clean_drop_same"] if same else cfg["head_clean_drop"]
        # 溶接很快（2–3 格）；慢慢搖鏡 5、6 格也會掉這麼多（12/09 威秀、鯖魚），所以只看前 3 格
        for k in range(1, (n if same else min(n, cfg["head_clean_dissolve_frames"])) + 1):
            fk = pic[i0 + k]
            # 而且是在 2 格內突然變的（溶接、切換），不是一路慢慢變（12/09 鯖魚變奢侈 起點前後是同一個搖鏡）
            sudden = corr(pic[i0 + max(k - 2, 0)], fk) < cfg["head_clean_sudden"]
            if corr(fk, a) <= a0 - drop and sudden and corr(fk, pic[i0 + k + 1]) >= cfg["head_clean_steady"]:
                best = k if best is None else min(best, k)
                break
    if best:
        rec.start = round(frames[i0 + best][0], 3)
        rec.start_clock = format_clock(rec.start)
        rec.notes.append(f"開頭 {best} 格還是前一個畫面（主播溶接殘影），起點往後 {best} 格")


def check_tail(rec: Record, segs: list[Segment], tape: sources.Tape, cfg: dict) -> None:
    """Is the tape's tail frame (scan: file − tail safety) on ch04 where the start puts it? Sets rec.check.

    Not there: the start is off, the airing was cut short, or this is not the tape that aired."""
    if not cfg["tail_check"] or tape.tail is None or tape.tail_offset is None or rec.start is None:
        return
    exp = rec.start + tape.tail_offset
    w = cfg["tail_check_window"]
    try:
        with tempfile.TemporaryDirectory(prefix="autocut_") as td:
            frames = decode(segs, exp - w, exp + w, Path(td), cfg["ffmpeg"])
    except Exception:
        frames = []
    if not frames:
        rec.notes.append("片尾幀檢查：讀不到 ch04 畫面")
        return
    near = [(corr(f, tape.tail), t) for t, f in frames if abs(t - exp) <= cfg["tail_shift_max"]]
    good = [(s, t) for s, t in near if s >= cfg["tail_match_min"]]
    if good:
        s, t = min(good, key=lambda x: abs(x[1] - exp))
        rec.check = "對上"
        rec.notes.append(f"片尾幀對上（相似 {s:.2f}，偏 {t - exp:+.2f} 秒）")
        return
    s, t = max((corr(f, tape.tail), t) for t, f in frames)
    rec.check = "對不上"
    where = (f"最像的在 {t - exp:+.1f} 秒（{s:.2f}），起點可能偏了" if s >= cfg["tail_match_min"]
             else f"前後 {w:g} 秒都找不到（最像 {s:.2f}），可能被切短或起點錯")
    rec.notes.append(f"片尾幀對不上：{where}")


def credit_spans(rows: list[Row], segs: list[Segment], tops: list[str], length: float,
                 lo: float, hi: float, taken: list[tuple[float, float]], cfg: dict) -> list[tuple[float, float]]:
    """Where a story with no headline bar may have aired (12/10 專題：整段沒有標題條，只有片尾記者字卡).

    Every package ends on the reporter credit (「…台北報導」), cut to the studio right after it. A credit
    is this story's when, `length` before that cut, the picture also changes; the run between shows no
    other story's top-left title; and no story already cut sits there.
    """
    runs: list[list[float]] = []
    for r in rows:
        if lo <= r.t <= hi and "報導" in r.bar + r.bar2 + r.credit:
            if runs and r.t - runs[-1][-1] <= 4.0:
                runs[-1].append(r.t)
            else:
                runs.append([r.t])
    ffmpeg = cfg["ffmpeg"]
    out = []
    with tempfile.TemporaryDirectory(prefix="autocut_") as td:
        work = Path(td)
        for run in runs:
            last = run[-1]
            cuts = [first - cfg["end_before_change"]
                    for first, _, _ in change_runs(_changes(segs, last - 1.0, last + 3.5, work, ffmpeg), cfg)
                    if first >= last - 0.2]
            end = cuts[0] if cuts else last + 0.3
            start = end - length
            if start < lo or any(min(b, end) - max(a, start) > 5.0 for a, b in taken):
                continue
            near = [abs(l + cfg["start_after_change"] - start)
                    for _, l, _ in change_runs(_changes(segs, start - 4.0, start + 4.0, work, ffmpeg), cfg)]
            if not near or min(near) > cfg["credit_start_agree"]:
                continue
            inside = [r for r in rows if start + 3.0 <= r.t <= end - 3.0]
            foreign = [r for r in inside if len(r.top) >= 3 and not (tops and bar_score(tops, r.top) >= cfg["top_match_min"])]
            if not inside or len(foreign) > cfg["credit_foreign_top_max"] * len(inside):
                continue
            out.append((round(start, 3), round(end, 3)))
    return out


def draft_points(rec: Record, hint: float, cfg: dict, span: tuple[float, float] | None = None) -> None:
    """No cut points: cut a draft from where the airing most likely starts, for a person to fix (12/10).

    `span`: where the reporter credit says it aired (credit_spans). Else from the first bar seen (or the
    first start candidate), else from the write time; as long as the tape minus its tail (LIVE:
    draft_live_seconds). Never claims the segment: a real cut may still own it.
    """
    start = rec.guess if rec.guess is not None else hint
    length = (rec.tape_seconds - cfg["tail_seconds"][0]) if rec.tape_seconds > 0 else cfg["draft_live_seconds"]
    if span is not None:
        start, length = span[0], span[1] - span[0]
    if length < 3.0:
        return
    why = rec.reason
    rec.start, rec.end = round(start, 3), round(start + length, 3)
    rec.start_clock, rec.end_clock = format_clock(rec.start), format_clock(rec.end)
    rec.check, rec.reason = DRAFT, ""
    src = "片尾記者字卡" if span is not None else ("標題條" if rec.guess is not None else "寫入時間")
    rec.notes.append(f"草稿：自動找不到切點（{why}），從{src}推 {rec.start_clock[:8]} 起剪 {length:.0f} 秒，請在剪輯頁校正")


def cut_points(rec: Record, rows: list[Row], segs: list[Segment], texts: Texts, others: list[Texts],
               hint_a: float, hint_b: float, claimed: dict[int, str], cfg: dict,
               tape: sources.Tape | None = None, early: bool = False) -> None:
    """Fill rec.start/end, or rec.reason.

    When the 2B scan has the tape's first clean frame, the start is where ch04 shows it. Otherwise the
    airing is the run of this story's headline bar near the write time; inside it, a picture change out of
    the studio is the start when another picture change sits where the tape says the story ends.
    `early`: the first frame only, nothing else; the full run later does the rest.
    """
    if tape is not None and tape.head is not None and cfg["head_match"]:
        if cut_by_head(rec, rows, segs, tape, texts, hint_a, hint_b, claimed, cfg, early):
            return
    if early:
        return
    chains = [c for c in bar_chains(rows, texts, others, cfg)
              if hint_a <= c[0].t <= hint_b and c[-1].t - c[0].t >= cfg["chain_min"]]
    if not chains:
        any_hit = any(row_score(texts, r, cfg) >= cfg["match_min"] for r in rows)
        rec.reason = ("寫入時間附近的標題條和另一則寫入稿太像，分不出來" if any_hit
                      else "寫入時間附近的 ch04 畫面找不到這則的標題條")
        return
    chains.sort(key=lambda c: -(c[-1].t - c[0].t))
    if len(chains) > 1 and chains[1][-1].t - chains[1][0].t >= 0.6 * (chains[0][-1].t - chains[0][0].t):
        rec.reason = "寫入時間附近有兩段都是這則的標題條（重複播出），分不出來"
        return
    chain = chains[0]
    # the 天標 stays up longer than the bar, so the start range comes from the bar hits when there are any
    by_bar = [r for r in chain if r.text and bar_score(texts.bars, r.text) >= cfg["match_min"]]
    span = by_bar if len(by_bar) >= 2 else chain
    b0, b1 = span[0].t, span[-1].t
    rec.score = round(max(row_score(texts, r, cfg) for r in chain), 2)
    ffmpeg = cfg["ffmpeg"]
    # The bar may come up during the studio lead-in, so the start is a change out of a still shot
    # from a little before the first bar to lead_max after it.
    rec.guess = b0                                 # 切不出來時草稿從這裡剪（12/10）

    with tempfile.TemporaryDirectory(prefix="autocut_") as td:
        work = Path(td)

        def try_lead(lead: float, slack: float = 0.0):
            lo = b0 - cfg["start_before_bar"]
            s_hi = min(b0 + lead, b1 + slack)
            hi = s_hi + rec.tape_seconds + 3.0
            runs = change_runs(_changes(segs, lo - 2.0, hi, work, ffmpeg), cfg)
            starts = [(last + cfg["start_after_change"], quiet) for first, last, quiet in runs if lo <= last <= s_hi]
            if cfg["start_quiet_only"]:
                starts = [s for s in starts if s[1]]
            # the big screen behind the anchor changing is not a cut: the edges of the picture must change too
            starts = [(s, q) for s, q in starts if edge_change(rows, s, cfg) is None or edge_change(rows, s, cfg) >= cfg["edge_change_min"]]
            # a change inside the story before: its bar is still up just after
            starts = [(s, q) for s, q in starts if not others_bar_after(rows, s, texts, others, cfg)]
            full_ends = [first - cfg["end_before_change"] for first, last, quiet in runs]
            pairs = []
            for tail in cfg["tail_seconds"]:
                length = rec.tape_seconds - tail
                for s, quiet in starts:
                    want = s + length
                    near = [e for e in full_ends if abs(e - want) <= cfg["end_agree"]]
                    if not near:
                        near = [t - END_BEFORE_DISSOLVE for t, _ in
                                scene_peaks(segs, want - cfg["end_agree"] - 0.2, want + cfg["end_agree"] + 0.2,
                                            "crop=1920:96:0:867", cfg["bar_peak"], work, ffmpeg)
                                if abs(t - END_BEFORE_DISSOLVE - want) <= cfg["end_agree"]]
                    if near:
                        e = min(near, key=lambda e: abs(e - want))
                        pairs.append((tail, s, e, quiet))
                if pairs:
                    break                                  # the first tail that fits wins
            return starts, pairs

        starts, pairs = try_lead(cfg["lead_max"])
        if (not pairs or pairs[0][0] != cfg["tail_seconds"][0]) and cfg["bar_last_slack"] > 0:
            # 畫面每 1.5 秒取一格，最後看到標題條那格之後標題條可能還在（12/10 專海爾新品秀：先秀 12 秒標題才進帶，
            # 起點晚最後一格 0.25 秒被排除，改用尾端 0 秒湊成早 14 秒）。只在原本切不出或要退到備用尾端時才放寬，
            # 而且放寬後要用正常尾端對上才採用：原本切得好的不受影響
            slack_starts, slack_pairs = try_lead(cfg["lead_max"], cfg["bar_last_slack"])
            if slack_pairs and slack_pairs[0][0] == cfg["tail_seconds"][0]:
                starts, pairs = slack_starts, slack_pairs
        wide = False
        if not pairs and cfg["draft_lead_max"] > cfg["lead_max"]:
            # 主播導言很長（「主播嚴選」講 90 秒才進帶，12/10 北捷送樂高）：放寬再找一次，找到的當草稿
            wide_starts, wide_pairs = try_lead(cfg["draft_lead_max"])
            if wide_pairs:
                starts, pairs, wide = wide_starts, wide_pairs, True
    if starts:
        rec.guess = starts[0][0]
    if not starts:
        rec.reason = f"標題條在 {format_clock(b0)[:8]} 出現，附近沒有從棚內鏡頭切出去的畫面"
        return
    if not pairs:
        rec.reason = (f"標題條在 {format_clock(b0)[:8]} 出現，但起點候選 {len(starts)} 個都找不到"
                      f"相隔帶長（{rec.tape_seconds:.1f}−安全秒）的結尾切換")
        return
    distinct = sorted({round(p[1], 1) for p in pairs})
    if distinct[-1] - distinct[0] > cfg["start_agree"] and cfg["rise_check"]:
        risen = [p for p in pairs if title_rises(rows, p[1], cfg)]
        if risen:
            # the story starts where its title first comes up; later rises are cuts inside the story
            first = min(p[1] for p in risen)
            pairs = [p for p in risen if p[1] - first <= cfg["start_agree"]]
            rec.notes.append(f"{len(distinct)} 組切換對得上帶長，用最早出現天標/地點標的那組")
            distinct = sorted({round(p[1], 1) for p in pairs})
    if distinct[-1] - distinct[0] > cfg["start_agree"]:
        rec.reason = "有好幾組畫面切換都對得上帶長：" + "、".join(format_clock(x)[:10] for x in distinct[:4])
        return
    tail, start, pic_end, quiet = min(pairs, key=lambda p: (not p[3], p[1]))
    end = start + rec.tape_seconds - tail if cfg["end_from"] == "tape" else pic_end
    rec.picture_end = round(pic_end, 3)
    if tail != cfg["tail_seconds"][0]:
        rec.notes.append(f"帶子尾端安全秒用 {tail:g} 秒才對得上")
    if not quiet:
        rec.notes.append("起點前的畫面不是靜止的棚內鏡頭")
    if wide:
        rec.notes.append(f"主播導言超過 {cfg['lead_max']:g} 秒，放寬到 {cfg['draft_lead_max']:g} 秒才找到起點")
        rec.check = DRAFT                  # 片尾幀對上才算數（process_day）
    inside = sum(start - cfg["lead_max"] <= r.t <= end + 2 for r in chain) / len(chain)
    key = round(start)
    if inside < 0.8:
        rec.reason = "標題條大多在剪輯範圍外，可能對錯段落"
    elif not cfg["length_min"] <= end - start <= cfg["length_max"]:
        rec.reason = f"長度 {end - start:.0f} 秒不在合理範圍"
    elif key in claimed:
        rec.reason = f"這一段已經給了 {claimed[key]}"
    else:
        rec.start, rec.end, rec.tail = round(start, 3), round(end, 3), tail
        rec.start_clock, rec.end_clock = format_clock(start), format_clock(end)
        rec.package_t0 = key
        claimed[key] = rec.slug


WEATHER_RE = re.compile(r"\d+\D{0,2}/\D{0,2}\d+")   # the rotating temperature box in the bar row: "21。/33。台中市"


def _other_row(r: Row, texts: Texts, cfg: dict) -> bool:
    """This keyframe's bar is clearly some other story's (not this one's, not the temperature box)."""
    t = WEATHER_RE.sub("", r.text)       # the temperature box may be read along with the bar
    cjk = sum("一" <= c <= "鿿" for c in t)
    return (len(t) >= cfg["others_min_chars"] and cjk >= 0.6 * len(t)
            and row_score(texts, r, cfg) < cfg["match_min"])   # mostly Chinese: not a misread of a moving graphic


def cut_bs(rec: Record, rows: list[Row], segs: list[Segment], texts: Texts, hint_a: float, hint_b: float,
           cfg: dict) -> None:
    """專題 BS／SOBS（12/11 使用者）：上一則結束回棚主播就開始講，中間可能帶一點這則的畫面，講完接著講下一則。
    剪整段含主播：上一則結束後的第一個切換 → 下一則標題條出現前的最後一個切換。

    標題條常讀不清楚（12/11 專饗賓法說會 15:20:16–15:21:12 只有 15:20:25 一格讀到），所以只要有一格讀到就算；
    上一則的結尾＝讀到這則之前最後一格「別則標題條（連 3 格）」或「…報導」字卡，下一則＝之後第一格別則標題條、
    或標題條消失（片頭、預告）。"""
    hits = [r for r in rows if hint_a <= r.t <= hint_b and row_score(texts, r, cfg) >= cfg["match_min"]]
    if not hits:
        rec.reason = "寫入時間附近的 ch04 畫面找不到這則的標題條"
        return
    # 別則：別的標題條連 3 格都一樣。SOBS 的 SO 段字幕也在標題條位置、每 1–2 格就換（12/11 專台南開江紀
    # 10:50:58–10:51:24），不算
    other = set()
    for i in range(len(rows) - 2):
        w = rows[i:i + 3]
        if all(_other_row(q, texts, cfg) for q in w) and \
                all(SequenceMatcher(None, w[0].text, q.text).ratio() >= 0.6 for q in w[1:]):
            other.add(w[0].t)
    mid = (hint_a + hint_b) / 2
    first = last = min(hits, key=lambda r: abs(r.t - mid))
    for r in sorted(hits, key=lambda r: r.t):            # 同一段（中間沒有別則）的都算進來
        if r.t < first.t and not any(r.t < t < first.t for t in other):
            first = r
        if r.t > last.t and not any(last.t < t < r.t for t in other):
            last = r
    rec.guess = first.t
    rec.score = round(max(row_score(texts, r, cfg) for r in hits), 2)
    prev = [r for r in rows if first.t - cfg["bs_search"] <= r.t < first.t
            and (r.t in other or "報導" in r.bar + r.bar2 + r.credit)]
    # 下一則：別則標題條，或標題條連兩格不見（片頭／預告／廣告，12/11 專饗賓 15:21:10 進「NEXT ON」）
    after = [r for r in rows if last.t < r.t <= last.t + cfg["bs_search"]]
    nxt = [r for i, r in enumerate(after) if r.t in other
           or (not r.has_bar and i + 1 < len(after) and not after[i + 1].has_bar)]
    if not prev or not nxt:
        rec.reason = f"專題 BS：前後 {cfg['bs_search']:.0f} 秒內找不到{'上一則的結尾' if not prev else '下一則的標題條'}"
        return
    with tempfile.TemporaryDirectory(prefix="autocut_") as td:
        work = Path(td)
        lo = prev[-1].t
        cuts = _transitions(segs, lo, first.t + 0.1, work, cfg)
        start = cuts[0][1] + 1 / 29.97 if cuts else lo + 1.5
        hi = nxt[0].t
        before = max([r.t for r in rows if last.t <= r.t < hi] + [last.t])
        cuts = _transitions(segs, before, hi + 0.1, work, cfg)
        end = cuts[-1][0] - 1 / 29.97 if cuts else before
    if end - start < cfg["bs_min"]:
        rec.reason = f"專題 BS：算出來只有 {end - start:.0f} 秒"
        return
    rec.start, rec.end = round(start, 3), round(end, 3)
    rec.start_clock, rec.end_clock = format_clock(rec.start), format_clock(rec.end)
    rec.notes.append(f"上一則結尾 {format_clock(lo)[:8]} 後切回棚 → 下一則標題條 {format_clock(hi)[:8]} 前，"
                     f"{end - start:.0f} 秒" + ("" if cuts else "（結尾找不到切換，用最後一格）"))


def _transitions(segs: list[Segment], lo: float, hi: float, work: Path, cfg: dict) -> list[tuple[float, float, float]]:
    """Cuts and short dissolves/wipes in [lo, hi], every frame: (first new frame, last changing frame, peak).

    A burst of a few frames that change a lot; a camera moving changes as much but for many frames on end."""
    if hi - lo < 0.1:
        return []
    frames = decode(segs, lo, hi, work, cfg["ffmpeg"])
    diffs = [(t1, sum(abs(x - y) for x, y in zip(f0[:32 * 14], f1[:32 * 14])) / (32 * 14))   # above the bar row
             for (_, f0), (t1, f1) in zip(frames, frames[1:])]
    out, i = [], 0
    while i < len(diffs):
        if diffs[i][1] < cfg["live_move"]:
            i += 1
            continue
        j = i
        while j + 1 < len(diffs) and diffs[j + 1][1] >= cfg["live_move"]:
            j += 1
        run = diffs[i:j + 1]
        if len(run) <= cfg["live_cut_frames"] and max(d for _, d in run) >= cfg["live_cut_min"]:
            out.append((run[0][0], run[-1][0], max(d for _, d in run)))
        i = j + 1
    return out


def cut_live(rec: Record, rows: list[Row], segs: list[Segment], texts: Texts, others: list[Texts],
             hint_a: float, hint_b: float, claimed: dict[int, str], cfg: dict, early: bool = False) -> None:
    """A live link (LIVE / 4G): no tape, so the story is its bars on screen. It may show several bars in turn
    and pictures without one (inserts, the temperature box), so runs a little apart are one airing.

    Start: the cut into the story (anchor alone or in a two-box with the reporter); with live_start "full",
    the cut to the reporter full screen, where the reporter's credit line (記者…) first shows. End: the
    cut to what follows, before the first keyframe showing another story's bar.
    (12/05-06 hand-made clips: the end always the cut to the next story; the start 2 of 4 at the two-box,
    2 of 4 at the full screen.)"""
    chains = [c for c in bar_chains(rows, texts, others, cfg)
              if hint_a <= c[0].t <= hint_b and c[-1].t - c[0].t >= cfg["chain_min"]]
    if not chains:
        any_hit = any(row_score(texts, r, cfg) >= cfg["match_min"] for r in rows)
        rec.reason = ("寫入時間附近的標題條和另一則寫入稿太像，分不出來" if any_hit
                      else "寫入時間附近的 ch04 畫面找不到這則的標題條")
        return
    chains.sort(key=lambda c: -(c[-1].t - c[0].t))
    if len(chains) > 1 and chains[1][-1].t - chains[1][0].t >= 0.6 * (chains[0][-1].t - chains[0][0].t):
        rec.reason = "寫入時間附近有兩段都是這則的標題條（重複播出），分不出來"
        return
    chain = chains[0]
    first, last = chain[0], chain[-1]
    rec.guess = first.t                            # 切不出來時草稿從這裡剪（12/10）
    rec.score = round(max(row_score(texts, r, cfg) for r in chain), 2)
    with tempfile.TemporaryDirectory(prefix="autocut_") as td:
        work = Path(td)
        # start: the cut into the story, after the last keyframe still showing the story before
        before = [r for r in rows if first.t - cfg["live_lead_search"] <= r.t < first.t and _other_row(r, texts, cfg)]
        lo = before[-1].t if before else first.t - cfg["live_lead_search"]
        cuts = _transitions(segs, lo, first.t + 0.1, work, cfg)
        cut = cuts[-1] if cuts else None
        start = cut[1] + 1 / 29.97 if cut else first.t
        if cut is None:
            rec.notes.append("找不到切進這則的畫面切換，起點用標題條第一次出現")
        if cfg["live_start"] == "full":
            # Skip the anchor's lead-in. Field lives: the reporter's credit (記者…) coming up marks the full screen.
            # Weather / push news (credit off the read area): in the two-box the credit row reads "BR…" (12/04-07),
            # the full screen is the first cut after the last such keyframe.
            new, why = None, ""
            cred = next((r for r in rows if start <= r.t <= start + 60.0
                         and any(w in r.credit for w in cfg["live_credit_words"])), None)
            if cred is not None:
                cuts = _transitions(segs, max(start + 1.0, cred.t - 4.6), cred.t + 0.1, work, cfg) if cred.t - start > 3.0 else []
                new = cuts[-1][1] + 1 / 29.97 if cuts else start
                why = f"記者署名在 {format_clock(cred.t)[:8]} 出現"
            else:
                o = [r.t for r in rows if first.t < r.t and _other_row(r, texts, cfg)]
                lim = min([first.t + 60.0] + o)
                lead = [r for r in rows if first.t - 40.0 <= r.t <= lim and (r.credit.startswith("BR") or r.dual)]
                lead = [r for r in lead if not any(r.t < q < first.t for q in o)]
                if lead:
                    cuts = _transitions(segs, lead[-1].t, lead[-1].t + 4.0, work, cfg)
                    if cuts:
                        new = cuts[0][1] + 1 / 29.97
                        why = f"雙框到 {format_clock(lead[-1].t)[:8]}"
                else:
                    # neither read: the two-box is still there (a 12/05 weather report), the first cut after it opens
                    cuts = _transitions(segs, start + 2.0, start + 30.0, work, cfg)
                    if cuts:
                        new = cuts[0][1] + 1 / 29.97
                        why = "沒讀到雙框或署名，用開頭後第一個轉場，請留意"
            if new is None:
                rec.reason = "開頭 60 秒內看不到雙框導言結束或記者署名，分不出導言和正文"
                return
            if new != start:
                rec.notes.append(f"跳過主播導言（{why}），從 {format_clock(new)[:8]} 開始")
            start = new
        # end: the cut before the first keyframe showing another story's bar (or the studio) after the last bar
        # (another story's bar, or the bar row and credit both empty: a bumper or the studio)
        # "no headline" only when no yellow bar is seen either: a yellow bar the OCR could not read is still this
        # story (a 12/08 weather report: 3 of its bars read as "1B、埶", ended 10 s early); the anchor's shot after it
        # shows only the temperature box and a place name
        after = [r for r in rows if last.t < r.t <= last.t + cfg["live_tail_search"]
                 and (_other_row(r, texts, cfg)
                      or (not r.has_bar and not r.credit and row_score(texts, r, cfg) < cfg["match_min"]
                          and all(len(WEATHER_RE.sub("", s)) < cfg["others_min_chars"] for s in (r.bar, r.bar2))))]
        hi = after[0].t if after else last.t + 3.0
        if early:
            # 只錄到一部分：要看到別則的標題條，而且之後錄了 live_early_confirm 秒都沒再出現這則，才算播完。
            # 沒到就照舊等（清掉原因，process_day 記成等待中）
            nxt = next((r for r in after if _other_row(r, texts, cfg)), None)
            if (nxt is None or rows[-1].t < nxt.t + cfg["live_early_confirm"]
                    or any(row_score(texts, r, cfg) >= cfg["match_min"] for r in rows if r.t > nxt.t)):
                rec.reason = ""
                return
        # the last cut before the next story's bar: cuts inside the live (box to full screen) come earlier
        # (12/04 外牆落險砸: the reporter's box going full screen at 58.4, the next story at 01.9)
        # the bar may stay up a moment after the picture has cut away (a 12/04 weather report: 1.5 s), so from a
        # keyframe before the last bar; a real cut changes the whole picture, a hand or camera moving less
        cuts = _transitions(segs, last.t - 1.6, hi + 0.1, work, cfg)
    big = [c for c in cuts if c[2] >= cfg["live_cut_big"]]
    cut = (big or cuts)[-1] if cuts else None
    end = cut[0] if cut else last.t + 1.0
    if cut is None:
        rec.notes.append("找不到切出這則的畫面切換，終點用標題條最後一次出現")
    rec.notes.append(f"連線：標題條 {format_clock(first.t)[:8]}–{format_clock(last.t)[:8]}")
    key = round(start)
    if not cfg["live_min"] <= end - start <= cfg["live_max"]:
        rec.reason = f"長度 {end - start:.0f} 秒不在合理範圍"
    elif key in claimed:
        rec.reason = f"這一段已經給了 {claimed[key]}"
    else:
        rec.start, rec.end, rec.tail = round(start, 3), round(end, 3), 0.0
        rec.start_clock, rec.end_clock = format_clock(start), format_clock(end)
        rec.package_t0 = key
        claimed[key] = rec.slug


def cut_points_by_tag(rec: Record, rows: list[Row], segs: list[Segment], bars: list[str], others: list[list[str]],
                      hint_a: float, hint_b: float, claimed: dict[int, str], cfg: dict) -> None:
    """First version (blue location tag runs). Kept for comparison only."""
    pk = packages(rows)
    scored = sorted(((set_score(bars, p.bars), n) for n, p in enumerate(pk) if hint_a <= p.t0 <= hint_b), reverse=True)
    if not scored or scored[0][0] < cfg["match_min"]:
        rec.reason = "寫入時間附近的畫面標題條找不到這則"
        rec.score = scored[0][0] if scored else 0.0
        return
    best, n = scored[0]
    rec.score = round(best, 2)
    if len(scored) > 1 and scored[1][0] >= best - cfg["match_margin"]:
        rec.reason = "寫入時間附近有兩段都像這則，分不出來"
        return
    for ob in others:
        if set_score(ob, pk[n].bars) >= best - cfg["match_margin"]:
            rec.reason = "這一段同樣符合另一則寫入稿的標題條，分不出來"
            return
    p = pk[n]
    key = round(p.t0)
    if key in claimed:
        rec.reason = f"這一段已經給了 {claimed[key]}"
        return
    ffmpeg = cfg["ffmpeg"]
    with tempfile.TemporaryDirectory(prefix="autocut_") as td:
        work = Path(td)
        changes = _changes(segs, p.t0 - 75.0, p.t0 + 1.2, work, ffmpeg)
        start, why = package_start(changes, p.t0, cfg)
        peaks = scene_peaks(segs, p.t1, p.t1 + 4.0, "crop=1920:96:0:867", END_PEAK, work, ffmpeg)
    pic_end = peaks[0][0] - END_BEFORE_DISSOLVE if peaks else None
    rec.picture_end = round(pic_end, 3) if pic_end is not None else None
    end = tail = None
    if start is not None:
        for t in cfg["tail_seconds"]:
            e = start + rec.tape_seconds - t
            if pic_end is not None and abs(e - pic_end) <= cfg["end_agree"]:
                end, tail = e, t
                break
        if end is None and pic_end is None and cfg["end_without_picture"]:
            e = start + rec.tape_seconds - cfg["tail_seconds"][0]
            lo, hi = cfg["end_without_picture_range"]
            if p.t1 + lo <= e <= p.t1 + hi:
                end, tail = e, cfg["tail_seconds"][0]
                rec.notes.append("畫面找不到結尾轉場，終點只用帶長")
        if end is None:
            rec.reason = ("帶長推算的終點和畫面結尾對不上（差 " +
                          f"{start + rec.tape_seconds - cfg['tail_seconds'][0] - pic_end:+.1f} 秒）" if pic_end is not None
                          else "畫面找不到結尾轉場")
    elif pic_end is not None and cfg["start_from_end"]:
        for t in cfg["tail_seconds"]:
            s = start_from_end(changes, pic_end, rec.tape_seconds - t, cfg)
            if s is not None and s <= p.t0 + 0.7:
                start, end, tail = s, pic_end, t
                rec.notes.append(f"起點規則不成立（{why}），改用 畫面結尾−帶長 對到轉場")
                break
        if start is None:
            rec.reason = why + "；用畫面結尾−帶長也對不到轉場"
    else:
        rec.reason = why + ("" if pic_end is not None else "；畫面也找不到結尾轉場")
    if end is None or start is None:
        return
    length = end - start
    if tag_break(rows, start, end):
        rec.reason = "地名標籤在中間斷過，可能是兩則報導接在一起"
    elif not cfg["length_min"] <= length <= cfg["length_max"]:
        rec.reason = f"長度 {length:.0f} 秒不在合理範圍"
    else:
        rec.start, rec.end, rec.tail = round(start, 3), round(end, 3), tail
        rec.start_clock, rec.end_clock = format_clock(start), format_clock(end)
        rec.package_t0 = key
        claimed[key] = rec.slug


# ---------------------------------------------------------------- one day

def show_start(show: str) -> float | None:
    """"0700" → 25200 (seconds from the day's midnight; "2400" = 86400). Not a show folder: None."""
    if not (len(show) == 4 and show.isdigit()):
        return None
    return int(show[:2]) * 3600 + int(show[2:]) * 60


def _clock_to_dt(day: date, clock: str) -> datetime | None:
    """Broadcast-day clock string ('HH:MM:SS', HH may be >= 24) -> datetime."""
    m = re.match(r"^(\d{1,2}):(\d{2}):(\d{2})", str(clock or "").strip())
    if not m:
        return None
    return datetime.combine(day, datetime.min.time()) + timedelta(
        hours=int(m[1]), minutes=int(m[2]), seconds=int(m[3])
    )


def _has_newer_tape(tp: sources.Tape | None, prev_rec: Record, day: date) -> bool:
    """True when `tp` is a real 2B tape that is newer or a different length/file than what `prev_rec` used."""
    if tp is None or not tp.file:
        return False
    if prev_rec.tape_file and tp.file != prev_rec.tape_file:
        return True
    if prev_rec.tape_seconds > 0 and abs(tp.seconds - prev_rec.tape_seconds) >= 1.0:
        return True
    tp_mod = f"{tp.modified:%Y-%m-%d %H:%M:%S}"
    if prev_rec.tape_modified:
        return tp_mod > prev_rec.tape_modified
    prev_dt = _clock_to_dt(day, prev_rec.written)
    return prev_dt is not None and tp.modified > prev_dt + timedelta(seconds=30)


def _same_show_refresh_reason(
    ev: sources.WriteEvent,
    prev_rec: Record,
    tp: sources.Tape | None,
    refreshes: dict[str, list[datetime]],
    day: date,
) -> str:
    """Why a second write of the same slug in the same show is a real 抓新 (empty = treat as re-paste)."""
    if prev_rec.status == SKIP or day_clock(ev.when, day) <= prev_rec.written:
        return ""
    prev_dt = _clock_to_dt(day, prev_rec.written)
    reasons: list[str] = []
    if ev.refresh or sources.has_refresh_near(refreshes, ev.slug, ev.when, after=prev_dt):
        reasons.append("文稿標記抓新")
    if _has_newer_tape(tp, prev_rec, day):
        reasons.append(f"2B 新帶 {tp.seconds:.1f} 秒")
    return "同節次抓新（" + "、".join(reasons) + "）" if reasons else ""


def _invalidate_stale_review(root: Path, day: date, rec_key: str) -> bool:
    """Remove any stale review verdict for `rec_key` after a same-show 抓新 replaces the clip,
    so promote_confirmed / deliver.run never auto-publish an unreviewed or failed refreshed clip."""
    folder = root / "review" / f"{day:%Y%m%d}"
    if not folder.is_dir():
        return False
    removed = False
    for p in folder.glob("*.json"):
        try:
            o = json.loads(p.read_text(encoding="utf-8-sig"))
        except (OSError, ValueError):
            continue
        if o.get("slug") == rec_key:
            try:
                p.unlink()
                removed = True
            except OSError:
                pass
    return removed


def _archive_old_clip(root: Path, day: date, old_path: Path) -> Path | None:
    """Move an existing clip into `<root>/<MMDD>/舊版/` before overwriting it."""
    if not old_path.exists():
        return None
    keep = root / f"{day:%m%d}" / "舊版"
    keep.mkdir(parents=True, exist_ok=True)
    stamp = f"{datetime.now():%H%M%S}"
    dest = keep / f"{old_path.stem}_{stamp}{old_path.suffix}"
    n = 1
    while dest.exists():
        dest = keep / f"{old_path.stem}_{stamp}_{n}{old_path.suffix}"
        n += 1
    os.replace(old_path, dest)
    return dest


def day_clock(when: datetime, day: date) -> str:
    """"HH:MM:SS" counted from `day`'s midnight: the small hours of the next day are 24:00–25:59."""
    s = int((when - datetime.combine(day, datetime.min.time())).total_seconds())
    return f"{s // 3600:02d}:{s % 3600 // 60:02d}:{s % 60:02d}" if s >= 0 else f"{when:%H:%M:%S}"


def load_rundowns(day: date) -> dict[date, dict[str, list[RundownStory]]]:
    out = {}
    for d in (day - timedelta(days=1), day):
        path = RUNDOWN_DIR / f"{d:%Y%m%d}.json"
        if path.exists():
            out[d] = load_json(path)
    return out


def load_tops(day: date, root: Path, refresh_minutes: float, log, url: str = "") -> dict[str, list[str]]:
    """slug -> 天標 lines, from the rundown XML of the day and the day before (the script tool's JSON has none)."""
    import urllib.request
    import xml.etree.ElementTree as ET
    from .rundown import parse_script
    out: dict[str, list[str]] = {}
    for d in (day - timedelta(days=1), day):
        path = root / "rundown_xml" / f"{d:%Y%m%d}RunDown.xml"
        stale = bool(url) and (not path.exists() or (d >= date.today() - timedelta(days=1) and
                 time.time() - path.stat().st_mtime > refresh_minutes * 60))
        if stale:
            try:
                path.parent.mkdir(parents=True, exist_ok=True)
                with urllib.request.urlopen(url.format(d=f"{d:%Y%m%d}"), timeout=60) as r:
                    data = r.read()
                path.write_bytes(data)
            except Exception as e:
                log(f"rundown XML {d} 讀取失敗：{e}")
        if not path.exists():
            continue
        try:
            root_el = ET.parse(path).getroot()
        except ET.ParseError as e:
            log(f"rundown XML {d} 格式錯誤：{e}")
            continue
        for rd in root_el.findall("RUNDOWN"):
            for n in rd.findall("NEWS"):
                slug = (n.findtext("TITLE") or "").strip()
                tops = parse_script((n.findtext("CONTENT") or "").splitlines())["tops"]
                if slug and tops:
                    out.setdefault(slug, [])
                    out[slug] += [t for t in tops if t not in out[slug]]
    return out


def find_story(rundowns, slug: str, day: date, hint: float) -> tuple[RundownStory | None, list[str]]:
    for d, shows in sorted(rundowns.items(), reverse=True):
        h = hint + (day - d).days * 86400
        r, notes = pick_version(shows, slug, h)
        if r is not None:
            return r, notes
    return None, ["rundown 找不到這個 slug"]


def slug_core(slug: str) -> str:
    """`拆除牆倒困1800` and `拆除牆倒困1700` are the same story in two shows."""
    return re.sub(r"\d{2,4}$", "", re.sub(r"^\([^)]*\)", "", slug)).strip()


def state_path(root: Path, day: date) -> Path:
    return root / "state" / f"{day:%Y%m%d}.json"


def load_state(root: Path, day: date) -> dict[str, dict]:
    p = state_path(root, day)
    return json.loads(p.read_text(encoding="utf-8")) if p.exists() else {}


def save_state(root: Path, day: date, recs: dict[str, Record]) -> None:
    write_json(state_path(root, day), {k: asdict(v) for k, v in recs.items()})   # the script tool reads it too


def process_day(day: date, cfg: dict, index: Index, log, now: datetime, redo: bool = False,
                only: set[str] | None = None, since: str = "", until: str = "") -> dict[str, Record]:
    """`only`: judge just these slugs, for testing; nothing is saved then.
    `since` ("HH:MM"): writes before it are left out altogether (the sync run starts at a set time)."""
    root = Path(cfg["output_root"])
    old = load_state(root, day)
    # every record already in the state file: a run that starts later (since) must not drop the earlier ones
    # (12/09: restarting the watch at 20:19 with since 20:09 left only the stories written after 20:09;
    # the cut page lost the rest and hand re-cuts were cut again automatically)
    on_file = dict(old)
    if redo:                                   # judge again, but never undo a clip cut by hand
        old = {k: v for k, v in old.items() if v.get("check") == HUMAN}
    # yesterday's writes, from the tool's own log (the cutter's state of yesterday may not exist)
    prev = {ev.slug: {"written": f"{ev.when:%H:%M:%S}"}
            for ev in reversed(sources.write_events(day - timedelta(days=1)))}
    for s in sources.renewed(day):         # same slug as yesterday but the tool found it a new story
        prev.pop(s, None)
    recs: dict[str, Record] = {}
    events = sources.write_events(day) + sources.extra_writes(day, root)
    # 播出日的鐘點：隔天凌晨記成 24:xx（24 節 00:02 寫入的稿＝"24:02"），才比得過 since／until
    if since:
        events = [ev for ev in events if _event_in_since(ev, day, since)]
    if until:
        events = [ev for ev in events if day_clock(ev.when, day)[:5] < until]
    rundowns = load_rundowns(day)
    # 含 day + 1：24 節跨午夜播出的帶子在 2B 掃描會記在隔天日曆日的 txt。
    tapes = sources.load_tapes([day - timedelta(days=1), day, day + timedelta(days=1)], cfg["tape_dir"])
    segs = day_segments(day, cfg["recording_root"])
    midnight = datetime.combine(day, datetime.min.time())
    styles = {s.lower() for s in cfg["sot_styles"]}
    live_styles = {s.lower() for s in cfg["live_styles"]}

    # first pass: who is a candidate, and the window to look in
    plan = []
    bs_slugs: set[str] = set()     # 專題 BS：照 LIVE 用標題條剪整段、不跳主播導言
    tops = load_tops(day, root, cfg["xml_refresh_minutes"], log, cfg["rundown_url"])
    airs = sources.aired(day)
    written_bars: list[tuple[float, str, Texts]] = []   # every written story, for telling stories apart
    for ev in events:
        h, _, _ = _resolve_search_hint(ev, airs, midnight, cfg)
        r, _ = find_story(rundowns, ev.slug, day, h)
        if r is not None:
            written_bars.append((h, ev.slug, Texts(story_bars(r), tops.get(ev.slug, []))))
    xlist = sources.prelisted(day)
    found = sources.stories(day)
    noted = sources.blocked_by_note(day, found)
    secs = sources.sections(day)
    refreshes = sources.refresh_signals(day)
    last_key: dict[str, str] = {}                  # slug → 這個 slug 最近一次播出的紀錄鍵
    quiet: dict[int, float] = {}                   # id(rec) → 寫入前文稿工具停擺的開始（當天秒數）
    replace_old: dict[str, str] = {}               # key → 同節次抓新要取代並歸檔進 舊版 的舊成品路徑
    prev_done: dict[str, dict] = {}                # key → 同節次抓新前的舊 DONE 狀態（若新版失敗可安全還原）
    for ev in events:
        retry = False
        refresh_note = ""
        ev_clock = day_clock(ev.when, day)
        key = ev.slug
        if ev.slug in last_key:
            p = recs[last_key[ev.slug]]
            sec = sources.section_at(secs, ev.when)
            if p.status == NOCLIP and p.reason.startswith(NOT_SEEN) and ev_clock > p.written:
                # 第一次寫入時畫面上根本沒這則（沒播的備用稿），後來又寫一次＝真的播了，改看這次（12/10 興宇遭掏空
                # 21:58 寫入沒播、00:13 在 24 節播出又寫一次，以前被當重播跳過）
                key = last_key[ev.slug]
                del recs[key]
                retry = True
            elif cfg["cut_reairs"] and sec and p.show and sec != p.show and p.status != SKIP:
                # 文稿怎貼怎剪（12/11 使用者）：文稿工具在別節又寫一次（抓新）＝又播了一次，另剪一支，
                # 鍵是「slug｜節次」（12/11 表舅外甥毆 1800 播、2000 抓新）。
                key = f"{ev.slug}｜{sec}"
                if key in recs:
                    p2 = recs[key]
                    tp_now = sources.tape_for(tapes, ev.slug, ev.when)
                    why = _same_show_refresh_reason(ev, p2, tp_now, refreshes, day)
                    if not why:
                        continue
                    saved = old.get(key)
                    if saved and str(saved.get("written", "")) >= ev_clock and saved.get("status") in (DONE, SKIP, NOCLIP) \
                            and not (saved.get("status") == NOCLIP and redo):
                        recs[key] = Record(**saved)
                        continue
                    if p2.status == DONE:
                        prev_done[key] = asdict(p2)
                    if p2.output:
                        replace_old[key] = p2.output
                    elif saved and saved.get("replace_old"):
                        replace_old[key] = str(saved["replace_old"])
                    elif saved and saved.get("output"):
                        replace_old[key] = str(saved["output"])
                    refresh_note = f"{why}，重剪覆蓋舊版（原 {p2.written[:8]}）"
                    del recs[key]
                    retry = True
            else:
                # 同一節次再次寫入（含併節，例 1900 併入 1800）：有抓新標記或 2B 出現新帶時重剪覆蓋舊片（0.4.27），
                # 否則仍當成重貼跳過。
                tp_now = sources.tape_for(tapes, ev.slug, ev.when)
                why = _same_show_refresh_reason(ev, p, tp_now, refreshes, day)
                if not why:
                    continue
                key = last_key[ev.slug]
                saved = old.get(key)
                if saved and str(saved.get("written", "")) >= ev_clock and saved.get("status") in (DONE, SKIP, NOCLIP) \
                        and not (saved.get("status") == NOCLIP and redo):
                    recs[key] = Record(**saved)
                    continue
                if p.status == DONE:
                    prev_done[key] = asdict(p)
                if p.output:
                    replace_old[key] = p.output
                elif saved and saved.get("replace_old"):
                    replace_old[key] = str(saved["replace_old"])
                elif saved and saved.get("output"):
                    replace_old[key] = str(saved["output"])
                refresh_note = f"{why}，重剪覆蓋舊版（原 {p.written[:8]}）"
                del recs[key]
                retry = True
        elif cfg["cut_reairs"]:
            # 監看從 since 開始補：較早那次寫入不在 events 裡，看存檔（12/11 表舅外甥毆 1800 已剪、20:10 在 2000 抓新）
            q, sec = old.get(ev.slug), sources.section_at(secs, ev.when)
            if q and q.get("show") and sec and q["show"] != sec and q.get("status") != SKIP \
                    and str(q.get("written", "")) < ev_clock \
                    and not (q.get("status") == NOCLIP and str(q.get("reason", "")).startswith(NOT_SEEN)):
                key = f"{ev.slug}｜{sec}"
        if only and ev.slug not in only:
            continue
        o = None if retry else old.get(key)
        # 存檔已推進到較晚的同節次抓新版本：跳過這個較早的舊寫入事件，避免重跑舊版（0.4.27）
        if o and str(o.get("written", "")) > ev_clock:
            continue
        if o and o.get("status") == WAIT and o.get("replace_old") and key not in replace_old:
            # 上一輪同節次抓新還在等 ch04 錄完：接續保留要取代歸檔的舊片路徑。
            replace_old[key] = str(o["replace_old"])
        if o and o.get("status") == DONE and ev_clock > str(o.get("written", "")):
            prev_r = Record(**o)
            tp_now = sources.tape_for(tapes, ev.slug, ev.when)
            why = _same_show_refresh_reason(ev, prev_r, tp_now, refreshes, day)
            if why:
                prev_done[key] = dict(o)
                if prev_r.output:
                    replace_old[key] = prev_r.output
                refresh_note = f"{why}，重剪覆蓋舊版（原 {prev_r.written[:8]}）"
                o = None
        last_key[ev.slug] = key
        if o and o["status"] == NOCLIP and str(o.get("reason", "")).startswith(NOT_SEEN) and o.get("written", "") < ev_clock:
            o = None                                  # 存檔裡是較早那次沒播的寫入：這次是後來的寫入，重新判斷
        if o and o["status"] == SKIP and str(o.get("reason", "")).startswith("類型「"):
            o = None                                  # 類型規則會改（12/11 專字頭一律剪）：每輪重看，很快
        if o and o["status"] in (DONE, SKIP, NOCLIP) and not (o["status"] == NOCLIP and redo):
            recs[key] = Record(**o)
            continue
        rec = Record(ev.slug, ev_clock, ev.manual, updated=f"{now:%Y-%m-%d %H:%M:%S}",
                     replace_old=replace_old.get(key, ""))
        if refresh_note:
            rec.notes.append(refresh_note)
        recs[key] = rec
        if ev.quiet_since is not None and ev.aired is None:
            quiet[id(rec)] = (ev.quiet_since - midnight).total_seconds()
        if ev.slug in xlist:
            rec.status, rec.reason = SKIP, "預列清單的 (X) 稿（不上網）"
            continue
        if ev.slug in noted:
            rec.status, rec.reason = SKIP, "不上網：" + noted[ev.slug]
            continue
        if ev.slug in prev:
            if not cfg["prev_day_draft"]:
                rec.status, rec.reason = SKIP, f"前一天 {prev[ev.slug]['written'][:5]} 已寫入過（重播）"
                continue
            # 前一天寫過、今天文稿工具又寫（抓新）：每天會有不少，全出片太多（12/11 使用者）。照樣找起訖，
            # 只給草稿不出片；剪輯頁看過抓得準按「對」，下一輪才出片
            rec.hold = True
            rec.notes.append(f"前一天 {prev[ev.slug]['written'][:5]} 寫過、今天又抓新：只給草稿不出片，按「對」才出片")
        # 寫入紀錄附的播出時間優先（0.4.25 起每則都有）；舊紀錄只有每輪「最後納入」那一則（12/14 鄭嗆不提名
        # 13:22 播，工具暫停 24 分鐘、13:42 才寫入，又不是最後納入，剪輯去錯時間點找）
        hint, air, used_air = _resolve_search_hint(ev, airs, midnight, cfg)
        r, notes = find_story(rundowns, ev.slug, day, hint)
        rec.notes += notes
        if used_air and air is not None:
            # written late (paused while the user worked, or held for the next show's divider): the search
            # window goes by when the tool took it in as aired (12/06 華裔廚遇襲 06:54 taken in, 07:01 written)
            rec.notes.append(f"整理工具晚 {(ev.when - air).total_seconds() / 60:.0f} 分鐘才寫入，"
                             f"改從 {air:%H:%M:%S}（工具納入時間）找")
        if r is None:
            rec.status, rec.reason = SKIP, "rundown 找不到這個 slug"
            continue
        # 延遲認到的 [別台寫入]（例如重開 App 或換節後補認較早播出的稿）以 rundown 所屬節次為準，
        # 避免誤歸到寫入當下已換過去的新節次；一般寫入維持以工具當時節次為準（含提早換節）。
        rec.show = (r.show or sources.section_at(secs, ev.when)) if (used_air and ev.other) else (sources.section_at(secs, ev.when) or r.show)
        rec.style = r.style
        bars = story_bars(r)
        rec.title = found.get(ev.slug, ("", ""))[1] or (bars[0] if bars else "")   # the title the script tool writes
        style_lower = r.style.strip().lower()
        live = style_lower in live_styles
        if not style_lower and "推播" in ev.slug and live_styles:
            # rundown 的類型欄空白，但 slug 寫明是推播（12/10 國際推播1500）：照 LIVE 剪
            live = True
            rec.notes.append("rundown 類型空白，slug 是推播，照 LIVE 剪")
        bare = re.sub(r"^\([^)]*\)", "", ev.slug).strip()
        prefixed = any(p and bare.startswith(p) for p in cfg["always_cut_prefixes"])
        matched_term = next((t for t in cfg["always_cut_terms"] if t and t in bare), "")
        always_cut = prefixed or bool(matched_term)
        if always_cut and cfg["bs_whole"] and ("bs" in style_lower or (not style_lower and bare.lower().endswith("bs"))):
            # 專題／氣象 BS／SOBS（12/11、12/17）：上一則結束回棚主播就開始講，沒有帶長可用，
            # 跟 LIVE 一樣等錄影、用畫面找範圍（cut_bs）剪整段含主播。
            label = f"專題" if prefixed else f"含「{matched_term}」"
            rec.notes.append(f"{label} {r.style.strip() or 'BS'}：從上一則結束回棚剪到下一則開始前（含主播）")
            live = True
            bs_slugs.add(ev.slug)
        if style_lower not in styles and not live:
            if not always_cut:
                rec.status, rec.reason = SKIP, f"類型「{r.style or '空白'}」不是 SOT"
                continue
            if prefixed:
                rec.notes.append(f"類型「{r.style or '空白'}」不是 SOT，但 slug 是「{bare[0]}」字頭，照 SOT 剪")
            else:
                rec.notes.append(f"類型「{r.style or '空白'}」不是 SOT，但 slug 含「{matched_term}」，照剪輯流程處理")
        tp = sources.tape_for(tapes, ev.slug, ev.when) if not live else             sources.Tape("", cfg["live_window_after"] - cfg["window_after"], ev.when)   # no tape: the range to wait for
        if tp is None:
            waited = now - ev.when
            if cfg["inews_length"] and r.tape_seconds > 0 and waited >= timedelta(minutes=cfg["inews_length_after_minutes"]):
                # No 2B tape: iNEWS's tape length is the 2B file length minus the 5 s tail to within 1 s
                # (12/03-12/04: 202 of 209 SOTs), so it stands in for the file; no first frame, so the start
                # comes from the bar.
                tp = sources.Tape("", r.tape_seconds + cfg["tail_seconds"][0], ev.when)
                rec.notes.append(f"無 2B，用 iNEWS 帶長 {r.tape_seconds} 秒")
            elif matched_term and r.tape_seconds <= 0 and waited >= timedelta(minutes=cfg["inews_length_after_minutes"]):
                # 12/17：氣象主播若是棚內現場（例如類型空白的「氣象主播-樺仙-二分」），沒有 2B 帶子也無 iNEWS 帶長；
                # 等滿 inews_length_after_minutes 仍無 2B 時改走 LIVE 標題條剪輯，避免白等 180 分鐘後跳過。
                live = True
                tp = sources.Tape("", cfg["live_window_after"] - cfg["window_after"], ev.when)
                rec.notes.append(f"含「{matched_term}」且無 2B／iNEWS 帶長，改照 LIVE 標題條剪")
            elif waited < timedelta(minutes=cfg["tape_wait_minutes"]):
                rec.status, rec.reason = WAIT, "2B 掃描還沒有這支帶子"
                continue
            else:
                rec.status, rec.reason = SKIP, "2B 掃描沒有這支帶子，iNEWS 也沒有帶長"
                continue
        rec.tape_file, rec.tape_seconds = tp.file, (0.0 if live else tp.seconds)
        rec.tape_modified = f"{tp.modified:%Y-%m-%d %H:%M:%S}" if (tp.file and not live) else ""
        texts = Texts(bars, tops.get(ev.slug, []))
        if not bars and not texts.tops:
            rec.status, rec.reason = NOCLIP, "rundown 沒有這則的標題字卡，無法比對畫面"
            continue
        before, after = ((cfg["manual_window_before"], cfg["manual_window_after"]) if ev.manual
                         else (cfg["window_before"], cfg["window_after"]))
        a, b = hint - before, hint + after
        need_a, need_b = a - 80.0, b + tp.seconds + 10.0
        early = False
        if not recording_ready(segs, need_a, need_b, day, now, cfg["recording_settle_seconds"]):
            # The whole range waits for write + window_after + tape length; a story that started early is
            # over long before that. Try the 2B first frame in what is recorded so far: when the tape's
            # whole length fits in it, cut now.
            ru = (ready_until(segs, need_a, day, now, cfg["recording_settle_seconds"])
                  if cfg["early_cut"] and tp.head is not None and cfg["head_match"] and not ev.manual else None)
            # LIVE（沒帶長）：不等滿 15 分鐘，錄到下一則的標題條出現、站穩了就剪（12/10 使用者要求）
            live_ru = (ready_until(segs, need_a, day, now, cfg["recording_settle_seconds"])
                       if live and cfg["live_early"] and not ev.manual else None)
            if ru is not None and min(b, ru - tp.seconds - 10.0) > a:
                b, need_b, early = min(b, ru - tp.seconds - 10.0), ru, True
            elif live_ru is not None and live_ru > hint:
                b, need_b, early = min(b, live_ru), live_ru, True
            elif now > midnight + timedelta(days=2):
                rec.status, rec.reason = NOCLIP, "ch04 錄影缺這段"
                continue
            else:
                rec.status, rec.reason = WAIT, "ch04 錄影還沒錄完這段"
                continue
        if ev.manual:
            rec.notes.append("手動寫入，寫入時間不是播出時間，搜尋範圍放大")
        plan.append((rec, texts, a, b, need_a, need_b, hint, None if live else tp, early))

    active_recs = {id(v) for v in recs.values()}
    plan = [p for p in plan if id(p[0]) in active_recs]
    if plan:
        # 還在錄的檔不索引（讀不到結尾會失敗、整輪出錯）；它的畫面等錄完下一輪再用
        need = {s.path: s for _, _, _, _, na, nb, _, _, _ in plan for s in covering(segs, na, nb)
                if now >= midnight + timedelta(seconds=s.start + 600 + cfg["recording_settle_seconds"])}
        index.ensure(sorted(need.values(), key=lambda s: s.start))
    claimed: dict[int, str] = {v.package_t0: v.slug for v in recs.values()
                               if v.status in (DONE, CUTTABLE) and v.package_t0 is not None}
    jobs: list[tuple[Record, Path]] = []
    for rec, texts, a, b, na, nb, hint, tp, early in plan:
        core = slug_core(rec.slug)
        others = [ob for oh, os, ob in written_bars
                  if os != rec.slug and slug_core(os) != core and abs(oh - hint) <= cfg["others_window"]]
        kept = list(rec.notes)
        try:
            rows = index.rows_between(segs, na, nb)
            if tp is None:
                if rec.slug in bs_slugs:
                    cut_bs(rec, rows, segs, texts, a, b, cfg)
                else:
                    cut_live(rec, rows, segs, texts, others, a, b, claimed, cfg, early)
            else:
                cut_points(rec, rows, segs, texts, others, a, b, claimed, cfg, tp, early)
        except Exception as e:
            rec.reason = f"程式錯誤：{e}"
            log(f"{rec.slug} 錯誤\n{traceback.format_exc()}")
        if early:
            if rec.start is None:              # not settled by the first frame yet: the full range decides later
                rec.status, rec.reason, rec.notes, rec.score, rec.picture_end = WAIT, "ch04 錄影還沒錄完這段", kept, 0.0, None
                continue
            rec.notes.append("提早剪：下一則標題條已出現，不等滿 15 分鐘" if tp is None
                             else "提早剪：帶子首幀已找到，錄影錄到播完就剪")
        wide_b = hint + cfg["window_after_wide"]
        if (rec.start is None and not early and tp is not None and wide_b > b
                and not rec.reason.startswith("程式錯誤")):
            # 節目比 rundown 晚：寫入後 2 分鐘內沒播（12/10 全拓好年終 19:14 寫入、19:16:55 才播）。
            # 正常範圍找不到才放寬，已經找得到的不受影響；放寬的範圍還沒錄完就等
            wide_nb = wide_b + tp.seconds + 10.0
            if not recording_ready(segs, na, wide_nb, day, now, cfg["recording_settle_seconds"]):
                rec.status, rec.reason, rec.notes, rec.score, rec.picture_end = WAIT, "ch04 錄影還沒錄完這段（節目可能比 rundown 晚）", kept, 0.0, None
                continue
            first_try = rec.reason
            rec.reason, rec.notes, rec.guess, rec.picture_end, rec.check = "", list(kept), None, None, ""
            try:
                index.ensure(covering(segs, nb, wide_nb))
                cut_points(rec, index.rows_between(segs, na, wide_nb), segs, texts, others, a, wide_b, claimed, cfg, tp)
            except Exception as e:
                rec.reason = f"程式錯誤：{e}"
                log(f"{rec.slug} 錯誤\n{traceback.format_exc()}")
            if rec.start is not None:
                rec.notes.append(f"寫入後 {cfg['window_after']:g} 秒內沒找到（{first_try}），放寬到 {cfg['window_after_wide']:g} 秒才找到")
        back_a = a
        show_t0 = show_start(rec.show)
        if (rec.start is None and not early and tp is not None and cfg["window_back_to_show"]
                and show_t0 is not None and not rec.reason.startswith("程式錯誤")):
            # 寫得比播出晚很多（12/09 07:31 文稿工具才開，一次補寫 07 節前段 5 則；工具日誌沒有它們的納入時間）：
            # 往前放寬到寫入那一節的開頭前 10 分鐘。正常範圍找得到的不會走到這裡
            lo = show_t0 - cfg["show_lead_seconds"]
            where = f"{rec.show} 節開頭"
            if a - lo > cfg["window_back_max"]:
                # 節次開頭太遠（12/11 青菜園換人1800：19:19 播、文稿工具 9 分鐘沒跑輪次、19:26 才寫入，
                # 1800 節開頭在 1 小時半前）：改往前找 window_back_near 秒
                # 只找帶子首幀；片尾字卡草稿不跟著放寬（12/09 牆壁長店面 放寬後草稿落在廣告和別則上）
                lo, where = a - cfg["window_back_near"], f"寫入前 {(cfg['window_before'] + cfg['window_back_near']) / 60:g} 分鐘"
            q = quiet.get(id(rec))
            if q is not None and q - 60.0 < lo and a - (q - 60.0) <= cfg["window_back_max"]:
                # 文稿工具整段沒紀錄、恢復後才補寫，寫入紀錄又沒附播出時間（12/14 13:18–13:42 停擺，
                # 鄭嗆不提名 13:23 播、13:42 寫入）：從停擺開始前 1 分鐘找
                lo, where = q - 60.0, f"文稿工具停擺開始（{format_clock(q)[:8]}）"
            if lo < a - 30.0:
                first_try = rec.reason
                rec.reason, rec.notes, rec.guess, rec.picture_end, rec.check = "", list(kept), None, None, ""
                try:
                    index.ensure(covering(segs, lo - 80.0, a))
                    cut_points(rec, index.rows_between(segs, lo - 80.0, nb), segs, texts, others, lo, b, claimed, cfg, tp)
                except Exception as e:
                    rec.reason = f"程式錯誤：{e}"
                    log(f"{rec.slug} 錯誤\n{traceback.format_exc()}")
                if rec.start is not None:
                    rec.notes.append(f"寫入時間附近沒找到（{first_try}），往前放寬到{where}才找到")
                if where.endswith("節開頭"):
                    back_a = lo
        if rec.start is None and cfg["draft"] and not rec.reason.startswith("程式錯誤"):
            span = None
            if cfg["draft_credit"] and tp is not None and rec.tape_seconds > 0:
                # 標題條找不到或切不出來：找片尾記者字卡（12/10 專整體衛浴夯 整段沒標題條、寫入時已播完）
                lo, hi = back_a, max(b, wide_b)
                taken = [(v.start, v.end) for v in recs.values() if v is not rec and v.start is not None
                         and v.end is not None and v.status in (DONE, CUTTABLE) and v.check != DRAFT]
                taken += [(o["start"], o["end"]) for k, o in on_file.items() if k != rec.slug and k not in recs
                          and o.get("status") == DONE and o.get("start") is not None and o.get("end") is not None
                          and o.get("check") != DRAFT]
                try:
                    index.ensure(covering(segs, lo - 5.0, hi + 5.0))
                    spans = credit_spans(index.rows_between(segs, lo - 5.0, hi + 5.0), segs, texts.tops,
                                         rec.tape_seconds - cfg["tail_seconds"][0], lo, hi, taken, cfg)
                except Exception as e:
                    spans = []
                    log(f"{rec.slug} 找片尾字卡出錯：{e}")
                if rec.guess is not None:      # 看到過標題條：字卡要包住它
                    spans = [sp for sp in spans if sp[0] - cfg["draft_lead_max"] <= rec.guess <= sp[1]]
                if spans:
                    span = min(spans, key=lambda sp: abs(sp[1] - hint))
                    if len(spans) > 1:
                        rec.notes.append(f"片尾字卡有 {len(spans)} 處都可能，取最接近寫入時間的")
            if span is None and rec.guess is None:
                # 標題條、帶子首幀、片尾字卡都沒看到：從寫入時間剪的草稿是別則的畫面（12/10 興宇遭掏空、
                # 涮乃葉農藥 21:58 是 ENDING 下的備用稿、當時沒播），不出片
                rec.reason = f"{NOT_SEEN}：{rec.reason}" if rec.reason else NOT_SEEN
            else:
                draft_points(rec, hint, cfg, span)
        if rec.start is None:
            rec.status = NOCLIP
            log(f"不出片 {rec.slug}：{rec.reason}")
            continue
        drafted = rec.check == DRAFT
        rec.status, rec.reason = CUTTABLE, ""
        if not drafted and tp is not None:
            try:
                skip_dissolve_head(rec, segs, cfg)
            except Exception as e:
                log(f"{rec.slug} 檢查開頭溶接出錯：{e}")
        if not drafted and cfg["start_trim_frames"] > 0:
            # 起點再往後收 N 格（12/14 使用者：開頭還是常夾到一格主播進帶子，溶接偵測抓不到的那種）
            rec.start = round(rec.start + cfg["start_trim_frames"] * 1001 / 30000, 3)
            rec.start_clock = format_clock(rec.start)
        if tp is not None and rec.tape_file:
            check_tail(rec, segs, tp, cfg)
        if drafted and rec.check != "對上":
            rec.check = DRAFT
        if rec.hold:
            rec.status, rec.finished = DONE, f"{datetime.now():%Y-%m-%d %H:%M:%S}"
            log(f"草稿（不出片）{rec.slug} {rec.start_clock}-{rec.end_clock}：前一天寫過又抓新，按「對」才出片")
            continue
        if cfg["render"]:
            folder = root / f"{day:%m%d}"
            if not rec.tape_file or rec.check in ("對不上", DRAFT):
                folder = folder / "待確認"           # no 2B tape (start from the bar alone), or its tail frame missing
            jobs.append((rec, folder / (rec.show or "未知節次") / (safe_name(rec.title or rec.slug) + ".mp4")))

    # 只給草稿的（前一天寫過又抓新）：剪輯頁按了「對」才出片，放節次資料夾
    if cfg["render"]:
        reviews = load_reviews(root, day)
        for k, v in recs.items():
            if v.hold and v.status == DONE and not v.output and v.start is not None and \
                    (reviews.get(k) or {}).get("verdict") == "對":
                jobs.append((v, root / f"{day:%m%d}" / (v.show or "未知節次") / (safe_name(v.title or v.slug) + ".mp4")))

    key_of_rec = {id(v): k for k, v in recs.items()}

    def output(job) -> None:
        rec, out = job
        rec_key = key_of_rec.get(id(rec), rec.slug)
        old_out = replace_old.get(rec_key, "")
        need_replace = bool(old_out) or out.exists()
        tmp_out = out.with_name(out.stem + ".new.mp4") if need_replace else out
        try:
            render(segs, rec.start, rec.end, cfg["bar_png"], tmp_out, cfg["ffmpeg"])
            if need_replace:
                archived = []
                seen_paths: set[str] = set()
                for cand in (Path(old_out) if old_out else None, out):
                    if cand is None or not cand.exists():
                        continue
                    norm = str(cand.resolve())
                    if norm in seen_paths:
                        continue
                    seen_paths.add(norm)
                    moved = _archive_old_clip(root, day, cand)
                    if moved is not None:
                        archived.append(moved.name)
                os.replace(tmp_out, out)
                if archived:
                    rec.notes.append(f"舊版已移至 舊版\\{'、'.join(archived)}")
                if old_out and _invalidate_stale_review(root, day, rec_key):
                    rec.notes.append("同節次抓新已清除舊的人工確認，新片依檢查結果重新確認")
            rec.status, rec.output, rec.replace_old = DONE, str(out), ""
            rec.finished = f"{datetime.now():%Y-%m-%d %H:%M:%S}"
            tag = "（抓新覆蓋舊版）" if old_out else ""
            log(f"已剪輯{tag} {rec.slug} {rec.start_clock}-{rec.end_clock} → {out}")
        except Exception as e:
            if need_replace and tmp_out.exists():
                try:
                    tmp_out.unlink()
                except OSError:
                    pass
            rec.status, rec.reason = NOCLIP, f"輸出失敗：{e}"
            log(f"輸出失敗 {rec.slug}\n{traceback.format_exc()}")

    # several stories in one finished segment: render them side by side (one after another: 30-40 s each)
    with ThreadPoolExecutor(max(1, cfg["render_threads"])) as ex:
        list(ex.map(output, jobs))
    for k, r in list(recs.items()):
        if r.status == NOCLIP and k in prev_done:
            old_out_p = prev_done[k].get("output") or ""
            if old_out_p and Path(old_out_p).exists():
                restored = Record(**prev_done[k])
                restored.notes.append(f"同節次抓新重剪失敗（{r.reason}），保留原版成品")
                recs[k] = restored
                continue
        if r.status in (SKIP, NOCLIP) and not r.finished:
            r.finished = f"{datetime.now():%Y-%m-%d %H:%M:%S}"
    if only:
        for r in recs.values():
            log(f"[測試] {r.slug} {r.status} {r.start_clock}-{r.end_clock} {r.reason} {'；'.join(r.notes)}")
        return recs
    kept = keep_unjudged(on_file, recs)
    save_state(root, day, kept)
    write_report(root, day, kept)
    return recs


OTHER_LATE_MAX_SECONDS = 7200   # [別台寫入] 附有明確 rundown 播出時間時，容許補認同節較早的稿（含兩小時併節）


def _event_in_since(ev: sources.WriteEvent, day: date, since: str) -> bool:
    """篩選 watch 模式自 since 起要剪的事件：
    一般寫入看寫入時間；[別台寫入] 若附有 rundown 播出時間（ev.aired），兩者都必須 >= since，
    避免重開 App 補掃到上一節較早（例如 14:00 節）的稿在 15:53 一次記成 [別台寫入] 時穿過 since（14:50）。"""
    if not since:
        return True
    if day_clock(ev.when, day)[:5] < since:
        return False
    if ev.other and ev.aired is not None and day_clock(ev.aired, day)[:5] < since:
        return False
    return True


def _resolve_search_hint(ev: sources.WriteEvent, airs: dict[str, list[tuple[datetime, datetime]]],
                         midnight: datetime, cfg: dict) -> tuple[float, datetime | None, bool]:
    """算出這則事件在 ch04 與 rundown 的搜尋中心時間（當天秒數），以及是否採用了較早的播出時間。"""
    hint = (ev.when - midnight).total_seconds()
    air = ev.aired or sources.aired_before(airs, ev.slug, ev.when)
    max_late = (max(cfg["late_write_max_seconds"], OTHER_LATE_MAX_SECONDS)
                if (ev.other and ev.aired is not None) else cfg["late_write_max_seconds"])
    if air is not None and not ev.manual and cfg["late_write_seconds"] < (ev.when - air).total_seconds() <= max_late:
        return (air - midnight).total_seconds() + 60.0, air, True
    return hint, air, False


def keep_unjudged(on_file: dict[str, dict], recs: dict[str, Record]) -> dict[str, Record]:
    """What to save: this round's records, plus the ones on file it did not judge (written before `since`).
    Only for saving: the watch's "still waiting" list stays this round's."""
    out = {k: Record(**v) for k, v in on_file.items() if k not in recs}
    out.update(recs)
    return out


# ---------------------------------------------------------------- report

REPORT_COLS = ["寫入時間", "slug", "手動", "節次", "類型", "狀態", "完成時間", "理由", "標題", "帶子", "帶子秒", "尾端安全秒",
               "起點", "終點", "長度", "配對分數", "片尾檢查", "人工確認", "成品", "備註"]


def write_report(root: Path, day: date, recs: dict[str, Record]) -> None:
    folder = root / f"{day:%m%d}"
    folder.mkdir(parents=True, exist_ok=True)
    reviews = load_reviews(root, day)
    rows = []
    for k, r in sorted(recs.items(), key=lambda kv: kv[1].written):
        v = reviews.get(k) or reviews.get(r.slug) or {}
        rows.append({"寫入時間": r.written, "slug": r.slug, "手動": "是" if r.manual else "", "節次": r.show, "類型": r.style,
                     "狀態": r.status, "完成時間": r.finished[11:], "理由": r.reason, "標題": r.title, "帶子": r.tape_file,
                     "帶子秒": r.tape_seconds or "", "尾端安全秒": "" if r.tail is None else r.tail,
                     "起點": r.start_clock, "終點": r.end_clock,
                     "長度": "" if r.start is None else round(r.end - r.start, 2), "配對分數": r.score or "", "片尾檢查": r.check,
                     "人工確認": v.get("verdict", ""), "成品": r.output, "備註": "；".join(r.notes)})
    csv_path = folder / f"報表_{day:%m%d}.csv"
    with open(csv_path.with_name(csv_path.name + ".tmp"), "w", encoding="utf-8-sig", newline="") as f:
        w = csv.DictWriter(f, REPORT_COLS)
        w.writeheader()
        w.writerows(rows)
    os.replace(csv_path.with_name(csv_path.name + ".tmp"), csv_path)
    seen = [v.get("verdict") for v in reviews.values()]
    right, wrong = seen.count("對"), seen.count("重剪")
    counts: dict[str, int] = {}
    for r in recs.values():
        counts[r.status] = counts.get(r.status, 0) + 1
    lines = [f"自動剪輯報表 {day:%Y-%m-%d}（更新 {datetime.now():%Y-%m-%d %H:%M}）",
             f"工具寫入 {len(recs)} 則：" + "、".join(f"{k} {v}" for k, v in counts.items())]
    if right + wrong:
        lines.append(f"人工看過 {right + wrong} 則：對 {right}、重剪 {wrong}（正確率 {right / (right + wrong):.0%}）")
    lines.append("")
    for status in (DONE, CUTTABLE, NOCLIP, WAIT, SKIP):
        group = [r for r in rows if r["狀態"] == status]
        if not group:
            continue
        lines.append(f"== {status}（{len(group)}）")
        reasons: dict[str, list[str]] = {}
        for r in group:
            reasons.setdefault(r["理由"] or "", []).append(f'{r["寫入時間"][:5]} {r["slug"]}')
        for why, items in sorted(reasons.items(), key=lambda kv: -len(kv[1])):
            lines.append(f"  {why or '—'}（{len(items)}）：" + "、".join(items))
        lines.append("")
    (folder / f"報表_{day:%m%d}.txt").write_text("\n".join(lines), encoding="utf-8")


# ---------------------------------------------------------------- entry points

def run_days(days: list[date], redo: bool, render_override: bool | None = None, only: set[str] | None = None) -> None:
    root = Path(DEFAULTS["output_root"])
    cfg = load_config(root)
    if render_override is not None:
        cfg["render"] = render_override
    log = Logger(root)
    index = Index(root / "cache", cfg["ffmpeg"], cfg["index_threads"], log, cfg["ocr_workers"])
    try:
        for d in days:
            log(f"處理 {d}")
            recs = process_day(d, cfg, index, log, datetime.now(), redo, only)
            log(f"{d} 完成：" + "、".join(f"{s} {sum(r.status == s for r in recs.values())}"
                                         for s in (DONE, CUTTABLE, NOCLIP, WAIT, SKIP)))
    finally:
        index.close()


WATCH_STATUS = "watch.json"      # the script tool's 剪輯 page reads this: is the watch running?
WATCH_STOP = "watch.stop"        # the page drops this to ask the watch to stop after the current round
WATCH_BEAT_SECONDS = 15
WATCH_FRESH_SECONDS = 60         # a status older than this means the watch is gone (crashed, killed, PC off)


def watch_status(root: Path) -> dict:
    try:
        return json.loads((root / WATCH_STATUS).read_text(encoding="utf-8"))
    except (OSError, ValueError):
        return {}


WATCH_LOOKBACK_MINUTES = 10     # 從啟動前這麼久開始補：接住剛播完、還沒剪的那則


def watch_since(prev: dict, started: datetime, watch_from: str, day0: date | None = None) -> str:
    """從幾點寫入的稿開始剪：當節次（整點）開頭前 10 分鐘起，但不早於 watch_from。
    12/09 使用者決定只補按下啟動前 10 分鐘；12/10 改成從當節開頭補：15:30 才啟動，15:00 節開頭的稿也要剪
    （整理工具會提早換節，所以再往前 10 分鐘）。早上的稿別人已經處理過，不從一整天的頭補。
    同一天上一次沒有正常結束（當掉、被結束，run_watch.cmd 重開）就沿用它的起點，不然中間那段會漏掉。
    `day0` 是播出日（12/11）：00:03 啟動算 12/10 的 24 節，起點 23:50（播出日的鐘點，隔天凌晨是 24:xx）。"""
    day0 = day0 or started.date()
    if prev.get("state") == "running" and prev.get("day") == day0.isoformat() and prev.get("since"):
        return str(prev["since"])
    t = started.replace(minute=0, second=0, microsecond=0) - timedelta(minutes=WATCH_LOOKBACK_MINUTES)
    own = "00:00" if t < datetime.combine(day0, datetime.min.time()) else day_clock(t, day0)[:5]
    return max(own, watch_from) if watch_from else own


def _hhmm(text: str) -> timedelta:
    t = datetime.strptime(text, "%H:%M")
    return timedelta(hours=t.hour, minutes=t.minute)


def watch_end(day0: date, since: str, until: str) -> datetime | None:
    """同步模式什麼時候停。until 早於（或等於）since＝隔天凌晨，例如 07:00 開始、01:00 結束（12/09）。"""
    if not until:
        return None
    end = datetime.combine(day0, datetime.min.time()) + _hhmm(until)
    return end + timedelta(days=1) if watch_crosses_midnight(since, until) else end


def watch_crosses_midnight(since: str, until: str) -> bool:
    return bool(since and until and until <= since)


def _other_watch_exists(status: dict) -> bool:
    """同一台電腦就看那個 pid 還在不在（被結束後 run_watch.cmd 10 秒就重開，心跳還沒過期）。
    別台電腦看不到它的程序，只能信心跳。"""
    if status.get("host") != os.environ.get("COMPUTERNAME", "") or os.name != "nt":
        return True
    import ctypes
    k = ctypes.windll.kernel32
    h = k.OpenProcess(0x00100000, False, int(status.get("pid") or 0))   # SYNCHRONIZE
    if not h:
        return False
    try:
        return k.WaitForSingleObject(h, 0) == 0x102                    # WAIT_TIMEOUT = still running
    finally:
        k.CloseHandle(h)


def watch_alive(status: dict, now: float | None = None) -> bool:
    """Running = says so and its heartbeat is fresh (the beat comes from a thread, so a long round still beats)."""
    fresh = (now or time.time()) - float(status.get("beat", 0)) < WATCH_FRESH_SECONDS
    return status.get("state") == "running" and fresh


class _Status:
    """Writes root/watch.json every WATCH_BEAT_SECONDS from a thread, whole or not at all."""

    def __init__(self, root: Path, base: dict):
        self.root, self.info, self._stop = root, dict(base), threading.Event()
        self.write()
        self._t = threading.Thread(target=self._run, daemon=True)
        self._t.start()

    def write(self, **changes) -> None:
        self.info.update(changes, beat=time.time())
        tmp = self.root / (WATCH_STATUS + ".tmp")
        try:
            tmp.write_text(json.dumps(self.info, ensure_ascii=False), encoding="utf-8")
            os.replace(tmp, self.root / WATCH_STATUS)
        except OSError:
            pass                         # the page then shows "not running" after a minute; the watch goes on

    def _run(self) -> None:
        while not self._stop.wait(WATCH_BEAT_SECONDS):
            self.write()

    def close(self, **changes) -> None:
        self._stop.set()
        self.write(**changes)


def watch() -> None:
    root = Path(DEFAULTS["output_root"])
    log = Logger(root)
    # 12/06 17:56 the watch stopped with only "^C" in its console (no traceback: Ctrl+Break, or Ctrl+C reaching
    # the console). It must run until watch_until: ignore both; stop it from the 剪輯 page
    # (watch.stop) or by ending the process. Set before the status file, so a failure here leaves no false "running".
    import signal
    for sig in ("SIGINT", "SIGBREAK"):
        if hasattr(signal, sig):
            signal.signal(getattr(signal, sig), signal.SIG_IGN)
    other = watch_status(root)
    if watch_alive(other) and other.get("pid") != os.getpid() and _other_watch_exists(other):
        log(f"同步模式沒有啟動：已經有一個在跑（{other.get('host', '?')} pid {other.get('pid')}，{other.get('started', '')} 開始）")
        return
    stop_flag = root / WATCH_STOP
    if stop_flag.exists():               # an old request; starting now means "run"
        stop_flag.unlink()
    cfg0 = load_config(root)
    started = datetime.now()
    # 開始那天。有作業結束時間時一律處理這一天、照這一天的結束時間停：23:59 結束、還在等的稿
    # 會跨過午夜，以前會變成換到隔天、一路跑到隔天的結束時間（12/09 改）。
    # 用播出日，不用日曆日：00:03 重開還是 12/10 的 24 節（12/11 改；以前變成 12/11、整晚讀不到稿）。
    day_start = sources.day_start()
    day0 = sources.broadcast_day(started, day_start)
    since = watch_since(other, started, cfg0["watch_from"], day0)
    status = _Status(root, {"state": "running", "pid": os.getpid(), "host": os.environ.get("COMPUTERNAME", ""),
                            "started": f"{started:%Y-%m-%d %H:%M:%S}", "day": day0.isoformat(), "since": since,
                            "from": cfg0["watch_from"], "until": cfg0["watch_until"], "round": "", "ended": "",
                            "reason": ""})
    log(f"同步模式啟動（補 {since} 之後寫入的稿）")
    index = None
    from . import proxy
    from .render import has_nvenc
    previews = proxy.Worker(root, day0, since, load_config, day_segments, has_nvenc, log)
    previews.start()
    try:
        (root / "delivered" / "active.json").unlink()
    except OSError:
        pass
    try:
        while True:
            cfg = load_config(root)                # re-read every round: parameters can be tuned while running
            if index is None or index.threads != cfg["index_threads"] or index.ocr_workers != cfg["ocr_workers"]:
                if index:
                    index.close()
                index = Index(root / "cache", cfg["ffmpeg"], cfg["index_threads"], log, cfg["ocr_workers"])
            now = datetime.now()
            recs = {}
            try:
                apply_requests(root, cfg, log, now)       # hand re-cuts from the script tool's 剪輯 page first
            except Exception:
                log(f"人工重剪處理失敗\n{traceback.format_exc()}")
            if now.minute == 0 and now.second < cfg["poll_seconds"] + 5:
                try:
                    cleanup(root, cfg["old_keep_days"], cfg["clip_keep_days"], log)
                except OSError:
                    log(f"清理舊版失敗\n{traceback.format_exc()}")
            for d in ((day0,) if cfg["watch_until"] else (sources.broadcast_day(now, day_start),)):
                try:
                    # index each segment as soon as it closes, so a story ending in it need not wait the 45 s
                    segs = day_segments(d, cfg["recording_root"])
                    done = (now - datetime.combine(d, datetime.min.time())).total_seconds()
                    index.ensure([s for s in segs if done - 1800 <= s.start + 600 + cfg["recording_settle_seconds"] <= done
                                  and s.start + 600 > 0])
                except Exception:
                    log(f"預先索引 {d} 失敗\n{traceback.format_exc()}")
                try:
                    # 結束時間跨到隔天凌晨（例 01:00）：轉成 25:00 與 day_clock 對齊，寬限期不再多剪 01:00 之後的新稿
                    crosses = watch_crosses_midnight(cfg["watch_from"], cfg["watch_until"])
                    if crosses and ":" in cfg["watch_until"]:
                        uh, um = cfg["watch_until"].split(":")[:2]
                        eff_until = f"{int(uh) + 24:02d}:{um}"
                    else:
                        eff_until = cfg["watch_until"]
                    recs = process_day(d, cfg, index, log, now, since=max(since, cfg["watch_from"]),
                                       until=eff_until)
                except Exception:
                    log(f"處理 {d} 失敗\n{traceback.format_exc()}")
                try:
                    # 審查按「對」或人工重剪過的，複製一份到上傳資料夾（12/10）；一併看前一天，避免隔早補審 24 節漏送
                    from . import deliver
                    for d_chk in (d - timedelta(days=1), d):
                        if d_chk != d and not state_path(root, d_chk).exists():
                            continue
                        st, rv = load_state(root, d_chk), load_reviews(root, d_chk)
                        if promote_confirmed(root, st, rv, log):      # 按「對」的待確認片搬到節次資料夾（12/10）
                            write_json(state_path(root, d_chk), st)
                        deliver.run(root, d_chk, st, rv, cfg["deliver_root"], log)
                except Exception:
                    log(f"複製到上傳資料夾失敗\n{traceback.format_exc()}")
            status.write(round=f"{datetime.now():%H:%M:%S}", **{"from": cfg["watch_from"], "until": cfg["watch_until"]})
            end = watch_end(day0, cfg["watch_from"], cfg["watch_until"])
            if end and now >= end:
                waiting = [r.slug for r in recs.values() if r.status == WAIT]
                if not waiting or now >= end + timedelta(minutes=cfg["watch_grace_minutes"]):
                    reason = f"同步模式結束（作業到 {cfg['watch_until']}）" + (f"，還在等待：{'、'.join(waiting)}" if waiting else "")
                    log(reason)
                    status.info["reason"] = reason
                    return
            # stop asked from the 剪輯 page: only between rounds, so no clip is left half written
            wake_flag = root / "delivered" / ".wake"
            for _ in range(max(int(cfg["poll_seconds"]), 1)):
                if stop_flag.exists():
                    break
                if wake_flag.exists():
                    try:
                        wake_flag.unlink()
                    except OSError:
                        pass
                    break
                time.sleep(1)
            if stop_flag.exists():
                status.info["reason"] = "從剪輯頁停止"
                log("同步模式結束（從剪輯頁停止）")
                return
    except BaseException as e:
        status.info["reason"] = f"出錯停止：{e!r}"
        raise
    finally:
        previews.stop.set()               # 做到一半的預覽檔留 .part，下次開頭清掉
        try:
            (root / "delivered" / "active.json").unlink()
        except OSError:
            pass
        status.close(state="stopped", ended=f"{datetime.now():%Y-%m-%d %H:%M:%S}")
        if stop_flag.exists():
            try:
                stop_flag.unlink()
            except OSError:
                pass
        if index:
            index.close()
