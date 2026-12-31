"""Command line entry. Every command writes JSON lines to stdout, for the app to read.

  python -m news_cut run manifest.json [--render]
"""
from __future__ import annotations

import argparse
import json
import os
import subprocess
import sys
from pathlib import Path

from .index import load_index
from .locate import locate
from .recording import DEFAULT_FFMPEG, DEFAULT_ROOT, format_clock, list_segments, parse_clock
from .render import render, safe_name

DEFAULT_BAR = os.environ.get("NEWS_CUT_BAR", "")   # 文稿工具設定帶進來（程式碼公開，不寫死路徑）


def _load_root_cfg() -> tuple[Path, dict]:
    from .auto import DEFAULTS, load_config
    root = Path(DEFAULTS["output_root"])
    return root, load_config(root)


def check_machine() -> dict:
    """這台能不能跑自動剪輯。每項 {name, ok, need, detail}；need＝缺了就不能啟動。"""
    from datetime import date
    from .auto import DEFAULTS, day_segments, load_config
    from . import sources
    items: list[dict] = []

    def add(name: str, ok: bool, detail: str, need: bool = True) -> None:
        items.append({"name": name, "ok": bool(ok), "need": need, "detail": detail})

    root = Path(DEFAULTS["output_root"])
    try:
        root.mkdir(parents=True, exist_ok=True)
        probe = root / ".write_test"
        probe.write_text("x", encoding="utf-8")
        probe.unlink()
        add("自動剪輯資料夾", True, str(root))
    except OSError as e:
        add("自動剪輯資料夾", False, f"{root} 寫不進去：{e}")
        return {"ok": False, "items": items}
    cfg = load_config(root)
    try:
        v = subprocess.run([cfg["ffmpeg"], "-hide_banner", "-version"], capture_output=True, text=True,
                           timeout=20, creationflags=subprocess.CREATE_NO_WINDOW)
        add("ffmpeg", v.returncode == 0, (v.stdout.splitlines() or ["?"])[0][:80])
    except (OSError, subprocess.SubprocessError) as e:
        add("ffmpeg", False, f"{cfg['ffmpeg']}：{e}")
    ocr_logs: list[str] = []
    try:
        from .ocr import create_ocr
        with create_ocr(log=ocr_logs.append) as ocr:
            if getattr(ocr, "handles_color", False):
                add("繁中文字辨識（RapidOCR）", True, "可用")
            else:
                reason = ocr_logs[0] if ocr_logs else "未安裝 rapidocr_onnxruntime"
                add(
                    "繁中文字辨識（RapidOCR）",
                    False,
                    f"目前退回 Windows OCR（{reason}），標題辨識率較低；建議清空「設定 → 剪輯 → Python」改用內建剪輯元件",
                    need=False,
                )
    except Exception as e:  # noqa: BLE001 — shown to the user as is
        add("繁中文字辨識（Windows OCR）", False,
            f"{e}；請在 Windows 設定 → 時間與語言 → 語言 加入「中文（台灣）」並勾選光學字元辨識")
    rec = cfg["recording_root"]
    try:
        n = len(day_segments(date.today(), rec)) if rec else 0
        add("ch04 錄影", n > 0, f"{rec}：今天前後 {n} 段" if rec else "沒有設定 ch04 位置")
    except OSError as e:
        add("ch04 錄影", False, f"{rec}：{e}")
    tape = cfg["tape_dir"]
    add("2B 帶長掃描", bool(tape) and Path(tape, f"{date.today():%Y%m%d}.txt").exists(),
        (f"{tape}：今天的 txt " + ("有" if Path(tape, f"{date.today():%Y%m%d}.txt").exists() else "還沒有"))
        if tape else "沒有設定（沒有帶子的稿只能靠標題條判斷）", need=False)
    add("rundown 網址", bool(cfg["rundown_url"]), cfg["rundown_url"] or "沒有設定（不會用天標比對）", need=False)
    bar = cfg["bar_png"]
    add("BAR 圖", bool(bar) and Path(bar).is_file(), bar or "沒有設定")
    deliver = cfg["deliver_root"]
    if deliver:
        add("成品上傳搬移資料夾", Path(deliver).is_dir(), deliver, need=False)
    log = sources.LOG_DIR / f"inews-{date.today():%Y%m%d}.log"
    add("文稿工具今天的紀錄", log.exists(), str(log) if log.exists()
        else "還沒有：這台的文稿工具今天還沒開自動刷新，剪輯程式不知道哪些稿播了", need=False)
    return {"ok": all(i["ok"] for i in items if i["need"]), "items": items}


def emit(obj: dict) -> None:
    sys.stdout.write(json.dumps(obj, ensure_ascii=False) + "\n")
    sys.stdout.flush()


def run(manifest_path: str, do_render: bool) -> int:
    m = json.loads(Path(manifest_path).read_text(encoding="utf-8-sig"))
    ffmpeg = m.get("ffmpeg", DEFAULT_FFMPEG)
    cache = Path(m.get("cache_dir", Path(manifest_path).with_name("cache")))
    out_dir = Path(m.get("output_dir", Path(manifest_path).with_name("output")))
    all_segments = list_segments(m["date"], m.get("recording_root", DEFAULT_ROOT))
    lo = parse_clock(m.get("from", "00:00:00"))
    hi = parse_clock(m.get("to", "23:59:59"))
    chosen = [s for s in all_segments if s.start + 600 > lo and s.start < hi]
    rows = load_index(chosen, cache, ffmpeg, emit)
    for story in m["stories"]:
        hint = parse_clock(story["time_hint"]) if story.get("time_hint") else None
        res = locate(rows, all_segments, story["title"], story.get("style", ""), hint, ffmpeg)
        record = {"event": "located", "slug": story.get("slug", ""), "title": story["title"], "found": res.found,
                  "confidence": res.confidence, "start": round(res.start, 3), "end": round(res.end, 3),
                  "start_clock": format_clock(res.start), "end_clock": format_clock(res.end),
                  "dual": res.dual, "airings": res.airings, "title_score": res.title_score, "notes": res.notes}
        if do_render and res.found:
            out = out_dir / (safe_name(story["title"]) + ".mp4")
            render(all_segments, res.start, res.end, m.get("bar_png", DEFAULT_BAR), out, ffmpeg)
            record["output"] = str(out)
        emit(record)
    emit({"event": "done"})
    return 0


def main() -> int:
    sys.stdout.reconfigure(encoding="utf-8")
    p = argparse.ArgumentParser(prog="news_cut")
    sub = p.add_subparsers(dest="cmd", required=True)
    r = sub.add_parser("run")
    r.add_argument("manifest")
    r.add_argument("--render", action="store_true")
    d = sub.add_parser("days", help="自動剪輯：處理指定日期（YYYY-MM-DD，可多個）")
    d.add_argument("dates", nargs="+")
    d.add_argument("--redo", action="store_true", help="不沿用先前的判斷，全部重判")
    d.add_argument("--no-render", action="store_true", help="只判斷不輸出影片")
    d.add_argument("--only", default="", help="只判斷這些 slug（逗號分隔），測試用，不存檔")
    sub.add_parser("watch", help="自動剪輯：跟著現在時間同步跑")
    sub.add_parser("check", help="這台能不能跑自動剪輯：文字辨識、ffmpeg、ch04、2B、BAR、文稿工具紀錄")
    for name, text in (("preview", "剪輯頁：ch04 一段的小預覽影片（含聲音）"), ("thumbs", "剪輯頁：ch04 一段平均取縮圖")):
        q = sub.add_parser(name, help=text)
        q.add_argument("--day", required=True, help="YYYY-MM-DD；時間從這天 00:00 起算")
        q.add_argument("--from", dest="a", required=True, help="秒數（可負）或 HH:MM:SS.fff")
        q.add_argument("--to", dest="b", required=True)
        q.add_argument("--out", required=True, help="preview：mp4 路徑；thumbs：資料夾")
        q.add_argument("--count", type=int, default=20)
        q.add_argument("--no-marks", action="store_true", help="preview：先回片段，鏡頭切點和波形另外用 marks 做")
    m = sub.add_parser("marks", help="剪輯頁：預覽片段的鏡頭切點和聲音波形（12/09 從 preview 拆出來，片段先播）")
    m.add_argument("--clip", required=True)
    ev = sub.add_parser("evening", help="晚報含主播自動串剪：依 evening.json 定位每則主播導讀＋SOT，輸出至當天\\晚報")
    ev.add_argument("date", nargs="?", default="", help="YYYY-MM-DD（省略則用 evening.json 的日期）")
    ev.add_argument("--no-render", action="store_true", help="只定位不輸出影片")
    ev.add_argument("--no-thumb", action="store_true", help="不產出 YouTube 主播封面截圖")
    ev.add_argument("--evening", default="", help="自訂 evening.json 路徑")
    ev.add_argument("--groups", type=int, default=0, help="強制分組數（0＝依預設規則）")
    ev.add_argument("--group", type=int, default=0, help="只輸出第幾支（1 起算；0＝全部）")
    a = p.parse_args()
    if a.cmd == "marks":
        from . import review
        _, cfg = _load_root_cfg()
        try:
            emit({"ok": True, **review.preview_marks(Path(a.clip), cfg["ffmpeg"])})
            return 0
        except (OSError, subprocess.SubprocessError) as e:
            emit({"ok": False, "error": f"鏡頭切點／波形沒做出來：{e}"})
            return 1
    if a.cmd in ("preview", "thumbs"):
        from datetime import date, datetime
        from .auto import day_segments
        from . import review
        root, cfg = _load_root_cfg()
        def sec(x: str) -> float:
            return parse_clock(x) if ":" in x else float(x)
        try:
            day = date.fromisoformat(a.day)
            segs = day_segments(day, cfg["recording_root"])
            # 監看已經轉好的預覽檔（proxy.py）涵蓋這段就從那裡做：解 540p 比解 1080i 原檔快很多
            lo, hi = sec(a.a), sec(a.b)
            resolved = review.resolve_preview_range(
                segs, lo, hi, day, datetime.now(), cfg.get("recording_settle_seconds", 30), root
            )
            if not resolved["ok"]:
                emit({"ok": False, "error": resolved["error"]})
                return 1
            eff_hi = resolved["hi"]
            fast = resolved["fast"]
            src = resolved["src"]
            clamp_extra: dict = {}
            if resolved["clamped_to"] is not None:
                clamp_extra = {
                    "clamped_to": resolved["clamped_to"],
                    "clamped_clock": resolved["clamped_clock"],
                    "clamped_notice": resolved["clamped_notice"],
                }
            if a.cmd == "preview":
                from .recording import FRAME, frame_time
                # 預覽檔每 15 格一個關鍵格：對齊關鍵格直接剪接（約 0.3–0.5 秒）；沒有就照舊從 ch04 做（5–10 秒）
                if fast:
                    pv = review.preview_copy(fast, lo, eff_hi, Path(a.out), cfg["ffmpeg"])
                    out, pv_start, pv_frames, pv_first_pts = pv["out"], pv["start"], pv["frames"], pv["first_pts"]
                else:
                    out = review.preview(segs, lo, eff_hi, Path(a.out), cfg["ffmpeg"])
                    pv_start = round(frame_time(segs, lo), 6)
                    pv_frames = max(round((eff_hi - lo) / FRAME), 1)
                    pv_first_pts = 0.0
                marks: dict = {}
                if not a.no_marks:
                    try:
                        marks = review.preview_marks(out, cfg["ffmpeg"])
                    except (OSError, subprocess.SubprocessError) as e:  # the clip is fine without them
                        marks = {"cuts": [], "wave": "", "marks_error": str(e)}
                # the page counts frames from here (spec §4.4.1): frame i of the clip is start + i × FRAME
                emit({"ok": True, "out": str(out), "start": pv_start,
                      "frames": pv_frames, "frame": FRAME, "firstPts": pv_first_pts,
                      "source": "proxy" if fast else "ch04", **marks, **clamp_extra})
            else:
                emit({"ok": True, "source": "proxy" if fast else "ch04",
                      "items": review.thumbs(src, lo, eff_hi, a.count, Path(a.out), cfg["ffmpeg"]),
                      **clamp_extra})
            return 0
        except Exception as e:  # noqa: BLE001 — the page shows it
            emit({"ok": False, "error": str(e)})
            return 1
    if a.cmd == "evening":
        from datetime import date
        from .evening import run_evening
        try:
            rep = run_evening(
                day=date.fromisoformat(a.date) if a.date else None,
                do_render=not a.no_render,
                do_thumb=not a.no_thumb,
                evening_path=Path(a.evening) if a.evening else None,
                forced_groups=a.groups or None,
                only_group=a.group or None,
            )
            groups_out = [{"group": g["group"], "output": g["output"], "rendered": g["rendered"],
                           "thumb": (g.get("thumbnail") or {}).get("output", ""),
                           "located": g["located_count"], "total": g["story_count"],
                           "seconds": g["total_seconds"],
                           "still_recording": g.get("still_recording", [])} for g in rep["groups"]]
            still = rep.get("still_recording", [])
            warning = rep.get("warning", "")
            if still and not a.no_render and not any(g["rendered"] for g in rep["groups"]):
                emit({"ok": False, "error": warning or "ch04 錄影還沒錄完，請稍後再剪",
                      "date": rep["date"], "output_dir": rep["output_dir"],
                      "still_recording": still, "groups": groups_out})
                return 1
            emit({"ok": True, "date": rep["date"], "output_dir": rep["output_dir"],
                  "still_recording": still, "warning": warning, "groups": groups_out})
            return 0
        except Exception as e:  # noqa: BLE001 — the evening page shows it
            emit({"ok": False, "error": str(e)})
            return 1
    if a.cmd == "days":
        from datetime import date
        from .auto import run_days
        run_days([date.fromisoformat(x) for x in a.dates], a.redo, False if a.no_render else None,
                 set(filter(None, a.only.split(","))) or None)
        return 0
    if a.cmd == "watch":
        from .auto import watch
        watch()
        return 0
    if a.cmd == "check":
        emit(check_machine())
        return 0
    return run(a.manifest, a.render)


if __name__ == "__main__":
    raise SystemExit(main())
