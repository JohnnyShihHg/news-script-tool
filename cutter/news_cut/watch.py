"""Watch loop, heartbeat status file, and multi-day CLI runner."""
from __future__ import annotations

import os
import threading
import time
import traceback
from datetime import date, datetime, timedelta
from pathlib import Path

from . import __version__ as CUTTER_VERSION, sources
from .cut_config import (CUTTABLE, DEFAULTS, DONE, Logger, NOCLIP, SKIP, WAIT,
                         day_clock, load_config, load_state, state_path)
from .index import Index
from .recording import day_segments, read_json_dict, write_json
from .review import apply_requests, cleanup, load_reviews, pending_request_keys, promote_confirmed

WATCH_STATUS = "watch.json"      # the script tool's 剪輯 page reads this: is the watch running?
WATCH_STOP = "watch.stop"        # the page drops this to ask the watch to stop after the current round
WATCH_HANDOFF = "watch.handoff"  # the page drops this before restarting an outdated watch to preserve `since`
WATCH_BEAT_SECONDS = 15
WATCH_FRESH_SECONDS = 60         # older status means watch is gone (crashed, killed, PC off)
WATCH_LOOKBACK_MINUTES = 10      # look back before show hour start to catch just-aired stories


def watch_version() -> str:
    """Return running cutter/app version for watch.json stale-process detection."""
    return os.environ.get("NEWS_CUT_APP_VERSION", "").strip() or CUTTER_VERSION


def watch_waiting_slugs(root: Path, day0: date, recs: dict) -> list[str]:
    """Return deduped, order-preserving slugs keeping watch alive past `watch_until`."""
    waiting: list[str] = []
    seen: set[str] = set()
    for r in recs.values():
        if r.status == WAIT and r.slug and r.slug not in seen:
            seen.add(r.slug)
            waiting.append(r.slug)
    for d_chk in (day0 - timedelta(days=1), day0):
        for slug in sorted(pending_request_keys(root, d_chk)):
            if slug and slug not in seen:
                seen.add(slug)
                waiting.append(slug)
    return waiting


def run_days(days: list[date], redo: bool, render_override: bool | None = None, only: set[str] | None = None) -> None:
    from .auto import process_day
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


def watch_status(root: Path) -> dict:
    return read_json_dict(root / WATCH_STATUS)


def watch_since(prev: dict, started: datetime, watch_from: str, day0: date | None = None, *, handoff: bool = False) -> str:
    """Start clock for watch: current show hour minus lookback (>= watch_from), or reuse crashed/handoff run's `since`."""
    day0 = day0 or started.date()
    prev_reason = str(prev.get("reason") or "")
    same_day_handoff = (
        prev.get("state") == "stopped"
        and (
            handoff
            or bool(prev.get("handoff"))
            or bool(prev.get("restart"))
            or "平滑重啟" in prev_reason
            or "升級交棒" in prev_reason
        )
    )
    if (prev.get("state") in ("running", "crashed") or same_day_handoff) \
            and prev.get("day") == day0.isoformat() and prev.get("since"):
        return str(prev["since"])
    t = started.replace(minute=0, second=0, microsecond=0) - timedelta(minutes=WATCH_LOOKBACK_MINUTES)
    own = "00:00" if t < datetime.combine(day0, datetime.min.time()) else day_clock(t, day0)[:5]
    return max(own, watch_from) if watch_from else own


def _hhmm(text: str) -> timedelta:
    t = datetime.strptime(text, "%H:%M")
    return timedelta(hours=t.hour, minutes=t.minute)


def watch_end(day0: date, since: str, until: str) -> datetime | None:
    """Return watch stop datetime; until <= since means next calendar morning (e.g. 07:00 -> 01:00)."""
    if not until:
        return None
    end = datetime.combine(day0, datetime.min.time()) + _hhmm(until)
    return end + timedelta(days=1) if watch_crosses_midnight(since, until) else end


def watch_crosses_midnight(since: str, until: str) -> bool:
    return bool(since and until and until <= since)


def _other_watch_exists(status: dict) -> bool:
    """On the same PC check whether that PID is still alive (run_watch.cmd restarts within 10s before beat expires)."""
    if status.get("host") != os.environ.get("COMPUTERNAME", "") or os.name != "nt":
        return True
    pid = int(status.get("pid") or 0)
    if pid <= 0:
        return False
    import ctypes
    from ctypes import wintypes
    k = ctypes.WinDLL("kernel32", use_last_error=True)
    k.OpenProcess.argtypes = [wintypes.DWORD, wintypes.BOOL, wintypes.DWORD]
    k.OpenProcess.restype = wintypes.HANDLE
    k.WaitForSingleObject.argtypes = [wintypes.HANDLE, wintypes.DWORD]
    k.WaitForSingleObject.restype = wintypes.DWORD
    k.CloseHandle.argtypes = [wintypes.HANDLE]
    k.CloseHandle.restype = wintypes.BOOL
    h = k.OpenProcess(0x00100000, False, pid)   # SYNCHRONIZE
    if not h:
        return ctypes.get_last_error() == 5     # ERROR_ACCESS_DENIED: process exists under higher privilege
    try:
        return k.WaitForSingleObject(h, 0) == 0x102                    # WAIT_TIMEOUT = still running
    finally:
        k.CloseHandle(h)


def watch_alive(status: dict, now: float | None = None) -> bool:
    """Running = says so and its heartbeat is fresh."""
    fresh = (now or time.time()) - float(status.get("beat", 0)) < WATCH_FRESH_SECONDS
    return status.get("state") == "running" and fresh


class _Status:
    """Writes root/watch.json every WATCH_BEAT_SECONDS from a thread, whole or not at all."""

    def __init__(self, root: Path, base: dict):
        self.root, self.info, self._stop = root, dict(base), threading.Event()
        self._lock = threading.Lock()
        self.write()
        self._t = threading.Thread(target=self._run, daemon=True)
        self._t.start()

    def write(self, **changes) -> None:
        with self._lock:
            self.info.update(changes, beat=time.time())
            snapshot = dict(self.info)
            try:
                write_json(self.root / WATCH_STATUS, snapshot, indent=None)
            except OSError:
                pass                         # page marks stopped after 60s; watch keeps running

    def _run(self) -> None:
        while not self._stop.wait(WATCH_BEAT_SECONDS):
            self.write()

    def close(self, **changes) -> None:
        self._stop.set()
        self._t.join(timeout=5)
        self.write(**changes)


def maintain_day_post_process(
    root: Path,
    d_chk: date,
    is_prev_day: bool,
    cfg: dict,
    log,
    now: datetime,
    *,
    run_deliver: bool = True,
) -> None:
    """Sync collab titles, render confirmed holds, promote confirmed clips, and optionally deliver for one day."""
    if is_prev_day and not state_path(root, d_chk).exists():
        return
    from dataclasses import asdict
    from . import deliver
    from .auto import Record, render_confirmed_holds, sync_collab_titles, write_report

    st, rv = load_state(root, d_chk), load_reviews(root, d_chk)
    st_changed = False
    report_dirty = False
    if is_prev_day:
        if cfg.get("collab_title_sync", True):
            ct = sources.load_collab_titles(d_chk)
            if ct:
                prev_recs = {k: Record(**v) for k, v in st.items()}
                if sync_collab_titles(prev_recs, ct, log, now_ts=time.time(),
                                      settle_seconds=float(cfg.get("collab_title_settle_seconds", 20.0))):
                    st = {k: asdict(v) for k, v in prev_recs.items()}
                    st_changed = True
                    report_dirty = True
        if render_confirmed_holds(root, d_chk, st, rv, cfg, log, now):
            st_changed = True
            report_dirty = True
    if promote_confirmed(root, st, rv, log):
        st_changed = True
    if st_changed:
        write_json(state_path(root, d_chk), st)
    if report_dirty:
        write_report(root, d_chk, {k: Record(**v) for k, v in st.items()})
    if run_deliver:
        deliver.sync_delivered_names(root, d_chk, st, cfg["deliver_root"], log)
        deliver.run(root, d_chk, st, rv, cfg["deliver_root"], log)


def watch() -> None:
    from .auto import process_day
    root = Path(DEFAULTS["output_root"])
    log = Logger(root)
    # Ignore console signals so watch stops only via watch.stop (between rounds) or process termination.
    import signal
    for sig in ("SIGINT", "SIGBREAK"):
        if hasattr(signal, sig):
            signal.signal(getattr(signal, sig), signal.SIG_IGN)
    other = watch_status(root)
    if watch_alive(other) and other.get("pid") != os.getpid() and _other_watch_exists(other):
        log(f"同步模式沒有啟動：已經有一個在跑（{other.get('host', '?')} pid {other.get('pid')}，{other.get('started', '')} 開始）")
        return
    stop_flag = root / WATCH_STOP
    if stop_flag.exists():
        stop_flag.unlink()
    handoff_flag = root / WATCH_HANDOFF
    handoff_start = os.environ.get("NEWS_CUT_WATCH_HANDOFF", "").strip() == "1"
    if handoff_flag.exists():
        handoff_start = True
        try:
            handoff_flag.unlink()
        except OSError:
            pass
    cfg0 = load_config(root)
    started = datetime.now()
    # Pin broadcast day (02:00 boundary) at startup so 00:03 restarts stay on the 24-show day.
    day_start = sources.day_start()
    day0 = sources.broadcast_day(started, day_start)
    since = watch_since(other, started, cfg0["watch_from"], day0, handoff=handoff_start)
    status = _Status(root, {"state": "running", "pid": os.getpid(), "host": os.environ.get("COMPUTERNAME", ""),
                            "version": watch_version(), "handoff": False,
                            "started": f"{started:%Y-%m-%d %H:%M:%S}", "day": day0.isoformat(), "since": since,
                            "from": cfg0["watch_from"], "until": cfg0["watch_until"], "round": "", "ended": "",
                            "reason": ""})
    log(f"同步模式啟動（補 {since} 之後寫入的稿）")
    index = None
    try:
        (root / "delivered" / "active.json").unlink()
    except OSError:
        pass
    main_wake = threading.Event()
    from . import deliver, proxy
    from .render import has_nvenc
    previews = proxy.Worker(root, day0, since, load_config, day_segments, has_nvenc, log)
    previews.start()
    deliverer = deliver.Worker(root, day0, load_config, log, main_wake=main_wake)
    deliverer.start()
    crashed = False
    handoff_stop = False
    end_reason = ""
    try:
        while True:
            cfg = load_config(root)                # re-read every round for live parameter tuning
            if index is None or index.threads != cfg["index_threads"] or index.ocr_workers != cfg["ocr_workers"]:
                if index:
                    index.close()
                index = Index(root / "cache", cfg["ffmpeg"], cfg["index_threads"], log, cfg["ocr_workers"])
            now = datetime.now()
            recs = {}
            try:
                if apply_requests(root, cfg, log, now):
                    deliverer.notify()
            except Exception:
                log(f"人工重剪處理失敗\n{traceback.format_exc()}")
            if now.minute == 0 and now.second < cfg["poll_seconds"] + 5:
                try:
                    cleanup(root, cfg["old_keep_days"], cfg["clip_keep_days"], log)
                except OSError:
                    log(f"清理舊版失敗\n{traceback.format_exc()}")
            if not cfg["watch_until"]:
                cur_day = sources.broadcast_day(now, day_start)
                if cur_day != day0:
                    day0 = cur_day
                    since = cfg["watch_from"] or "00:00"
                    previews.day0, previews.since = day0, since
                    deliverer.day0 = day0
                    deliverer.notify()
                    status.write(day=day0.isoformat(), since=since)
            for d in (day0,):
                try:
                    segs = day_segments(d, cfg["recording_root"])
                    done = (now - datetime.combine(d, datetime.min.time())).total_seconds()
                    index.ensure([s for s in segs if done - 1800 <= s.start + 600 + cfg["recording_settle_seconds"] <= done
                                  and s.start + 600 > 0])
                except Exception:
                    log(f"預先索引 {d} 失敗\n{traceback.format_exc()}")
                try:
                    # Convert post-midnight watch_until (e.g. 01:00 -> 25:00) to match day_clock during grace period.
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
                    # Also maintain yesterday so morning reviews of the 24-show are not missed.
                    for d_chk in (d - timedelta(days=1), d):
                        maintain_day_post_process(root, d_chk, d_chk != d, cfg, log, now, run_deliver=False)
                    deliverer.notify()
                except Exception:
                    log(f"複製到上傳資料夾失敗\n{traceback.format_exc()}")
            status.write(round=f"{datetime.now():%H:%M:%S}", **{"from": cfg["watch_from"], "until": cfg["watch_until"]})
            end = watch_end(day0, cfg["watch_from"], cfg["watch_until"])
            if end and now >= end:
                waiting = watch_waiting_slugs(root, day0, recs)
                if not waiting or now >= end + timedelta(minutes=cfg["watch_grace_minutes"]):
                    try:
                        # Synchronously flush pending deliveries before closing the worker thread.
                        for d_chk in (day0 - timedelta(days=1), day0):
                            maintain_day_post_process(root, d_chk, d_chk != day0, cfg, log, now, run_deliver=True)
                    except Exception:
                        log(f"收工前同步搬移失敗\n{traceback.format_exc()}")
                    end_reason = f"同步模式結束（作業到 {cfg['watch_until']}）" + (f"，還在等待：{'、'.join(waiting)}" if waiting else "")
                    log(end_reason)
                    return
            wake_flag = root / "delivered" / ".wake"
            for _ in range(max(int(cfg["poll_seconds"]), 1)):
                if stop_flag.exists():
                    break
                if main_wake.is_set():
                    main_wake.clear()
                    break
                if wake_flag.exists():
                    try:
                        wake_flag.unlink()
                    except OSError:
                        pass
                    break
                time.sleep(1)
            if stop_flag.exists():
                stop_text = ""
                try:
                    stop_text = stop_flag.read_text(encoding="utf-8")
                except OSError:
                    stop_text = ""
                if "handoff" in stop_text.lower() or "平滑重啟" in stop_text:
                    handoff_stop = True
                    end_reason = "版本更新平滑重啟"
                    log("同步模式結束（版本更新平滑重啟）")
                else:
                    end_reason = "從剪輯頁停止"
                    log("同步模式結束（從剪輯頁停止）")
                return
    except BaseException as e:
        crashed = True
        end_reason = f"出錯停止：{e!r}"
        raise
    finally:
        previews.stop.set()
        deliverer.close(timeout=10)
        try:
            (root / "delivered" / "active.json").unlink()
        except OSError:
            pass
        status.close(
            state="crashed" if crashed else "stopped",
            ended=f"{datetime.now():%Y-%m-%d %H:%M:%S}",
            reason=end_reason,
            handoff=handoff_stop,
        )
        if stop_flag.exists():
            try:
                stop_flag.unlink()
            except OSError:
                pass
        if index:
            index.close()
