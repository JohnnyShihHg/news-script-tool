"""Automatic SOT cutter: daily orchestration, state/report persistence, and compatibility facade."""
from __future__ import annotations

import csv
import os
import re
import time
import traceback
from concurrent.futures import ThreadPoolExecutor
from dataclasses import asdict
from datetime import date, datetime, timedelta
from pathlib import Path

from . import sources
from .cut_config import (CONFIG_VERSION, CUTTABLE, DEFAULTS, DONE, DRAFT, ENV_KEYS, LOCAL_KEYS,
                         NOCLIP, NOT_SEEN, RERUN_STYLES, SKIP, WAIT, Logger, Record, day_clock, load_config,
                         load_state, save_state, show_start, slug_core, state_path)
from .cutting import (EDGE_CELLS, WEATHER_RE, Texts, _changes, _other_row, _pick_bar_chain, _transitions,
                      bar_chains, bar_starts, bar_support, change_runs, check_tail, credit_spans,
                      cut_bs, cut_by_head, cut_live, cut_points, draft_points, edge_change,
                      others_bar_after, row_score, shorten_cut_short_tail, skip_dissolve_head, title_rises)
from .headmatch import choose, corr, decode, earlier_repeat, find_head, tail_head_places
from .index import Index, Row, cache_path, index_segment
from .recording import (DEFAULT_FFMPEG, DEFAULT_ROOT, Segment, archive_old_clip, covering, day_segments,
                        format_clock, list_segments, read_json_dict, ready_until, recording_ready, write_json)
from .render import render, render_atomic, safe_name
from .review import HUMAN, apply_requests, cleanup, load_reviews, pending_request_keys, promote_confirmed
from .rundown import (DEFAULT_DIR as RUNDOWN_DIR, RundownStory, bar_score, find_story, load_json,
                      load_rundowns, load_tops, pick_version, story_bars)
from .watch import (WATCH_BEAT_SECONDS, WATCH_FRESH_SECONDS, WATCH_LOOKBACK_MINUTES, WATCH_STATUS, WATCH_STOP,
                    _Status, _hhmm, _other_watch_exists, run_days, watch, watch_alive,
                    watch_crosses_midnight, watch_end, watch_since, watch_status)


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


def _same_airing_already_cut(ev: sources.WriteEvent, prev_rec: Record, day: date) -> bool:
    """True when `ev.aired` points to an airing already covered by `prev_rec` (re-paste of the same broadcast)."""
    if prev_rec.status != DONE or ev.aired is None:
        return False
    if prev_rec.start is not None:
        aired_sec = (ev.aired - datetime.combine(day, datetime.min.time())).total_seconds()
        cut_end = prev_rec.end if prev_rec.end is not None else prev_rec.start + 60.0
        return aired_sec <= cut_end
    return day_clock(ev.aired, day) <= prev_rec.written


def _parse_finished_dt(finished: str) -> datetime | None:
    """Parse `Record.finished` ('YYYY-MM-DD HH:MM:SS') into datetime, or None if invalid/missing."""
    text = str(finished or "").strip()
    if not text:
        return None
    for fmt in ("%Y-%m-%d %H:%M:%S", "%Y-%m-%dT%H:%M:%S"):
        try:
            return datetime.strptime(text[:19], fmt)
        except ValueError:
            continue
    return None


def _protected_reair_key(reair_key: str, old: dict[str, dict], pending_reqs: set[str]) -> bool:
    """True when a cross-show key `slug｜show` holds a manual/completed/pending clip and must not fold."""
    if reair_key in pending_reqs:
        return True
    existing = old.get(reair_key)
    if not existing:
        return False
    return existing.get("check") == HUMAN or existing.get("status") == DONE


def _is_orphan_auto_wait(reair_key: str, on_file: dict[str, dict], pending_reqs: set[str]) -> bool:
    """True when `slug｜show` is a pure automatic WAIT record with no pending manual request."""
    if reair_key in pending_reqs:
        return False
    existing = on_file.get(reair_key)
    if not existing:
        return False
    return existing.get("status") == WAIT and existing.get("check") != HUMAN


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
    if prev_rec.check == HUMAN:
        finished_dt = _parse_finished_dt(prev_rec.finished)
        if finished_dt is not None:
            if ev.when <= finished_dt:
                return ""
            newer_tape = bool(tp is not None and tp.file and tp.modified > finished_dt)
            has_refresh = bool(ev.refresh or sources.has_refresh_near(refreshes, ev.slug, ev.when, after=finished_dt))
        else:
            prev_dt = _clock_to_dt(day, prev_rec.written)
            newer_tape = _has_newer_tape(tp, prev_rec, day)
            has_refresh = bool(ev.refresh or sources.has_refresh_near(refreshes, ev.slug, ev.when, after=prev_dt))
    else:
        prev_dt = _clock_to_dt(day, prev_rec.written)
        newer_tape = _has_newer_tape(tp, prev_rec, day)
        has_refresh = bool(ev.refresh or sources.has_refresh_near(refreshes, ev.slug, ev.when, after=prev_dt))
    if not newer_tape and _same_airing_already_cut(ev, prev_rec, day):
        return ""
    reasons: list[str] = []
    if has_refresh:
        reasons.append("文稿標記抓新")
    if newer_tape:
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
        if read_json_dict(p).get("slug") == rec_key:
            try:
                p.unlink()
                removed = True
            except OSError:
                pass
    return removed


def _archive_old_clip(root: Path, day: date, old_path: Path) -> Path | None:
    return archive_old_clip(root / f"{day:%m%d}", old_path)


def _prepare_same_show_refresh(
    key: str,
    prev_rec: Record,
    prev_dict: dict,
    ev: sources.WriteEvent,
    tapes: dict[str, list[sources.Tape]],
    refreshes: dict[str, list[datetime]],
    day: date,
    prev_done: dict[str, dict],
    replace_old: dict[str, str],
    saved: dict | None = None,
) -> str | None:
    """Record previous DONE output for rollback/archiving on a confirmed same-show 抓新; return note or None."""
    tp_now = sources.tape_for(tapes, ev.slug, ev.when)
    why = _same_show_refresh_reason(ev, prev_rec, tp_now, refreshes, day)
    if not why:
        return None
    if prev_rec.status == DONE:
        prev_done[key] = dict(prev_dict)
    if prev_rec.output:
        replace_old[key] = prev_rec.output
    elif saved and saved.get("replace_old"):
        replace_old[key] = str(saved["replace_old"])
    elif saved and saved.get("output"):
        replace_old[key] = str(saved["output"])
    return f"{why}，重剪覆蓋舊版（原 {prev_rec.written[:8]}）"


def _late_air_deadline(ev: sources.WriteEvent, show: str, midnight: datetime, cfg: dict) -> datetime:
    """Deadline for a same-show delayed 2B story before finalizing NOCLIP."""
    base_min = ev.when + timedelta(minutes=30)
    show_t0 = show_start(show)
    if show_t0 is not None:
        show_grace = midnight + timedelta(seconds=show_t0 + 3600 + 600)
        deadline = max(base_min, show_grace)
    else:
        deadline = base_min
    return min(deadline, ev.when + timedelta(minutes=90))


def _try_cut(rec: Record, log, fn) -> None:
    try:
        fn()
    except Exception as e:
        rec.reason = f"程式錯誤：{e}"
        log(f"{rec.slug} 錯誤\n{traceback.format_exc()}")


def process_day(day: date, cfg: dict, index: Index, log, now: datetime, redo: bool = False,
                only: set[str] | None = None, since: str = "", until: str = "") -> dict[str, Record]:
    """Process one broadcast day: filter writes, cut stories, render clips, and write state + report."""
    root = Path(cfg["output_root"])
    old = load_state(root, day)
    # Keep earlier records already on file so a later `since` start never drops prior clips or manual cuts.
    on_file = dict(old)
    pending_reqs = pending_request_keys(root, day)
    if redo:
        old = {k: v for k, v in old.items() if v.get("check") == HUMAN}
    prev = {ev.slug: {"written": f"{ev.when:%H:%M:%S}"}
            for ev in reversed(sources.write_events(day - timedelta(days=1)))}
    for s in sources.renewed(day):
        prev.pop(s, None)
    prev_state = load_state(root, day - timedelta(days=1))
    if prev_state:
        prev_statuses: dict[str, list[str]] = {}
        for pk, pv in prev_state.items():
            pslug = pv.get("slug") or pk
            pstatus = pv.get("status", "")
            prev_statuses.setdefault(pslug, []).append(pstatus)
            if pk != pslug:
                prev_statuses.setdefault(pk, []).append(pstatus)
        for s, statuses in prev_statuses.items():
            if statuses and all(st in (SKIP, NOCLIP) for st in statuses):
                prev.pop(s, None)
    recs: dict[str, Record] = {}
    events = sources.write_events(day) + sources.extra_writes(day, root)
    if since:
        # 既有 state 裡尚未結案的「等待中」稿件即使寫入時間早於重啟後的 since，也必須繼續重判，
        # 否則手動停啟自動剪輯會把原本在等的稿永久孤立成殭屍 WAIT（12/19 案例）。
        pending_wait_slugs = {
            str(v.get("slug") or k)
            for k, v in old.items()
            if v.get("status") == WAIT
        }
        events = [ev for ev in events if _event_in_since(ev, day, since) or ev.slug in pending_wait_slugs]
    if until:
        events = [ev for ev in events if day_clock(ev.when, day)[:5] < until]
    rundowns = load_rundowns(day)
    # Look back TAPE_LOOKBACK_DAYS for re-aired older tapes (common in late-night shows), and include
    # day + 1 because 24-show tapes airing past midnight appear in the next calendar day's 2B txt.
    tape_days = [day + timedelta(days=offset) for offset in range(-sources.TAPE_LOOKBACK_DAYS, 2)]
    tapes = sources.load_tapes(tape_days, cfg["tape_dir"])
    segs = day_segments(day, cfg["recording_root"])
    midnight = datetime.combine(day, datetime.min.time())
    style_rules = sources.filter_rules()
    default_live_styles = {sources.style_key(s) for s in DEFAULTS["live_styles"] if sources.style_key(s)}
    tool_allowed_styles = {
        sources.style_key(s) for s in (style_rules.get("allowed_styles") or []) if sources.style_key(s)
    }
    styles = {sources.style_key(s) for s in cfg["sot_styles"] if sources.style_key(s)}
    if "dl" in styles:
        styles.add("dlive")
    live_styles = {sources.style_key(s) for s in cfg["live_styles"] if sources.style_key(s)}
    for st_key in tool_allowed_styles:
        if st_key in styles or st_key in live_styles:
            continue
        if st_key in default_live_styles:
            live_styles.add(st_key)
        else:
            styles.add(st_key)
    always_prefixes = list(dict.fromkeys([
        *(str(p).strip() for p in cfg["always_cut_prefixes"] if str(p).strip()),
        *(str(p).strip() for p in (style_rules.get("force_pass_slug_prefixes") or []) if str(p).strip()),
    ]))
    always_terms = list(dict.fromkeys([
        *(str(t).strip() for t in cfg["always_cut_terms"] if str(t).strip()),
        *(str(t).strip() for t in (style_rules.get("blank_style_body_pass_terms") or []) if str(t).strip()),
        *(str(t).strip() for t in (style_rules.get("no_body_pass_terms") or []) if str(t).strip()),
    ]))

    plan = []
    bs_slugs: set[str] = set()
    tops = load_tops(day, root, cfg["xml_refresh_minutes"], log, cfg["rundown_url"])
    airs = sources.aired(day)
    written_bars: list[tuple[float, str, Texts]] = []
    ev_hints: list[tuple[float, datetime | None, bool, RundownStory | None, list[str]]] = []
    for ev in events:
        h, air, used_air = _resolve_search_hint(ev, airs, midnight, cfg)
        r, r_notes = find_story(rundowns, ev.slug, day, h)
        ev_hints.append((h, air, used_air, r, r_notes))
        if r is not None:
            written_bars.append((h, ev.slug, Texts(story_bars(r), tops.get(ev.slug, []))))
    xlist = sources.prelisted(day)
    found = sources.stories(day)
    video_ids = sources.story_video_ids(day)
    collab_titles = sources.load_collab_titles(day) if cfg.get("collab_title_sync", True) else []
    noted = sources.blocked_by_note(day, found)
    secs = sources.sections(day)
    refreshes = sources.refresh_signals(day)
    last_key: dict[str, str] = {}
    quiet: dict[int, float] = {}
    ev_of_rec: dict[int, sources.WriteEvent] = {}
    replace_old: dict[str, str] = {}
    prev_done: dict[str, dict] = {}
    absorbed_keys: set[str] = set()
    for ev, (hint, air, used_air, r, r_notes) in zip(events, ev_hints):
        retry = False
        refresh_note = ""
        ev_clock = day_clock(ev.when, day)
        ev_show = _event_show(ev, secs, r, air, used_air)
        key = ev.slug
        if ev.slug in last_key:
            p = recs[last_key[ev.slug]]
            sec = ev_show
            reair_key = f"{ev.slug}｜{sec}" if (cfg["cut_reairs"] and sec and sec != p.show) else ""
            if p.status == NOCLIP and p.reason.startswith(NOT_SEEN) and ev_clock > p.written \
                    and last_key[ev.slug] not in pending_reqs:
                # Earlier write was an unaired backup; later write means it actually aired.
                # Rule A: never fold back over a HUMAN/DONE/pending cross-show key.
                if reair_key and _protected_reair_key(reair_key, old, pending_reqs):
                    key = reair_key
                else:
                    key = last_key[ev.slug]
                    del recs[key]
                    retry = True
                    # Rule B: clean up superseded automatic orphan WAIT under `slug｜節次`.
                    if reair_key and reair_key != key and _is_orphan_auto_wait(reair_key, on_file, pending_reqs):
                        absorbed_keys.add(reair_key)
            elif cfg["cut_reairs"] and sec and p.show and sec != p.show and p.status != SKIP:
                # Cross-show re-air: track separately as `slug｜節次`.
                key = f"{ev.slug}｜{sec}"
            else:
                key = last_key[ev.slug]
            if not retry and key in recs:
                if key in pending_reqs:
                    continue
                p_cur = recs[key]
                saved = old.get(key)
                note = _prepare_same_show_refresh(key, p_cur, asdict(p_cur), ev, tapes, refreshes, day,
                                                  prev_done, replace_old, saved=saved)
                if note is None:
                    continue
                if saved and str(saved.get("written", "")) >= ev_clock and saved.get("status") in (DONE, SKIP, NOCLIP) \
                        and not (saved.get("status") == NOCLIP and redo) \
                        and not (saved.get("status") == SKIP and str(saved.get("reason", "")).startswith("類型「")):
                    recs[key] = Record(**saved)
                    continue
                refresh_note = note
                del recs[key]
                retry = True
        elif cfg["cut_reairs"]:
            q, sec = old.get(ev.slug), ev_show
            reair_key = f"{ev.slug}｜{sec}" if sec else ""
            if q and q.get("show") and sec and q["show"] != sec and q.get("status") != SKIP \
                    and str(q.get("written", "")) < ev_clock:
                q_not_seen = q.get("status") == NOCLIP and str(q.get("reason", "")).startswith(NOT_SEEN)
                if not q_not_seen or ev.slug in pending_reqs \
                        or (reair_key and _protected_reair_key(reair_key, old, pending_reqs)):
                    key = reair_key
                elif reair_key and _is_orphan_auto_wait(reair_key, on_file, pending_reqs):
                    absorbed_keys.add(reair_key)
            elif key == ev.slug and reair_key and q and q.get("show") == sec \
                    and reair_key not in recs and _is_orphan_auto_wait(reair_key, on_file, pending_reqs):
                absorbed_keys.add(reair_key)
        if only and ev.slug not in only:
            continue
        if key in pending_reqs and key in on_file:
            last_key[ev.slug] = key
            recs[key] = Record(**on_file[key])
            continue
        o = None if retry else old.get(key)
        if o and str(o.get("written", "")) > ev_clock:
            continue
        if o and o.get("status") == WAIT and o.get("replace_old") and key not in replace_old:
            replace_old[key] = str(o["replace_old"])
        if o and o.get("status") == DONE and ev_clock > str(o.get("written", "")):
            note = _prepare_same_show_refresh(key, Record(**o), o, ev, tapes, refreshes, day,
                                              prev_done, replace_old)
            if note is not None:
                refresh_note = note
                o = None
        last_key[ev.slug] = key
        if o and o["status"] == NOCLIP and str(o.get("reason", "")).startswith(NOT_SEEN) and o.get("written", "") < ev_clock:
            o = None
        if o and o["status"] == SKIP and str(o.get("reason", "")).startswith("類型「"):
            o = None
        if o and o["status"] in (DONE, SKIP, NOCLIP) and not (o["status"] == NOCLIP and redo):
            recs[key] = Record(**o)
            continue
        rec = Record(ev.slug, ev_clock, ev.manual, title=found.get(ev.slug, ("", ""))[1],
                     updated=f"{now:%Y-%m-%d %H:%M:%S}", replace_old=replace_old.get(key, ""),
                     aired=day_clock(air, day) if air is not None else "")
        if refresh_note:
            rec.notes.append(refresh_note)
        recs[key] = rec
        ev_of_rec[id(rec)] = ev
        if ev.quiet_since is not None and ev.aired is None:
            quiet[id(rec)] = (ev.quiet_since - midnight).total_seconds()
        if ev.slug in xlist:
            rec.status, rec.reason = SKIP, "預列清單的 (X) 稿（不上網）"
            continue
        if ev.slug in noted:
            rec.status, rec.reason = SKIP, "不上網：" + noted[ev.slug]
            continue
        rec.notes += r_notes
        if used_air and air is not None:
            rec.notes.append(f"整理工具晚 {(ev.when - air).total_seconds() / 60:.0f} 分鐘才寫入，"
                             f"改從 {air:%H:%M:%S}（工具納入時間）找")
        if r is None:
            rec.status, rec.reason = SKIP, "rundown 找不到這個 slug"
            continue
        rec.show = ev_show
        raw_style = r.style.strip()
        editor_note = found.get(ev.slug, ("", ""))[0]
        video_id = r.video_id or video_ids.get(ev.slug, "")
        eff_style, style_note = sources.infer_style(
            raw_style, ev.slug, video_id=video_id, editor_note=editor_note, rules=style_rules
        )
        rec.style = eff_style
        if style_note:
            rec.notes.append(style_note)
        bars = story_bars(r)
        rec.title = rec.title or (bars[0] if bars else "")
        ct = sources.collab_title_for(collab_titles, ev.slug, rec.show)
        if ct and ct[0] and ct[0] != rec.title:
            if rec.title:
                rec.notes.append(f"標題採協作文件修改版（原：{rec.title}）")
            rec.title = ct[0]
        style_lower = sources.style_key(eff_style)
        live = style_lower in live_styles
        if not raw_style and not live and (style_lower == "推播" or "推播" in ev.slug) and live_styles:
            live = True
            rec.notes.append("rundown 類型空白，slug 是推播，照 LIVE 剪")
        bare = sources.strip_leading_tags(ev.slug)
        folded_bare = sources._fold(bare)
        matched_prefix = next((p for p in always_prefixes if sources._fold(p) and folded_bare.startswith(sources._fold(p))), "")
        matched_term = next((t for t in always_terms if sources._fold(t) and sources._fold(t) in folded_bare), "")
        always_cut = bool(matched_prefix) or bool(matched_term)
        if always_cut and cfg["bs_whole"] and ("bs" in style_lower or (not style_lower and folded_bare.endswith("bs"))):
            label = "專題" if matched_prefix else f"含「{matched_term}」"
            rec.notes.append(f"{label} {eff_style or 'BS'}：從上一則結束回棚剪到下一則開始前（含主播）")
            live = True
            bs_slugs.add(ev.slug)
        is_refresh_ev = bool(refresh_note or ev.refresh or sources.has_refresh_near(refreshes, ev.slug, ev.when))
        rerun_cut = (style_lower == "重播") or (style_lower == "預錄" and is_refresh_ev)
        timecode_pass = (
            (not style_lower)
            and bool(style_rules.get("blank_style_timecode_pass", True))
            and bool(sources.slug_timecode(ev.slug))
        )
        if style_lower not in styles and not live:
            if rerun_cut:
                rec.notes.append(f"類型「{eff_style}」，照 SOT 剪輯流程處理")
            elif timecode_pass:
                rec.notes.append("類型空白但 slug 含時間標，比照文稿工具放行剪輯")
            elif ev.manual:
                rec.notes.append(f"手動寫入（類型「{eff_style or '空白'}」），照剪輯流程處理")
            elif not always_cut:
                rec.status, rec.reason = SKIP, f"類型「{eff_style or '空白'}」不是 SOT"
                continue
            elif matched_prefix:
                rec.notes.append(f"類型「{eff_style or '空白'}」不是 SOT，但 slug 是「{matched_prefix}」字頭，照 SOT 剪")
            else:
                rec.notes.append(f"類型「{eff_style or '空白'}」不是 SOT，但 slug 含「{matched_term}」，照剪輯流程處理")
        if ev.slug in prev and not live and not matched_term:
            if not cfg["prev_day_draft"]:
                rec.status, rec.reason = SKIP, f"前一天 {prev[ev.slug]['written'][:5]} 已寫入過（重播）"
                continue
            rec.hold = True
            rec.notes.append(f"前一天 {prev[ev.slug]['written'][:5]} 寫過、今天又抓新：只給草稿不出片，按「對」才出片")
        tp = sources.tape_for(tapes, ev.slug, ev.when) if not live else sources.Tape("", cfg["live_window_after"] - cfg["window_after"], ev.when)
        if tp is None:
            waited = now - ev.when
            live_fb_min = cfg.get("live_fallback_after_minutes", cfg["inews_length_after_minutes"])
            weather_live_style = bool(matched_term) and style_lower not in styles and style_lower not in RERUN_STYLES
            if weather_live_style and waited >= timedelta(minutes=live_fb_min):
                # Live/studio weather (e.g. blank style or 直進) with no 2B: cut as LIVE even if iNEWS has estimated seconds.
                live = True
                tp = sources.Tape("", cfg["live_window_after"] - cfg["window_after"], ev.when)
                rec.notes.append(f"含「{matched_term}」且無 2B（類型「{eff_style or '空白'}」），改照 LIVE 標題條剪")
            elif cfg["inews_length"] and r.tape_seconds > 0 and waited >= timedelta(minutes=cfg["inews_length_after_minutes"]):
                tp = sources.Tape("", r.tape_seconds + cfg["tail_seconds"][0], ev.when)
                rec.notes.append(f"無 2B，用 iNEWS 帶長 {r.tape_seconds} 秒")
            elif matched_term and r.tape_seconds <= 0 and waited >= timedelta(minutes=live_fb_min):
                # Studio weather/always-cut item with no 2B and no iNEWS length: fall back to LIVE bar cutting.
                live = True
                tp = sources.Tape("", cfg["live_window_after"] - cfg["window_after"], ev.when)
                rec.notes.append(f"含「{matched_term}」且無 2B／iNEWS 帶長，改照 LIVE 標題條剪")
            elif cfg.get("no_tape_as_live", True) and r.tape_seconds <= 0 and waited >= timedelta(minutes=live_fb_min):
                # No 2B after scan grace and no iNEWS length (e.g. SL/DL/SLIVE aired live): cut as LIVE instead of waiting 180m.
                live = True
                tp = sources.Tape("", cfg["live_window_after"] - cfg["window_after"], ev.when)
                rec.notes.append("無 2B 且無 iNEWS 帶長，改照 LIVE 標題條剪")
            elif waited < timedelta(minutes=cfg["tape_wait_minutes"]):
                rec.status, rec.reason = WAIT, "2B 掃描還沒有這支帶子"
                continue
            else:
                rec.status, rec.reason = SKIP, "2B 掃描沒有這支帶子，iNEWS 也沒有帶長"
                continue
        rec.tape_file, rec.tape_seconds = tp.file, (0.0 if live else tp.seconds)
        rec.tape_modified = f"{tp.modified:%Y-%m-%d %H:%M:%S}" if (tp.file and not live) else ""
        if not bars and rec.title:
            fallback_title = re.sub(r"^(?:獨家|最新|快訊)》\s*", "", rec.title).strip()
            if fallback_title:
                bars = [fallback_title]
                rec.notes.append("rundown 沒有標題字卡，改用文稿標題比對畫面")
        texts = Texts(bars, tops.get(ev.slug, []))
        if not bars and not texts.tops:
            rec.status, rec.reason = NOCLIP, "rundown 沒有這則的標題字卡，無法比對畫面"
            continue
        before, after = ((cfg["manual_window_before"], cfg["manual_window_after"]) if ev.manual
                         else (cfg["window_before"], cfg["window_after"]))
        written_sec = (ev.when - midnight).total_seconds()
        hi_base = max(hint, written_sec)
        a, b = hint - before, hi_base + after
        need_a, need_b = a - 80.0, b + tp.seconds + 10.0
        early = False
        if not recording_ready(segs, need_a, need_b, day, now, cfg["recording_settle_seconds"]):
            ru = (ready_until(segs, need_a, day, now, cfg["recording_settle_seconds"])
                  if cfg["early_cut"] and tp.head is not None and cfg["head_match"] and not ev.manual else None)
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
        plan.append((rec, texts, a, b, need_a, need_b, hint, hi_base, None if live else tp, early))

    active_recs = {id(v) for v in recs.values()}
    plan = [p for p in plan if id(p[0]) in active_recs]
    if plan:
        # Never index an in-progress segment file (unreadable moov atom fails the round).
        need = {s.path: s for _, _, _, _, na, nb, _, _, _, _ in plan for s in covering(segs, na, nb)
                if now >= midnight + timedelta(seconds=s.start + 600 + cfg["recording_settle_seconds"])}
        index.ensure(sorted(need.values(), key=lambda s: s.start))
    claimed: dict[int, str] = {v.package_t0: v.slug for v in recs.values()
                               if v.status in (DONE, CUTTABLE) and v.package_t0 is not None}
    jobs: list[tuple[Record, Path]] = []
    for rec, texts, a, b, na, nb, hint, hi_base, tp, early in plan:
        ev = ev_of_rec[id(rec)]
        core = slug_core(rec.slug)
        others = [ob for oh, os, ob in written_bars
                  if os != rec.slug and slug_core(os) != core and abs(oh - hint) <= cfg["others_window"]]
        kept = list(rec.notes)

        def _cut_main() -> None:
            rows = index.rows_between(segs, na, nb)
            if tp is None:
                if rec.slug in bs_slugs:
                    cut_bs(rec, rows, segs, texts, a, b, cfg)
                else:
                    cut_live(rec, rows, segs, texts, others, a, b, claimed, cfg, early)
            else:
                cut_points(rec, rows, segs, texts, others, a, b, claimed, cfg, tp, early)

        _try_cut(rec, log, _cut_main)
        if early:
            if rec.start is None:
                rec.status, rec.reason, rec.notes, rec.score, rec.picture_end = WAIT, "ch04 錄影還沒錄完這段", kept, 0.0, None
                continue
            rec.notes.append("提早剪：本則已確認播完，不等滿 15 分鐘" if tp is None
                             else "提早剪：帶子首幀已找到，錄影錄到播完就剪")
        wide_b = hi_base + cfg["window_after_wide"]
        if (rec.start is None and not early and tp is not None and wide_b > b
                and not rec.reason.startswith("程式錯誤")):
            wide_nb = wide_b + tp.seconds + 10.0
            if not recording_ready(segs, na, wide_nb, day, now, cfg["recording_settle_seconds"]):
                rec.status, rec.reason, rec.notes, rec.score, rec.picture_end = WAIT, "ch04 錄影還沒錄完這段（節目可能比 rundown 晚）", kept, 0.0, None
                continue
            first_try = rec.reason
            rec.reason, rec.notes, rec.guess, rec.picture_end, rec.check = "", list(kept), None, None, ""
            _try_cut(rec, log, lambda: (
                index.ensure(covering(segs, nb, wide_nb)),
                cut_points(rec, index.rows_between(segs, na, wide_nb), segs, texts, others, a, wide_b, claimed, cfg, tp),
            ))
            if rec.start is not None:
                rec.notes.append(f"寫入後 {cfg['window_after']:g} 秒內沒找到（{first_try}），放寬到 {cfg['window_after_wide']:g} 秒才找到")
        back_a = a
        show_t0 = show_start(rec.show)
        if (rec.start is None and not early and tp is not None and cfg["window_back_to_show"]
                and show_t0 is not None and not rec.reason.startswith("程式錯誤")):
            lo = show_t0 - cfg["show_lead_seconds"]
            where = f"{rec.show} 節開頭"
            if a - lo > cfg["window_back_max"]:
                lo, where = a - cfg["window_back_near"], f"寫入前 {(cfg['window_before'] + cfg['window_back_near']) / 60:g} 分鐘"
            q = quiet.get(id(rec))
            if q is not None and q - 60.0 < lo and a - (q - 60.0) <= cfg["window_back_max"]:
                lo, where = q - 60.0, f"文稿工具停擺開始（{format_clock(q)[:8]}）"
            if lo < a - 30.0:
                first_try = rec.reason
                rec.reason, rec.notes, rec.guess, rec.picture_end, rec.check = "", list(kept), None, None, ""
                _try_cut(rec, log, lambda: (
                    index.ensure(covering(segs, lo - 80.0, a)),
                    cut_points(rec, index.rows_between(segs, lo - 80.0, nb), segs, texts, others, lo, b, claimed, cfg, tp),
                ))
                if rec.start is not None:
                    rec.notes.append(f"寫入時間附近沒找到（{first_try}），往前放寬到{where}才找到")
                if where.endswith("節開頭"):
                    back_a = lo
        deadline_dt: datetime | None = None
        deadline_ready = False
        eligible = tp is not None and bool(rec.tape_file) and not ev.manual
        if rec.start is None and not early and eligible and not rec.reason.startswith("程式錯誤"):
            deadline_dt = _late_air_deadline(ev, rec.show, midnight, cfg)
            deadline_sec = (deadline_dt - midnight).total_seconds()
            full_deadline_nb = deadline_sec + tp.seconds + 10.0
            deadline_ready = recording_ready(segs, na, full_deadline_nb, day, now, cfg["recording_settle_seconds"])
            ru = ready_until(segs, na, day, now, cfg["recording_settle_seconds"])
            avail_b = deadline_sec if deadline_ready else (min(deadline_sec, ru - tp.seconds - 10.0) if ru is not None else b)
            if avail_b > wide_b + 10.0:
                index.ensure([s for s in covering(segs, wide_b - 30.0, avail_b + tp.seconds + 10.0)
                              if now >= midnight + timedelta(seconds=s.start + 600 + cfg["recording_settle_seconds"])])
                rec.reason, rec.notes, rec.guess, rec.picture_end, rec.check = "", list(kept), None, None, ""
                _try_cut(rec, log, lambda: cut_points(
                    rec,
                    index.rows_between(segs, max(na, wide_b - 110.0), avail_b + tp.seconds + 10.0),
                    segs, texts, others, max(a, wide_b - 30.0), avail_b, claimed, cfg, tp,
                ))
                if rec.start is not None:
                    rec.notes.append(f"寫入後 {cfg['window_after_wide']:g} 秒內沒找到，延後到 {format_clock(rec.start)[:8]} 播出才找到")
        blind_credit_tail_checked = False
        if rec.start is None and cfg["draft"] and not rec.reason.startswith("程式錯誤"):
            span = None
            spans: list[tuple[float, float]] = []
            if cfg["draft_credit"] and tp is not None and rec.tape_seconds > 0:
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
                if rec.guess is not None:
                    spans = [sp for sp in spans if sp[0] - cfg["draft_lead_max"] <= rec.guess <= sp[1]]
                if spans:
                    ordered = sorted(spans, key=lambda sp: abs(sp[1] - hint))
                    # 無標題條、無首幀且有 2B 片尾幀時，先以片尾幀驗證候選，避免誤抓別則「…報導」字卡當草稿。
                    if (rec.guess is None and rec.tape_file and tp.tail is not None
                            and tp.tail_offset is not None and cfg["tail_check"]):
                        blind_credit_why = rec.reason
                        matched_span = None
                        tail_verified = False
                        saw_mismatch = False
                        last_notes: list[str] = []
                        for cand in ordered:
                            probe = Record(rec.slug, rec.written, start=cand[0], end=cand[1],
                                           tape_file=rec.tape_file, tape_seconds=rec.tape_seconds)
                            check_tail(probe, segs, tp, cfg)
                            if probe.check == "對上":
                                matched_span = cand
                                tail_verified = True
                                last_notes = probe.notes
                                break
                            if probe.check == "對不上":
                                saw_mismatch = True
                                last_notes = probe.notes
                            elif probe.check == "":
                                # 解碼失敗無法驗證時保留最接近候選，交由人工確認
                                matched_span = ordered[0]
                                last_notes = probe.notes
                                break
                        if matched_span is not None:
                            span = matched_span
                            blind_credit_tail_checked = True
                            if len(ordered) > 1:
                                rec.notes.append(
                                    f"片尾字卡有 {len(ordered)} 處候選，採片尾幀驗證通過者"
                                    if tail_verified else
                                    f"片尾字卡有 {len(ordered)} 處都可能，取最接近寫入時間的"
                                )
                            draft_points(rec, hint, cfg, span)
                            rec.notes.extend(last_notes)
                            rec.check = "對上" if tail_verified else DRAFT
                        elif saw_mismatch:
                            rec.notes.extend(last_notes)
                            rec.notes.append("片尾記者字卡候選皆與 2B 片尾幀對不上且無本則標題條，判定未播出或非本則，不出草稿")
                            rec.reason = f"{NOT_SEEN}：{blind_credit_why}" if blind_credit_why else NOT_SEEN
                        else:
                            span = ordered[0]
                    else:
                        span = ordered[0]
                        if len(ordered) > 1:
                            rec.notes.append(f"片尾字卡有 {len(ordered)} 處都可能，取最接近寫入時間的")
            if rec.start is None:
                if span is None and rec.guess is None:
                    if not rec.reason.startswith(NOT_SEEN):
                        rec.reason = f"{NOT_SEEN}：{rec.reason}" if rec.reason else NOT_SEEN
                else:
                    draft_points(rec, hint, cfg, span)
        if rec.start is None:
            if (eligible and rec.reason.startswith(NOT_SEEN) and not deadline_ready
                    and deadline_dt is not None and now < deadline_dt + timedelta(minutes=20)
                    and now <= midnight + timedelta(days=2)):
                rec.status = WAIT
                rec.reason = f"畫面上還找不到，同節次等待延後播出（最多等到 {deadline_dt:%H:%M}）"
                continue
            rec.status = NOCLIP
            log(f"不出片 {rec.slug}：{rec.reason}")
            continue
        drafted = rec.check == DRAFT or blind_credit_tail_checked
        rec.status, rec.reason = CUTTABLE, ""
        if not drafted and rec.slug not in bs_slugs:
            try:
                skip_dissolve_head(rec, segs, cfg)
            except Exception as e:
                log(f"{rec.slug} 檢查開頭溶接出錯：{e}")
        if not drafted and cfg["start_trim_frames"] > 0:
            rec.start = round(rec.start + cfg["start_trim_frames"] * 1001 / 30000, 3)
            rec.start_clock = format_clock(rec.start)
        if tp is not None and rec.tape_file and not blind_credit_tail_checked:
            check_tail(rec, segs, tp, cfg)
            if (rec.check == "對不上" and rec.start is not None and rec.end is not None
                    and not drafted and rec.slug not in bs_slugs):
                shorten_cut_short_tail(rec, index.rows_between(segs, rec.start, rec.end), segs, texts, cfg)
        if drafted and rec.check != "對上":
            rec.check = DRAFT
        if rec.hold:
            rec.status, rec.finished = DONE, f"{datetime.now():%Y-%m-%d %H:%M:%S}"
            log(f"草稿（不出片）{rec.slug} {rec.start_clock}-{rec.end_clock}：前一天寫過又抓新，按「對」才出片")
            continue
        if cfg["render"]:
            folder = root / f"{day:%m%d}"
            if not rec.tape_file or rec.check in ("對不上", DRAFT):
                folder = folder / "待確認"
            jobs.append((rec, folder / (rec.show or "未知節次") / (safe_name(rec.title or rec.slug) + ".mp4")))

    # C1 in-flight yield #1: re-check pending manual requests before rendering jobs.
    live_pending = pending_request_keys(root, day)
    key_of_rec = {id(v): k for k, v in recs.items()}
    if live_pending:
        jobs = [job for job in jobs if key_of_rec.get(id(job[0]), job[0].slug) not in live_pending]
        for k in list(live_pending):
            if k not in recs:
                continue
            if k in on_file:
                recs[k] = Record(**on_file[k])
            else:
                recs.pop(k, None)
            log(f"偵測到人工重剪需求，自動剪輯讓路：{k}")

    if cfg["render"]:
        reviews = load_reviews(root, day)
        for k, v in recs.items():
            if k in live_pending:
                continue
            if v.hold and v.status == DONE and not v.output and v.start is not None and v.end is not None and \
                    (reviews.get(k) or {}).get("verdict") == "對":
                jobs.append((v, root / f"{day:%m%d}" / (v.show or "未知節次") / (safe_name(v.title or v.slug) + ".mp4")))
        for k, raw in on_file.items():
            if k in recs or k in live_pending:
                continue
            if only and raw.get("slug") not in only:
                continue
            if (reviews.get(k) or {}).get("verdict") != "對":
                continue
            v = Record(**raw)
            if v.hold and v.status == DONE and not v.output and v.start is not None and v.end is not None:
                if recording_ready(segs, v.start, v.end, day, now, cfg["recording_settle_seconds"]):
                    recs[k] = v
                    jobs.append((v, root / f"{day:%m%d}" / (v.show or "未知節次") / (safe_name(v.title or v.slug) + ".mp4")))

    key_of_rec = {id(v): k for k, v in recs.items()}

    def output(job) -> None:
        rec, out = job
        rec_key = key_of_rec.get(id(rec), rec.slug)
        if rec_key in pending_request_keys(root, day):
            log(f"偵測到人工重剪需求，取消自動輸出：{rec_key}")
            return
        old_out = replace_old.get(rec_key, "")
        try:
            archived = render_atomic(
                segs, rec.start, rec.end, cfg["bar_png"], out, cfg["ffmpeg"],
                day_dir=root / f"{day:%m%d}",
                archive_paths=(Path(old_out),) if old_out else (),
                render_fn=render,
                archive_fn=lambda _dd, p: _archive_old_clip(root, day, p),
            )
            if archived:
                rec.notes.append(f"舊版已移至 舊版\\{'、'.join(p.name for p in archived)}")
            if old_out and _invalidate_stale_review(root, day, rec_key):
                rec.notes.append("同節次抓新已清除舊的人工確認，新片依檢查結果重新確認")
            rec.status, rec.output, rec.replace_old = DONE, str(out), ""
            rec.finished = f"{datetime.now():%Y-%m-%d %H:%M:%S}"
            tag = "（抓新覆蓋舊版）" if old_out else ""
            log(f"已剪輯{tag} {rec.slug} {rec.start_clock}-{rec.end_clock} → {out}")
        except Exception as e:
            rec.status, rec.reason = NOCLIP, f"輸出失敗：{e}"
            log(f"輸出失敗 {rec.slug}\n{traceback.format_exc()}")

    with ThreadPoolExecutor(max(1, cfg["render_threads"])) as ex:
        list(ex.map(output, jobs))
    rendered_keys = {key_of_rec.get(id(rec), rec.slug) for rec, _ in jobs}
    # C1 in-flight yield #3: re-check pending manual requests before finalizing/saving state.
    final_pending = pending_request_keys(root, day)
    for k in final_pending:
        if k in on_file:
            recs[k] = Record(**on_file[k])
        else:
            recs.pop(k, None)
    for k, r in list(recs.items()):
        if k in final_pending:
            continue
        if r.status in (NOCLIP, SKIP) and k in prev_done and not r.reason.startswith("不上網"):
            old_out_p = prev_done[k].get("output") or ""
            if old_out_p and Path(old_out_p).exists():
                restored = Record(**prev_done[k])
                restored.notes.append(f"同節次抓新重剪失敗（{r.reason}），保留原版成品")
                recs[k] = restored
                continue
        if r.status in (SKIP, NOCLIP) and not r.finished:
            r.finished = f"{datetime.now():%Y-%m-%d %H:%M:%S}"
        if k in on_file and k not in rendered_keys:
            try:
                prev_rec = Record(**on_file[k])
            except TypeError:
                prev_rec = None
            if prev_rec is not None:
                cur_cmp = {f: v for f, v in asdict(r).items() if f not in ("updated", "finished")}
                prev_cmp = {f: v for f, v in asdict(prev_rec).items() if f not in ("updated", "finished")}
                if cur_cmp == prev_cmp:
                    if prev_rec.updated:
                        r.updated = prev_rec.updated
                    if prev_rec.finished:
                        r.finished = prev_rec.finished
    if only:
        for r in recs.values():
            log(f"[測試] {r.slug} {r.status} {r.start_clock}-{r.end_clock} {r.reason} {'；'.join(r.notes)}")
        return recs
    drop_keys = absorbed_keys - final_pending
    kept = keep_unjudged(on_file, recs, drop_keys=drop_keys)
    if collab_titles:
        sync_collab_titles(
            kept, collab_titles, log,
            now_ts=time.time(),
            settle_seconds=float(cfg.get("collab_title_settle_seconds", 20.0)),
        )
    save_state(root, day, kept)
    write_report(root, day, kept)
    return recs


def render_confirmed_holds(
    root: Path,
    day: date,
    st: dict[str, dict],
    reviews: dict[str, dict],
    cfg: dict,
    log,
    now: datetime,
) -> bool:
    """Render `hold=True` clips confirmed 「對」 after `process_day()` no longer re-evaluates them."""
    if not cfg.get("render", True):
        return False
    pending_reqs = pending_request_keys(root, day)
    targets: list[tuple[str, Record]] = []
    for k, raw in st.items():
        if k in pending_reqs:
            continue
        if (reviews.get(k) or {}).get("verdict") != "對":
            continue
        rec = Record(**raw)
        if rec.hold and rec.status == DONE and not rec.output and rec.start is not None and rec.end is not None:
            targets.append((k, rec))
    if not targets:
        return False
    segs = day_segments(day, cfg["recording_root"])
    changed = False
    for k, rec in targets:
        if not recording_ready(segs, rec.start, rec.end, day, now, cfg["recording_settle_seconds"]):
            continue
        out = root / f"{day:%m%d}" / (rec.show or "未知節次") / (safe_name(rec.title or rec.slug) + ".mp4")
        try:
            archived = render_atomic(
                segs, rec.start, rec.end, cfg["bar_png"], out, cfg["ffmpeg"],
                day_dir=root / f"{day:%m%d}",
                render_fn=render,
                archive_fn=lambda _dd, p: _archive_old_clip(root, day, p),
            )
            if archived:
                rec.notes.append(f"舊版已移至 舊版\\{'、'.join(p.name for p in archived)}")
            rec.output = str(out)
            rec.finished = f"{now:%Y-%m-%d %H:%M:%S}"
            rec.notes.append("草稿人工確認「對」，補出片")
            log(f"草稿人工確認「對」，補出片 {rec.slug} {rec.start_clock}-{rec.end_clock} → {out}")
        except Exception as e:
            rec.status = NOCLIP
            rec.reason = f"輸出失敗：{e}"
            rec.finished = f"{now:%Y-%m-%d %H:%M:%S}"
            log(f"補出片失敗 {rec.slug}\n{traceback.format_exc()}")
        st[k] = asdict(rec)
        changed = True
    return changed


_RENAME_WARNED: set[str] = set()


def sync_collab_titles(
    recs: dict[str, Record],
    collab_titles: list[dict],
    log,
    *,
    now_ts: float,
    settle_seconds: float = 20.0,
) -> bool:
    """Update `rec.title` and rename local rendered `.mp4` files when the collab doc title changed."""
    if not collab_titles:
        return False
    changed = False
    for key, rec in recs.items():
        if rec.status == SKIP:
            continue
        ct = sources.collab_title_for(collab_titles, rec.slug, rec.show)
        if not ct:
            continue
        new_title, changed_at = ct
        if not new_title or new_title == rec.title:
            continue
        if changed_at > 0 and settle_seconds > 0 and now_ts - changed_at < settle_seconds:
            continue
        if rec.status == DONE and rec.output:
            old_path = Path(rec.output)
            new_path = old_path.with_name(safe_name(new_title) + (old_path.suffix or ".mp4"))
            if old_path != new_path:
                if old_path.exists():
                    if old_path.name.lower() != new_path.name.lower() and new_path.exists():
                        warn_key = f"exists:{old_path}->{new_path}"
                        if warn_key not in _RENAME_WARNED:
                            _RENAME_WARNED.add(warn_key)
                            log(f"依協作文件改名略過 {key}：已有同名檔 {new_path.name}")
                        continue
                    try:
                        os.rename(old_path, new_path)
                    except OSError as exc:
                        warn_key = f"err:{old_path}->{new_path}"
                        if warn_key not in _RENAME_WARNED:
                            _RENAME_WARNED.add(warn_key)
                            log(f"依協作文件改名失敗 {key}（檔案可能開著，下輪再試）：{exc}")
                        continue
                    _RENAME_WARNED.discard(f"err:{old_path}->{new_path}")
                    rec.output = str(new_path)
                    rec.notes.append(f"依協作文件改名：{old_path.name} → {new_path.name}")
                    log(f"已依協作文件改名 {key}：{old_path.name} → {new_path.name}")
        rec.title = new_title
        changed = True
    return changed


OTHER_LATE_MAX_SECONDS = 7200   # [別台寫入] 附有明確 rundown 播出時間時，容許補認同節較早的稿（含兩小時併節）


def _event_in_since(ev: sources.WriteEvent, day: date, since: str) -> bool:
    """Filter watch events >= `since`; delayed [別台寫入] must pass both write and aired clocks."""
    if not since:
        return True
    if day_clock(ev.when, day)[:5] < since:
        return False
    if ev.other and ev.aired is not None and day_clock(ev.aired, day)[:5] < since:
        return False
    return True


def _event_show(
    ev: sources.WriteEvent,
    secs: list[tuple[datetime, str]],
    r: RundownStory | None,
    air: datetime | None,
    used_air: bool,
) -> str:
    """Resolve the broadcast show of a write event.

    Priority:
    1. `ev.show` matched from the log's exact show ranges (`｜範圍 ...`) against `ev.aired`
       (handles both early show switches and post-switch back-fills of the previous show).
    2. Delayed writes (`used_air`, both local `[寫入] 成功` and `[別台寫入]`) prefer the rundown's
       show (`r.show`) or `section_at(secs, air)` so they are not misassigned to a newer show.
    3. Otherwise fall back to `section_at(secs, ev.when) or r.show`.
    """
    if ev.show and not ev.manual:
        return ev.show
    if used_air:
        if r is not None and r.show:
            return r.show
        if air is not None:
            by_air = sources.section_at(secs, air)
            if by_air:
                return by_air
    return sources.section_at(secs, ev.when) or (r.show if r is not None else "")


def _resolve_search_hint(ev: sources.WriteEvent, airs: dict[str, list[tuple[datetime, datetime]]],
                         midnight: datetime, cfg: dict) -> tuple[float, datetime | None, bool]:
    """Resolve search center (seconds from midnight) and whether an earlier aired time was used."""
    hint = (ev.when - midnight).total_seconds()
    air = ev.aired or sources.aired_before(airs, ev.slug, ev.when)
    max_late = (max(cfg["late_write_max_seconds"], OTHER_LATE_MAX_SECONDS)
                if (ev.other and ev.aired is not None) else cfg["late_write_max_seconds"])
    if air is not None and not ev.manual and cfg["late_write_seconds"] < (ev.when - air).total_seconds() <= max_late:
        return (air - midnight).total_seconds() + 60.0, air, True
    return hint, air, False


def keep_unjudged(
    on_file: dict[str, dict],
    recs: dict[str, Record],
    drop_keys: set[str] | None = None,
) -> dict[str, Record]:
    """Merge this round's records with prior records on file that were not re-judged."""
    dropped = drop_keys or set()
    out = {k: Record(**v) for k, v in on_file.items() if k not in recs and k not in dropped}
    out.update(recs)
    return out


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
