"""Configuration, state constants, Record model, and Logger for automatic cutting."""
from __future__ import annotations

import os
import re
import threading
from dataclasses import asdict, dataclass, field
from datetime import date, datetime
from pathlib import Path

from .recording import DEFAULT_FFMPEG, DEFAULT_ROOT, archive_old_clip, read_json_dict, write_json

DEFAULTS = {
    "output_root": os.environ.get("NEWS_CUT_ROOT", "") or r"E:\自動剪輯",
    # Internal addresses stay out of source; filled by NEWS_CUT_* env vars or <output_root>/config.json.
    "recording_root": DEFAULT_ROOT,
    "ffmpeg": DEFAULT_FFMPEG,
    "bar_png": "",
    "tape_dir": "",                       # 2B 帶長掃描的每日 txt 資料夾
    "rundown_url": "",                    # rundown XML 網址，{d}＝YYYYMMDD
    "sot_styles": ["sot", "短sot", "sl", "dl", "slive", "dlive"],
    "always_cut_prefixes": ["專"],        # slug prefixes cut regardless of style (e.g. 專題 BS)
    "always_cut_terms": ["氣象"],         # slug terms cut regardless of style (pre-recorded / LIVE weather)
    "bs_whole": True,                     # 專題/氣象 BS：從上一則回棚剪到下一則開始前整段（含主播）
    "bs_search": 240.0,                   # 往前／往後找上一則結尾、下一則標題條最多這麼遠
    "bs_min": 5.0,                        # 算出來短於這個就不出片
    # live links (no tape): the airing is the run of this story's bars, from the cut into it to the cut out
    "live_styles": ["live", "4g", "旋風", "閃電", "海神", "sng", "連線", "直進", "真連", "推播", "tel", "電連", "電聯"],
    "live_start": "full",                # "full": cut out of anchor two-box; "story": story's first cut
    "live_window_after": 900,            # a live may run long: how far after the write the end may be
    "live_min": 20.0,
    "live_max": 600.0,
    "live_credit_words": ["記", "者:", "氣象", "預報", "主播"],
    "live_lead_search": 8.0,             # how far before the first bar the cut into the story may be
    "live_dual_lookback": 60.0,          # how far before the first bar a dual-box lead-in may sit
    "live_early": True,                   # LIVE 看到下一則標題條站穩或持續消失就剪，不等滿 live_window_after
    "live_early_confirm": 20.0,           # 下一則標題條出現後，再錄這麼久都沒回到這則才算播完
    "live_tail_search": 40.0,            # how far after the last bar another story's bar may come
    "live_move": 8.0,                    # mean gray change (0-255) between frames that counts as changing
    "live_cut_min": 12.0,                # a cut or dissolve: at least this much at its peak ...
    "live_cut_frames": 8,
    "live_cut_big": 25.0,                # a cut to another scene (vs camera movement over more frames)
    "tail_seconds": [5.0, 0.0],          # tape file = aired part + this tail; tried in order
    "window_before": 300,                 # seconds before the write time the airing may start
    "window_after": 120,
    "window_after_wide": 300,             # 正常範圍找不到時，放寬到寫入後這麼多秒再找一次
    "window_back_to_show": True,          # 還找不到：往前放寬到寫入那一節的開頭（晚寫入的稿）
    "show_lead_seconds": 600,             # 節開頭再往前這麼多秒（整理工具會提早換節）
    "window_back_max": 3600,              # 往前最多放寬這麼多秒
    "cut_reairs": True,                   # 同一天在別節又寫一次（抓新）另剪一支
    "prev_day_draft": True,               # 前一天寫過又抓新：只給草稿不出片，按「對」才出片（False＝當重播跳過）
    "window_back_near": 600,              # 節次開頭超過 window_back_max 時改從正常範圍再往前這麼多秒
    "manual_window_before": 7200,         # manual writes are made later, in batches
    "manual_window_after": 300,
    "match_min": 0.6,
    "match_margin": 0.15,                 # another written story's bar this close: keyframe not counted
    "others_window": 900,                 # other written stories this close in time are told apart
    "chain_gap": 60.0,                   # seconds without this story's bar that still belong to one airing
    "chain_min": 6.0,
    "start_before_bar": 8.0,              # the start change may come this long before the first bar seen
    "end_after_bar": 12.0,                # the end change may come this long after the last bar seen
    "lead_max": 75.0,                     # the bar may show this long before the start (studio lead-in)
    "draft_lead_max": 180.0,              # 找不到時放寬導言再找一次（找到的當草稿）；0＝不放寬
    "draft": True,                        # 切不出來的也從最接近播出的地方剪一份草稿，放待確認
    "draft_live_seconds": 120.0,          # 沒有帶長（LIVE）的草稿長度
    "draft_credit": True,                 # 沒標題條的草稿：用片尾「…報導」字卡找播出位置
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
    "end_without_picture_range": [-1.5, 6.0],   # tape end allowed vs last tag time
    "start_from_end": True,               # no start change: start = picture end - tape length, snapped
    "start_snap": 1.0,
    "length_min": 20.0,
    "length_max": 330.0,
    "tape_wait_minutes": 180,             # give up waiting for the 2B scan after this
    "recording_settle_seconds": 20,       # a segment is complete this long after its 10 minutes end
    "poll_seconds": 20,
    "proxy": True,                        # 錄影錄完就轉預覽檔，剪輯頁點了就播
    "deliver_root": "",                   # 上傳資料夾（MMDD早播／MMDD晚播）；空的＝不複製
    "proxy_cq": 32,                       # 預覽檔壓縮值（-g 15：32 約 13 GB/天、36 約 8–9 GB/天）
    "index_threads": 3,
    "ocr_workers": 6,
    "clip_keep_days": 3,                  # 成品日期資料夾（MMDD）保留幾天，0＝不刪
    "old_keep_days": 7,                   # 舊版\ keeps replaced clips this many days
    "render_threads": 3,                  # clips rendered at the same time
    "top_min_chars": 4,                   # top-left title reading shorter than this is ignored
    "top_match_min": 0.5,                 # top-left titles are read worse than bars
    "rise_check": True,                   # several starts fit: keep where 天標/location tag comes up
    "rise_before": 4.5,                   # look this far before a start for the title already on screen
    "rise_after": 4.0,
    "others_after": 3.5,
    "credit_words": ["報導"],
    "others_min_chars": 10,
    "end_snap": True,                     # head-matched stories: end at picture cut near tape - safety
    "end_snap_before": 0.8,               # look this far before tape - safety
    "end_snap_after": 1.6,                # and this far after
    "early_cut": True,                    # cut as soon as 2B first frame is found and story recorded
    "head_match": True,                   # use the tape's first clean frame from 2B scan when present
    "head_coarse_min": 0.5,               # keyframes this alike are places to look closer
    "head_places": 6,
    "head_support_seconds": 30.0,
    "head_support_min": 3,
    "head_cluster": 20.0,                 # alike points this close are one held picture: earliest = start
    "head_match_min": 0.9,                # one of the two thumbnails this alike (middle of picture)
    "head2_match_min": 0.7,               # and the other at least this (may fall in a dissolve)
    "head2_alone_min": 0.97,              # or the second this alike alone (first frame a fade)
    "head_repeat": True,                  # looped tape: start at first round of its first shot
    "head_dissolve_min": 0.6,             # 同上，首幀前後幾格至少這麼像（半透明疊著）
    "head_bar_places": True,              # nothing found: look frame by frame after bar comes up
    "late_write_seconds": 240,            # written this much after tool took it in as aired
    "late_write_max_seconds": 1800,
    "head_clean": True,                   # 開頭幾格還疊著主播（溶接）：起點往後移到乾淨格
    "start_trim_frames": 1,               # 自動剪起點往後收 N 格（防單格主播殘影）
    "head_clean_max_frames": 6,           # 最多往後移這麼多格（0.2 秒）
    "head_clean_prev": 0.5,               # 第 0 格跟前畫面至少這麼像才算疊著主播
    "head_clean_drop": 0.3,               # 乾淨格跟主播相似度比第 0 格低這麼多
    "head_clean_drop_same": 0.15,         # 第 0 格整格就是主播時，掉這麼多就算切過去了
    "head_clean_dissolve_frames": 3,      # 溶接殘影最多這麼多格
    "head_clean_sudden": 0.92,            # 乾淨格跟 2 格前低於此值：突然切換而非慢搖鏡
    "head_clean_steady": 0.95,            # 乾淨格跟下一格至少這麼像（非溶接中）
    "head_clean_alpha_min": 0.08,         # 線性溶接殘影權重達此值（8%）就繼續往後找乾淨格
    "head_clean_orth_max": 0.35,          # 非線性正交殘差上限（擋掉搖鏡／移動畫面，避免誤切）
    "head_clean_min_diff": 12.0,          # 前後畫面遮罩區 RMS 灰階差下限（避免同畫面微晃誤判）
    "head_clean_max_ab_corr": 0.80,       # 前後參考畫面相關係數上限（同鏡頭微移不當場景切換）
    "head_hold": 0.01,                    # held picture: take first frame this close to best
    "edge_change_min": 20.0,              # a start must change picture edges this much (0-255 gray)
    "edge_after": 2.0,                    # drop start whose bar is still another story's this long after
    "xml_refresh_minutes": 10,            # rundown XML (for 天標) refresh interval
    "render": True,
    "watch_from": "07:00",
    "watch_until": "01:00",               # sync run cutoff time of day; "" = no end
    "watch_grace_minutes": 40,            # keep going past watch_until for waiting stories
    "inews_length": True,                 # no 2B tape: cut with iNEWS's tape length and the bar
    "tail_check": True,                   # 2B tail frame check: clip end must show it, else 待確認
    "tail_check_window": 3.0,             # search +/- around start + tail_offset
    "tail_match_min": 0.9,
    "tail_shift_max": 1.0,
    "inews_length_after_minutes": 2,      # wait this long for 2B (30s scan) before falling back to iNEWS length
    "live_fallback_after_minutes": 2,     # no 2B after this long (weather non-prerecorded / no-length clip) -> LIVE
    "no_tape_as_live": True,              # 播出後無 2B 且無 iNEWS 帶長時改走 LIVE 標題條剪，不等滿 180 分鐘
    "collab_title_sync": True,            # 讀取協作文件修改後的最新標題（如人工加【淑麗氣象】）同步檔名
    "collab_title_settle_seconds": 20.0,  # 已出片檔改名前確認協作文件標題穩定這麼久（防打字中途改名）
}

WAIT = "等待中"
DONE = "已剪輯"
SKIP = "不處理"
NOCLIP = "不出片"
DRAFT = "草稿"                            # Record.check: cut points are a guess, waits for a person
NOT_SEEN = "畫面上找不到這則（可能沒播）"   # NOCLIP reason: no bar, first frame or credit seen at all
CUTTABLE = "可剪"                         # decided, render pending / disabled
RERUN_STYLES = ("重播", "預錄")           # same rerun/prerecorded family as app/src/logic/inews.js

# Per-machine settings preserved across CONFIG_VERSION upgrades.
LOCAL_KEYS = {"output_root", "recording_root", "ffmpeg", "bar_png", "tape_dir", "rundown_url", "deliver_root",
              "index_threads", "ocr_workers", "render_threads"}
CONFIG_VERSION = 1

ENV_KEYS = {
    "output_root": "NEWS_CUT_ROOT",
    "recording_root": "NEWS_CUT_RECORDINGS",
    "ffmpeg": "NEWS_CUT_FFMPEG",
    "bar_png": "NEWS_CUT_BAR",
    "tape_dir": "NEWS_CUT_TAPES",
    "rundown_url": "NEWS_CUT_RUNDOWN_URL",
    "deliver_root": "NEWS_CUT_DELIVER",
}


def load_config(root: Path) -> dict:
    # Keep env overrides (e.g. NEWS_CUT_FFMPEG) in memory only so config.json stays portable and hot-reloadable.
    cfg = dict(DEFAULTS)
    path = root / "config.json"
    saved = read_json_dict(path) if path.exists() else {}
    stale = saved.get("config_version", 0) < CONFIG_VERSION
    if stale:
        saved = {k: v for k, v in saved.items() if k in LOCAL_KEYS}
    cfg.update(saved)
    cfg["config_version"] = CONFIG_VERSION
    if stale or set(DEFAULTS) - set(saved):
        write_json(path, cfg, indent=2)
    for key, env in ENV_KEYS.items():
        if os.environ.get(env, "").strip():
            cfg[key] = os.environ[env].strip()
    return cfg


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
    tape_modified: str = ""          # 2B 帶子修改時間（YYYY-MM-DD HH:MM:SS），判斷同節次抓新有沒有新帶子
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
    finished: str = ""               # when the clip was written to E: (or given up on)
    check: str = ""                  # 2B tail frame check: "對上" / "對不上" / ""
    hold: bool = False               # 前一天寫過又抓新：只算起訖不出片，剪輯頁按「對」才出片
    replace_old: str = ""            # 同節次抓新跨 WAIT 輪次保留的舊成品路徑，成功出片時歸檔進 舊版\
    aired: str = ""                  # 播出時間（HH:MM:SS，跨午夜 >= 24），供等待中手動介入定位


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


def show_start(show: str) -> float | None:
    """"0700" -> 25200 (seconds from the day's midnight; "2400" = 86400). Not a show folder: None."""
    if not (len(show) == 4 and show.isdigit()):
        return None
    return int(show[:2]) * 3600 + int(show[2:]) * 60


def day_clock(when: datetime, day: date) -> str:
    """"HH:MM:SS" counted from `day`'s midnight: early next morning is 24:00-25:59."""
    s = int((when - datetime.combine(day, datetime.min.time())).total_seconds())
    return f"{s // 3600:02d}:{s % 3600 // 60:02d}:{s % 60:02d}" if s >= 0 else f"{when:%H:%M:%S}"


def slug_core(slug: str) -> str:
    """`合成工地事故1800` and `合成工地事故1700` are the same story in two shows."""
    return re.sub(r"\d{2,4}$", "", re.sub(r"^\([^)]*\)", "", slug)).strip()


def state_path(root: Path, day: date) -> Path:
    return root / "state" / f"{day:%Y%m%d}.json"


def load_state(root: Path, day: date) -> dict[str, dict]:
    return read_json_dict(state_path(root, day))


def save_state(root: Path, day: date, recs: dict[str, Record]) -> None:
    write_json(state_path(root, day), {k: asdict(v) for k, v in recs.items()})


__all__ = [
    "CONFIG_VERSION",
    "CUTTABLE",
    "DEFAULTS",
    "DONE",
    "DRAFT",
    "ENV_KEYS",
    "LOCAL_KEYS",
    "Logger",
    "NOCLIP",
    "NOT_SEEN",
    "RERUN_STYLES",
    "Record",
    "SKIP",
    "WAIT",
    "archive_old_clip",
    "day_clock",
    "load_config",
    "load_state",
    "read_json_dict",
    "save_state",
    "show_start",
    "slug_core",
    "state_path",
    "write_json",
]
