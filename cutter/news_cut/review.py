"""Hand review from the script tool's 剪輯 page (spec: 剪輯頁_規格.md §3).

The page never writes the state file (the watch rewrites it every round). It drops files instead:
  requests\\YYYYMMDD\\<slug>__<stamp>.json   re-cut with these start/end (seconds from that day's midnight)
  review\\YYYYMMDD\\<slug>.json              this clip was checked: "對" or "重剪"
The watch handles requests before each round; done ones move to requests\\YYYYMMDD\\done\\ with
<name>.result.json beside them.
"""
from __future__ import annotations

import json
import re
import os
import shutil
import subprocess
import tempfile
import time
from dataclasses import asdict
from datetime import date, datetime, timedelta
from pathlib import Path

from .recording import (FRAME, NO_WINDOW, concat_list, format_clock, frame_time, open_range_args,
                        segments_between)
from .render import has_nvenc, render, safe_name

HUMAN = "人工"                 # Record.check of a clip cut by hand: never recomputed
PREVIEW_DIR = Path(tempfile.gettempdir()) / "news-cut-preview"


def write_json(path: Path, obj) -> None:
    """Write whole or not at all: a reader never sees half a file."""
    path.parent.mkdir(parents=True, exist_ok=True)
    tmp = path.with_name(path.name + ".tmp")
    tmp.write_text(json.dumps(obj, ensure_ascii=False, indent=1), encoding="utf-8")
    os.replace(tmp, path)


def load_reviews(root: Path, day: date) -> dict[str, dict]:
    out: dict[str, dict] = {}
    folder = root / "review" / f"{day:%Y%m%d}"
    if folder.is_dir():
        for p in folder.glob("*.json"):
            try:
                o = json.loads(p.read_text(encoding="utf-8-sig"))
                out[o["slug"]] = o
            except (OSError, ValueError, KeyError):
                continue          # being written right now: read next round
    return out


def _pending(folder: Path) -> list[tuple[Path, dict]]:
    out = []
    for p in sorted(folder.glob("*.json")):
        if p.name.endswith((".result.json", ".wait.json")):
            continue
        try:
            out.append((p, json.loads(p.read_text(encoding="utf-8-sig"))))
        except (OSError, ValueError):
            continue
    return out


def _finish(p: Path, result: dict) -> None:
    done = p.parent / "done"
    done.mkdir(exist_ok=True)
    write_json(done / (p.stem + ".result.json"), {**result, "finished": f"{datetime.now():%Y-%m-%d %H:%M:%S}"})
    os.replace(p, done / p.name)
    wait = p.with_name(p.stem + ".wait.json")
    if wait.exists():
        wait.unlink()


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
                _finish(latest[s][0], {"ok": False, "error": "被較新的重剪需求取代"})
            elif s in latest:
                _finish(p, {"ok": False, "error": "被較新的重剪需求取代"})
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
                _finish(p, {"ok": False, "error": "需求檔缺起點或終點"})
                continue
            frames = max(round((end - start) / FRAME), 1)
            if slug not in state:
                _finish(p, {"ok": False, "error": f"{day:%m/%d} 的剪輯狀態裡沒有 {slug}"})
                continue
            if not 3.0 <= end - start <= 900.0:
                _finish(p, {"ok": False, "error": f"長度 {end - start:.1f} 秒不在 3～900 秒"})
                continue
            if not recording_ready(segs, start, end, day, now, cfg["recording_settle_seconds"]):
                write_json(p.with_name(p.stem + ".wait.json"), {"waiting": "ch04 錄影還沒錄完這段，錄完自動出片"})
                continue
            rec = Record(**state[slug])
            folder_out = root / f"{day:%m%d}" / (rec.show or "未知節次")
            out = folder_out / (safe_name(rec.title or rec.slug) + ".mp4")
            old = Path(rec.output) if rec.output else None
            before = f"{rec.start_clock}–{rec.end_clock}" if rec.start is not None else "沒有成品"
            try:
                if old and old.exists():
                    keep = root / f"{day:%m%d}" / "舊版"
                    keep.mkdir(parents=True, exist_ok=True)
                    os.replace(old, keep / f"{old.stem}_{datetime.now():%H%M%S}{old.suffix}")
                render(segs, start, end, cfg["bar_png"], out, cfg["ffmpeg"])
            except Exception as e:  # noqa: BLE001 — reported back to the page and the log
                _finish(p, {"ok": False, "error": f"出片失敗：{e}"})
                log(f"人工重剪失敗 {slug}：{e}")
                continue
            by = o.get("by", "")
            rec.start, rec.end = round(start, 3), round(end, 3)
            rec.start_clock, rec.end_clock = format_clock(start), format_clock(end)
            rec.status, rec.reason, rec.check, rec.output = DONE, "", HUMAN, str(out)
            rec.picture_end = None
            rec.finished = f"{datetime.now():%Y-%m-%d %H:%M:%S}"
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
            _finish(p, {"ok": True, "output": str(out), "start": rec.start, "end": rec.end, "frames": frames,
                        "frame_check": fc})
            log(f"人工重剪 {slug} {rec.start_clock}-{rec.end_clock} → {out}")
        if changed:
            recs = {k2: Record(**v) for k2, v in state.items()}
            save_state(root, day, recs)
            write_report(root, day, recs)
    return cut


def _gray_frames(args: list[str], ffmpeg: str) -> list[bytes]:
    from .headmatch import H, W
    raw = subprocess.run([ffmpeg, "-hide_banner", "-loglevel", "error", *args, "-map", "0:v:0", "-an",
                          "-fps_mode", "passthrough", "-vf", f"scale={W}:{H}:flags=area,format=gray",
                          "-f", "rawvideo", "-"], capture_output=True, creationflags=NO_WINDOW).stdout
    n = W * H
    return [raw[i:i + n] for i in range(0, len(raw) - n + 1, n)]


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
            if dest.exists():
                keep = day_dir / "舊版"
                keep.mkdir(parents=True, exist_ok=True)
                os.replace(dest, keep / f"{dest.stem}_{datetime.now():%H%M%S}{dest.suffix}")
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
    """Old versions after keep_days, preview files after a day, whole day folders after clip_keep_days
    (12/10 使用者決定保留 3 天：確認過的已複製到上傳資料夾，E 槽這份只是備份)."""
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

def preview(segs, a: float, b: float, out: Path, ffmpeg: str) -> Path:
    """Clip of ch04 [a, b] with sound, every frame kept (stepped frame by frame on the page), 960x540.

    12/08 (0.4.1 feedback, "畫質太低"): 480x270 straight from the interlaced picture showed combing on every
    movement. Now deinterlaced one frame per frame (bwdif send_frame: same frame count, same frame times)
    and 960x540.

    Decoding the 1080i recording is what takes the time (12/08: 130 s → 7.7 s with NVENC, 17 s with
    x264+yadif; 12 s → 2.8 s), so the page asks for the edges first and the whole range after.

    Every frame is a keyframe (`-g 1`) and frames pass through untouched, so the page's seek lands on the
    exact frame, never on a nearby keyframe (spec §4.4.1). Its frame 0 is `frame_time(segs, a)`, stamped 0 s
    (setpts: the read starts half a frame early, which used to stamp frame 0 at 0.033 s)."""
    if not 0.5 <= b - a <= 1200:
        raise ValueError(f"預覽範圍 {b - a:.1f} 秒不在 0.5～1200 秒")
    out.parent.mkdir(parents=True, exist_ok=True)
    work = Path(tempfile.mkdtemp(prefix="newscut_"))
    video = (["-c:v", "h264_nvenc", "-preset", "p1", "-cq", "28"] if has_nvenc(ffmpeg)
             else ["-c:v", "libx264", "-preset", "ultrafast", "-crf", "26"])
    try:
        subprocess.run([ffmpeg, "-hide_banner", "-loglevel", "error", "-y", *open_range_args(segs, a, b, work, skip_ahead=True, ffmpeg=ffmpeg),
                        "-map", "0:v:0", "-map", "0:a:0",
                        "-vf", "setpts=PTS-STARTPTS,bwdif=mode=send_frame:parity=tff,scale=960:540", *video, "-g", "1",
                        "-fps_mode", "passthrough", "-af", "asetpts=PTS-STARTPTS",
                        "-c:a", "aac", "-b:a", "96k", "-movflags", "+faststart", str(out)],
                       check=True, creationflags=NO_WINDOW)
    finally:
        shutil.rmtree(work, ignore_errors=True)
    return out


def preview_copy(proxy_segs, a: float, b: float, out: Path, ffmpeg: str) -> Path:
    """Same clip as `preview`, cut out of the watch's preview files (proxy.py) without encoding (12/09).

    Those files are 960x540, deinterlaced and every frame a keyframe, so the joiner's `inpoint` lands on the
    exact frame (`round((a - start) / FRAME)`, as `open_range_args`) and nothing has to be decoded: well
    under a second instead of 5-9 s. Same frame count; frame 0 is `frame_time(segs, a)`."""
    if not 0.5 <= b - a <= 1200:
        raise ValueError(f"預覽範圍 {b - a:.1f} 秒不在 0.5～1200 秒")
    chosen = segments_between(proxy_segs, a, b)
    if not chosen:
        raise FileNotFoundError(f"沒有預覽檔涵蓋 {format_clock(a)}-{format_clock(b)}")
    first = round(max(a - chosen[0].start, 0.0) / FRAME)
    count = max(round((b - a) / FRAME), 1)
    out.parent.mkdir(parents=True, exist_ok=True)
    work = Path(tempfile.mkdtemp(prefix="newscut_"))
    try:
        listing = work / "copy.ffconcat"
        # a quarter frame past the frame: the joiner also passes the packet the in-point falls after
        # (half a frame before, as open_range_args, came out one frame early, 12/09 measured)
        listing.write_text(concat_list(chosen, first * FRAME + FRAME / 4 if first else 0.0), encoding="utf-8")
        subprocess.run([ffmpeg, "-hide_banner", "-loglevel", "error", "-y", "-f", "concat", "-safe", "0",
                        "-i", str(listing), "-map", "0:v:0", "-map", "0:a:0", "-frames:v", str(count),
                        "-t", f"{count * FRAME:.6f}", "-c", "copy", "-avoid_negative_ts", "make_zero",
                        "-movflags", "+faststart", str(out)],
                       check=True, creationflags=NO_WINDOW)
    finally:
        shutil.rmtree(work, ignore_errors=True)
    return out


def preview_marks(clip: Path, ffmpeg: str, scene: float = 0.3) -> dict:
    """Shot changes and the sound's waveform of a preview clip, for the page's timeline.

    - `cuts`: frame numbers (of the clip) where the picture changes shot; ↑↓ on the page jump between them.
    - `wave`: PNG of the waveform beside the clip (`<clip>.wave.png`), drawn under the thumbnails.
    Read from the small preview, not the recording; scene detection and waveform run in parallel."""
    wave = clip.with_name(clip.stem + ".wave.png")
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
             str(wave)],
            stdout=subprocess.PIPE, stderr=subprocess.PIPE, creationflags=NO_WINDOW,
        )
    except Exception:
        p_scene.kill()
        p_scene.wait()
        raise
    _, scene_err = p_scene.communicate()
    _, wave_err = p_wave.communicate()
    if p_wave.returncode != 0:
        raise subprocess.CalledProcessError(p_wave.returncode, p_wave.args, stderr=wave_err)
    cuts = sorted({round(float(m) / FRAME) for m in re.findall(r"pts_time:([0-9.]+)", scene_err)})
    return {"cuts": cuts, "wave": str(wave)}


def thumbs(segs, a: float, b: float, count: int, out_dir: Path, ffmpeg: str) -> list[dict]:
    """About `count` pictures evenly over [a, b] (192x108 jpg) and their times: 0001.jpg…, times.json.

    Picked by frame number (every k-th recorded frame), so each time in times.json is the exact time of
    the frame in the picture. The old way took keyframes only for wide ranges and labelled them with the
    evenly spaced time asked for, up to 0.75 s away from the picture (12/08)."""
    if not 0.5 <= b - a <= 1800 or not 1 <= count <= 200:
        raise ValueError("縮圖範圍或張數不合理")
    out_dir.mkdir(parents=True, exist_ok=True)
    for old in out_dir.glob("*.jpg"):
        old.unlink()
    work = Path(tempfile.mkdtemp(prefix="newscut_"))
    first = frame_time(segs, a)
    k = max(round(max(round((b - a) / FRAME), 1) / count), 1)
    try:
        subprocess.run([ffmpeg, "-hide_banner", "-loglevel", "error", "-y", *open_range_args(segs, a, b, work, skip_ahead=True, ffmpeg=ffmpeg),
                        "-map", "0:v:0", "-vf", f"select='not(mod(n\\,{k}))',scale=192:108",
                        "-fps_mode", "passthrough", "-frames:v", str(count), "-q:v", "5",
                        str(out_dir / "%04d.jpg")],
                       check=True, creationflags=NO_WINDOW)
    finally:
        shutil.rmtree(work, ignore_errors=True)
    files = sorted(out_dir.glob("*.jpg"))
    items = [{"file": f.name, "t": round(first + i * k * FRAME, 6), "frame": i * k} for i, f in enumerate(files)]
    write_json(out_dir / "times.json", items)
    return items
