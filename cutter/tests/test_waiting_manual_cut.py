"""TDD tests for C1-C7: waiting-state manual cutting, race yielding, fold protection, orphan cleanup, and tail clamping."""
from __future__ import annotations

import contextlib
import io
import json
import os
import sys
import tempfile
import unittest
from datetime import date, datetime, timedelta
from pathlib import Path
from unittest import mock

sys.path.insert(0, str(Path(__file__).resolve().parents[1]))

from news_cut import __main__ as cli
from news_cut import auto, deliver, proxy, review, sources, watch
from news_cut.recording import Segment, format_clock
from news_cut.rundown import RundownStory


class _DummyIndex:
    def ensure(self, _segs) -> None:
        return None

    def rows_between(self, _segs, _a, _b):
        return []


def _base_cfg(root: Path, rec_root: Path | None = None) -> dict:
    cfg = dict(auto.DEFAULTS)
    cfg.update({
        "output_root": str(root),
        "recording_root": str(rec_root or (root / "rec")),
        "render": True,
        "bar_png": "bar.png",
        "ffmpeg": "ffmpeg",
        "start_trim_frames": 0,
        "collab_title_sync": False,
        "window_back_to_show": False,
        "deliver_root": "",
        "recording_settle_seconds": 20,
    })
    return cfg


def _make_tape(name: str = "t1.mxf", seconds: float = 65.0, mod: datetime | None = None) -> sources.Tape:
    return sources.Tape(
        name,
        seconds,
        mod or datetime(2026, 12, 31, 21, 50, 0),
        head_offset=0.5,
        head=b"\x01" * 16,
        head2=b"\x02" * 16,
        tail_offset=seconds - 5.0,
        tail=b"\x03" * 16,
        tail2=b"\x04" * 16,
    )


def _write_req(root: Path, day: date, slug: str, start: float, end: float, at: str = "2026-12-31 22:05:00",
               name: str | None = None) -> Path:
    folder = root / "requests" / f"{day:%Y%m%d}"
    folder.mkdir(parents=True, exist_ok=True)
    req_path = folder / (name or f"{slug}__1.json")
    req_path.write_text(json.dumps({
        "slug": slug,
        "start": start,
        "end": end,
        "by": "PC1",
        "at": at,
    }, ensure_ascii=False), encoding="utf-8")
    return req_path


def _process_day_patches(
    day: date,
    events: list[sources.WriteEvent],
    rundowns: dict,
    *,
    tapes: dict | None = None,
    stories: dict | None = None,
    sections: list | None = None,
    refreshes: dict | None = None,
    collab_titles: list | None = None,
    segs: list[Segment] | None = None,
    recording_ready_fn=None,
    cut_points_fn=None,
    cut_live_fn=None,
    render_fn=None,
):
    stack = contextlib.ExitStack()
    stack.enter_context(mock.patch.object(sources, "write_events", side_effect=lambda d: events if d == day else []))
    stack.enter_context(mock.patch.object(sources, "extra_writes", return_value=[]))
    stack.enter_context(mock.patch.object(sources, "renewed", return_value=set()))
    stack.enter_context(mock.patch.object(sources, "load_tapes", return_value=tapes or {}))
    stack.enter_context(mock.patch.object(sources, "aired", return_value={}))
    stack.enter_context(mock.patch.object(sources, "prelisted", return_value=set()))
    stack.enter_context(mock.patch.object(sources, "stories", return_value=stories or {}))
    stack.enter_context(mock.patch.object(sources, "blocked_by_note", return_value={}))
    stack.enter_context(mock.patch.object(sources, "sections", return_value=sections or []))
    stack.enter_context(mock.patch.object(sources, "refresh_signals", return_value=refreshes or {}))
    stack.enter_context(mock.patch.object(sources, "load_collab_titles", return_value=collab_titles or []))
    stack.enter_context(mock.patch.object(auto, "load_rundowns", return_value=rundowns))
    stack.enter_context(mock.patch.object(auto, "load_tops", return_value={}))
    stack.enter_context(mock.patch.object(auto, "day_segments", return_value=segs if segs is not None else [Segment(Path("seg.mp4"), 78600.0)]))
    if recording_ready_fn is None:
        stack.enter_context(mock.patch.object(auto, "recording_ready", return_value=True))
    elif callable(recording_ready_fn):
        stack.enter_context(mock.patch.object(auto, "recording_ready", side_effect=recording_ready_fn))
    else:
        stack.enter_context(mock.patch.object(auto, "recording_ready", return_value=bool(recording_ready_fn)))
    if cut_points_fn is not None:
        stack.enter_context(mock.patch.object(auto, "cut_points", side_effect=cut_points_fn))
    if cut_live_fn is not None:
        stack.enter_context(mock.patch.object(auto, "cut_live", side_effect=cut_live_fn))
    stack.enter_context(mock.patch.object(auto, "skip_dissolve_head"))
    stack.enter_context(mock.patch.object(auto, "check_tail"))
    if render_fn is not None:
        stack.enter_context(mock.patch.object(auto, "render", side_effect=render_fn))
    return stack


class WaitingManualCutTests(unittest.TestCase):
    # ------------------------------------------------------------------ C1
    def test_c1_pending_request_keys_and_in_flight_yield(self) -> None:
        day = date(2026, 12, 31)
        with tempfile.TemporaryDirectory() as td:
            root = Path(td)
            req_dir = root / "requests" / "20261231"
            done_dir = req_dir / "done"
            done_dir.mkdir(parents=True)

            # Normal pending request
            _write_req(root, day, "合成等待甲2200", 79200.0, 79260.0)
            # Pending request with .wait.json beside it -> MUST be included
            p_wait = _write_req(root, day, "合成等待乙2200", 79500.0, 79560.0, name="合成等待乙2200__1.json")
            p_wait.with_name("合成等待乙2200__1.wait.json").write_text(
                json.dumps({"waiting": "ch04 錄影還沒錄完這段"}, ensure_ascii=False), encoding="utf-8"
            )
            # Stray .result.json in pending folder -> MUST be excluded
            (req_dir / "合成結果丙2200__1.result.json").write_text(
                json.dumps({"slug": "合成結果丙2200", "ok": True}, ensure_ascii=False), encoding="utf-8"
            )
            # Request already in done/ -> MUST be excluded
            (done_dir / "合成已完丁2200__1.json").write_text(
                json.dumps({"slug": "合成已完丁2200", "start": 79000.0, "end": 79060.0}, ensure_ascii=False),
                encoding="utf-8",
            )

            keys = review.pending_request_keys(root, day)
            self.assertEqual(keys, {"合成等待甲2200", "合成等待乙2200"})

        # In-flight yield sub-case 1: request arrives inside cut_points before render
        with tempfile.TemporaryDirectory() as td:
            root = Path(td)
            cfg = _base_cfg(root)
            slug = "合成競態讓路2200"
            title = "合成競態讓路標題"
            wait_rec = auto.Record(
                slug=slug, written="22:00:00", status=auto.WAIT, show="2200", style="SOT",
                title=title, reason="ch04 錄影還沒錄完這段", tape_file="t1.mxf", tape_seconds=65.0,
            )
            auto.save_state(root, day, {slug: wait_rec})
            ev = sources.WriteEvent(datetime(2026, 12, 31, 22, 0, 0), slug, False, show="2200")
            story = RundownStory(slug=slug, style="SOT", tape_seconds=60, bars=[title], show="2200")
            tp = _make_tape("t1.mxf", 65.0, datetime(2026, 12, 31, 21, 55, 0))
            render_calls: list[Path] = []

            def fake_cut_and_drop_req(rec, *_a, **_kw):
                # User submits manual request while auto cutting is in flight!
                _write_req(root, day, slug, 79210.0, 79270.0)
                rec.start, rec.end = 79200.0, 79260.0
                rec.start_clock, rec.end_clock = format_clock(rec.start), format_clock(rec.end)
                rec.check = "對上"

            def fake_render(_s, _a, _b, _bar, out_path, _ff):
                out_path.parent.mkdir(parents=True, exist_ok=True)
                out_path.write_bytes(b"AUTO")
                render_calls.append(out_path)
                return out_path

            with _process_day_patches(
                day, [ev], {day: {"2200": [story]}},
                tapes={slug: [tp]}, stories={slug: ("", title)},
                sections=[(datetime(2026, 12, 31, 21, 55, 0), "2200")],
                cut_points_fn=fake_cut_and_drop_req, render_fn=fake_render,
            ):
                auto.process_day(day, cfg, _DummyIndex(), lambda _m: None, datetime(2026, 12, 31, 22, 15, 0))

            self.assertEqual(render_calls, [], "有未結案人工重剪需求時，不得執行自動渲染")
            saved = auto.load_state(root, day)
            self.assertEqual(saved[slug]["status"], auto.WAIT)
            self.assertEqual(saved[slug]["reason"], "ch04 錄影還沒錄完這段")
            self.assertIsNone(saved[slug]["start"])

        # In-flight yield sub-case 2: request arrives when auto would judge WAIT -> NOCLIP
        with tempfile.TemporaryDirectory() as td:
            root = Path(td)
            cfg = _base_cfg(root)
            slug = "合成競態擋不出片2200"
            title = "合成競態擋不出片標題"
            wait_rec = auto.Record(
                slug=slug, written="22:00:00", status=auto.WAIT, show="2200", style="SOT",
                title=title, reason="ch04 錄影還沒錄完這段", tape_file="t1.mxf", tape_seconds=65.0,
            )
            auto.save_state(root, day, {slug: wait_rec})
            ev = sources.WriteEvent(datetime(2026, 12, 31, 22, 0, 0), slug, False, show="2200")
            story = RundownStory(slug=slug, style="SOT", tape_seconds=60, bars=[title], show="2200")
            tp = _make_tape("t1.mxf", 65.0, datetime(2026, 12, 31, 21, 55, 0))

            def fake_cut_miss(rec, *_a, **_kw):
                _write_req(root, day, slug, 79210.0, 79270.0)
                rec.reason = f"{auto.NOT_SEEN}：沒找到"

            with _process_day_patches(
                day, [ev], {day: {"2200": [story]}},
                tapes={slug: [tp]}, stories={slug: ("", title)},
                sections=[(datetime(2026, 12, 31, 21, 55, 0), "2200")],
                cut_points_fn=fake_cut_miss,
            ), mock.patch.object(auto, "credit_spans", return_value=[]):
                auto.process_day(day, cfg, _DummyIndex(), lambda _m: None, datetime(2026, 12, 31, 23, 50, 0))

            saved = auto.load_state(root, day)
            self.assertEqual(saved[slug]["status"], auto.WAIT, "不可把有待處理人工需求的 WAIT 改判為 NOCLIP")
            self.assertEqual(saved[slug]["reason"], "ch04 錄影還沒錄完這段")

        # In-flight yield sub-case 3: request arrives during output of another clip before save_state
        with tempfile.TemporaryDirectory() as td:
            root = Path(td)
            cfg = _base_cfg(root)
            slug_a = "合成先渲染甲2200"
            slug_b = "合成同輪讓路乙2200"
            wait_b = auto.Record(
                slug=slug_b, written="22:02:00", status=auto.WAIT, show="2200", style="SOT",
                title="乙標題", reason="2B 掃描還沒有這支帶子",
            )
            auto.save_state(root, day, {slug_b: wait_b})
            ev_a = sources.WriteEvent(datetime(2026, 12, 31, 22, 0, 0), slug_a, False, show="2200")
            ev_b = sources.WriteEvent(datetime(2026, 12, 31, 22, 2, 0), slug_b, False, show="2200")
            st_a = RundownStory(slug=slug_a, style="SOT", tape_seconds=60, bars=["甲標題"], show="2200")
            st_b = RundownStory(slug=slug_b, style="SOT", tape_seconds=60, bars=["乙標題"], show="2200")
            tp_a = _make_tape("a.mxf", 65.0, datetime(2026, 12, 31, 21, 55, 0))

            def fake_cut_a(rec, *_a, **_kw):
                rec.start, rec.end = 79200.0, 79260.0
                rec.start_clock, rec.end_clock = format_clock(rec.start), format_clock(rec.end)
                rec.check = "對上"

            def fake_render_a(_s, _a, _b, _bar, out_path, _ff):
                # User submits manual request for B while A is being encoded!
                _write_req(root, day, slug_b, 79320.0, 79380.0)
                out_path.parent.mkdir(parents=True, exist_ok=True)
                out_path.write_bytes(b"CLIP_A")
                return out_path

            with _process_day_patches(
                day, [ev_a, ev_b], {day: {"2200": [st_a, st_b]}},
                tapes={slug_a: [tp_a]},
                stories={slug_a: ("", "甲標題"), slug_b: ("", "乙標題")},
                sections=[(datetime(2026, 12, 31, 21, 55, 0), "2200")],
                cut_points_fn=fake_cut_a, render_fn=fake_render_a,
            ):
                # Now 22:15 (past 2 min fallback) would otherwise change slug_b's reason to iNEWS length / WAIT note
                auto.process_day(day, cfg, _DummyIndex(), lambda _m: None, datetime(2026, 12, 31, 22, 15, 0))

            saved = auto.load_state(root, day)
            self.assertEqual(saved[slug_a]["status"], auto.DONE)
            self.assertEqual(saved[slug_b]["status"], auto.WAIT)
            self.assertEqual(saved[slug_b]["reason"], "2B 掃描還沒有這支帶子")
            self.assertEqual(saved[slug_b]["notes"], [], "save_state 前必須讓路保留 on_file 原狀")

    # ------------------------------------------------------------------ C2
    def test_c2_wait_json_exclusive_lock_across_rounds_until_sealed(self) -> None:
        # Cross-midnight 2400 show case: start=86700 (24:05:00), end=86760 (24:06:00)
        day = date(2026, 12, 31)
        slug = "合成跨夜等待2400"
        title = "合成跨夜等待標題"
        start, end = 86700.0, 86760.0
        with tempfile.TemporaryDirectory() as td:
            root = Path(td)
            cfg = _base_cfg(root)
            auto.save_state(root, day, {
                slug: auto.Record(
                    slug=slug, written="24:04:00", status=auto.WAIT, show="2400",
                    style="LIVE", title=title, reason="ch04 錄影還沒錄完這段",
                )
            })
            req_path = _write_req(root, day, slug, start, end, at="2027-01-01 00:08:00")
            wait_path = req_path.with_name(req_path.stem + ".wait.json")
            ev = sources.WriteEvent(datetime(2027, 1, 1, 0, 4, 0), slug, False, show="2400")
            story = RundownStory(slug=slug, style="LIVE", tape_seconds=0, bars=[title], show="2400")
            segs = [Segment(Path("seg_2400.mp4"), 86400.0)]  # 24:00..24:10 -> seals at 00:10:20
            render_calls: list[Path] = []
            auto_cut_calls: list[str] = []

            def fake_render(_segs, _s, _e, _bar, out_path, _ff):
                out_path.parent.mkdir(parents=True, exist_ok=True)
                out_path.write_bytes(b"MANUAL_2400_CLIP")
                render_calls.append(out_path)
                return out_path

            # Round 1 & Round 2: recording not settled yet (00:09:00 and 00:10:10)
            for now_dt in (datetime(2027, 1, 1, 0, 9, 0), datetime(2027, 1, 1, 0, 10, 10)):
                with (
                    mock.patch.object(auto, "day_segments", return_value=segs),
                    mock.patch.object(review, "render", side_effect=fake_render),
                ):
                    cut = review.apply_requests(root, cfg, lambda _m: None, now_dt, days_back=2)
                self.assertEqual(cut, 0)
                self.assertTrue(req_path.exists())
                self.assertTrue(wait_path.exists())

                with _process_day_patches(
                    day, [ev], {day: {"2400": [story]}},
                    stories={slug: ("", title)},
                    sections=[(datetime(2026, 12, 31, 23, 55, 0), "2400")],
                    segs=segs, recording_ready_fn=True,
                    cut_live_fn=lambda rec, *_a, **_kw: auto_cut_calls.append(rec.slug),
                    render_fn=fake_render,
                ):
                    auto.process_day(day, cfg, _DummyIndex(), lambda _m: None, now_dt)
                self.assertEqual(auto_cut_calls, [], "有 .wait.json 鎖定時 auto 不得介入")
                self.assertEqual(auto.load_state(root, day)[slug]["status"], auto.WAIT)

            # Round 3: recording settled at 00:10:25 -> manual cut succeeds and removes .wait.json
            sealed_now = datetime(2027, 1, 1, 0, 10, 25)
            with (
                mock.patch.object(auto, "day_segments", return_value=segs),
                mock.patch.object(review, "render", side_effect=fake_render),
                mock.patch.object(review, "frame_check", return_value={"result": "對上"}),
            ):
                cut = review.apply_requests(root, cfg, lambda _m: None, sealed_now, days_back=2)
            self.assertEqual(cut, 1)
            expected_out = root / "1231" / "2400" / f"{title}.mp4"
            self.assertTrue(expected_out.is_file())
            self.assertFalse(req_path.exists())
            self.assertFalse(wait_path.exists())
            self.assertTrue((req_path.parent / "done" / req_path.name).exists())
            self.assertTrue((req_path.parent / "done" / (req_path.stem + ".result.json")).exists())

            st = auto.load_state(root, day)
            self.assertEqual(st[slug]["status"], auto.DONE)
            self.assertEqual(st[slug]["check"], review.HUMAN)
            self.assertEqual(st[slug]["output"], str(expected_out))

            # Round 4: subsequent process_day leaves HUMAN clip untouched
            with _process_day_patches(
                day, [ev], {day: {"2400": [story]}},
                stories={slug: ("", title)},
                sections=[(datetime(2026, 12, 31, 23, 55, 0), "2400")],
                segs=segs, recording_ready_fn=True,
                cut_live_fn=lambda rec, *_a, **_kw: auto_cut_calls.append(rec.slug),
                render_fn=fake_render,
            ):
                auto.process_day(day, cfg, _DummyIndex(), lambda _m: None, datetime(2027, 1, 1, 0, 15, 0))
            self.assertEqual(len(render_calls), 1)
            self.assertEqual(auto_cut_calls, [])
            self.assertEqual(auto.load_state(root, day)[slug]["check"], review.HUMAN)

    # ------------------------------------------------------------------ C3
    def test_c3_cross_show_fold_protection_and_orphan_wait_cleanup(self) -> None:
        day = date(2026, 12, 31)
        slug = "合成跨節折疊"
        reair_key = f"{slug}｜2200"
        title = "合成跨節標題"
        ev1 = sources.WriteEvent(datetime(2026, 12, 31, 20, 10, 0), slug, False, show="2000")
        ev2 = sources.WriteEvent(datetime(2026, 12, 31, 22, 10, 0), slug, False, show="2200")
        story_2000 = RundownStory(slug=slug, style="SOT", tape_seconds=60, bars=[title], show="2000")
        story_2200 = RundownStory(slug=slug, style="SOT", tape_seconds=60, bars=[title], show="2200")
        tp = _make_tape("v1.mxf", 65.0, datetime(2026, 12, 31, 19, 50, 0))
        secs = [(datetime(2026, 12, 31, 19, 55, 0), "2000"), (datetime(2026, 12, 31, 21, 55, 0), "2200")]

        # Direct unit check of keep_unjudged(..., drop_keys=...)
        merged = auto.keep_unjudged(
            {
                slug: auto.asdict(auto.Record(slug=slug, written="22:10:00", status=auto.WAIT)),
                reair_key: auto.asdict(auto.Record(slug=slug, written="22:10:00", status=auto.WAIT, show="2200")),
                "其他未判": auto.asdict(auto.Record(slug="其他未判", written="18:00:00", status=auto.DONE)),
            },
            {slug: auto.Record(slug=slug, written="22:10:00", status=auto.DONE, show="2200")},
            drop_keys={reair_key},
        )
        self.assertIn(slug, merged)
        self.assertIn("其他未判", merged)
        self.assertNotIn(reair_key, merged)

        # Rule A: protected reair_key (HUMAN / DONE / pending_request) must NOT fold back to slug
        for mode in ("human", "done", "pending_req"):
            for since_mode in ("", "21:50"):
                with self.subTest(rule="A", mode=mode, since=since_mode), tempfile.TemporaryDirectory() as td:
                    root = Path(td)
                    cfg = _base_cfg(root)
                    cfg["render"] = False
                    rec_2000 = auto.Record(
                        slug=slug, written="20:10:00", status=auto.NOCLIP, show="2000",
                        style="SOT", title=title, reason=f"{auto.NOT_SEEN}：沒找到",
                    )
                    if mode == "human":
                        rec_2200 = auto.Record(
                            slug=slug, written="22:10:00", status=auto.DONE, show="2200",
                            style="SOT", title=title, check=review.HUMAN, output=str(root / "h.mp4"),
                            start=79800.0, end=79860.0, finished="2026-12-31 22:12:00",
                        )
                    elif mode == "done":
                        rec_2200 = auto.Record(
                            slug=slug, written="22:10:00", status=auto.DONE, show="2200",
                            style="SOT", title=title, check="對上", output=str(root / "d.mp4"),
                            start=79800.0, end=79860.0, finished="2026-12-31 22:12:00",
                        )
                    else:
                        rec_2200 = auto.Record(
                            slug=slug, written="22:10:00", status=auto.WAIT, show="2200",
                            style="SOT", title=title, reason="ch04 錄影還沒錄完這段",
                        )
                        _write_req(root, day, reair_key, 79800.0, 79860.0)
                    auto.save_state(root, day, {slug: rec_2000, reair_key: rec_2200})

                    with _process_day_patches(
                        day, [ev1, ev2], {day: {"2000": [story_2000], "2200": [story_2200]}},
                        tapes={slug: [tp]}, stories={slug: ("", title)}, sections=secs,
                        cut_points_fn=lambda rec, *_a, **_kw: setattr(rec, "reason", f"{auto.NOT_SEEN}：x"),
                    ):
                        auto.process_day(day, cfg, _DummyIndex(), lambda _m: None,
                                         datetime(2026, 12, 31, 22, 30, 0), since=since_mode)

                    saved = auto.load_state(root, day)
                    self.assertIn(reair_key, saved, f"Rule A 失敗 ({mode}, since={since_mode})")
                    self.assertEqual(saved[reair_key]["status"], rec_2200.status)
                    self.assertEqual(saved[reair_key]["check"], rec_2200.check)
                    self.assertEqual(saved[slug]["status"], auto.NOCLIP, "主 key 不應被折疊覆寫")

        # Rule B: pure automatic orphan WAIT is removed when folded back to slug
        for since_mode in ("", "21:50"):
            with self.subTest(rule="B", since=since_mode), tempfile.TemporaryDirectory() as td:
                root = Path(td)
                cfg = _base_cfg(root)
                cfg["render"] = False
                rec_2000 = auto.Record(
                    slug=slug, written="20:10:00", status=auto.NOCLIP, show="2000",
                    style="SOT", title=title, reason=f"{auto.NOT_SEEN}：沒找到",
                )
                orphan_wait = auto.Record(
                    slug=slug, written="22:10:00", status=auto.WAIT, show="2200",
                    style="SOT", title=title, reason="ch04 錄影還沒錄完這段",
                )
                auto.save_state(root, day, {slug: rec_2000, reair_key: orphan_wait})

                def fake_cut_found(rec, *_a, **_kw):
                    rec.start, rec.end = 79800.0, 79860.0
                    rec.start_clock, rec.end_clock = format_clock(rec.start), format_clock(rec.end)
                    rec.check = "對上"

                with _process_day_patches(
                    day, [ev1, ev2], {day: {"2000": [story_2000], "2200": [story_2200]}},
                    tapes={slug: [tp]}, stories={slug: ("", title)}, sections=secs,
                    cut_points_fn=fake_cut_found,
                ):
                    auto.process_day(day, cfg, _DummyIndex(), lambda _m: None,
                                     datetime(2026, 12, 31, 22, 30, 0), since=since_mode)

                saved = auto.load_state(root, day)
                self.assertEqual(saved[slug]["show"], "2200")
                self.assertEqual(saved[slug]["status"], auto.CUTTABLE)
                self.assertNotIn(reair_key, saved, f"Rule B 失敗：孤兒 {reair_key} 必須移除 (since={since_mode})")

        # Rule B safety: if manual request for orphan reair_key arrives mid-round before save_state, keep it!
        with tempfile.TemporaryDirectory() as td:
            root = Path(td)
            cfg = _base_cfg(root)
            cfg["render"] = False
            rec_2000 = auto.Record(
                slug=slug, written="20:10:00", status=auto.NOCLIP, show="2000",
                style="SOT", title=title, reason=f"{auto.NOT_SEEN}：沒找到",
            )
            orphan_wait = auto.Record(
                slug=slug, written="22:10:00", status=auto.WAIT, show="2200",
                style="SOT", title=title, reason="ch04 錄影還沒錄完這段",
            )
            auto.save_state(root, day, {slug: rec_2000, reair_key: orphan_wait})

            def fake_cut_and_drop_reair_req(rec, *_a, **_kw):
                _write_req(root, day, reair_key, 79800.0, 79860.0)
                rec.start, rec.end = 79800.0, 79860.0
                rec.start_clock, rec.end_clock = format_clock(rec.start), format_clock(rec.end)
                rec.check = "對上"

            with _process_day_patches(
                day, [ev1, ev2], {day: {"2000": [story_2000], "2200": [story_2200]}},
                tapes={slug: [tp]}, stories={slug: ("", title)}, sections=secs,
                cut_points_fn=fake_cut_and_drop_reair_req,
            ):
                auto.process_day(day, cfg, _DummyIndex(), lambda _m: None, datetime(2026, 12, 31, 22, 30, 0))

            saved = auto.load_state(root, day)
            self.assertIn(reair_key, saved, "同輪收到 reair_key 人工需求時不可將其當孤兒刪除")

    # ------------------------------------------------------------------ C4
    def test_c4_apply_requests_archives_output_and_replace_old_and_clears_hold(self) -> None:
        day = date(2026, 12, 31)
        now = datetime(2026, 12, 31, 22, 30, 0)
        segs = [Segment(Path("seg.mp4"), 79200.0)]

        def ok_render(_segs, _s, _e, _bar, out_path, _ff):
            out_path.parent.mkdir(parents=True, exist_ok=True)
            out_path.write_bytes(b"NEW_HUMAN_MP4")

        # Case 1: WAIT with hold=True, output="", replace_old=existing
        with tempfile.TemporaryDirectory() as td:
            root = Path(td)
            cfg = _base_cfg(root)
            slug = "合成待出替換2200"
            old_rep = root / "1231" / "2200" / "舊替換片.mp4"
            old_rep.parent.mkdir(parents=True)
            old_rep.write_bytes(b"OLD_REPLACE")
            auto.save_state(root, day, {
                slug: auto.Record(
                    slug=slug, written="22:00:00", status=auto.WAIT, show="2200",
                    title="新標題", hold=True, output="", replace_old=str(old_rep),
                )
            })
            _write_req(root, day, slug, 79210.0, 79270.0)
            with (
                mock.patch.object(auto, "day_segments", return_value=segs),
                mock.patch.object(auto, "recording_ready", return_value=True),
                mock.patch.object(review, "render", side_effect=ok_render),
                mock.patch.object(review, "frame_check", return_value={"result": "對上"}),
            ):
                self.assertEqual(review.apply_requests(root, cfg, lambda _m: None, now, days_back=1), 1)
            st = auto.load_state(root, day)[slug]
            self.assertFalse(st["hold"])
            self.assertEqual(st["replace_old"], "")
            self.assertEqual(st["status"], auto.DONE)
            self.assertEqual(st["check"], review.HUMAN)
            self.assertFalse(old_rep.exists())
            archived = list((root / "1231" / "舊版").glob("舊替換片_*.mp4"))
            self.assertEqual(len(archived), 1)
            self.assertEqual(archived[0].read_bytes(), b"OLD_REPLACE")

        # Case 2: BOTH distinct output and replace_old + missing/duplicate tolerance
        with tempfile.TemporaryDirectory() as td:
            root = Path(td)
            cfg = _base_cfg(root)
            slug = "合成雙舊檔2200"
            clip_a = root / "1231" / "2200" / "舊輸出A.mp4"
            clip_b = root / "1231" / "2200" / "舊替換B.mp4"
            clip_a.parent.mkdir(parents=True)
            clip_a.write_bytes(b"CLIP_A")
            clip_b.write_bytes(b"CLIP_B")
            auto.save_state(root, day, {
                slug: auto.Record(
                    slug=slug, written="22:00:00", status=auto.WAIT, show="2200",
                    title="雙舊檔新片", hold=True, output=str(clip_a), replace_old=str(clip_b),
                )
            })
            _write_req(root, day, slug, 79210.0, 79270.0)
            with (
                mock.patch.object(auto, "day_segments", return_value=segs),
                mock.patch.object(auto, "recording_ready", return_value=True),
                mock.patch.object(review, "render", side_effect=ok_render),
                mock.patch.object(review, "frame_check", return_value={"result": "對上"}),
            ):
                self.assertEqual(review.apply_requests(root, cfg, lambda _m: None, now, days_back=1), 1)
            st = auto.load_state(root, day)[slug]
            self.assertFalse(st["hold"])
            self.assertEqual(st["replace_old"], "")
            self.assertFalse(clip_a.exists())
            self.assertFalse(clip_b.exists())
            self.assertEqual(len(list((root / "1231" / "舊版").glob("舊輸出A_*.mp4"))), 1)
            self.assertEqual(len(list((root / "1231" / "舊版").glob("舊替換B_*.mp4"))), 1)

        # Case 3: duplicate output == replace_old archives only once
        with tempfile.TemporaryDirectory() as td:
            root = Path(td)
            cfg = _base_cfg(root)
            slug = "合成重複舊檔2200"
            clip = root / "1231" / "2200" / "同路徑.mp4"
            clip.parent.mkdir(parents=True)
            clip.write_bytes(b"SAME_OLD")
            auto.save_state(root, day, {
                slug: auto.Record(
                    slug=slug, written="22:00:00", status=auto.WAIT, show="2200",
                    title="同路徑", hold=True, output=str(clip), replace_old=str(clip),
                )
            })
            _write_req(root, day, slug, 79210.0, 79270.0)
            with (
                mock.patch.object(auto, "day_segments", return_value=segs),
                mock.patch.object(auto, "recording_ready", return_value=True),
                mock.patch.object(review, "render", side_effect=ok_render),
                mock.patch.object(review, "frame_check", return_value={"result": "對上"}),
            ):
                self.assertEqual(review.apply_requests(root, cfg, lambda _m: None, now, days_back=1), 1)
            self.assertEqual(len(list((root / "1231" / "舊版").glob("同路徑_*.mp4"))), 1)

        # Case 4: render failure leaves hold, replace_old, and old file untouched
        with tempfile.TemporaryDirectory() as td:
            root = Path(td)
            cfg = _base_cfg(root)
            slug = "合成失敗不改2200"
            old_rep = root / "1231" / "2200" / "保留舊片.mp4"
            old_rep.parent.mkdir(parents=True)
            old_rep.write_bytes(b"KEEP_ME")
            auto.save_state(root, day, {
                slug: auto.Record(
                    slug=slug, written="22:00:00", status=auto.WAIT, show="2200",
                    title="失敗新片", hold=True, output="", replace_old=str(old_rep),
                )
            })
            _write_req(root, day, slug, 79210.0, 79270.0)
            with (
                mock.patch.object(auto, "day_segments", return_value=segs),
                mock.patch.object(auto, "recording_ready", return_value=True),
                mock.patch.object(review, "render", side_effect=RuntimeError("boom")),
            ):
                self.assertEqual(review.apply_requests(root, cfg, lambda _m: None, now, days_back=1), 0)
            st = auto.load_state(root, day)[slug]
            self.assertTrue(st["hold"])
            self.assertEqual(st["replace_old"], str(old_rep))
            self.assertEqual(old_rep.read_bytes(), b"KEEP_ME")

    # ------------------------------------------------------------------ C5
    def test_c5_human_record_protected_from_old_or_non_refresh_events(self) -> None:
        day = date(2026, 12, 31)
        slug = "合成人工保護2200"
        human_rec = auto.Record(
            slug=slug, written="22:00:00", status=auto.DONE, show="2200", style="SOT",
            title="人工保護標題", check=review.HUMAN, tape_file="", tape_seconds=0.0,
            tape_modified="", start=79200.0, end=79260.0,
            start_clock="22:00:00.000", end_clock="22:01:00.000",
            finished="2026-12-31 22:05:00", output="E:\\old.mp4",
        )
        # 1) ev.when <= finished (even with refresh=True & newer tape) -> BLOCKED
        ev_old = sources.WriteEvent(datetime(2026, 12, 31, 22, 3, 0), slug, False, refresh=True)
        tp_during = sources.Tape("t1.mxf", 65.0, datetime(2026, 12, 31, 22, 4, 0))
        self.assertEqual(auto._same_show_refresh_reason(ev_old, human_rec, tp_during, {}, day), "")

        # 2) ev.when > finished, NO refresh signal, tape modified <= finished -> BLOCKED
        ev_plain = sources.WriteEvent(datetime(2026, 12, 31, 22, 8, 0), slug, False, refresh=False)
        tp_old = sources.Tape("t1.mxf", 65.0, datetime(2026, 12, 31, 22, 1, 0))
        self.assertEqual(auto._same_show_refresh_reason(ev_plain, human_rec, tp_old, {}, day), "")

        # 3) ev.when > finished WITH explicit refresh -> ALLOWED
        ev_new_ref = sources.WriteEvent(datetime(2026, 12, 31, 22, 10, 0), slug, False, refresh=True)
        self.assertIn("文稿標記抓新", auto._same_show_refresh_reason(ev_new_ref, human_rec, tp_old, {}, day))

        # 4) ev.when > finished, NO refresh flag, WITH tape.modified > finished -> ALLOWED
        ev_new_tape = sources.WriteEvent(datetime(2026, 12, 31, 22, 10, 0), slug, False, refresh=False)
        tp_new = sources.Tape("t2.mxf", 70.0, datetime(2026, 12, 31, 22, 7, 0))
        self.assertIn("2B 新帶", auto._same_show_refresh_reason(ev_new_tape, human_rec, tp_new, {}, day))

        # 5) Cross-midnight 2400 show HUMAN record
        human_2400 = auto.Record(
            slug="合成跨夜人工2400", written="24:02:00", status=auto.DONE, show="2400",
            check=review.HUMAN, tape_file="", tape_modified="",
            start=86520.0, end=86580.0, finished="2027-01-01 00:12:00",
        )
        ev_2400_old = sources.WriteEvent(datetime(2027, 1, 1, 0, 8, 0), "合成跨夜人工2400", False, refresh=True)
        tp_2400_new = sources.Tape("t24.mxf", 65.0, datetime(2027, 1, 1, 0, 15, 0))
        ev_2400_new = sources.WriteEvent(datetime(2027, 1, 1, 0, 20, 0), "合成跨夜人工2400", False, refresh=False)
        self.assertEqual(auto._same_show_refresh_reason(ev_2400_old, human_2400, tp_2400_new, {}, day), "")
        self.assertIn("2B 新帶", auto._same_show_refresh_reason(ev_2400_new, human_2400, tp_2400_new, {}, day))

        # End-to-end process_day check: old refresh + non-refresh tape do NOT overwrite HUMAN clip
        with tempfile.TemporaryDirectory() as td:
            root = Path(td)
            cfg = _base_cfg(root)
            human_mp4 = root / "1231" / "2200" / "人工保護標題.mp4"
            human_mp4.parent.mkdir(parents=True)
            human_mp4.write_bytes(b"HUMAN_BYTES")
            rec = auto.Record(**{**auto.asdict(human_rec), "output": str(human_mp4)})
            auto.save_state(root, day, {slug: rec})
            story = RundownStory(slug=slug, style="SOT", tape_seconds=60, bars=["人工保護標題"], show="2200")
            render_calls: list[Path] = []
            with _process_day_patches(
                day, [ev_old, ev_plain], {day: {"2200": [story]}},
                tapes={slug: [tp_old]}, stories={slug: ("", "人工保護標題")},
                sections=[(datetime(2026, 12, 31, 21, 55, 0), "2200")],
                render_fn=lambda _s, _a, _b, _bar, out, _ff: render_calls.append(out),
            ):
                auto.process_day(day, cfg, _DummyIndex(), lambda _m: None, datetime(2026, 12, 31, 22, 15, 0))
            self.assertEqual(render_calls, [])
            self.assertEqual(human_mp4.read_bytes(), b"HUMAN_BYTES")
            self.assertEqual(auto.load_state(root, day)[slug]["check"], review.HUMAN)

    # ------------------------------------------------------------------ C6
    def test_c6_preview_and_thumbs_tail_clamping_and_aired_record_field(self) -> None:
        day = date(2026, 12, 31)
        seg1 = Segment(Path("rec_2150.mp4"), 21 * 3600 + 50 * 60)  # 78600..79200 (21:50..22:00)
        seg2 = Segment(Path("rec_2200.mp4"), 22 * 3600)            # 79200..79800 (22:00..22:10)
        now = datetime(2026, 12, 31, 22, 5, 0)

        def _run_cli(args: list[str], root: Path, cfg: dict, segs: list[Segment], *,
                     preview_copy_mock=None, preview_mock=None, thumbs_mock=None) -> tuple[int, dict]:
            class _Buf(io.StringIO):
                def reconfigure(self, **_kw) -> None:
                    return None
            buf = _Buf()
            class _FakeNow(datetime):
                @classmethod
                def now(cls, tz=None):
                    return now
            with contextlib.ExitStack() as st:
                st.enter_context(mock.patch.object(cli, "_load_root_cfg", return_value=(root, cfg)))
                st.enter_context(mock.patch.object(auto, "day_segments", return_value=segs))
                st.enter_context(mock.patch.object(sys, "argv", ["news_cut", *args]))
                st.enter_context(mock.patch.object(sys, "stdout", buf))
                st.enter_context(mock.patch("datetime.datetime", _FakeNow))
                if preview_copy_mock is not None:
                    st.enter_context(mock.patch.object(review, "preview_copy", side_effect=preview_copy_mock))
                if preview_mock is not None:
                    st.enter_context(mock.patch.object(review, "preview", side_effect=preview_mock))
                if thumbs_mock is not None:
                    st.enter_context(mock.patch.object(review, "thumbs", side_effect=thumbs_mock))
                rc = cli.main()
            return rc, json.loads(buf.getvalue().strip().splitlines()[-1])

        with tempfile.TemporaryDirectory() as td:
            root = Path(td)
            cfg = _base_cfg(root)
            # Create proxy for seg1 only
            p1 = proxy.proxy_path(root, seg1)
            p1.parent.mkdir(parents=True, exist_ok=True)
            p1.write_bytes(b"PROXY1")
            seen_ranges: list[tuple[float, float]] = []

            def fake_pv_copy(_fast, a, b, out, _ff):
                seen_ranges.append((a, b))
                return {"out": Path(out), "start": a, "frames": 3600, "first_pts": 0.0}

            def fake_thumbs(_src, a, b, _cnt, _out, _ff):
                seen_ranges.append((a, b))
                return [{"file": "0001.jpg", "t": a, "frame": 0}]

            # Clamped preview using proxy
            rc, out = _run_cli(
                ["preview", "--day", "2026-12-31", "--from", "79080", "--to", "79320",
                 "--out", str(root / "pv.mp4"), "--no-marks"],
                root, cfg, [seg1, seg2], preview_copy_mock=fake_pv_copy,
            )
            self.assertEqual(rc, 0)
            self.assertTrue(out["ok"])
            self.assertEqual(out["source"], "proxy")
            self.assertEqual(out["clamped_to"], 79200.0)
            self.assertEqual(out["clamped_clock"], "22:00:00")
            self.assertIn("22:00:00 之後仍在錄影封檔中，目前已載入至最新封檔位置", out["clamped_notice"])
            self.assertEqual(seen_ranges[-1], (79080.0, 79200.0))

            # Clamped thumbs using proxy
            rc, out_th = _run_cli(
                ["thumbs", "--day", "2026-12-31", "--from", "79080", "--to", "79320",
                 "--out", str(root / "th"), "--count", "12"],
                root, cfg, [seg1, seg2], thumbs_mock=fake_thumbs,
            )
            self.assertEqual(rc, 0)
            self.assertTrue(out_th["ok"])
            self.assertEqual(out_th["source"], "proxy")
            self.assertEqual(out_th["clamped_to"], 79200.0)
            self.assertEqual(out_th["clamped_clock"], "22:00:00")
            self.assertIn("22:00:00", out_th["clamped_notice"])
            self.assertEqual(seen_ranges[-1], (79080.0, 79200.0))

            # Without proxy -> falls back to ch04 and still clamps
            p1.unlink()
            rc, out_ch04 = _run_cli(
                ["preview", "--day", "2026-12-31", "--from", "79080", "--to", "79320",
                 "--out", str(root / "pv2.mp4"), "--no-marks"],
                root, cfg, [seg1, seg2],
                preview_mock=lambda _segs, a, b, out_p, _ff: (seen_ranges.append((a, b)), Path(out_p))[1],
            )
            self.assertEqual(rc, 0)
            self.assertEqual(out_ch04["source"], "ch04")
            self.assertEqual(out_ch04["clamped_to"], 79200.0)
            self.assertEqual(seen_ranges[-1], (79080.0, 79200.0))

            # ru - lo < 3.0s -> fails with expected seal time 22:10
            rc, out_short = _run_cli(
                ["preview", "--day", "2026-12-31", "--from", "79198", "--to", "79320",
                 "--out", str(root / "pv3.mp4"), "--no-marks"],
                root, cfg, [seg1, seg2],
            )
            self.assertEqual(rc, 1)
            self.assertFalse(out_short["ok"])
            self.assertIn("22:10", out_short["error"])

            # lo itself not sealed -> fails with expected seal time 22:10
            rc, out_unsealed = _run_cli(
                ["preview", "--day", "2026-12-31", "--from", "79260", "--to", "79380",
                 "--out", str(root / "pv4.mp4"), "--no-marks"],
                root, cfg, [seg1, seg2],
            )
            self.assertEqual(rc, 1)
            self.assertFalse(out_unsealed["ok"])
            self.assertIn("22:10", out_unsealed["error"])

        # Cross-midnight 2400 show clamping: seg_2400 (24:00..24:10), seg_2410 (24:10..24:20) at 00:15
        seg_2400 = Segment(Path("rec_2400.mp4"), 86400.0)
        seg_2410 = Segment(Path("rec_2410.mp4"), 87000.0)
        with tempfile.TemporaryDirectory() as td:
            root = Path(td)
            cfg = _base_cfg(root)
            res = review.resolve_preview_range(
                [seg_2400, seg_2410], 86880.0, 87120.0, day,
                datetime(2027, 1, 1, 0, 15, 0), 20.0, root,
            )
            self.assertTrue(res["ok"])
            self.assertEqual(res["clamped_to"], 87000.0)
            self.assertEqual(res["clamped_clock"], "00:10:00")
            self.assertEqual(res["clamped_notice"], "00:10:00 之後仍在錄影封檔中，目前已載入至最新封檔位置")

        # process_day persists rec.aired on WAIT records
        with tempfile.TemporaryDirectory() as td:
            root = Path(td)
            cfg = _base_cfg(root)
            slug = "合成保存播出時間2200"
            ev = sources.WriteEvent(
                datetime(2026, 12, 31, 22, 10, 0), slug, False,
                aired=datetime(2026, 12, 31, 22, 5, 10), show="2200",
            )
            story = RundownStory(slug=slug, style="SOT", tape_seconds=60, bars=["標題"], show="2200")
            with _process_day_patches(
                day, [ev], {day: {"2200": [story]}},
                stories={slug: ("", "標題")},
                sections=[(datetime(2026, 12, 31, 21, 55, 0), "2200")],
            ):
                recs = auto.process_day(day, cfg, _DummyIndex(), lambda _m: None, datetime(2026, 12, 31, 22, 11, 0))
            self.assertEqual(recs[slug].status, auto.WAIT)
            self.assertEqual(recs[slug].aired, "22:05:10")
            self.assertEqual(auto.load_state(root, day)[slug]["aired"], "22:05:10")

    # ------------------------------------------------------------------ C7
    def test_c7_waiting_manual_cut_deliver_and_collab_title_sync(self) -> None:
        day = date(2026, 12, 31)
        for slug, show, start, end, title, new_title, now_dt in (
            ("合成晚會人工2200", "2200", 79500.0, 79560.0, "跨年原標題", "跨年新標題",
             datetime(2026, 12, 31, 22, 20, 0)),
            ("合成跨夜人工2400", "2400", 86700.0, 86760.0, "倒數原標題", "倒數新標題",
             datetime(2027, 1, 1, 0, 20, 0)),
        ):
            with self.subTest(show=show), tempfile.TemporaryDirectory() as td:
                root = Path(td) / "root"
                upload = Path(td) / "upload"
                next_morning = upload / "0101早播"
                next_morning.mkdir(parents=True)
                cfg = _base_cfg(root)
                cfg["deliver_root"] = str(upload)

                auto.save_state(root, day, {
                    slug: auto.Record(
                        slug=slug, written="22:00:00" if show == "2200" else "24:00:00",
                        status=auto.WAIT, show=show, style="LIVE", title=title,
                        reason="ch04 錄影還沒錄完這段",
                    )
                })
                rev_dir = root / "review" / "20261231"
                rev_dir.mkdir(parents=True)
                rev_path = rev_dir / f"{slug}.json"
                rev_path.write_text(
                    json.dumps({"slug": slug, "verdict": "重剪", "deliver": "stop"}, ensure_ascii=False),
                    encoding="utf-8",
                )
                _write_req(root, day, slug, start, end, at=f"{now_dt:%Y-%m-%d %H:%M:%S}")
                segs = [Segment(Path("seg.mp4"), 79200.0 if show == "2200" else 86400.0)]

                def ok_render(_segs, _s, _e, _bar, out_path, _ff):
                    out_path.parent.mkdir(parents=True, exist_ok=True)
                    out_path.write_bytes(b"HUMAN_CUT_CLIP")

                with (
                    mock.patch.object(auto, "day_segments", return_value=segs),
                    mock.patch.object(auto, "recording_ready", return_value=True),
                    mock.patch.object(review, "render", side_effect=ok_render),
                    mock.patch.object(review, "frame_check", return_value={"result": "對上"}),
                ):
                    self.assertEqual(review.apply_requests(root, cfg, lambda _m: None, now_dt, days_back=2), 1)

                st = auto.load_state(root, day)
                expected_local = root / "1231" / show / f"{title}.mp4"
                self.assertEqual(st[slug]["status"], auto.DONE)
                self.assertEqual(st[slug]["check"], review.HUMAN)
                self.assertEqual(st[slug]["output"], str(expected_local))
                self.assertNotIn("待確認", st[slug]["output"])
                saved_rev = json.loads(rev_path.read_text(encoding="utf-8"))
                self.assertNotIn("deliver", saved_rev)

                # Deliver copies straight to next-day 早播
                rv = review.load_reviews(root, day)
                self.assertEqual(deliver.run(root, day, st, rv, str(upload), lambda _m: None), 1)
                self.assertTrue((next_morning / f"{title}.mp4").is_file())

                # Collab doc title changes -> local + uploaded rename without re-cut
                recs = {k: auto.Record(**v) for k, v in st.items()}
                ct = [{"header": f"{slug} LIVE 22:00:00", "title": new_title,
                       "show_hour": show[:2], "changed_at": 100}]
                self.assertTrue(auto.sync_collab_titles(recs, ct, lambda _m: None, now_ts=200.0, settle_seconds=20.0))
                auto.save_state(root, day, recs)
                expected_renamed = root / "1231" / show / f"{new_title}.mp4"
                self.assertTrue(expected_renamed.is_file())
                self.assertEqual(recs[slug].output, str(expected_renamed))

                st2 = auto.load_state(root, day)
                self.assertEqual(deliver.sync_delivered_names(root, day, st2, str(upload), lambda _m: None), 1)
                self.assertTrue((next_morning / f"{new_title}.mp4").is_file())
                self.assertFalse((next_morning / f"{title}.mp4").exists())
                # No redundant re-copy
                self.assertEqual(deliver.run(root, day, st2, rv, str(upload), lambda _m: None), 0)

                # Subsequent process_day does NOT re-cut the HUMAN clip
                ev = sources.WriteEvent(now_dt - timedelta(minutes=15), slug, False, show=show)
                story = RundownStory(slug=slug, style="LIVE", tape_seconds=0, bars=[title], show=show)
                render_spy: list[Path] = []
                with _process_day_patches(
                    day, [ev], {day: {show: [story]}},
                    stories={slug: ("", title)},
                    collab_titles=ct,
                    sections=[(now_dt - timedelta(minutes=25), show)],
                    segs=segs,
                    render_fn=lambda _s, _a, _b, _bar, out_p, _ff: render_spy.append(out_p),
                ):
                    auto.process_day(day, cfg, _DummyIndex(), lambda _m: None, now_dt + timedelta(minutes=5))
                self.assertEqual(render_spy, [])
                self.assertEqual(auto.load_state(root, day)[slug]["check"], review.HUMAN)
                self.assertEqual(auto.load_state(root, day)[slug]["title"], new_title)

    # ------------------------------------------------------------------ Phase 2: P0-A
    def test_p0a_wait_json_overwrite_and_cancel_safety(self) -> None:
        import subprocess
        day = date(2026, 12, 31)
        now = datetime(2026, 12, 31, 22, 10, 0)
        segs = [Segment(Path("seg_2200.mp4"), 79200.0)]  # 22:00..22:10

        # 1) Same-second millisecond overwrite supersedes old request and deletes old .wait.json
        with tempfile.TemporaryDirectory() as td:
            root = Path(td)
            cfg = _base_cfg(root)
            slug = "合成改單覆蓋2200"
            auto.save_state(root, day, {
                slug: auto.Record(slug=slug, written="22:05:00", status=auto.WAIT, show="2200", title="改單標題")
            })
            p1 = _write_req(
                root, day, slug, 79500.0, 79560.0,
                at="2026-12-31 22:08:00", name=f"{slug}__20261231-220800_100.json",
            )
            w1 = p1.with_name(p1.stem + ".wait.json")
            w1.write_text(json.dumps({"waiting": "old wait"}, ensure_ascii=False), encoding="utf-8")
            # Second request in same second with higher suffix -> supersedes p1
            p2 = _write_req(
                root, day, slug, 79860.0, 79920.0,  # 22:11..22:12 (not settled yet)
                at="2026-12-31 22:08:00", name=f"{slug}__20261231-220800_250.json",
            )
            with (
                mock.patch.object(auto, "day_segments", return_value=segs),
                mock.patch.object(auto, "recording_ready", return_value=False),
            ):
                cut = review.apply_requests(root, cfg, lambda _m: None, now, days_back=1)
            self.assertEqual(cut, 0)
            self.assertFalse(p1.exists(), "舊需求應移入 done/")
            self.assertFalse(w1.exists(), "舊 .wait.json 應被刪除")
            self.assertTrue((p1.parent / "done" / p1.name).exists())
            self.assertTrue(p2.exists(), "新需求應保留等待封檔")
            self.assertTrue(p2.with_name(p2.stem + ".wait.json").exists())

        # 2) _finish() returns False and does not overwrite existing done result if p vanished
        with tempfile.TemporaryDirectory() as td:
            root = Path(td)
            req_dir = root / "requests" / "20261231"
            done_dir = req_dir / "done"
            done_dir.mkdir(parents=True)
            p_gone = req_dir / "合成取消__1.json"
            w_orphan = req_dir / "合成取消__1.wait.json"
            w_orphan.write_text(json.dumps({"waiting": "x"}), encoding="utf-8")
            res_cancel = done_dir / "合成取消__1.result.json"
            res_cancel.write_text(json.dumps({"ok": False, "cancelled": True}), encoding="utf-8")

            ok = review._finish(p_gone, {"ok": True, "output": "should-not-overwrite"}, now=now)
            self.assertFalse(ok)
            self.assertFalse(w_orphan.exists(), "殘留 .wait.json 應被清理")
            saved_res = json.loads(res_cancel.read_text(encoding="utf-8"))
            self.assertTrue(saved_res.get("cancelled"), "不可覆寫既有取消結果")

        # 3) Request vanished before wait.json write -> no orphan .wait.json
        with tempfile.TemporaryDirectory() as td:
            root = Path(td)
            cfg = _base_cfg(root)
            slug = "合成等前取消2200"
            auto.save_state(root, day, {
                slug: auto.Record(slug=slug, written="22:05:00", status=auto.WAIT, show="2200", title="等前取消")
            })
            p = _write_req(root, day, slug, 79860.0, 79920.0, at="2026-12-31 22:09:00")

            def cancel_during_ready_check(*_a, **_kw):
                p.unlink()
                return False

            with (
                mock.patch.object(auto, "day_segments", return_value=segs),
                mock.patch.object(auto, "recording_ready", side_effect=cancel_during_ready_check),
            ):
                self.assertEqual(review.apply_requests(root, cfg, lambda _m: None, now, days_back=1), 0)
            self.assertFalse(p.with_name(p.stem + ".wait.json").exists(), "已取消需求不得產生孤兒 .wait.json")

        # 4) Request enters render: .wait.json MUST be deleted BEFORE render_atomic runs;
        #    if cancelled mid-render, no FileNotFoundError, cancelled result preserved,
        #    AND state.json MUST still be synced to DONE/HUMAN/output for disk consistency.
        with tempfile.TemporaryDirectory() as td:
            root = Path(td)
            cfg = _base_cfg(root)
            slug = "合成渲染中取消2200"
            auto.save_state(root, day, {
                slug: auto.Record(slug=slug, written="22:05:00", status=auto.WAIT, show="2200", title="渲染中取消")
            })
            rev_dir = root / "review" / "20261231"
            rev_dir.mkdir(parents=True)
            rev_path = rev_dir / f"{slug}.json"
            rev_path.write_text(json.dumps({"slug": slug, "verdict": "重剪", "deliver": "stop"}, ensure_ascii=False), encoding="utf-8")
            p = _write_req(root, day, slug, 79210.0, 79270.0, at="2026-12-31 22:09:00")
            wait_p = p.with_name(p.stem + ".wait.json")
            wait_p.write_text(json.dumps({"waiting": "ch04 錄影還沒錄完這段"}, ensure_ascii=False), encoding="utf-8")
            wait_exists_in_render: list[bool] = []
            rendered_out: list[Path] = []

            def cancel_during_render(_s, _a, _b, _bar, out_path, _ff):
                wait_exists_in_render.append(wait_p.exists())
                out_path.parent.mkdir(parents=True, exist_ok=True)
                out_path.write_bytes(b"MP4")
                rendered_out.append(out_path)
                if p.exists():
                    done_dir = p.parent / "done"
                    done_dir.mkdir(exist_ok=True)
                    p.replace(done_dir / p.name)
                    (done_dir / f"{p.stem}.result.json").write_text(json.dumps({"ok": False, "cancelled": True}), encoding="utf-8")

            with (
                mock.patch.object(auto, "day_segments", return_value=segs),
                mock.patch.object(auto, "recording_ready", return_value=True),
                mock.patch.object(review, "render", side_effect=cancel_during_render),
            ):
                cut = review.apply_requests(root, cfg, lambda _m: None, now, days_back=1)
            self.assertEqual(wait_exists_in_render, [False], "進入 render_atomic 前必須先刪除 .wait.json")
            self.assertEqual(cut, 1, "已寫出成品檔時必須同步更新 state 計數，避免磁碟與 state 分歧")
            saved_state = auto.load_state(root, day)[slug]
            self.assertEqual(saved_state["status"], auto.DONE)
            self.assertEqual(saved_state["check"], review.HUMAN)
            self.assertEqual(saved_state["output"], str(root / "1231" / "2200" / "渲染中取消.mp4"))
            self.assertEqual(len(rendered_out), 1)
            self.assertTrue(rendered_out[0].name.endswith(".new.mp4"))
            saved_res = json.loads((p.parent / "done" / f"{p.stem}.result.json").read_text(encoding="utf-8"))
            self.assertTrue(saved_res.get("cancelled"), "不可覆寫既有 cancelled 結果檔")
            self.assertIsNone(json.loads(rev_path.read_text(encoding="utf-8")).get("deliver"), "成品已覆寫並同步 state，應一致清除 deliver: stop")

        # 5) Request vanished inside recording_ready (returning True) -> render MUST NOT run
        with tempfile.TemporaryDirectory() as td:
            root = Path(td)
            cfg = _base_cfg(root)
            slug = "合成開轉前取消2200"
            auto.save_state(root, day, {
                slug: auto.Record(slug=slug, written="22:05:00", status=auto.WAIT, show="2200", title="開轉前取消")
            })
            p = _write_req(root, day, slug, 79210.0, 79270.0, at="2026-12-31 22:09:00")
            wait_p = p.with_name(p.stem + ".wait.json")
            wait_p.write_text(json.dumps({"waiting": "x"}, ensure_ascii=False), encoding="utf-8")
            render_called: list[Path] = []

            def cancel_then_ready(*_a, **_kw):
                p.unlink()
                return True

            with (
                mock.patch.object(auto, "day_segments", return_value=segs),
                mock.patch.object(auto, "recording_ready", side_effect=cancel_then_ready),
                mock.patch.object(review, "render", side_effect=lambda _s, _a, _b, _bar, out_path, _ff: render_called.append(out_path)),
            ):
                cut = review.apply_requests(root, cfg, lambda _m: None, now, days_back=1)
            self.assertEqual(cut, 0)
            self.assertEqual(render_called, [], "開轉前需求已消失不得進入 render")
            self.assertFalse(wait_p.exists(), "開轉前應清理 .wait.json")
            self.assertEqual(auto.load_state(root, day)[slug]["status"], auto.WAIT)

        _ = subprocess

    # ------------------------------------------------------------------ Phase 2: P0-B
    def test_p0b_watch_until_waits_for_pending_manual_request_past_midnight(self) -> None:
        day0 = date(2026, 12, 31)
        slug = "合成跨夜收工保護2400"
        title = "合成跨夜收工標題"
        with tempfile.TemporaryDirectory() as td:
            root = Path(td)
            cfg = _base_cfg(root)
            cfg.update({"watch_from": "07:00", "watch_until": "01:00", "watch_grace_minutes": 40, "poll_seconds": 1})
            # State record is NOCLIP (NOT WAIT!)
            auto.save_state(root, day0, {
                slug: auto.Record(slug=slug, written="24:45:00", status=auto.NOCLIP, show="2400", title=title)
            })
            # Pending manual request covering 00:50..01:00 (24:50..25:00), seals at 01:00:20
            start = 24 * 3600 + 50 * 60
            end = 25 * 3600
            req_path = _write_req(root, day0, slug, start, end, at="2027-01-01 00:59:00")
            segs = [Segment(Path("seg_2450.mp4"), start)]

            # Unit check of watch_waiting_slugs (dedup + preserves order)
            recs_map = {slug: auto.Record(slug=slug, written="24:45:00", status=auto.NOCLIP, show="2400")}
            self.assertEqual(watch.watch_waiting_slugs(root, day0, recs_map), [slug])

            # Simulated clock: start at 01:00:05 (not settled yet), round 2 at 01:00:25 (settled!), round 3 at 01:00:45 (exits)
            ticks = iter([
                datetime(2027, 1, 1, 1, 0, 5),   # started
                datetime(2027, 1, 1, 1, 0, 5),   # round 1 now
                datetime(2027, 1, 1, 1, 0, 5),   # status round write
                datetime(2027, 1, 1, 1, 0, 25),  # round 2 now
                datetime(2027, 1, 1, 1, 0, 25),  # status round write
                datetime(2027, 1, 1, 1, 0, 45),  # round 3 now
                datetime(2027, 1, 1, 1, 0, 45),  # status round write
                datetime(2027, 1, 1, 1, 0, 45),  # ended
            ])
            last_dt = datetime(2027, 1, 1, 1, 0, 45)

            class _FakeClock(datetime):
                @classmethod
                def now(cls, tz=None):
                    nonlocal last_dt
                    last_dt = next(ticks, last_dt)
                    return cls(*last_dt.timetuple()[:6])

            events: list[str] = []
            deliver_mock = mock.Mock()
            deliver_mock.notify = mock.Mock(side_effect=lambda: events.append("notify"))
            deliver_mock.start = mock.Mock()
            deliver_mock.close = mock.Mock(side_effect=lambda **_k: events.append("close"))
            proxy_mock = mock.Mock()
            proxy_mock.stop = mock.Mock()
            proxy_mock.start = mock.Mock()
            rendered: list[Path] = []
            maintain_calls: list[tuple[date, bool]] = []

            def track_maintain(_r, d_chk, _is_prev, _c, _l, _n, *, run_deliver=True):
                maintain_calls.append((d_chk, run_deliver))
                if run_deliver:
                    events.append(f"flush:{d_chk.isoformat()}")

            def ok_render(_segs, _s, _e, _bar, out_path, _ff):
                out_path.parent.mkdir(parents=True, exist_ok=True)
                out_path.write_bytes(b"MIDNIGHT_MANUAL_MP4")
                rendered.append(out_path)

            with contextlib.ExitStack() as st:
                st.enter_context(mock.patch.dict(watch.DEFAULTS, output_root=str(root)))
                st.enter_context(mock.patch.object(watch, "datetime", _FakeClock))
                st.enter_context(mock.patch.object(watch, "load_config", return_value=cfg))
                st.enter_context(mock.patch.object(watch, "Index"))
                st.enter_context(mock.patch.object(watch, "Logger", lambda _r: (lambda _m: None)))
                st.enter_context(mock.patch.object(watch, "day_segments", return_value=segs))
                st.enter_context(mock.patch.object(auto, "day_segments", return_value=segs))
                st.enter_context(mock.patch.object(watch, "maintain_day_post_process", side_effect=track_maintain))
                st.enter_context(mock.patch.object(watch.time, "sleep", return_value=None))
                st.enter_context(mock.patch.object(proxy, "Worker", return_value=proxy_mock))
                st.enter_context(mock.patch.object(deliver, "Worker", return_value=deliver_mock))
                st.enter_context(mock.patch("signal.signal"))
                st.enter_context(mock.patch.object(sources, "day_start", return_value="02:00"))
                st.enter_context(mock.patch.object(sources, "broadcast_day", return_value=day0))
                st.enter_context(mock.patch.object(auto, "process_day", return_value=recs_map))
                st.enter_context(mock.patch.object(review, "render", side_effect=ok_render))
                st.enter_context(mock.patch.object(review, "frame_check", return_value={"result": "對上"}))
                watch.watch()

            self.assertEqual(len(rendered), 1, "watch 必須等跨夜人工需求封檔出片後才收工")
            self.assertFalse(req_path.exists())
            self.assertFalse(req_path.with_name(req_path.stem + ".wait.json").exists())
            self.assertGreaterEqual(deliver_mock.notify.call_count, 1)
            self.assertIn((day0, True), maintain_calls, "正常收工前必須同步沖刷 deliver (run_deliver=True)")
            self.assertIn((day0 - timedelta(days=1), True), maintain_calls, "正常收工前也須沖刷前一日 deliver")
            flush_idx = events.index(f"flush:{day0.isoformat()}")
            close_idx = events.index("close")
            self.assertLess(flush_idx, close_idx, "同步 deliver 沖刷必須早於 deliverer.close()")
            self.assertEqual(auto.load_state(root, day0)[slug]["check"], review.HUMAN)

    def test_p0b_watch_until_flushes_last_midnight_clip_into_upload_dir(self) -> None:
        day0 = date(2026, 12, 31)
        slug = "合成壓線搬移2400"
        title = "合成壓線搬移標題"
        with tempfile.TemporaryDirectory() as td:
            root = Path(td) / "cut"
            upload = Path(td) / "upload"
            root.mkdir()
            (upload / "0101早播").mkdir(parents=True)
            cfg = _base_cfg(root)
            cfg.update({
                "watch_from": "07:00",
                "watch_until": "01:00",
                "watch_grace_minutes": 40,
                "poll_seconds": 1,
                "deliver_root": str(upload),
            })
            auto.save_state(root, day0, {
                slug: auto.Record(slug=slug, written="24:45:00", status=auto.NOCLIP, show="2400", title=title)
            })
            start = 24 * 3600 + 50 * 60
            end = 25 * 3600
            _write_req(root, day0, slug, start, end, at="2027-01-01 00:59:00")
            segs = [Segment(Path("seg_2450.mp4"), start)]
            recs_map = {slug: auto.Record(slug=slug, written="24:45:00", status=auto.NOCLIP, show="2400", title=title)}

            ticks = iter([
                datetime(2027, 1, 1, 1, 0, 25),  # started
                datetime(2027, 1, 1, 1, 0, 25),  # round 1 now (already settled!)
                datetime(2027, 1, 1, 1, 0, 25),  # status round write
                datetime(2027, 1, 1, 1, 0, 25),  # ended
            ])
            last_dt = datetime(2027, 1, 1, 1, 0, 25)

            class _FakeClock(datetime):
                @classmethod
                def now(cls, tz=None):
                    nonlocal last_dt
                    last_dt = next(ticks, last_dt)
                    return cls(*last_dt.timetuple()[:6])

            # Background deliverer is a no-op so only synchronous flush before exit can copy the clip
            deliver_mock = mock.Mock()
            deliver_mock.notify = mock.Mock()
            deliver_mock.start = mock.Mock()
            deliver_mock.close = mock.Mock()
            proxy_mock = mock.Mock()
            proxy_mock.stop = mock.Mock()
            proxy_mock.start = mock.Mock()

            def ok_render(_segs, _s, _e, _bar, out_path, _ff):
                out_path.parent.mkdir(parents=True, exist_ok=True)
                out_path.write_bytes(b"MIDNIGHT_FINAL_CLIP")

            with contextlib.ExitStack() as st:
                st.enter_context(mock.patch.dict(watch.DEFAULTS, output_root=str(root)))
                st.enter_context(mock.patch.object(watch, "datetime", _FakeClock))
                st.enter_context(mock.patch.object(watch, "load_config", return_value=cfg))
                st.enter_context(mock.patch.object(watch, "Index"))
                st.enter_context(mock.patch.object(watch, "Logger", lambda _r: (lambda _m: None)))
                st.enter_context(mock.patch.object(watch, "day_segments", return_value=segs))
                st.enter_context(mock.patch.object(auto, "day_segments", return_value=segs))
                st.enter_context(mock.patch.object(watch.time, "sleep", return_value=None))
                st.enter_context(mock.patch.object(proxy, "Worker", return_value=proxy_mock))
                st.enter_context(mock.patch.object(deliver, "Worker", return_value=deliver_mock))
                st.enter_context(mock.patch("signal.signal"))
                st.enter_context(mock.patch.object(sources, "day_start", return_value="02:00"))
                st.enter_context(mock.patch.object(sources, "broadcast_day", return_value=day0))
                st.enter_context(mock.patch.object(auto, "process_day", return_value=recs_map))
                st.enter_context(mock.patch.object(review, "render", side_effect=ok_render))
                st.enter_context(mock.patch.object(review, "frame_check", return_value={"result": "對上"}))
                watch.watch()

            dest_clip = upload / "0101早播" / f"{title}.mp4"
            self.assertTrue(dest_clip.is_file(), f"壓線成品應在收工前同步搬進 {dest_clip}")
            self.assertEqual(dest_clip.read_bytes(), b"MIDNIGHT_FINAL_CLIP")

    # ------------------------------------------------------------------ Phase 2: P0-C
    def test_p0c_watch_version_and_handoff_preserves_since(self) -> None:
        day0 = date(2026, 12, 31)
        started = datetime(2026, 12, 31, 14, 5, 0)
        with mock.patch.dict(os.environ, {"NEWS_CUT_APP_VERSION": "0.5.99"}, clear=False):
            self.assertEqual(watch.watch_version(), "0.5.99")
        with mock.patch.dict(os.environ, {}, clear=False):
            os.environ.pop("NEWS_CUT_APP_VERSION", None)
            self.assertTrue(watch.watch_version())

        # Handoff flag/reason preserves same-day since
        self.assertEqual(
            watch.watch_since({"state": "stopped", "day": "2026-12-31", "since": "07:00", "handoff": True},
                              started, "07:00", day0=day0),
            "07:00",
        )
        self.assertEqual(
            watch.watch_since({"state": "stopped", "day": "2026-12-31", "since": "07:00", "reason": "版本更新平滑重啟"},
                              started, "07:00", day0=day0),
            "07:00",
        )
        self.assertEqual(
            watch.watch_since({"state": "stopped", "day": "2026-12-31", "since": "07:00", "reason": "從剪輯頁停止"},
                              started, "07:00", day0=day0, handoff=True),
            "07:00",
        )
        # Previous broadcast day never inherits since even with handoff=True
        self.assertEqual(
            watch.watch_since({"state": "stopped", "day": "2026-12-30", "since": "07:00", "handoff": True},
                              started, "07:00", day0=day0),
            "13:50",
        )
        # Regular stop without handoff keeps existing behavior
        self.assertEqual(
            watch.watch_since({"state": "stopped", "day": "2026-12-31", "since": "07:00", "reason": "從剪輯頁停止"},
                              started, "07:00", day0=day0),
            "13:50",
        )

        # Full watch.watch() writes version and handoff flag, next watch consumes watch.handoff
        with tempfile.TemporaryDirectory() as td:
            root = Path(td)
            cfg = dict(auto.DEFAULTS, output_root=str(root), watch_from="07:00", watch_until="", poll_seconds=1)
            seen_since: list[str] = []

            def run_once(hh: int, mm: int, stop_text: str) -> None:
                now = datetime(2026, 12, 31, hh, mm, 0)

                class _Clock(datetime):
                    @classmethod
                    def now(cls, tz=None):
                        return cls(*now.timetuple()[:6])

                with contextlib.ExitStack() as st:
                    st.enter_context(mock.patch.dict(watch.DEFAULTS, output_root=str(root)))
                    st.enter_context(mock.patch.dict(os.environ, {"NEWS_CUT_APP_VERSION": "0.5.24"}, clear=False))
                    st.enter_context(mock.patch.object(watch, "datetime", _Clock))
                    st.enter_context(mock.patch.object(watch, "load_config", return_value=cfg))
                    st.enter_context(mock.patch.object(watch, "Index"))
                    st.enter_context(mock.patch.object(watch, "Logger", lambda _r: (lambda _m: None)))
                    st.enter_context(mock.patch.object(watch, "day_segments", return_value=[]))
                    st.enter_context(mock.patch.object(watch, "maintain_day_post_process"))
                    st.enter_context(mock.patch.object(watch.time, "sleep", lambda *_: (root / watch.WATCH_STOP).write_text(stop_text, encoding="utf-8")))
                    st.enter_context(mock.patch.object(proxy, "Worker"))
                    st.enter_context(mock.patch.object(deliver, "Worker"))
                    st.enter_context(mock.patch("signal.signal"))
                    st.enter_context(mock.patch.object(sources, "day_start", return_value="02:00"))
                    st.enter_context(mock.patch.object(sources, "broadcast_day", return_value=day0))
                    st.enter_context(mock.patch.object(auto, "process_day", lambda *_a, since="", **_k: seen_since.append(since) or {}))
                    watch.watch()

            run_once(7, 5, "PC1 handoff")
            st1 = watch.watch_status(root)
            self.assertEqual(st1.get("version"), "0.5.24")
            self.assertEqual(st1.get("since"), "07:00")
            self.assertTrue(st1.get("handoff"))

            # Simulate restart with watch.handoff file present
            handoff_flag = root / watch.WATCH_HANDOFF
            handoff_flag.write_text("1", encoding="utf-8")
            run_once(15, 5, "PC1 normal")
            self.assertEqual(seen_since, ["07:00", "07:00"])
            self.assertFalse(handoff_flag.exists(), "啟動後應清除 watch.handoff")
            self.assertFalse(watch.watch_status(root).get("handoff"))

    # ------------------------------------------------------------------ Phase 2: P2
    def test_p2_preview_and_marks_atomic_writes_preserve_existing_on_failure(self) -> None:
        import subprocess
        with tempfile.TemporaryDirectory() as td:
            work = Path(td)
            seg = Segment(work / "seg1.mp4", 36000.0)
            out = work / "pv.mp4"
            out.write_bytes(b"ORIGINAL_VALID_PV")

            # 1) preview() success writes temp .part.mp4 then replaces target
            seen_pv_out: list[Path] = []

            def fake_pv_ok(cmd, **_kw):
                target = Path(cmd[-1])
                seen_pv_out.append(target)
                target.write_bytes(b"NEW_PV_DATA")
                return mock.Mock(returncode=0)

            with (
                mock.patch.object(review, "has_nvenc", return_value=False),
                mock.patch.object(review, "open_range_args", return_value=["-i", "in.mp4"]),
                mock.patch.object(review.subprocess, "run", side_effect=fake_pv_ok),
            ):
                review.preview([seg], 36000.0, 36010.0, out, "ffmpeg")
            self.assertTrue(seen_pv_out[0].name.endswith(".part.mp4"))
            self.assertEqual(out.read_bytes(), b"NEW_PV_DATA")
            self.assertEqual(list(work.glob("*.part.mp4")), [])

            # 2) preview() failure leaves original file intact and deletes temp .part.mp4
            out.write_bytes(b"ORIGINAL_VALID_PV")

            def fake_pv_fail(cmd, **_kw):
                Path(cmd[-1]).write_bytes(b"BROKEN_HALF")
                raise subprocess.TimeoutExpired(cmd, 10)

            with (
                mock.patch.object(review, "has_nvenc", return_value=False),
                mock.patch.object(review, "open_range_args", return_value=["-i", "in.mp4"]),
                mock.patch.object(review.subprocess, "run", side_effect=fake_pv_fail),
            ):
                with self.assertRaises(RuntimeError):
                    review.preview([seg], 36000.0, 36010.0, out, "ffmpeg")
            self.assertEqual(out.read_bytes(), b"ORIGINAL_VALID_PV")
            self.assertEqual(list(work.glob("*.part.mp4")), [])

            # 3) preview_copy() failure leaves original intact and deletes temp .part.mp4
            with (
                mock.patch.object(review, "ffprobe_keyframes", return_value=[0.0]),
                mock.patch.object(review.subprocess, "run", side_effect=fake_pv_fail),
            ):
                with self.assertRaises(subprocess.TimeoutExpired):
                    review.preview_copy([seg], 36000.0, 36010.0, out, "ffmpeg")
            self.assertEqual(out.read_bytes(), b"ORIGINAL_VALID_PV")
            self.assertEqual(list(work.glob("*.part.mp4")), [])

            # 4) preview_marks() failure leaves original wave PNG intact and cleans temp .part.wave.png
            wave = work / "pv.wave.png"
            wave.write_bytes(b"ORIGINAL_VALID_WAVE")
            seen_wave_out: list[Path] = []

            def fake_popen(cmd, **_kw):
                if "showwavespic" in " ".join(str(c) for c in cmd):
                    target = Path(cmd[-1])
                    seen_wave_out.append(target)
                    target.write_bytes(b"HALF_WAVE")
                    return mock.Mock(communicate=mock.Mock(return_value=(b"", b"err")), returncode=1, args=cmd, poll=mock.Mock(return_value=1))
                return mock.Mock(communicate=mock.Mock(return_value=("", "")), returncode=0, args=cmd, poll=mock.Mock(return_value=0))

            with mock.patch.object(review.subprocess, "Popen", side_effect=fake_popen):
                with self.assertRaises(subprocess.CalledProcessError):
                    review.preview_marks(out, "ffmpeg")
            self.assertTrue(seen_wave_out[0].name.endswith(".part.wave.png"))
            self.assertEqual(wave.read_bytes(), b"ORIGINAL_VALID_WAVE")
            self.assertEqual(list(work.glob("*.part.wave.png")), [])


if __name__ == "__main__":
    unittest.main()
