"""Hand review from the script tool's 剪輯 page (spec: 剪輯頁_規格.md §3).

The page never writes the state file (the watch rewrites it every round). It drops files instead:
  requests\\YYYYMMDD\\<slug>__<stamp>.json   re-cut with these start/end (seconds from that day's midnight)
  review\\YYYYMMDD\\<slug>.json              this clip was checked: "對" or "重剪"
The watch handles requests before each round; done ones move to requests\\YYYYMMDD\\done\\ with
<name>.result.json beside them.
"""
from __future__ import annotations

import re
import os
import shutil
import subprocess
import tempfile
import threading
import time
from concurrent.futures import ThreadPoolExecutor
from dataclasses import asdict
from datetime import date, datetime, timedelta
from pathlib import Path

from .recording import (FRAME, HALF_FRAME, NO_WINDOW, archive_old_clip, concat_list, covering, ffmpeg_timeout,
                        ffprobe_keyframes, format_clock, frame_time, open_range_args, read_json_dict,
                        ready_until, segments_between, write_json)
from .render import has_nvenc, render, render_atomic, safe_name

HUMAN = "人工"                 # Record.check of a clip cut by hand: never recomputed
PREVIEW_DIR = Path(tempfile.gettempdir()) / "news-cut-preview"
MIN_CLAMPED_PREVIEW_SECONDS = 3.0


def load_reviews(root: Path, day: date) -> dict[str, dict]:
    out: dict[str, dict] = {}
    folder = root / "review" / f"{day:%Y%m%d}"
    if folder.is_dir():
        for p in folder.glob("*.json"):
            o = read_json_dict(p)
            if "slug" in o:
                out[o["slug"]] = o
    return out


def _clear_deliver_stop(root: Path, day: date, slug: str) -> None:
    """Clear `deliver: 'stop'` after a successful new manual re-cut so the new version can deliver."""
    folder = root / "review" / f"{day:%Y%m%d}"
    if not folder.is_dir():
        return
    for p in folder.glob("*.json"):
        o = read_json_dict(p)
        if o.get("slug") != slug:
            continue
        if o.get("deliver") == "stop":
            o.pop("deliver", None)
            write_json(p, o)
        return


def _pending(folder: Path) -> list[tuple[Path, dict]]:
    out = []
    for p in sorted(folder.glob("*.json")):
        if p.name.endswith((".result.json", ".wait.json")):
            continue
        o = read_json_dict(p)
        if o:
            out.append((p, o))
    return out


def pending_request_keys(root: Path, day: date) -> set[str]:
    """Return rec_keys that currently have an unresolved manual request (including `.wait.json` ones)."""
    folder = root / "requests" / f"{day:%Y%m%d}"
    if not folder.is_dir():
        return set()
    return {
        str(o.get("slug") or "").strip()
        for _p, o in _pending(folder)
        if str(o.get("slug") or "").strip()
    }


def _finish(p: Path, result: dict, *, now: datetime | None = None) -> bool:
    """Move request `p` to `done/` and write its result; return False if already cancelled/removed."""
    wait = p.with_name(p.stem + ".wait.json")
    if not p.exists():
        try:
            if wait.exists():
                wait.unlink()
        except OSError:
            pass
        return False
    done = p.parent / "done"
    done.mkdir(exist_ok=True)
    try:
        os.replace(p, done / p.name)
    except FileNotFoundError:
        try:
            if wait.exists():
                wait.unlink()
        except OSError:
            pass
        return False
    ts = now or datetime.now()
    write_json(done / (p.stem + ".result.json"), {**result, "finished": f"{ts:%Y-%m-%d %H:%M:%S}"})
    try:
        if wait.exists():
            wait.unlink()
    except OSError:
        pass
    return True


def apply_requests(root: Path, cfg: dict, log, now: datetime, days_back: int = 3) -> int:
    """Re-cut every pending request whose recording is complete. Returns how many were cut."""
    from .auto import Record, day_segments, load_state, recording_ready, save_state, write_report, DONE
    cut = 0
    for k in range(days_back):
        day = now.date() - timedelta(days=k)
        folder = root / "requests" / f"{day:%Y%m%d}"
        if not folder.is_dir():
            continue
        reqs = _pending(folder)
        if not reqs:
            continue
        latest: dict[str, tuple[Path, dict]] = {}
        for p, o in reqs:                       # several for one slug: the last sent wins
            s = o.get("slug", "")
            if s in latest and str(latest[s][1].get("at", "")) <= str(o.get("at", "")):
                _finish(latest[s][0], {"ok": False, "error": "被較新的重剪需求取代"}, now=now)
            elif s in latest:
                _finish(p, {"ok": False, "error": "被較新的重剪需求取代"}, now=now)
                continue
            latest[s] = (p, o)
        state = load_state(root, day)
        segs = day_segments(day, cfg["recording_root"])
        changed = False
        for slug, (p, o) in latest.items():
            try:
                start = float(o["start"])
                # frames (spec §4.4.1 rule 4) win over end: the page counts frames, end is for people
                end = start + int(o["frames"]) * FRAME if o.get("frames") else float(o["end"])
            except (KeyError, TypeError, ValueError):
                _finish(p, {"ok": False, "error": "需求檔缺起點或終點"}, now=now)
                continue
            frames = max(round((end - start) / FRAME), 1)
            if slug not in state:
                _finish(p, {"ok": False, "error": f"{day:%m/%d} 的剪輯狀態裡沒有 {slug}"}, now=now)
                continue
            if not 3.0 <= end - start <= 900.0:
                _finish(p, {"ok": False, "error": f"長度 {end - start:.1f} 秒不在 3～900 秒"}, now=now)
                continue
            if not recording_ready(segs, start, end, day, now, cfg["recording_settle_seconds"]):
                if not p.exists():
                    log(f"人工重剪已取消，略過寫入等待檔：{slug}")
                    continue
                write_json(p.with_name(p.stem + ".wait.json"), {"waiting": "ch04 錄影還沒錄完這段，錄完自動出片"})
                continue
            wait_p = p.with_name(p.stem + ".wait.json")
            try:
                wait_p.unlink()
            except FileNotFoundError:
                pass
            except OSError:
                pass
            if not p.exists():
                log(f"人工重剪已取消，略過：{slug}")
                continue
            rec = Record(**state[slug])
            folder_out = root / f"{day:%m%d}" / (rec.show or "未知節次")
            out = folder_out / (safe_name(rec.title or rec.slug) + ".mp4")
            archive_cands: list[Path] = []
            seen_archive: set[str] = set()
            for raw_old in (rec.output, rec.replace_old):
                if not raw_old:
                    continue
                cand = Path(raw_old)
                if not cand.exists():
                    continue
                norm = os.path.normcase(str(cand.resolve()))
                if norm in seen_archive:
                    continue
                seen_archive.add(norm)
                archive_cands.append(cand)
            before = f"{rec.start_clock}–{rec.end_clock}" if rec.start is not None else "沒有成品"
            try:
                archived = render_atomic(
                    segs, start, end, cfg["bar_png"], out, cfg["ffmpeg"],
                    day_dir=root / f"{day:%m%d}",
                    archive_paths=tuple(archive_cands),
                    render_fn=render,
                    archive_fn=archive_old_clip,
                    log=log,
                )
            except Exception as e:  # noqa: BLE001 — reported back to the page and the log
                _finish(p, {"ok": False, "error": f"出片失敗：{e}"}, now=now)
                log(f"人工重剪失敗 {slug}：{e}")
                continue
            by = o.get("by", "")
            rec.start, rec.end = round(start, 3), round(end, 3)
            rec.start_clock, rec.end_clock = format_clock(start), format_clock(end)
            rec.status, rec.reason, rec.check, rec.output = DONE, "", HUMAN, str(out)
            rec.hold, rec.replace_old = False, ""
            rec.picture_end = None
            rec.finished = f"{now:%Y-%m-%d %H:%M:%S}"
            if archived:
                rec.notes.append(f"舊版已移至 舊版\\{'、'.join(a.name for a in archived)}")
            rec.notes.append(f"人工重剪（{by} {o.get('at', '')}，原本 {before}）")
            try:
                fc = frame_check(segs, start, frames, out, cfg["ffmpeg"])
            except Exception as e:  # noqa: BLE001 — the clip is out; the check failing is reported, not fatal
                fc = {"result": "無法檢查", "error": str(e)}
            rec.notes.append(f"頭尾格比對：{fc['result']}" + (
                f"（頭 {fc.get('head')}／偏 {fc.get('head_offset')} 格，尾 {fc.get('tail')}／偏 {fc.get('tail_offset')} 格）"
                if "head" in fc and "tail" in fc else f"（{fc.get('error', '')}）"))
            state[slug] = asdict(rec)
            changed = True
            cut += 1
            _clear_deliver_stop(root, day, slug)
            if not _finish(p, {"ok": True, "output": str(out), "start": rec.start, "end": rec.end, "frames": frames,
                               "frame_check": fc}, now=now):
                log(f"人工重剪完成但需求檔已取消，已同步狀態維持磁碟一致：{slug} → {out}")
            else:
                log(f"人工重剪 {slug} {rec.start_clock}-{rec.end_clock} → {out}")
        if changed:
            recs = {k2: Record(**v) for k2, v in state.items()}
            save_state(root, day, recs)
            write_report(root, day, recs)
    return cut


def _gray_frames(args: list[str], ffmpeg: str) -> list[bytes]:
    from .headmatch import decode_gray
    return decode_gray(args, ffmpeg)


def frame_check(segs, start: float, frames: int, out: Path, ffmpeg: str, near: int = 3) -> dict:
    """Are the clip's first and last frames the requested ones (spec §4.4.1 rule 3)?

    Each end of the clip is compared with ch04 frames ±`near` around where it should be. 對上 only when the
    likeliest is exactly the requested frame and alike ≥ 0.9; "the likeliest" matters because neighbouring
    frames of a still shot are ≥ 0.9 too. Ties (a still picture) count for the requested frame."""
    from .headmatch import corr
    work = Path(tempfile.mkdtemp(prefix="newscut_"))
    try:
        first = frame_time(segs, start)
        ends = {"head": (first, _gray_frames(["-i", str(out), "-frames:v", "1"], ffmpeg)),
                "tail": (first + (frames - 1) * FRAME, _gray_frames(["-sseof", "-1", "-i", str(out)], ffmpeg)[-1:])}
        result: dict = {"result": "對上"}
        for name, (t, got) in ends.items():
            src = _gray_frames(open_range_args(segs, t - near * FRAME, t + (near + 1) * FRAME, work), ffmpeg)
            if not got or len(src) < near + 1:
                return {"result": "無法檢查", "error": f"{name} 讀不到畫面"}
            scores = [corr(got[0], s) for s in src]
            best = max(range(len(scores)), key=lambda i: (scores[i], -abs(i - near)))
            if scores[near] >= scores[best] - 1e-3:
                best = near
            result[name] = round(scores[near], 3)
            result[f"{name}_offset"] = best - near          # frames: + = the clip has a later frame
            if best != near or scores[near] < 0.9:
                result["result"] = "對不上"
        return result
    finally:
        shutil.rmtree(work, ignore_errors=True)


_MOVE_FAILED: set[str] = set()


def promote_confirmed(root: Path, state: dict[str, dict], reviews: dict[str, dict], log) -> bool:
    """Clips marked 「對」 that sit in MMDD\\待確認\\<show>: move them to MMDD\\<show> (12/10 使用者要求).
    A clip already there with that name goes to MMDD\\舊版. Updates `state` in place; True when it changed.
    A file open in a player cannot move: said once, tried again every round."""
    changed = False
    for slug, rec in state.items():
        if rec.get("status") != "已剪輯" or (reviews.get(slug) or {}).get("verdict") != "對":
            continue
        src = Path(rec.get("output") or "")
        if src.parent.parent.name != "待確認" or not src.is_file():
            continue
        day_dir = src.parent.parent.parent
        dest = day_dir / src.parent.name / src.name
        try:
            dest.parent.mkdir(parents=True, exist_ok=True)
            archive_old_clip(day_dir, dest)
            os.replace(src, dest)
        except OSError as e:
            if str(src) not in _MOVE_FAILED:
                _MOVE_FAILED.add(str(src))
                log(f"沒能從待確認移出 {slug}：{e}（檔案可能開著，下一輪再試）")
            continue
        rec["output"] = str(dest)
        rec.setdefault("notes", []).append("人工確認「對」，從待確認移到節次資料夾")
        log(f"已從待確認移到節次資料夾 {slug} → {dest}")
        changed = True
    return changed


def clip_day(name: str, today: date) -> date | None:
    """`MMDD` folder → its date (the latest one not after today; 1231 seen on 01/02 is last year)."""
    if not re.fullmatch(r"\d{4}", name):
        return None
    for year in (today.year, today.year - 1):
        try:
            d = date(year, int(name[:2]), int(name[2:]))
        except ValueError:
            return None
        if d <= today:
            return d
    return None


def old_clip_days(root: Path, keep: int, today: date) -> list[Path]:
    """Day folders (clips, 待確認, 舊版) at least `keep` days old: keep=3 on 12/10 keeps 1210, 1209, 1208.
    keep <= 0 keeps everything."""
    if keep <= 0:
        return []
    out = []
    for f in sorted(root.iterdir()):
        d = clip_day(f.name, today) if f.is_dir() else None
        if d is not None and (today - d).days >= keep:
            out.append(f)
    return out


def cleanup(root: Path, keep_days: int = 7, clip_keep_days: int = 0, log=None) -> None:
    """Purge old versions (>keep_days), stale preview temp dirs (>1d), and old day folders (>clip_keep_days)."""
    for folder in old_clip_days(root, clip_keep_days, date.today()):
        try:
            shutil.rmtree(folder)
            msg = f"刪除 {folder.name} 的成品（保留 {clip_keep_days} 天）"
        except OSError as e:          # a clip open in a player: the rest is gone, try again next hour
            msg = f"刪除 {folder.name} 的成品沒刪完：{e}"
        if log:
            log(msg)
    limit = time.time() - keep_days * 86400
    for folder in root.glob("[0-9][0-9][0-9][0-9]/舊版"):
        for f in folder.iterdir():
            if f.is_file() and f.stat().st_mtime < limit:
                f.unlink()
    if PREVIEW_DIR.is_dir():
        for f in PREVIEW_DIR.iterdir():
            if f.stat().st_mtime < time.time() - 86400:
                shutil.rmtree(f, ignore_errors=True) if f.is_dir() else f.unlink()


# ---------------------------------------------------------------- for the page's timeline


def preview_not_ready_reason(segs, a: float, b: float, day: date, now: datetime, settle: float = 30.0) -> str:
    """Human-readable message when ch04 has no finished segment covering `[a, b]` yet (empty = ready)."""
    midnight = datetime.combine(day, datetime.min.time())
    chosen = covering(segs, a, b)
    if not chosen or chosen[0].start > a or chosen[-1].start + 600 < b:
        if now < midnight + timedelta(seconds=b + 600 + settle):
            return "ch04 錄影檔還沒有資料（該時段尚未錄完封檔，請稍後重試）"
        return f"ch04 找不到涵蓋 {format_clock(a)[:8]}～{format_clock(b)[:8]} 的錄影檔"
    ready_at = midnight + timedelta(seconds=chosen[-1].start + 600 + settle)
    if now < ready_at:
        return f"ch04 錄影檔還沒有資料（該段錄影中，預計 {ready_at:%H:%M} 封檔後可預覽，請稍後重試）"
    return ""


def resolve_preview_range(
    segs,
    lo: float,
    hi: float,
    day: date,
    now: datetime,
    settle: float,
    root: Path,
) -> dict:
    """Resolve effective preview/thumbs range `[lo, eff_hi]`, clamping tail to latest sealed segment."""
    from .proxy import swap

    fast = swap(segs, root, lo, hi)
    if fast:
        return {
            "ok": True, "lo": lo, "hi": hi, "fast": fast, "src": fast,
            "clamped_to": None, "clamped_clock": "", "clamped_notice": "",
        }
    not_ready = preview_not_ready_reason(segs, lo, hi, day, now, settle)
    if not not_ready:
        return {
            "ok": True, "lo": lo, "hi": hi, "fast": None, "src": segs,
            "clamped_to": None, "clamped_clock": "", "clamped_notice": "",
        }
    ru = ready_until(segs, lo, day, now, settle)
    if ru is not None and ru < hi and (ru - lo) >= MIN_CLAMPED_PREVIEW_SECONDS:
        eff_hi = ru
        fast_clamped = swap(segs, root, lo, eff_hi)
        midnight = datetime.combine(day, datetime.min.time())
        clock_dt = midnight + timedelta(seconds=eff_hi)
        clamped_clock = f"{clock_dt:%H:%M:%S}"
        if now < midnight + timedelta(seconds=eff_hi + 600 + settle):
            notice = f"{clamped_clock} 之後仍在錄影封檔中，目前已載入至最新封檔位置"
        else:
            notice = f"{clamped_clock} 之後缺少錄影檔，目前已載入至最後可用位置"
        return {
            "ok": True, "lo": lo, "hi": eff_hi, "fast": fast_clamped, "src": fast_clamped or segs,
            "clamped_to": round(eff_hi, 3), "clamped_clock": clamped_clock, "clamped_notice": notice,
        }
    return {"ok": False, "error": not_ready}


def _ffmpeg_error_message(exc: subprocess.CalledProcessError) -> str:
    stderr = (exc.stderr or "").strip() if isinstance(exc.stderr, str) else ""
    low = stderr.lower()
    if "moov atom not found" in low or "invalid data found" in low:
        return "ch04 錄影檔還沒有完整資料（檔案可能尚未封檔，請稍後重試）"
    if "no such file or directory" in low:
        return "ch04 錄影檔還沒有資料或路徑無法讀取，請稍後重試"
    last = next((ln.strip() for ln in reversed(stderr.splitlines()) if ln.strip()), "")
    return f"ch04 影片讀取失敗（{last}）" if last else f"ch04 影片讀取失敗（exit {exc.returncode}）"


def preview(segs, a: float, b: float, out: Path, ffmpeg: str) -> Path:
    """960x540 deinterlaced all-keyframe (`-g 1`) preview clip of [a, b] with audio for exact frame stepping.

    Frame 0 is `frame_time(segs, a)` stamped at 0 s (`setpts` trims the half-frame pre-seek offset).
    """
    if not 0.5 <= b - a <= 1200:
        raise ValueError(f"預覽範圍 {b - a:.1f} 秒不在 0.5～1200 秒")
    out.parent.mkdir(parents=True, exist_ok=True)
    tmp_out = out.with_name(f"{out.stem}.{os.getpid()}.{threading.get_ident()}.part.mp4")
    work = Path(tempfile.mkdtemp(prefix="newscut_"))
    video = (["-c:v", "h264_nvenc", "-preset", "p1", "-cq", "28"] if has_nvenc(ffmpeg)
             else ["-c:v", "libx264", "-preset", "ultrafast", "-crf", "26"])
    timeout = ffmpeg_timeout(b - a, minimum=90.0, factor=1.5, overhead=60.0)
    try:
        subprocess.run([ffmpeg, "-hide_banner", "-loglevel", "error", "-y", *open_range_args(segs, a, b, work, skip_ahead=True, ffmpeg=ffmpeg),
                        "-map", "0:v:0", "-map", "0:a:0",
                        "-vf", "setpts=PTS-STARTPTS,bwdif=mode=send_frame:parity=tff,scale=960:540", *video, "-g", "1",
                        "-fps_mode", "passthrough", "-af", "asetpts=PTS-STARTPTS",
                        "-c:a", "aac", "-b:a", "96k", "-movflags", "+faststart", str(tmp_out)],
                       check=True, capture_output=True, text=True, encoding="utf-8", errors="replace",
                       timeout=timeout, creationflags=NO_WINDOW)
        if tmp_out.exists():
            os.replace(tmp_out, out)
    except subprocess.TimeoutExpired:
        raise RuntimeError("ch04 預覽製作逾時，請稍後重試") from None
    except subprocess.CalledProcessError as e:
        raise RuntimeError(_ffmpeg_error_message(e)) from None
    finally:
        try:
            if tmp_out.exists():
                tmp_out.unlink()
        except OSError:
            pass
        shutil.rmtree(work, ignore_errors=True)
    return out


def first_video_pts(path: Path, ffmpeg: str = "") -> float:
    """Return pts_time of the first video packet in `path` (0.0 on error or missing ffprobe)."""
    probe = "ffprobe" if not ffmpeg or ffmpeg == "ffmpeg" else str(Path(ffmpeg).with_name("ffprobe.exe"))
    cmd = [probe, "-v", "error", "-select_streams", "v:0", "-read_intervals", "%+0.2",
           "-show_entries", "packet=pts_time", "-of", "csv=p=0", str(path)]
    try:
        r = subprocess.run(cmd, capture_output=True, text=True, timeout=30.0, creationflags=NO_WINDOW)
    except (OSError, subprocess.SubprocessError):
        return 0.0
    for raw in r.stdout.split():
        try:
            v = float(raw.strip(","))
            if v >= 0.0:
                return v
        except ValueError:
            continue
    return 0.0


def _proxy_keyframe_before(path: Path, target_t: float, ffmpeg: str) -> float | None:
    """Latest keyframe pts_time <= target_t + HALF_FRAME in `path`, or None if ffprobe cannot inspect it."""
    for lo in (max(target_t - 5.0, 0.0), 0.0):
        try:
            keys = [p for p in ffprobe_keyframes(path, ffmpeg, f"{lo:.3f}%{target_t + HALF_FRAME:.3f}")
                    if p <= target_t + HALF_FRAME]
        except (OSError, subprocess.SubprocessError):
            return None
        if keys:
            return max(keys)
        if lo == 0.0:
            break
    return None


def preview_copy(proxy_segs, a: float, b: float, out: Path, ffmpeg: str) -> dict:
    """Fast `-c copy` cut of `preview` from proxy files (both `-g 1` and `-g 15`), aligned to keyframe.

    Returns `{"out": Path, "start": float, "frames": int, "first_pts": float}` so the timeline maps every
    frame with 0-frame error even when the start snaps back to an earlier keyframe or audio shifts PTS[0].
    """
    if not 0.5 <= b - a <= 1200:
        raise ValueError(f"預覽範圍 {b - a:.1f} 秒不在 0.5～1200 秒")
    chosen = segments_between(proxy_segs, a, b)
    if not chosen:
        raise FileNotFoundError(f"沒有預覽檔涵蓋 {format_clock(a)}-{format_clock(b)}")
    first = round(max(a - chosen[0].start, 0.0) / FRAME)
    count = max(round((b - a) / FRAME), 1)
    if first == 0:
        k_first, inpoint = 0, 0.0
    else:
        kf_t = _proxy_keyframe_before(chosen[0].path, first * FRAME, ffmpeg)
        if kf_t is None:
            # ffprobe 不可用或找不到關鍵格：退回重編碼，絕不對非關鍵格硬切導致花屏／掉格
            preview(proxy_segs, a, b, out, ffmpeg)
            return {"out": out, "start": round(frame_time(proxy_segs, a), 6), "frames": count, "first_pts": 0.0}
        k_first = min(max(round(kf_t / FRAME), 0), first)
        # a quarter frame past the keyframe: the joiner also passes the packet the in-point falls after
        # (half a frame before, as open_range_args, came out one frame early, 12/09 measured)
        inpoint = kf_t + FRAME / 4 if k_first else 0.0
    actual_frames = (first - k_first) + count
    actual_start = chosen[0].start + k_first * FRAME
    out.parent.mkdir(parents=True, exist_ok=True)
    tmp_out = out.with_name(f"{out.stem}.{os.getpid()}.{threading.get_ident()}.part.mp4")
    work = Path(tempfile.mkdtemp(prefix="newscut_"))
    timeout = ffmpeg_timeout(b - a, minimum=60.0, factor=0.5, overhead=45.0, maximum=600.0)
    try:
        listing = work / "copy.ffconcat"
        listing.write_text(concat_list(chosen, inpoint), encoding="utf-8")
        subprocess.run([ffmpeg, "-hide_banner", "-loglevel", "error", "-y", "-f", "concat", "-safe", "0",
                        "-i", str(listing), "-map", "0:v:0", "-map", "0:a:0", "-frames:v", str(actual_frames),
                        "-t", f"{actual_frames * FRAME + HALF_FRAME:.6f}", "-c", "copy",
                        "-avoid_negative_ts", "make_zero", "-movflags", "+faststart", str(tmp_out)],
                       check=True, timeout=timeout, creationflags=NO_WINDOW)
        if tmp_out.exists():
            os.replace(tmp_out, out)
    finally:
        try:
            if tmp_out.exists():
                tmp_out.unlink()
        except OSError:
            pass
        shutil.rmtree(work, ignore_errors=True)
    first_pts = first_video_pts(out, ffmpeg)
    return {"out": out, "start": round(actual_start, 6), "frames": actual_frames, "first_pts": round(first_pts, 6)}


def _communicate_with_timeout(proc: subprocess.Popen, timeout: float):
    try:
        return proc.communicate(timeout=timeout)
    except BaseException:
        if proc.poll() is None:
            proc.kill()
        proc.wait()
        raise


def preview_marks(clip: Path, ffmpeg: str, scene: float = 0.3, timeout: float = 180.0) -> dict:
    """Shot changes and the sound's waveform of a preview clip, for the page's timeline.

    - `cuts`: frame numbers (of the clip) where the picture changes shot; ↑↓ on the page jump between them.
    - `wave`: PNG of the waveform beside the clip (`<clip>.wave.png`), drawn under the thumbnails.
    Read from the small preview, not the recording; scene detection and waveform run in parallel."""
    wave = clip.with_name(clip.stem + ".wave.png")
    tmp_wave = clip.with_name(f"{clip.stem}.{os.getpid()}.{threading.get_ident()}.part.wave.png")
    p_scene = subprocess.Popen(
        [ffmpeg, "-hide_banner", "-nostats", "-i", str(clip), "-an",
         "-vf", f"scale=320:180,select='gt(scene\\,{scene})',showinfo", "-f", "null", "-"],
        stdout=subprocess.PIPE, stderr=subprocess.PIPE, text=True, encoding="utf-8", errors="replace",
        creationflags=NO_WINDOW,
    )
    try:
        p_wave = subprocess.Popen(
            [ffmpeg, "-hide_banner", "-loglevel", "error", "-y", "-i", str(clip), "-filter_complex",
             "aformat=channel_layouts=mono,showwavespic=s=4000x120:colors=0x6fd6c8:scale=sqrt", "-frames:v", "1",
             str(tmp_wave)],
            stdout=subprocess.PIPE, stderr=subprocess.PIPE, creationflags=NO_WINDOW,
        )
    except Exception:
        p_scene.kill()
        p_scene.wait()
        raise
    try:
        with ThreadPoolExecutor(max_workers=2) as ex:
            f_scene = ex.submit(_communicate_with_timeout, p_scene, timeout)
            f_wave = ex.submit(_communicate_with_timeout, p_wave, timeout)
            err_scene = err_wave = None
            scene_err = wave_err = ""
            try:
                _, scene_err = f_scene.result()
            except BaseException as exc:
                err_scene = exc
            try:
                _, wave_err = f_wave.result()
            except BaseException as exc:
                err_wave = exc
            if err_scene is not None:
                raise err_scene
            if err_wave is not None:
                raise err_wave
        if p_wave.returncode != 0:
            raise subprocess.CalledProcessError(p_wave.returncode, p_wave.args, stderr=wave_err)
        if tmp_wave.exists():
            os.replace(tmp_wave, wave)
    finally:
        try:
            if tmp_wave.exists():
                tmp_wave.unlink()
        except OSError:
            pass
    first_pts = first_video_pts(clip, ffmpeg)
    cuts = sorted({max(round((float(m) - first_pts) / FRAME), 0)
                   for m in re.findall(r"pts_time:([0-9.]+)", scene_err)})
    return {"cuts": cuts, "wave": str(wave)}


def thumbs(segs, a: float, b: float, count: int, out_dir: Path, ffmpeg: str) -> list[dict]:
    """Extract ~`count` 192x108 jpgs every k-th recorded frame over [a, b] and write exact timestamps to times.json."""
    if not 0.5 <= b - a <= 1800 or not 1 <= count <= 200:
        raise ValueError("縮圖範圍或張數不合理")
    out_dir.mkdir(parents=True, exist_ok=True)
    for old in out_dir.glob("*.jpg"):
        old.unlink()
    work = Path(tempfile.mkdtemp(prefix="newscut_"))
    first = frame_time(segs, a)
    k = max(round(max(round((b - a) / FRAME), 1) / count), 1)
    timeout = ffmpeg_timeout(b - a, minimum=60.0, factor=1.0, overhead=45.0, maximum=900.0)
    try:
        subprocess.run([ffmpeg, "-hide_banner", "-loglevel", "error", "-y", *open_range_args(segs, a, b, work, skip_ahead=True, ffmpeg=ffmpeg),
                        "-map", "0:v:0", "-vf", f"select='not(mod(n\\,{k}))',scale=192:108",
                        "-fps_mode", "passthrough", "-frames:v", str(count), "-q:v", "5",
                        str(out_dir / "%04d.jpg")],
                       check=True, capture_output=True, text=True, encoding="utf-8", errors="replace",
                       timeout=timeout, creationflags=NO_WINDOW)
    except subprocess.TimeoutExpired:
        raise RuntimeError("ch04 縮圖製作逾時，請稍後重試") from None
    except subprocess.CalledProcessError as e:
        raise RuntimeError(_ffmpeg_error_message(e)) from None
    finally:
        shutil.rmtree(work, ignore_errors=True)
    files = sorted(out_dir.glob("*.jpg"))
    items = [{"file": f.name, "t": round(first + i * k * FRAME, 6), "frame": i * k} for i, f in enumerate(files)]
    write_json(out_dir / "times.json", items)
    return items
