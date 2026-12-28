"""Evening bulletin (晚報) automatic cutting: filtering, span merge/render, main pipeline, and facade.

CLI:
  python -m news_cut evening [YYYY-MM-DD] [--no-render] [--evening PATH] [--groups N]
"""
from __future__ import annotations

import json
import math
import os
import re
import shutil
import subprocess
import tempfile
from concurrent.futures import ThreadPoolExecutor
from dataclasses import asdict, dataclass, field
from datetime import date, datetime, timedelta
from pathlib import Path

from . import sources
from .auto import (DEFAULTS, Index, Record, Texts, check_tail, covering, cut_points, day_segments,
                   find_story, load_config, load_rundowns, load_tops, skip_dissolve_head)
from .evening_anchor import (AD_MIN_NO_BAR_ROWS, ANCHOR_MIN_LEAD, ANCHOR_SEARCH_MAX, WEATHER_BAR_WORDS,
                             WEATHER_CREDIT_WORDS, _advance_past_package_tail, _choose_studio_cut,
                             _first_clean_frame_index, _is_my_anchor_lead, _is_no_bar,
                             _is_signoff_or_weather, _is_soft_blue, _matches_other_story, find_anchor_start)
from .evening_thumb import (clip_offset_in_rendered, generate_evening_thumbnail, load_gemini_settings,
                            parse_gemini_frame_pick, pick_best_frame_gemini, pick_headline_clip)
from .recording import (DEFAULT_FFMPEG, FRAME, Segment, ffmpeg_timeout, format_clock, open_range_args,
                        parse_clock, recording_ready, write_json)
from .render import (CUDA_DEINT_FILTER, OUTPUT_FPS, bar_overlay_filter, cuda_input_args, resolve_accel,
                     run_with_cuda_fallback, safe_name, video_codec_args)
from .rundown import story_bars

EVENING_FOLDER = "晚報"
EVENING_RENDER_THREADS = 2     # 晚報兩支並行壓縮（VRAM < 1.2 GB）
DEFAULT_BLOCKED_STYLES = ("SL", "BS", "改BS", "SOBS", "SO", "DRY", "乾", "乾稿", "PRO", "PROMO", "片頭")
DEFAULT_EXCLUDED_TERMS = ("專", "氣象")
LEADING_TAG_RE = re.compile(r"^(?:[（(][^）)\s]{1,6}[）)]|【[^】\s]{1,6}】|\[[^\]\s]{1,6}\])+\s*")

MERGE_GAP_MAX = 2.5            # 相鄰兩則間隔小於此值則直接合併連續截出
SPLICE_FADE_SEC = 0.015        # 跳段拼接處 15ms 微淡入淡出避免爆音
PREFIX_RE = re.compile(r"^(最新|獨家|快訊)》")


def fold_style(text: str) -> str:
    return sources._fold(str(text or "")).upper()


def load_evening_rules(config_path: Path | None = None) -> dict:
    """Read `[evening]` and `[annotations]` prefix rules from the script tool's config.toml."""
    raw = sources.read_tool_config(config_path)
    ev = raw.get("evening", {})
    ann = raw.get("annotations", {})
    blocked = list(ev["blocked_styles"]) if "blocked_styles" in ev and isinstance(ev["blocked_styles"], list) else list(DEFAULT_BLOCKED_STYLES)
    excluded = list(ev["excluded_terms"]) if "excluded_terms" in ev and isinstance(ev["excluded_terms"], list) else list(DEFAULT_EXCLUDED_TERMS)
    return {
        "blocked_styles": blocked,
        "excluded_terms": excluded,
        "window_start": str(ev.get("window_start") or "18:30"),
        "window_end": str(ev.get("window_end") or "19:30"),
        "inews_show": str(ev.get("inews_show") or "1800"),
        "exclusive_prefix": str(ann.get("exclusive_prefix") if "exclusive_prefix" in ann else "獨家》"),
        "latest_prefix": str(ann.get("latest_prefix") if "latest_prefix" in ann else "最新》"),
    }


def is_evening_style_allowed(style: str, blocked_styles: list[str]) -> bool:
    s = fold_style(style)
    if not s:
        return True
    return not any(fold_style(b) == s for b in blocked_styles)


def is_evening_excluded(slug: str, group: str, excluded_terms: list[str]) -> bool:
    """Single-char terms match slug prefix (ignoring leading tags) or group; multi-char terms match anywhere."""
    s = fold_style(slug)
    s_stripped = LEADING_TAG_RE.sub("", s)
    g = fold_style(group)
    for raw in excluded_terms:
        t = fold_style(raw)
        if not t:
            continue
        if len(t) == 1:
            if s.startswith(t) or s_stripped.startswith(t) or t in g:
                return True
        else:
            if t in s or t in g:
                return True
    return False


def evening_group_sizes(n: int, forced_groups: int | None = None) -> list[int]:
    """Same grouping rule as app/src/logic.js eveningGroupSizes (extra items go to later groups)."""
    if n <= 0:
        return []
    if forced_groups is not None and forced_groups >= 1:
        groups = min(forced_groups, n)
    elif n <= 8:
        return [n]
    else:
        groups = max(2, math.ceil(n / 10))
    base = n // groups
    extra = n % groups
    return [base + (1 if g >= groups - extra else 0) for g in range(groups)]


def split_groups(items: list, forced_groups: int | None = None) -> list[list]:
    out = []
    at = 0
    for size in evening_group_sizes(len(items), forced_groups):
        out.append(items[at:at + size])
        at += size
    return out


def load_evening_items(
    evening_path: Path | None = None,
    rules: dict | None = None,
    day: date | None = None,
) -> tuple[date, str, list[dict], list[dict]]:
    """Load evening.json and return (day, anchor, kept_items, dropped_items)."""
    path = evening_path or (sources.TOOL_DIR / "config" / "evening.json")
    data = json.loads(path.read_text(encoding="utf-8-sig"))
    ev_day = date.fromisoformat(data.get("date") or data.get("itemsDate") or date.today().isoformat())
    if day is not None and ev_day != day:
        raise ValueError(f"evening.json 日期是 {ev_day.isoformat()}，與指定日期 {day.isoformat()} 不符")
    anchor = str(data.get("anchor") or "").strip()
    rules = rules or load_evening_rules()
    kept, dropped = [], []
    for item in data.get("items", []):
        slug = str(item.get("slug") or "").strip()
        style = str(item.get("style") or "").strip()
        group = str(item.get("group") or "").strip()
        if not item.get("included"):
            dropped.append({**item, "drop_reason": "未勾選"})
            continue
        if not is_evening_style_allowed(style, rules["blocked_styles"]):
            dropped.append({**item, "drop_reason": f"樣式排除（{style}）"})
            continue
        if is_evening_excluded(slug, group, rules["excluded_terms"]):
            dropped.append({**item, "drop_reason": "關鍵詞排除（氣象/專題）"})
            continue
        kept.append(item)

    def _time_sort_key(item: dict) -> tuple[int, str]:
        raw = str(item.get("time") or "").strip()
        if not raw:
            return (1, "")
        m = re.match(r"^(\d{1,2}):(\d{2})(?::(\d{2}))?", raw.replace("：", ":"))
        if m:
            return (0, f"{int(m[1]):02d}:{m[2]}:{m[3] or '00'}")
        return (0, raw)

    kept.sort(key=_time_sort_key)
    return ev_day, anchor, kept, dropped


@dataclass
class EveningClip:
    slug: str
    title: str
    style: str
    air_time: str
    group_index: int
    anchor_start: float | None = None
    sot_start: float | None = None
    sot_end: float | None = None
    anchor_clock: str = ""
    sot_start_clock: str = ""
    sot_end_clock: str = ""
    lead_seconds: float = 0.0
    total_seconds: float = 0.0
    check: str = ""
    reason: str = ""
    barrier: str = ""
    notes: list[str] = field(default_factory=list)


@dataclass
class RenderSpan:
    start: float
    end: float
    start_clock: str
    end_clock: str
    slugs: list[str] = field(default_factory=list)


def merge_spans(clips: list[EveningClip], gap_max: float = MERGE_GAP_MAX) -> list[RenderSpan]:
    """Merge contiguous located clips that aired back-to-back without commercials or skipped stories."""
    valid = [c for c in clips if c.anchor_start is not None and c.sot_end is not None and c.sot_end > c.anchor_start]
    valid.sort(key=lambda c: c.anchor_start)
    spans: list[RenderSpan] = []
    for c in valid:
        a, b = c.anchor_start, c.sot_end
        if spans and a - spans[-1].end <= gap_max:
            spans[-1].end = max(spans[-1].end, b)
            spans[-1].end_clock = format_clock(spans[-1].end)
            spans[-1].slugs.append(c.slug)
        else:
            spans.append(RenderSpan(a, b, format_clock(a), format_clock(b), [c.slug]))
    return spans


def _build_render_spans_cmd(segs: list[Segment], spans: list[RenderSpan], bar_png: str, out: Path,
                            work: Path, ffmpeg: str, audio_track: int, use_nvenc: bool, use_cuda: bool) -> list[str]:
    video = video_codec_args(use_nvenc)
    cmd = [ffmpeg, "-hide_banner", "-loglevel", "error", "-y"]
    v_filters, a_filters, concat_inputs = [], [], []
    n = len(spans)
    for i, sp in enumerate(spans):
        in_args = open_range_args(segs, sp.start, sp.end, work, skip_ahead=True, ffmpeg=ffmpeg)
        if use_cuda:
            cmd += [*cuda_input_args(), *in_args]
            v_filters.append(f"[{i}:v:0]{CUDA_DEINT_FILTER},"
                             f"setpts=PTS-STARTPTS,fps={OUTPUT_FPS}[v{i}]")
        else:
            cmd += in_args
            v_filters.append(f"[{i}:v:0]bwdif=mode=send_frame:parity=tff,setpts=PTS-STARTPTS,fps={OUTPUT_FPS}[v{i}]")
        dur = max(round((sp.end - sp.start) / FRAME), 1) * FRAME
        af = ["aresample=async=1:first_pts=0"]
        if i > 0 and dur > 0.2:
            af.append(f"afade=t=in:st=0:d={SPLICE_FADE_SEC:.3f}")
        if i < n - 1 and dur > 0.2:
            af.append(f"afade=t=out:st={max(0.0, dur - SPLICE_FADE_SEC - 0.005):.3f}:d={SPLICE_FADE_SEC:.3f}")
        a_filters.append(f"[{i}:a:{audio_track}]{','.join(af)}[a{i}]")
        concat_inputs.append(f"[v{i}][a{i}]")
    cmd += ["-i", bar_png]
    parts = v_filters + a_filters
    if n > 1:
        parts.append(f"{''.join(concat_inputs)}concat=n={n}:v=1:a=1[vc][ac]")
        v_out, a_out = "[vc]", "[ac]"
    else:
        v_out, a_out = "[v0]", "[a0]"
    bar_parts, pix_args = bar_overlay_filter(v_out, n, use_cuda)
    parts.extend(bar_parts)
    return cmd + ["-filter_complex", ";".join(parts), "-map", "[o]", "-map", a_out,
                  *video, *pix_args, "-c:a", "aac", "-b:a", "192k", "-movflags", "+faststart", str(out)]


def render_spans(segs: list[Segment], spans: list[RenderSpan], bar_png: str, out: Path,
                 ffmpeg: str = DEFAULT_FFMPEG, audio_track: int = 0,
                 nvenc: bool | None = None, cuda: bool | None = None) -> Path:
    """Render one or more continuous spans into a single BAR-overlaid mp4 with direct splice concat."""
    if not spans:
        raise ValueError("沒有可輸出的影片區段")
    out.parent.mkdir(parents=True, exist_ok=True)
    tmp = out.with_name(f"{out.stem}.part{out.suffix or '.mp4'}")
    work = Path(tempfile.mkdtemp(prefix="evrender_"))
    dur = sum(max(sp.end - sp.start, 0.0) for sp in spans)
    timeout = ffmpeg_timeout(dur, minimum=120.0, factor=1.5, overhead=60.0)
    try:
        run_with_cuda_fallback(
            lambda un, uc: _build_render_spans_cmd(segs, spans, bar_png, tmp, work, ffmpeg, audio_track, un, uc),
            ffmpeg, nvenc=nvenc, cuda=cuda, run_fn=subprocess.run, timeout=timeout,
        )
        os.replace(tmp, out)
        return out
    finally:
        try:
            tmp.unlink(missing_ok=True)
        except OSError:
            pass
        shutil.rmtree(work, ignore_errors=True)


def evening_output_dir(root: Path, day: date) -> Path:
    """Hardcoded output directory: `<output_root>/<MMDD>/晚報/`."""
    return Path(root) / f"{day:%m%d}" / EVENING_FOLDER


def _evening_stem(day: date, anchor: str, group_num: int) -> str:
    prefix = f"{day:%m%d}_{safe_name(anchor)}晚報" if anchor else f"{day:%m%d}晚報"
    return f"{prefix}_{group_num}"


def evening_filename(day: date, anchor: str, group_num: int) -> str:
    return _evening_stem(day, anchor, group_num) + ".mp4"


def evening_thumb_filename(day: date, anchor: str, group_num: int) -> str:
    return _evening_stem(day, anchor, group_num) + ".jpg"


def default_output_root(config_path: Path | None = None) -> Path:
    """Resolve `<cut.root>` from NEWS_CUT_ROOT, else config.toml `[cut].root`, else DEFAULTS."""
    env = os.environ.get("NEWS_CUT_ROOT", "").strip()
    if env:
        return Path(env)
    cut_root = str(sources.read_tool_config(config_path).get("cut", {}).get("root") or "").strip()
    return Path(cut_root) if cut_root else Path(DEFAULTS["output_root"])


def _story_not_finished_reason(
    segs: list[Segment],
    start_sec: float,
    end_sec: float,
    day: date,
    now: datetime,
    settle: float,
) -> str:
    """Return a user-facing '還沒錄完' reason when `[start_sec, end_sec]` falls in an unsettled/unlisted ch04 segment."""
    if recording_ready(segs, start_sec, end_sec, day, now, settle):
        return ""
    midnight = datetime.combine(day, datetime.min.time())
    chosen = covering(segs, start_sec, end_sec)
    unsettled = [s for s in chosen if now < midnight + timedelta(seconds=s.start + 600 + settle)]
    if unsettled:
        ready_at = midnight + timedelta(seconds=max(s.start for s in unsettled) + 600 + settle)
        return f"ch04 還沒錄完（預計 {ready_at:%H:%M} 封檔後再剪）"
    if now < midnight + timedelta(seconds=end_sec + 600 + settle):
        return "ch04 還沒錄完（最新錄影檔尚未封檔，請稍後再剪）"
    return ""


def run_evening(day: date | None = None, do_render: bool = True, do_thumb: bool = True,
                evening_path: Path | None = None, forced_groups: int | None = None,
                only_group: int | None = None, root: Path | None = None,
                log=lambda m: print(m, flush=True)) -> dict:
    """Run the full evening bulletin pipeline: filter -> locate SOT + anchor -> merge -> render."""
    root = Path(root) if root is not None else default_output_root()
    cfg = load_config(root)
    rules = load_evening_rules()
    ev_day, anchor, kept, dropped = load_evening_items(evening_path, rules, day)
    out_dir = evening_output_dir(root, ev_day)
    out_dir.mkdir(parents=True, exist_ok=True)
    log(f"[晚報] 日期 {ev_day} 主播「{anchor or '未指定'}」：保留 {len(kept)} 則，排除 {len(dropped)} 則，輸出 {out_dir}")

    groups = split_groups(kept, forced_groups)
    segs = day_segments(ev_day, cfg["recording_root"])
    now = datetime.now()
    midnight = datetime.combine(ev_day, datetime.min.time())
    settle = float(cfg.get("recording_settle_seconds", 20))
    ready_segs = [s for s in segs if now >= midnight + timedelta(seconds=s.start + 600 + settle)]
    win_lo = parse_clock(rules["window_start"]) - 600.0
    win_hi = parse_clock(rules["window_end"]) + 600.0
    cov = covering(ready_segs, win_lo, win_hi)
    pool = Index(root / "cache", cfg["ffmpeg"], cfg["index_threads"], log, cfg["ocr_workers"])
    try:
        pool.ensure(cov)
        rows = pool.rows_between(ready_segs, win_lo, win_hi)
    finally:
        pool.close()

    rundowns = load_rundowns(ev_day)
    tapes = sources.load_tapes([ev_day - timedelta(days=1), ev_day], cfg["tape_dir"])
    tops = load_tops(ev_day, root, cfg["xml_refresh_minutes"], log, cfg["rundown_url"])

    # Build `others` pool from ALL 1800 rundown stories + ALL evening.json items (including excluded ones).
    all_texts: list[tuple[str, Texts]] = []
    seen_slugs: set[str] = set()
    for r in rundowns.get(ev_day, {}).get(rules["inews_show"], []):
        if r.slug and r.slug not in seen_slugs:
            bs = story_bars(r)
            ts = tops.get(r.slug, [])
            if bs or ts:
                all_texts.append((r.slug, Texts(bs, ts)))
                seen_slugs.add(r.slug)
    for item in kept + dropped:
        sl = str(item.get("slug") or "").strip()
        if sl and sl not in seen_slugs:
            t_clean = PREFIX_RE.sub("", str(item.get("title") or "").strip())
            if t_clean:
                all_texts.append((sl, Texts([t_clean], tops.get(sl, []))))
                seen_slugs.add(sl)

    claimed: dict[int, str] = {}
    group_reports: list[dict] = []
    prev_sot_end: float | None = None

    for g_idx, g_items in enumerate(groups, start=1):
        g_clips: list[EveningClip] = []
        g_still: list[dict] = []
        for item in g_items:
            slug = str(item["slug"]).strip()
            title = str(item.get("title") or "").strip()
            style = str(item.get("style") or "").strip()
            air_time = str(item.get("time") or "").strip()
            hint = parse_clock(air_time)
            when_dt = midnight + timedelta(seconds=hint)

            clip = EveningClip(slug=slug, title=title, style=style, air_time=air_time, group_index=g_idx)
            r, r_notes = find_story(rundowns, slug, ev_day, hint)
            clip.notes += r_notes
            bars = story_bars(r) if r is not None else []
            if not bars and title:
                bars = [PREFIX_RE.sub("", title)]
            texts = Texts(bars, tops.get(slug, []))

            tp = sources.tape_for(tapes, slug, when_dt)
            if tp is None and r is not None and r.tape_seconds > 0:
                tp = sources.Tape("", r.tape_seconds + cfg["tail_seconds"][0], when_dt)
                clip.notes.append(f"無 2B，用 iNEWS 帶長 {r.tape_seconds} 秒")

            rec = Record(slug=slug, written=air_time, show=rules["inews_show"], style=style, title=title)
            if tp is not None:
                rec.tape_file, rec.tape_seconds = tp.file, tp.seconds
            else:
                clip.reason = "找不到 2B 帶子也無 iNEWS 帶長"
                g_clips.append(clip)
                continue

            tape_len = max(float(tp.seconds or 0.0), 60.0)
            not_ready = _story_not_finished_reason(segs, hint, hint + tape_len, ev_day, now, settle)
            if not_ready:
                clip.reason = not_ready
                g_still.append({"slug": slug, "group": g_idx, "time": air_time, "reason": not_ready})
                log(f"  [G{g_idx}] {slug} ({air_time}) -> {not_ready}")
                g_clips.append(clip)
                continue

            hint_a = max(win_lo, hint - 420.0)
            hint_b = min(win_hi, hint + 420.0)
            others = [t for s_other, t in all_texts if s_other != slug]
            sub_rows = [row for row in rows if hint_a - 60 <= row.t <= hint_b + 360]

            cut_points(rec, sub_rows, ready_segs, texts, others, hint_a, hint_b, claimed, cfg, tape=tp)
            if rec.start is not None and rec.end is not None:
                not_ready_cut = _story_not_finished_reason(segs, rec.start, rec.end, ev_day, now, settle)
                if not_ready_cut:
                    clip.reason = not_ready_cut
                    g_still.append({"slug": slug, "group": g_idx, "time": air_time, "reason": not_ready_cut})
                    log(f"  [G{g_idx}] {slug} ({air_time}) -> {not_ready_cut}")
                    g_clips.append(clip)
                    continue
                skip_dissolve_head(rec, ready_segs, cfg)
                check_tail(rec, ready_segs, tp, cfg)
                clip.sot_start = rec.start
                clip.sot_end = rec.end
                clip.sot_start_clock = format_clock(rec.start)
                clip.sot_end_clock = format_clock(rec.end)
                clip.check = rec.check
                clip.notes += rec.notes

                anchor_t, barrier_desc, a_notes = find_anchor_start(
                    rec.start, rows, ready_segs, texts, others, cfg, prev_sot_end=prev_sot_end
                )
                clip.anchor_start = anchor_t
                clip.anchor_clock = format_clock(anchor_t)
                clip.barrier = barrier_desc
                clip.lead_seconds = round(rec.start - anchor_t, 2)
                clip.total_seconds = round(rec.end - anchor_t, 2)
                clip.notes += a_notes
                prev_sot_end = rec.end
                log(
                    f"  [G{g_idx}] {slug} ({air_time}) -> 主播 {clip.anchor_clock[:8]} | "
                    f"SOT {clip.sot_start_clock[:8]}~{clip.sot_end_clock[:8]} "
                    f"(導讀 {clip.lead_seconds:.1f}s, 全長 {clip.total_seconds:.1f}s, {clip.check or '未檢'})"
                )
            else:
                not_ready_late = _story_not_finished_reason(segs, hint, hint + tape_len + 120.0, ev_day, now, settle)
                if not_ready_late:
                    clip.reason = not_ready_late
                    g_still.append({"slug": slug, "group": g_idx, "time": air_time, "reason": not_ready_late})
                    log(f"  [G{g_idx}] {slug} ({air_time}) -> {not_ready_late}")
                else:
                    clip.reason = rec.reason or "找不到 SOT 切點"
                    clip.notes += rec.notes
                    log(f"  [G{g_idx}] {slug} ({air_time}) -> 失敗：{clip.reason}")
            g_clips.append(clip)

        spans = merge_spans(g_clips)
        out_path = out_dir / evening_filename(ev_day, anchor, g_idx)
        thumb_path = out_dir / evening_thumb_filename(ev_day, anchor, g_idx)
        group_reports.append({
            "group": g_idx, "output": str(out_path), "rendered": False, "thumbnail": None,
            "story_count": len(g_clips), "located_count": sum(1 for c in g_clips if c.anchor_start is not None),
            "still_recording": g_still,
            "total_seconds": round(sum(sp.end - sp.start for sp in spans), 2),
            "spans": [asdict(sp) for sp in spans], "clips": [asdict(c) for c in g_clips],
            "_job": (g_idx, spans, g_clips, out_path, thumb_path),
        })

    jobs = [rep for rep in group_reports
            if do_render and (only_group is None or only_group == rep["group"])
            and rep["_job"][1] and not rep["still_recording"]]
    if jobs:
        resolve_accel(cfg["ffmpeg"])
        api_key, gemini_model = load_gemini_settings() if do_thumb else ("", "")

        def _run_group(rep: dict) -> None:
            g_idx, spans, g_clips, out_path, thumb_path = rep["_job"]
            log(f"[晚報] 開始輸出第 {g_idx} 支（{len(spans)} 段連續區間，共 {sum(sp.end - sp.start for sp in spans):.0f} 秒）→ {out_path.name}")
            render_spans(ready_segs, spans, cfg["bar_png"], out_path, cfg["ffmpeg"])
            rep["rendered"] = True
            log(f"[晚報] 完成輸出：{out_path}")
            if do_thumb:
                rep["thumbnail"] = generate_evening_thumbnail(
                    out_path, spans, g_clips, thumb_path, cfg["ffmpeg"], api_key=api_key,
                    model=gemini_model, exclusive_prefix=rules["exclusive_prefix"],
                    latest_prefix=rules["latest_prefix"], log=log,
                )

        workers = min(EVENING_RENDER_THREADS, len(jobs))
        if workers > 1:
            with ThreadPoolExecutor(max_workers=workers) as ex:
                list(ex.map(_run_group, jobs))
        else:
            _run_group(jobs[0])

    for rep in group_reports:
        rep.pop("_job", None)
    target_groups = [rep for rep in group_reports if only_group is None or only_group == rep["group"]]
    all_still = [item for rep in target_groups for item in rep.get("still_recording", [])]
    warning = ""
    if all_still:
        slugs_txt = "、".join(item["slug"] for item in all_still)
        first_reason = all_still[0]["reason"]
        blocked_groups = sorted({item["group"] for item in all_still})
        g_label = "、".join(f"第 {g} 支" for g in blocked_groups)
        warning = f"{g_label}有稿件{first_reason}（{slugs_txt}），為避免漏則尚未輸出該支影片，請稍後再剪"
        log(f"[晚報] ⚠ {warning}")
    report = {
        "date": ev_day.isoformat(), "anchor": anchor, "output_dir": str(out_dir), "kept_count": len(kept),
        "still_recording": all_still,
        "warning": warning,
        "dropped": [{"slug": d.get("slug"), "style": d.get("style"), "time": d.get("time"),
                     "reason": d.get("drop_reason")} for d in dropped],
        "groups": group_reports,
    }
    write_json(out_dir / "evening_plan.json", report, indent=2)
    return report
