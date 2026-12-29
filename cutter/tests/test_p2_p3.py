"""Unit tests for Milestone C (P0-3 wiring, P2-1 delayed airing, P3-3 confirmed holds, P3-4 prev_day_draft)."""
from __future__ import annotations

import contextlib
import json
import sys
import tempfile
import unittest
from datetime import date, datetime, timedelta
from pathlib import Path
from unittest import mock

sys.path.insert(0, str(Path(__file__).resolve().parents[1]))
from news_cut import auto, cutting, sources, watch
from news_cut.index import Row
from news_cut.recording import Segment
from news_cut.rundown import RundownStory


class _DummyIndex:
    def __init__(self, rows: list[Row] | None = None):
        self._rows = rows or []
        self.ensured: list[list[Segment]] = []

    def ensure(self, segs) -> None:
        self.ensured.append(list(segs))

    def rows_between(self, _segs, a: float, b: float) -> list[Row]:
        return [r for r in self._rows if a <= r.t <= b]


def _base_cfg(root: Path) -> dict:
    cfg = dict(auto.DEFAULTS)
    cfg.update({
        "output_root": str(root),
        "render": True,
        "bar_png": "bar.png",
        "ffmpeg": "ffmpeg",
        "start_trim_frames": 0,
        "collab_title_sync": False,
        "window_back_to_show": False,
        "deliver_root": "",
    })
    return cfg


def _make_tape(name: str = "t1.mxf", seconds: float = 115.0, mod: datetime | None = None) -> sources.Tape:
    return sources.Tape(
        name,
        seconds,
        mod or datetime(2026, 12, 19, 13, 30, 0),
        head_offset=0.5,
        head=b"\x01" * 16,
        head2=b"\x02" * 16,
        tail_offset=seconds - 5.0,
        tail=b"\x03" * 16,
        tail2=b"\x04" * 16,
    )


class P03AutoWiringTests(unittest.TestCase):
    def test_process_day_calls_shorten_cut_short_tail_and_keeps_unconfirmed_folder(self) -> None:
        day = date(2026, 12, 19)
        slug = "合成提前切斷1400"
        title = "合成提前切斷標題"
        story = RundownStory(slug=slug, style="SOT", tape_seconds=110, bars=[title], show="1400")
        ev = sources.WriteEvent(datetime(2026, 12, 19, 14, 10, 0), slug, False)
        tp = _make_tape(seconds=115.0)
        segs = [Segment(Path("seg1400.mp4"), 14 * 3600)]
        rows = [
            Row(t=14 * 3600 + 600.0, bar=title, blue_tag=True, left_tag=False, has_bar=True, dual=False),
            Row(t=14 * 3600 + 650.0, bar=title, blue_tag=True, left_tag=False, has_bar=True, dual=False),
            Row(t=14 * 3600 + 652.0, bar="", blue_tag=False, left_tag=False, has_bar=False, dual=False),
            Row(t=14 * 3600 + 654.0, bar="他則合成標題甲乙丙丁戊己庚", blue_tag=False, left_tag=False, has_bar=True, dual=False),
            Row(t=14 * 3600 + 655.5, bar="他則合成標題甲乙丙丁戊己庚", blue_tag=False, left_tag=False, has_bar=True, dual=False),
        ]

        def fake_cut_points(rec, *_a, **_kw):
            rec.start = 14 * 3600 + 600.0
            rec.end = 14 * 3600 + 710.0
            rec.start_clock = auto.format_clock(rec.start)
            rec.end_clock = auto.format_clock(rec.end)
            rec.score = 1.0

        def fake_check_tail(rec, *_a, **_kw):
            rec.check = "對不上"
            rec.notes.append("片尾幀對不上")

        def fake_render(_segs, _s, _e, _bar, out_path, _ff):
            out_path.parent.mkdir(parents=True, exist_ok=True)
            out_path.write_bytes(b"MP4")
            return out_path

        with tempfile.TemporaryDirectory() as td:
            root = Path(td)
            cfg = _base_cfg(root)
            idx = _DummyIndex(rows)
            with contextlib.ExitStack() as stack:
                stack.enter_context(mock.patch.object(sources, "write_events", side_effect=lambda d: [ev] if d == day else []))
                stack.enter_context(mock.patch.object(sources, "extra_writes", return_value=[]))
                stack.enter_context(mock.patch.object(sources, "renewed", return_value=set()))
                stack.enter_context(mock.patch.object(sources, "load_tapes", return_value={slug: [tp]}))
                stack.enter_context(mock.patch.object(sources, "aired", return_value={}))
                stack.enter_context(mock.patch.object(sources, "prelisted", return_value=set()))
                stack.enter_context(mock.patch.object(sources, "stories", return_value={slug: ("", title)}))
                stack.enter_context(mock.patch.object(sources, "blocked_by_note", return_value={}))
                stack.enter_context(mock.patch.object(sources, "sections", return_value=[(datetime(2026, 12, 19, 13, 55, 0), "1400")]))
                stack.enter_context(mock.patch.object(sources, "refresh_signals", return_value={}))
                stack.enter_context(mock.patch.object(auto, "load_rundowns", return_value={day: {"1400": [story]}}))
                stack.enter_context(mock.patch.object(auto, "load_tops", return_value={}))
                stack.enter_context(mock.patch.object(auto, "day_segments", return_value=segs))
                stack.enter_context(mock.patch.object(auto, "recording_ready", return_value=True))
                stack.enter_context(mock.patch.object(auto, "cut_points", side_effect=fake_cut_points))
                stack.enter_context(mock.patch.object(auto, "skip_dissolve_head"))
                stack.enter_context(mock.patch.object(auto, "check_tail", side_effect=fake_check_tail))
                stack.enter_context(mock.patch.object(cutting, "_transitions", return_value=[(14 * 3600 + 651.2, 14 * 3600 + 651.3, 40.0)]))
                stack.enter_context(mock.patch.object(auto, "render", side_effect=fake_render))
                recs = auto.process_day(day, cfg, idx, lambda _m: None, datetime(2026, 12, 19, 14, 30, 0))

            rec = recs[slug]
            self.assertEqual(rec.status, auto.DONE)
            self.assertEqual(rec.check, "對不上")
            self.assertAlmostEqual(rec.end, 14 * 3600 + 651.2, places=3)
            self.assertIn("待確認", rec.output)
            self.assertTrue(any("實播提前切回棚" in n for n in rec.notes))

    def test_process_day_skips_shorten_cut_short_tail_for_draft_and_no_2b(self) -> None:
        day = date(2026, 12, 19)
        slug_draft = "合成草稿不縮1400"
        story = RundownStory(slug=slug_draft, style="SOT", tape_seconds=110, bars=["合成草稿標題"], show="1400")
        ev = sources.WriteEvent(datetime(2026, 12, 19, 14, 10, 0), slug_draft, False)
        tp = _make_tape(seconds=115.0)
        segs = [Segment(Path("seg1400.mp4"), 14 * 3600)]

        def fake_cut_points(rec, *_a, **_kw):
            rec.guess = 14 * 3600 + 600.0
            rec.reason = "找不到切點"

        with tempfile.TemporaryDirectory() as td:
            root = Path(td)
            cfg = _base_cfg(root)
            cfg["render"] = False
            with contextlib.ExitStack() as stack:
                stack.enter_context(mock.patch.object(sources, "write_events", side_effect=lambda d: [ev] if d == day else []))
                stack.enter_context(mock.patch.object(sources, "extra_writes", return_value=[]))
                stack.enter_context(mock.patch.object(sources, "renewed", return_value=set()))
                stack.enter_context(mock.patch.object(sources, "load_tapes", return_value={slug_draft: [tp]}))
                stack.enter_context(mock.patch.object(sources, "aired", return_value={}))
                stack.enter_context(mock.patch.object(sources, "prelisted", return_value=set()))
                stack.enter_context(mock.patch.object(sources, "stories", return_value={slug_draft: ("", "合成草稿標題")}))
                stack.enter_context(mock.patch.object(sources, "blocked_by_note", return_value={}))
                stack.enter_context(mock.patch.object(sources, "sections", return_value=[(datetime(2026, 12, 19, 13, 55, 0), "1400")]))
                stack.enter_context(mock.patch.object(sources, "refresh_signals", return_value={}))
                stack.enter_context(mock.patch.object(auto, "load_rundowns", return_value={day: {"1400": [story]}}))
                stack.enter_context(mock.patch.object(auto, "load_tops", return_value={}))
                stack.enter_context(mock.patch.object(auto, "day_segments", return_value=segs))
                stack.enter_context(mock.patch.object(auto, "recording_ready", return_value=True))
                stack.enter_context(mock.patch.object(auto, "cut_points", side_effect=fake_cut_points))
                stack.enter_context(mock.patch.object(auto, "credit_spans", return_value=[]))
                stack.enter_context(mock.patch.object(auto, "check_tail", side_effect=lambda rec, *_a: setattr(rec, "check", "對不上")))
                shorten_mock = stack.enter_context(mock.patch.object(auto, "shorten_cut_short_tail"))
                recs = auto.process_day(day, cfg, _DummyIndex(), lambda _m: None, datetime(2026, 12, 19, 14, 30, 0))

            self.assertEqual(recs[slug_draft].check, auto.DRAFT)
            shorten_mock.assert_not_called()


class P21DelayedAiringTests(unittest.TestCase):
    def test_late_air_deadline_rules(self) -> None:
        day = date(2026, 12, 19)
        midnight = datetime.combine(day, datetime.min.time())
        cfg = dict(auto.DEFAULTS)

        # Normal show: max(ev + 30m, show_end + 10m)
        ev1 = sources.WriteEvent(datetime(2026, 12, 19, 14, 20, 0), "合成甲1400", False)
        self.assertEqual(auto._late_air_deadline(ev1, "1400", midnight, cfg), datetime(2026, 12, 19, 15, 10, 0))

        # Write near end of show: ev + 30m wins over show + 70m
        ev2 = sources.WriteEvent(datetime(2026, 12, 19, 14, 55, 0), "合成乙1400", False)
        self.assertEqual(auto._late_air_deadline(ev2, "1400", midnight, cfg), datetime(2026, 12, 19, 15, 25, 0))

        # Anomalous future show code: capped at ev + 90m
        ev3 = sources.WriteEvent(datetime(2026, 12, 19, 14, 5, 0), "合成丙1600", False)
        self.assertEqual(auto._late_air_deadline(ev3, "1600", midnight, cfg), datetime(2026, 12, 19, 15, 35, 0))

        # 2400 post-midnight show
        ev4 = sources.WriteEvent(datetime(2026, 12, 20, 0, 5, 0), "合成丁2400", False)
        self.assertEqual(auto._late_air_deadline(ev4, "2400", midnight, cfg), datetime(2026, 12, 20, 1, 10, 0))

    def test_used_air_never_shrinks_forward_window_b_or_wide_b(self) -> None:
        day = date(2026, 12, 19)
        slug = "合成晚寫展延1400"
        title = "合成晚寫展延標題"
        story = RundownStory(slug=slug, style="SOT", tape_seconds=60, bars=[title], show="1400")
        ev = sources.WriteEvent(
            datetime(2026, 12, 19, 14, 30, 0),
            slug,
            False,
            aired=datetime(2026, 12, 19, 14, 15, 0),
        )
        tp = _make_tape(seconds=65.0)
        segs = [Segment(Path("s1.mp4"), 14 * 3600)]
        bounds: list[tuple[float, float]] = []

        def fake_cut_points(rec, _rows, _segs, _texts, _others, a, b, *_rest):
            bounds.append((a, b))
            rec.reason = "寫入時間附近的 ch04 畫面找不到這則的標題條"

        with tempfile.TemporaryDirectory() as td:
            root = Path(td)
            cfg = _base_cfg(root)
            cfg["render"] = False
            with contextlib.ExitStack() as stack:
                stack.enter_context(mock.patch.object(sources, "write_events", side_effect=lambda d: [ev] if d == day else []))
                stack.enter_context(mock.patch.object(sources, "extra_writes", return_value=[]))
                stack.enter_context(mock.patch.object(sources, "renewed", return_value=set()))
                stack.enter_context(mock.patch.object(sources, "load_tapes", return_value={slug: [tp]}))
                stack.enter_context(mock.patch.object(sources, "aired", return_value={}))
                stack.enter_context(mock.patch.object(sources, "prelisted", return_value=set()))
                stack.enter_context(mock.patch.object(sources, "stories", return_value={slug: ("", title)}))
                stack.enter_context(mock.patch.object(sources, "blocked_by_note", return_value={}))
                stack.enter_context(mock.patch.object(sources, "sections", return_value=[(datetime(2026, 12, 19, 13, 55, 0), "1400")]))
                stack.enter_context(mock.patch.object(sources, "refresh_signals", return_value={}))
                stack.enter_context(mock.patch.object(auto, "load_rundowns", return_value={day: {"1400": [story]}}))
                stack.enter_context(mock.patch.object(auto, "load_tops", return_value={}))
                stack.enter_context(mock.patch.object(auto, "day_segments", return_value=segs))
                stack.enter_context(mock.patch.object(auto, "recording_ready", return_value=True))
                stack.enter_context(mock.patch.object(auto, "cut_points", side_effect=fake_cut_points))
                stack.enter_context(mock.patch.object(auto, "credit_spans", return_value=[]))
                auto.process_day(day, cfg, _DummyIndex(), lambda _m: None, datetime(2026, 12, 19, 16, 0, 0))

        written_sec = 14 * 3600 + 30 * 60
        aired_hint = 14 * 3600 + 16 * 60
        self.assertGreaterEqual(len(bounds), 2)
        self.assertAlmostEqual(bounds[0][0], aired_hint - cfg["window_before"])
        self.assertAlmostEqual(bounds[0][1], written_sec + cfg["window_after"])
        self.assertAlmostEqual(bounds[1][1], written_sec + cfg["window_after_wide"])

    def test_2b_delayed_airing_waits_then_cuts_or_closes_noclip_after_deadline(self) -> None:
        day = date(2026, 12, 19)
        midnight = datetime.combine(day, datetime.min.time())
        slug = "合成延後播出1400"
        title = "合成延後播出標題"
        story = RundownStory(slug=slug, style="SOT", tape_seconds=60, bars=[title], show="1400")
        ev = sources.WriteEvent(datetime(2026, 12, 19, 14, 20, 0), slug, False)
        tp = _make_tape(seconds=65.0)
        # 10-minute ch04 segments covering 14:10 .. 15:20
        segs = [Segment(Path(f"seg_{h}_{m}.mp4"), h * 3600 + m * 60)
                for h, m in [(14, 10), (14, 20), (14, 30), (14, 40), (14, 50), (15, 0), (15, 10)]]

        def fake_recording_ready(_segs, na, nb, _day, now, settle):
            # Settled segments cover up to floor_10m(now - settle)
            avail = max(s.start + 600 for s in segs if now >= midnight + timedelta(seconds=s.start + 600 + settle))
            return na >= 14 * 3600 + 600 and nb <= avail

        def fake_ready_until(_segs, _na, _day, now, settle):
            settled = [s.start + 600 for s in segs if now >= midnight + timedelta(seconds=s.start + 600 + settle)]
            return float(max(settled)) if settled else None

        delayed_air_t = 14 * 3600 + 44 * 60 + 10.0

        def run_round(root: Path, now: datetime, hit_at_delayed: bool):
            cfg = _base_cfg(root)
            rendered: list[Path] = []

            def fake_cut_points(rec, _rows, _segs, _texts, _others, a, b, *_rest):
                if hit_at_delayed and a <= delayed_air_t <= b:
                    rec.start = delayed_air_t
                    rec.end = delayed_air_t + 60.0
                    rec.start_clock = auto.format_clock(rec.start)
                    rec.end_clock = auto.format_clock(rec.end)
                    rec.score = 1.0
                    return
                rec.reason = "寫入時間附近的 ch04 畫面找不到這則的標題條"

            def fake_render(_segs, _s, _e, _bar, out_path, _ff):
                out_path.parent.mkdir(parents=True, exist_ok=True)
                out_path.write_bytes(b"MP4")
                rendered.append(out_path)
                return out_path

            with contextlib.ExitStack() as stack:
                stack.enter_context(mock.patch.object(sources, "write_events", side_effect=lambda d: [ev] if d == day else []))
                stack.enter_context(mock.patch.object(sources, "extra_writes", return_value=[]))
                stack.enter_context(mock.patch.object(sources, "renewed", return_value=set()))
                stack.enter_context(mock.patch.object(sources, "load_tapes", return_value={slug: [tp]}))
                stack.enter_context(mock.patch.object(sources, "aired", return_value={}))
                stack.enter_context(mock.patch.object(sources, "prelisted", return_value=set()))
                stack.enter_context(mock.patch.object(sources, "stories", return_value={slug: ("", title)}))
                stack.enter_context(mock.patch.object(sources, "blocked_by_note", return_value={}))
                stack.enter_context(mock.patch.object(sources, "sections", return_value=[(datetime(2026, 12, 19, 13, 55, 0), "1400")]))
                stack.enter_context(mock.patch.object(sources, "refresh_signals", return_value={}))
                stack.enter_context(mock.patch.object(auto, "load_rundowns", return_value={day: {"1400": [story]}}))
                stack.enter_context(mock.patch.object(auto, "load_tops", return_value={}))
                stack.enter_context(mock.patch.object(auto, "day_segments", return_value=segs))
                stack.enter_context(mock.patch.object(auto, "recording_ready", side_effect=fake_recording_ready))
                stack.enter_context(mock.patch.object(auto, "ready_until", side_effect=fake_ready_until))
                stack.enter_context(mock.patch.object(auto, "cut_points", side_effect=fake_cut_points))
                stack.enter_context(mock.patch.object(auto, "credit_spans", return_value=[]))
                stack.enter_context(mock.patch.object(auto, "skip_dissolve_head"))
                stack.enter_context(mock.patch.object(auto, "check_tail", side_effect=lambda rec, *_a: setattr(rec, "check", "對上")))
                stack.enter_context(mock.patch.object(auto, "render", side_effect=fake_render))
                return auto.process_day(day, cfg, _DummyIndex(), lambda _m: None, now), rendered

        # Scenario A: Round 1 at 14:35 (segments settled to 14:30) -> WAIT; Round 2 at 14:52 (settled to 14:50) -> cuts!
        with tempfile.TemporaryDirectory() as td:
            root = Path(td)
            recs1, ren1 = run_round(root, datetime(2026, 12, 19, 14, 35, 0), hit_at_delayed=False)
            self.assertEqual(ren1, [])
            self.assertEqual(recs1[slug].status, auto.WAIT)
            self.assertIn("15:10", recs1[slug].reason)

            recs2, ren2 = run_round(root, datetime(2026, 12, 19, 14, 52, 0), hit_at_delayed=True)
            self.assertEqual(len(ren2), 1)
            self.assertEqual(recs2[slug].status, auto.DONE)
            self.assertAlmostEqual(recs2[slug].start, delayed_air_t, places=3)
            self.assertTrue(any("延後到 14:44:10 播出才找到" in n for n in recs2[slug].notes))

        # Scenario B: Truly unaired -> once deadline_dt (15:10 + 65 + 10 = 15:11:15) settles at 15:21 -> NOCLIP
        with tempfile.TemporaryDirectory() as td:
            root = Path(td)
            recs_wait, _ = run_round(root, datetime(2026, 12, 19, 14, 35, 0), hit_at_delayed=False)
            self.assertEqual(recs_wait[slug].status, auto.WAIT)

            recs_noclip, ren_noclip = run_round(root, datetime(2026, 12, 19, 15, 21, 0), hit_at_delayed=False)
            self.assertEqual(ren_noclip, [])
            self.assertEqual(recs_noclip[slug].status, auto.NOCLIP)
            self.assertTrue(recs_noclip[slug].reason.startswith(auto.NOT_SEEN))

        # Scenario C: Segments past deadline never arrive -> now >= deadline + 20m (15:31) still closes NOCLIP
        with tempfile.TemporaryDirectory() as td:
            root = Path(td)
            segs[:] = segs[:4]  # stops at 14:50
            recs_timeout, _ = run_round(root, datetime(2026, 12, 19, 15, 31, 0), hit_at_delayed=False)
            self.assertEqual(recs_timeout[slug].status, auto.NOCLIP)
            self.assertTrue(recs_timeout[slug].reason.startswith(auto.NOT_SEEN))


class P33ConfirmedHoldRenderTests(unittest.TestCase):
    def test_process_day_renders_on_file_hold_confirmed_even_past_since(self) -> None:
        day = date(2026, 12, 19)
        slug = "合成草稿確認1400"
        title = "合成草稿確認標題"
        held = auto.Record(
            slug=slug,
            written="14:10:00",
            status=auto.DONE,
            show="1400",
            style="SOT",
            title=title,
            tape_file="t1.mxf",
            tape_seconds=65.0,
            start=14 * 3600 + 600.0,
            end=14 * 3600 + 660.0,
            start_clock="14:10:00.000",
            end_clock="14:11:00.000",
            hold=True,
            output="",
        )
        rendered: list[Path] = []

        def fake_render(_segs, _s, _e, _bar, out_path, _ff):
            out_path.parent.mkdir(parents=True, exist_ok=True)
            out_path.write_bytes(b"HELD_MP4")
            rendered.append(out_path)
            return out_path

        with tempfile.TemporaryDirectory() as td:
            root = Path(td)
            cfg = _base_cfg(root)
            auto.save_state(root, day, {slug: held})
            rev_dir = root / "review" / f"{day:%Y%m%d}"
            rev_dir.mkdir(parents=True)
            (rev_dir / f"{slug}.json").write_text(json.dumps({"slug": slug, "verdict": "對"}), encoding="utf-8")

            with contextlib.ExitStack() as stack:
                stack.enter_context(mock.patch.object(sources, "write_events", return_value=[]))
                stack.enter_context(mock.patch.object(sources, "extra_writes", return_value=[]))
                stack.enter_context(mock.patch.object(sources, "renewed", return_value=set()))
                stack.enter_context(mock.patch.object(sources, "load_tapes", return_value={}))
                stack.enter_context(mock.patch.object(sources, "aired", return_value={}))
                stack.enter_context(mock.patch.object(sources, "prelisted", return_value=set()))
                stack.enter_context(mock.patch.object(sources, "stories", return_value={}))
                stack.enter_context(mock.patch.object(sources, "blocked_by_note", return_value={}))
                stack.enter_context(mock.patch.object(sources, "sections", return_value=[]))
                stack.enter_context(mock.patch.object(sources, "refresh_signals", return_value={}))
                stack.enter_context(mock.patch.object(auto, "load_rundowns", return_value={}))
                stack.enter_context(mock.patch.object(auto, "load_tops", return_value={}))
                stack.enter_context(mock.patch.object(auto, "day_segments", return_value=[Segment(Path("seg.mp4"), 14 * 3600)]))
                stack.enter_context(mock.patch.object(auto, "recording_ready", return_value=True))
                stack.enter_context(mock.patch.object(auto, "render", side_effect=fake_render))
                recs = auto.process_day(
                    day, cfg, _DummyIndex(), lambda _m: None,
                    datetime(2026, 12, 19, 19, 0, 0), since="18:00",
                )

            self.assertEqual(len(rendered), 1)
            self.assertIn(slug, recs)
            expected = root / "1219" / "1400" / f"{title}.mp4"
            self.assertEqual(recs[slug].output, str(expected))
            self.assertTrue(expected.is_file())
            saved = auto.load_state(root, day)
            self.assertEqual(saved[slug]["output"], str(expected))

    def test_watch_maintain_prev_day_renders_confirmed_hold_updates_report_and_delivers(self) -> None:
        d_prev = date(2026, 12, 18)
        slug = "合成跨夜確認2400"
        title = "合成跨夜確認標題"
        held = auto.Record(
            slug=slug,
            written="24:10:00",
            status=auto.DONE,
            show="2400",
            style="SOT",
            title=title,
            tape_file="t24.mxf",
            tape_seconds=65.0,
            start=24 * 3600 + 600.0,
            end=24 * 3600 + 660.0,
            start_clock="24:10:00.000",
            end_clock="24:11:00.000",
            hold=True,
            output="",
        )
        render_calls: list[Path] = []

        def fake_render(_segs, _s, _e, _bar, out_path, _ff):
            out_path.parent.mkdir(parents=True, exist_ok=True)
            out_path.write_bytes(b"PREV_DAY_MP4")
            render_calls.append(out_path)
            return out_path

        with tempfile.TemporaryDirectory() as td:
            root = Path(td) / "root"
            upload = Path(td) / "upload"
            (upload / "1219早播").mkdir(parents=True)
            cfg = _base_cfg(root)
            cfg["deliver_root"] = str(upload)
            auto.save_state(root, d_prev, {slug: held})
            rev_dir = root / "review" / f"{d_prev:%Y%m%d}"
            rev_dir.mkdir(parents=True)
            (rev_dir / f"{slug}.json").write_text(json.dumps({"slug": slug, "verdict": "對"}), encoding="utf-8")

            with contextlib.ExitStack() as stack:
                stack.enter_context(mock.patch.object(auto, "day_segments", return_value=[Segment(Path("seg24.mp4"), 24 * 3600)]))
                stack.enter_context(mock.patch.object(auto, "recording_ready", return_value=True))
                stack.enter_context(mock.patch.object(auto, "render", side_effect=fake_render))
                now = datetime(2026, 12, 19, 9, 0, 0)
                watch.maintain_day_post_process(root, d_prev, True, cfg, lambda _m: None, now)
                # Second round must be idempotent
                watch.maintain_day_post_process(root, d_prev, True, cfg, lambda _m: None, now + timedelta(seconds=20))

            self.assertEqual(len(render_calls), 1)
            expected_local = root / "1218" / "2400" / f"{title}.mp4"
            expected_upload = upload / "1219早播" / f"{title}.mp4"
            self.assertTrue(expected_local.is_file())
            self.assertTrue(expected_upload.is_file())
            st = auto.load_state(root, d_prev)
            self.assertEqual(st[slug]["output"], str(expected_local))
            self.assertIn("草稿人工確認「對」，補出片", st[slug]["notes"])
            self.assertTrue((root / "1218" / "報表_1218.csv").is_file())
            self.assertTrue((root / "1218" / "報表_1218.txt").is_file())

    def test_render_confirmed_holds_skips_day_segments_when_empty_and_cleans_up_on_error(self) -> None:
        day = date(2026, 12, 18)
        with tempfile.TemporaryDirectory() as td:
            root = Path(td)
            cfg = _base_cfg(root)
            with mock.patch.object(auto, "day_segments") as ds_mock:
                self.assertFalse(auto.render_confirmed_holds(root, day, {}, {}, cfg, lambda _m: None, datetime(2026, 12, 19, 9, 0, 0)))
                ds_mock.assert_not_called()

            rec = auto.Record(
                slug="合成失敗稿1400",
                written="14:00:00",
                status=auto.DONE,
                show="1400",
                title="合成失敗標題",
                start=14 * 3600,
                end=14 * 3600 + 60.0,
                hold=True,
                output="",
            )
            st = {"合成失敗稿1400": vars(rec).copy()}
            rv = {"合成失敗稿1400": {"verdict": "對"}}

            def fail_render(_segs, _s, _e, _bar, out_path, _ff):
                out_path.parent.mkdir(parents=True, exist_ok=True)
                out_path.write_bytes(b"PARTIAL")
                raise RuntimeError("disk error")

            with mock.patch.object(auto, "day_segments", return_value=[Segment(Path("s.mp4"), 14 * 3600)]), \
                 mock.patch.object(auto, "recording_ready", return_value=True), \
                 mock.patch.object(auto, "render", side_effect=fail_render):
                changed = auto.render_confirmed_holds(root, day, st, rv, cfg, lambda _m: None, datetime(2026, 12, 19, 9, 0, 0))

            self.assertTrue(changed)
            self.assertEqual(st["合成失敗稿1400"]["status"], auto.NOCLIP)
            self.assertIn("輸出失敗：disk error", st["合成失敗稿1400"]["reason"])
            self.assertEqual(st["合成失敗稿1400"]["output"], "")
            self.assertFalse((root / "1218" / "1400" / "合成失敗標題.new.mp4").exists())


class P34PrevDayDraftExclusionTests(unittest.TestCase):
    def test_prev_day_draft_excludes_skip_noclip_live_and_always_cut_terms(self) -> None:
        day = date(2026, 12, 19)
        yday = day - timedelta(days=1)
        prev_events = [
            sources.WriteEvent(datetime(2026, 12, 18, 18, 0, 0), "合成昨略過1800", False),
            sources.WriteEvent(datetime(2026, 12, 18, 18, 5, 0), "合成昨不出片1800", False),
            sources.WriteEvent(datetime(2026, 12, 18, 18, 10, 0), "合成昨已出片1800", False),
            sources.WriteEvent(datetime(2026, 12, 18, 18, 15, 0), "合成昨兩筆一成1800", False),
            sources.WriteEvent(datetime(2026, 12, 18, 18, 20, 0), "合成昨缺紀錄1800", False),
            sources.WriteEvent(datetime(2026, 12, 18, 18, 25, 0), "合成昨連線1800", False),
            sources.WriteEvent(datetime(2026, 12, 18, 18, 30, 0), "氣象預報1800", False),
            sources.WriteEvent(datetime(2026, 12, 18, 18, 35, 0), "合成昨非SOT1800", False),
        ]
        prev_state = {
            "合成昨略過1800": vars(auto.Record("合成昨略過1800", "18:00:00", status=auto.SKIP)),
            "合成昨不出片1800": vars(auto.Record("合成昨不出片1800", "18:05:00", status=auto.NOCLIP)),
            "合成昨已出片1800": vars(auto.Record("合成昨已出片1800", "18:10:00", status=auto.DONE)),
            "合成昨兩筆一成1800": vars(auto.Record("合成昨兩筆一成1800", "18:15:00", status=auto.NOCLIP)),
            "合成昨兩筆一成1800｜2000": vars(auto.Record("合成昨兩筆一成1800", "20:00:00", status=auto.DONE)),
            "合成昨連線1800": vars(auto.Record("合成昨連線1800", "18:25:00", status=auto.DONE)),
            "氣象預報1800": vars(auto.Record("氣象預報1800", "18:30:00", status=auto.DONE)),
            "合成昨非SOT1800": vars(auto.Record("合成昨非SOT1800", "18:35:00", status=auto.DONE)),
        }
        today_events = [
            sources.WriteEvent(datetime(2026, 12, 19, 14, i * 2, 0), ev.slug, False)
            for i, ev in enumerate(prev_events)
        ]
        stories = [
            RundownStory("合成昨略過1800", "SOT", 60, ["標題1"], show="1400"),
            RundownStory("合成昨不出片1800", "SOT", 60, ["標題2"], show="1400"),
            RundownStory("合成昨已出片1800", "SOT", 60, ["標題3"], show="1400"),
            RundownStory("合成昨兩筆一成1800", "SOT", 60, ["標題4"], show="1400"),
            RundownStory("合成昨缺紀錄1800", "SOT", 60, ["標題5"], show="1400"),
            RundownStory("合成昨連線1800", "LIVE", 0, ["標題6"], show="1400"),
            RundownStory("氣象預報1800", "預錄", 60, ["標題7"], show="1400"),
            RundownStory("合成昨非SOT1800", "口播", 0, ["標題8"], show="1400"),
        ]
        tapes = {s.slug: [_make_tape(f"{s.slug}.mxf", 65.0)] for s in stories if s.style != "LIVE"}

        def fake_cut(rec, *_a, **_kw):
            rec.start, rec.end = 14 * 3600 + 100.0, 14 * 3600 + 160.0
            rec.start_clock, rec.end_clock = auto.format_clock(rec.start), auto.format_clock(rec.end)

        with tempfile.TemporaryDirectory() as td:
            root = Path(td)
            cfg = _base_cfg(root)
            cfg["render"] = False
            auto.write_json(auto.state_path(root, yday), prev_state)

            with contextlib.ExitStack() as stack:
                stack.enter_context(mock.patch.object(
                    sources, "write_events",
                    side_effect=lambda d: today_events if d == day else (prev_events if d == yday else []),
                ))
                stack.enter_context(mock.patch.object(sources, "extra_writes", return_value=[]))
                stack.enter_context(mock.patch.object(sources, "renewed", return_value=set()))
                stack.enter_context(mock.patch.object(sources, "load_tapes", return_value=tapes))
                stack.enter_context(mock.patch.object(sources, "aired", return_value={}))
                stack.enter_context(mock.patch.object(sources, "prelisted", return_value=set()))
                stack.enter_context(mock.patch.object(sources, "stories", return_value={}))
                stack.enter_context(mock.patch.object(sources, "blocked_by_note", return_value={}))
                stack.enter_context(mock.patch.object(sources, "sections", return_value=[(datetime(2026, 12, 19, 13, 55, 0), "1400")]))
                stack.enter_context(mock.patch.object(sources, "refresh_signals", return_value={}))
                stack.enter_context(mock.patch.object(auto, "load_rundowns", return_value={day: {"1400": stories}}))
                stack.enter_context(mock.patch.object(auto, "load_tops", return_value={}))
                stack.enter_context(mock.patch.object(auto, "day_segments", return_value=[Segment(Path("s14.mp4"), 14 * 3600)]))
                stack.enter_context(mock.patch.object(auto, "recording_ready", return_value=True))
                stack.enter_context(mock.patch.object(auto, "cut_points", side_effect=fake_cut))
                stack.enter_context(mock.patch.object(auto, "cut_live", side_effect=fake_cut))
                stack.enter_context(mock.patch.object(auto, "skip_dissolve_head"))
                stack.enter_context(mock.patch.object(auto, "check_tail"))
                recs = auto.process_day(day, cfg, _DummyIndex(), lambda _m: None, datetime(2026, 12, 19, 15, 0, 0))

        self.assertFalse(recs["合成昨略過1800"].hold)
        self.assertEqual(recs["合成昨略過1800"].status, auto.CUTTABLE)
        self.assertFalse(recs["合成昨不出片1800"].hold)
        self.assertEqual(recs["合成昨不出片1800"].status, auto.CUTTABLE)
        self.assertTrue(recs["合成昨已出片1800"].hold)
        self.assertEqual(recs["合成昨已出片1800"].status, auto.DONE)
        self.assertTrue(recs["合成昨兩筆一成1800"].hold)
        self.assertTrue(recs["合成昨缺紀錄1800"].hold)
        self.assertFalse(recs["合成昨連線1800"].hold)
        self.assertEqual(recs["合成昨連線1800"].status, auto.CUTTABLE)
        self.assertFalse(recs["氣象預報1800"].hold)
        self.assertEqual(recs["氣象預報1800"].status, auto.CUTTABLE)
        self.assertEqual(recs["合成昨非SOT1800"].status, auto.SKIP)
        self.assertIn("不是 SOT", recs["合成昨非SOT1800"].reason)

    def test_prev_day_draft_false_skips_repeat_sot_but_allows_live_and_always_cut_terms(self) -> None:
        day = date(2026, 12, 19)
        yday = day - timedelta(days=1)
        prev_events = [
            sources.WriteEvent(datetime(2026, 12, 18, 18, 0, 0), "合成重播SOT1800", False),
            sources.WriteEvent(datetime(2026, 12, 18, 18, 5, 0), "合成重播連線1800", False),
            sources.WriteEvent(datetime(2026, 12, 18, 18, 10, 0), "氣象重播1800", False),
        ]
        prev_state = {ev.slug: vars(auto.Record(ev.slug, f"{ev.when:%H:%M:%S}", status=auto.DONE)) for ev in prev_events}
        today_events = [
            sources.WriteEvent(datetime(2026, 12, 19, 14, i * 2, 0), ev.slug, False)
            for i, ev in enumerate(prev_events)
        ]
        stories = [
            RundownStory("合成重播SOT1800", "SOT", 60, ["標題1"], show="1400"),
            RundownStory("合成重播連線1800", "4G", 0, ["標題2"], show="1400"),
            RundownStory("氣象重播1800", "SOT", 60, ["標題3"], show="1400"),
        ]
        tapes = {
            "合成重播SOT1800": [_make_tape("a.mxf", 65.0)],
            "氣象重播1800": [_make_tape("b.mxf", 65.0)],
        }

        def fake_cut(rec, *_a, **_kw):
            rec.start, rec.end = 14 * 3600 + 100.0, 14 * 3600 + 160.0
            rec.start_clock, rec.end_clock = auto.format_clock(rec.start), auto.format_clock(rec.end)

        with tempfile.TemporaryDirectory() as td:
            root = Path(td)
            cfg = _base_cfg(root)
            cfg["render"] = False
            cfg["prev_day_draft"] = False
            auto.write_json(auto.state_path(root, yday), prev_state)

            with contextlib.ExitStack() as stack:
                stack.enter_context(mock.patch.object(
                    sources, "write_events",
                    side_effect=lambda d: today_events if d == day else (prev_events if d == yday else []),
                ))
                stack.enter_context(mock.patch.object(sources, "extra_writes", return_value=[]))
                stack.enter_context(mock.patch.object(sources, "renewed", return_value=set()))
                stack.enter_context(mock.patch.object(sources, "load_tapes", return_value=tapes))
                stack.enter_context(mock.patch.object(sources, "aired", return_value={}))
                stack.enter_context(mock.patch.object(sources, "prelisted", return_value=set()))
                stack.enter_context(mock.patch.object(sources, "stories", return_value={}))
                stack.enter_context(mock.patch.object(sources, "blocked_by_note", return_value={}))
                stack.enter_context(mock.patch.object(sources, "sections", return_value=[(datetime(2026, 12, 19, 13, 55, 0), "1400")]))
                stack.enter_context(mock.patch.object(sources, "refresh_signals", return_value={}))
                stack.enter_context(mock.patch.object(auto, "load_rundowns", return_value={day: {"1400": stories}}))
                stack.enter_context(mock.patch.object(auto, "load_tops", return_value={}))
                stack.enter_context(mock.patch.object(auto, "day_segments", return_value=[Segment(Path("s14.mp4"), 14 * 3600)]))
                stack.enter_context(mock.patch.object(auto, "recording_ready", return_value=True))
                stack.enter_context(mock.patch.object(auto, "cut_points", side_effect=fake_cut))
                stack.enter_context(mock.patch.object(auto, "cut_live", side_effect=fake_cut))
                stack.enter_context(mock.patch.object(auto, "skip_dissolve_head"))
                stack.enter_context(mock.patch.object(auto, "check_tail"))
                recs = auto.process_day(day, cfg, _DummyIndex(), lambda _m: None, datetime(2026, 12, 19, 15, 0, 0))

        self.assertEqual(recs["合成重播SOT1800"].status, auto.SKIP)
        self.assertIn("已寫入過（重播）", recs["合成重播SOT1800"].reason)
        self.assertEqual(recs["合成重播連線1800"].status, auto.CUTTABLE)
        self.assertEqual(recs["氣象重播1800"].status, auto.CUTTABLE)

    def test_restart_with_later_since_still_reevaluates_orphan_wait_records(self) -> None:
        """重現 12/19：21:46 寫入並進入 WAIT 的稿，在 22:16 手動停啟自動剪輯（since 變成 21:50）後，
        仍必須被重新評估直到結案（沒播轉 NOCLIP、延後播轉 CUTTABLE/DONE），不可永久凍結在 WAIT。"""
        day = date(2026, 12, 19)
        slug_miss = "合成孤兒未播2100"
        slug_late = "合成孤兒晚播2100"
        slug_done = "合成早前已剪2000"
        ev_done = sources.WriteEvent(datetime(2026, 12, 19, 20, 15, 0), slug_done, False, show="2000")
        ev_miss = sources.WriteEvent(datetime(2026, 12, 19, 21, 46, 11), slug_miss, False, show="2000")
        ev_late = sources.WriteEvent(datetime(2026, 12, 19, 21, 46, 20), slug_late, False, show="2000")

        tapes = {
            slug_miss: [sources.Tape("miss.mxf", 69.5, datetime(2026, 12, 19, 20, 38, 4))],
            slug_late: [sources.Tape("late.mxf", 60.0, datetime(2026, 12, 19, 20, 40, 0))],
        }
        stories = [
            RundownStory(slug=slug_done, style="SOT", tape_seconds=60, bars=["早前已剪標題"], show="2000"),
            RundownStory(slug=slug_miss, style="短sot", tape_seconds=0, bars=["孤兒未播標題"], show="2000"),
            RundownStory(slug=slug_late, style="短sot", tape_seconds=0, bars=["孤兒晚播標題"], show="2000"),
        ]

        def fake_cut_points(rec, *_a, **_kw):
            if rec.slug == slug_miss:
                rec.reason = f"{auto.NOT_SEEN}：沒找到"
            elif rec.slug == slug_late:
                rec.start, rec.end = 22 * 3600 + 300.0, 22 * 3600 + 360.0
                rec.start_clock, rec.end_clock = auto.format_clock(rec.start), auto.format_clock(rec.end)
                rec.check = "對上"

        with tempfile.TemporaryDirectory() as td:
            root = Path(td)
            cfg = _base_cfg(root)
            cfg["render"] = False
            # 先落地重啟前已有的 state：1 則已剪輯、2 則早於 since=21:50 的 WAIT
            auto.save_state(root, day, {
                slug_done: auto.Record(slug=slug_done, written="20:15:00", status=auto.DONE, show="2000", style="SOT",
                                       output=str(root / "1219" / "2000" / "done.mp4"), start=72900.0, end=72960.0),
                slug_miss: auto.Record(slug=slug_miss, written="21:46:11", status=auto.WAIT, show="2000", style="短sot",
                                       reason="畫面上還找不到，同節次等待延後播出（最多等到 22:16）",
                                       tape_file="miss.mxf", tape_seconds=69.5),
                slug_late: auto.Record(slug=slug_late, written="21:46:20", status=auto.WAIT, show="2000", style="短sot",
                                       reason="畫面上還找不到，同節次等待延後播出（最多等到 22:16）",
                                       tape_file="late.mxf", tape_seconds=60.0),
            })

            with contextlib.ExitStack() as stack:
                stack.enter_context(mock.patch.object(
                    sources, "write_events",
                    side_effect=lambda d: [ev_done, ev_miss, ev_late] if d == day else [],
                ))
                stack.enter_context(mock.patch.object(sources, "extra_writes", return_value=[]))
                stack.enter_context(mock.patch.object(sources, "renewed", return_value=set()))
                stack.enter_context(mock.patch.object(sources, "load_tapes", return_value=tapes))
                stack.enter_context(mock.patch.object(sources, "aired", return_value={}))
                stack.enter_context(mock.patch.object(sources, "prelisted", return_value=set()))
                stack.enter_context(mock.patch.object(sources, "stories", return_value={}))
                stack.enter_context(mock.patch.object(sources, "blocked_by_note", return_value={}))
                stack.enter_context(mock.patch.object(sources, "sections", return_value=[(datetime(2026, 12, 19, 19, 55, 0), "2000")]))
                stack.enter_context(mock.patch.object(sources, "refresh_signals", return_value={}))
                stack.enter_context(mock.patch.object(auto, "load_rundowns", return_value={day: {"2000": stories}}))
                stack.enter_context(mock.patch.object(auto, "load_tops", return_value={}))
                stack.enter_context(mock.patch.object(auto, "day_segments", return_value=[
                    Segment(Path("s2141.mp4"), 21 * 3600 + 41 * 60),
                    Segment(Path("s2211.mp4"), 22 * 3600 + 11 * 60),
                ]))
                stack.enter_context(mock.patch.object(auto, "recording_ready", return_value=True))
                stack.enter_context(mock.patch.object(auto, "cut_points", side_effect=fake_cut_points))
                stack.enter_context(mock.patch.object(auto, "skip_dissolve_head"))
                stack.enter_context(mock.patch.object(auto, "check_tail"))
                # 重啟後 since="21:50"、now=22:26（split841 已封檔）：兩筆 WAIT 都必須被重判結案
                recs = auto.process_day(day, cfg, _DummyIndex(), lambda _m: None,
                                        datetime(2026, 12, 19, 22, 26, 0), since="21:50")
                self.assertEqual(recs[slug_miss].status, auto.NOCLIP)
                self.assertEqual(recs[slug_late].status, auto.CUTTABLE)
                # 落盤後先前 DONE 紀錄透過 keep_unjudged 保留、且兩筆都脫離 WAIT
                saved = auto.load_state(root, day)
                self.assertEqual(saved[slug_done]["status"], auto.DONE)
                self.assertEqual(saved[slug_miss]["status"], auto.NOCLIP)
                self.assertEqual(saved[slug_late]["status"], auto.CUTTABLE)
                # 下一輪再跑：已結案的不再進 pending_wait_slugs，冪等不重算
                recs2 = auto.process_day(day, cfg, _DummyIndex(), lambda _m: None,
                                         datetime(2026, 12, 19, 22, 27, 0), since="21:50")
                self.assertNotIn(slug_miss, recs2)
                self.assertNotIn(slug_done, recs2)

    def test_p1_18_skip_and_wait_recheck_preserves_updated_and_finished(self) -> None:
        """連續兩輪重判內容未變的 SKIP（類型「BS」）與 WAIT 稿，updated 與 finished 皆須保留原值。"""
        day = date(2026, 12, 24)
        at = datetime(2026, 12, 24, 10, 10, 0)
        evs = [
            sources.WriteEvent(at, "合成乾稿1000", False),
            sources.WriteEvent(at, "合成等帶1000", False),
        ]
        stories = [
            RundownStory(slug="合成乾稿1000", style="BS", tape_seconds=60, bars=["合成標題"], show="1000"),
            RundownStory(slug="合成等帶1000", style="SOT", tape_seconds=60, bars=["合成標題"], show="1000"),
        ]
        with tempfile.TemporaryDirectory() as td:
            root = Path(td)
            cfg = _base_cfg(root)
            cfg["always_cut_prefixes"] = []
            cfg["always_cut_terms"] = []
            with contextlib.ExitStack() as stack:
                stack.enter_context(mock.patch.object(sources, "write_events", side_effect=lambda d: evs if d == day else []))
                stack.enter_context(mock.patch.object(sources, "extra_writes", return_value=[]))
                stack.enter_context(mock.patch.object(sources, "renewed", return_value=set()))
                stack.enter_context(mock.patch.object(sources, "load_tapes", return_value={}))
                stack.enter_context(mock.patch.object(sources, "aired", return_value={}))
                stack.enter_context(mock.patch.object(sources, "prelisted", return_value=set()))
                stack.enter_context(mock.patch.object(sources, "stories", return_value={}))
                stack.enter_context(mock.patch.object(sources, "blocked_by_note", return_value={}))
                stack.enter_context(mock.patch.object(sources, "sections", return_value=[(at, "1000")]))
                stack.enter_context(mock.patch.object(sources, "refresh_signals", return_value={}))
                stack.enter_context(mock.patch.object(auto, "load_rundowns", return_value={day: {"1000": stories}}))
                stack.enter_context(mock.patch.object(auto, "load_tops", return_value={}))
                stack.enter_context(mock.patch.object(auto, "day_segments", return_value=[]))

                t1 = datetime(2026, 12, 24, 10, 10, 20)
                t2 = datetime(2026, 12, 24, 10, 10, 40)
                t3 = datetime(2026, 12, 24, 10, 12, 0)
                t4 = datetime(2026, 12, 24, 10, 13, 0)

                def run_at(moment: datetime) -> dict:
                    class _Clock(datetime):
                        @classmethod
                        def now(cls, tz=None):
                            return moment
                    with mock.patch.object(auto, "datetime", _Clock):
                        auto.process_day(day, cfg, _DummyIndex(), lambda _m: None, moment)
                    return auto.load_state(root, day)

                st1 = run_at(t1)
                st2 = run_at(t2)
                st3 = run_at(t3)
                st4 = run_at(t4)

            self.assertEqual(st1["合成乾稿1000"]["status"], auto.SKIP)
            self.assertEqual(st2["合成乾稿1000"]["updated"], st1["合成乾稿1000"]["updated"])
            self.assertEqual(st2["合成乾稿1000"]["finished"], st1["合成乾稿1000"]["finished"])
            self.assertEqual(st4["合成乾稿1000"]["updated"], st1["合成乾稿1000"]["updated"])
            self.assertEqual(st4["合成乾稿1000"]["finished"], st1["合成乾稿1000"]["finished"])

            # WAIT 內容沒變（10:10:20 → 10:10:40）時 updated 不變
            self.assertEqual(st1["合成等帶1000"]["status"], auto.WAIT)
            self.assertEqual(st2["合成等帶1000"]["updated"], st1["合成等帶1000"]["updated"])
            self.assertEqual(st2["合成等帶1000"]["finished"], st1["合成等帶1000"]["finished"])
            # 滿 2 分鐘（10:12:00）改用 iNEWS 帶長、reason/notes 實質變動時 updated 應更新，下一輪（10:13:00）沒變再維持
            self.assertNotEqual(st3["合成等帶1000"]["reason"], st2["合成等帶1000"]["reason"])
            self.assertEqual(st3["合成等帶1000"]["updated"], "2026-12-24 10:12:00")
            self.assertEqual(st4["合成等帶1000"]["updated"], st3["合成等帶1000"]["updated"])


class P114WatchTests(unittest.TestCase):
    def test_p1_14_crashed_watch_writes_crashed_state_and_resumes_since(self) -> None:
        day = date(2026, 12, 24)
        self.assertEqual(
            watch.watch_since({"state": "crashed", "day": "2026-12-24", "since": "09:50"},
                              datetime(2026, 12, 24, 13, 5), "", day0=day),
            "09:50",
        )
        self.assertEqual(
            watch.watch_since({"state": "stopped", "day": "2026-12-24", "since": "09:50"},
                              datetime(2026, 12, 24, 13, 5), "", day0=day),
            "12:50",
        )
        self.assertEqual(
            watch.watch_since({"state": "crashed", "day": "2026-12-24", "since": "09:50"},
                              datetime(2026, 12, 25, 13, 5), "", day0=date(2026, 12, 25)),
            "12:50",
        )

        # 真跑 watch.watch() 在例外崩潰時應寫 state="crashed"，重啟後接回原 since
        with tempfile.TemporaryDirectory() as td:
            root = Path(td)
            cfg = dict(auto.DEFAULTS, output_root=str(root), watch_from="", watch_until="", poll_seconds=1)
            from news_cut import deliver, proxy

            def run_watch(hh: int, mm: int, crash: bool) -> list[str]:
                now = datetime(2026, 12, 24, hh, mm)

                class _Clock(datetime):
                    @classmethod
                    def now(cls, tz=None):
                        return cls(*now.timetuple()[:6])

                calls = iter([cfg]) if crash else None
                seen_since: list[str] = []

                def load(_r):
                    if crash:
                        c = next(calls, None)
                        if c is None:
                            raise RuntimeError("boom")
                        return dict(c)
                    return dict(cfg)

                with contextlib.ExitStack() as st:
                    for p in (
                        mock.patch.dict(watch.DEFAULTS, output_root=str(root)),
                        mock.patch.object(watch, "datetime", _Clock),
                        mock.patch.object(watch, "load_config", load),
                        mock.patch.object(watch, "Index"),
                        mock.patch.object(watch, "Logger", lambda _r: (lambda _m: None)),
                        mock.patch.object(watch, "day_segments", return_value=[]),
                        mock.patch.object(watch, "maintain_day_post_process"),
                        mock.patch.object(watch.time, "sleep", lambda *_: (root / watch.WATCH_STOP).write_text("")),
                        mock.patch.object(proxy, "Worker"),
                        mock.patch.object(deliver, "Worker"),
                        mock.patch("signal.signal"),
                        mock.patch.object(sources, "day_start", return_value="02:00"),
                        mock.patch.object(auto, "process_day", lambda *_a, since="", **_k: seen_since.append(since) or {}),
                    ):
                        st.enter_context(p)
                    if crash:
                        with self.assertRaises(RuntimeError):
                            watch.watch()
                    else:
                        watch.watch()
                return seen_since

            run_watch(10, 5, crash=True)
            st_after_crash = watch.watch_status(root)
            self.assertEqual(st_after_crash.get("state"), "crashed")
            self.assertEqual(st_after_crash.get("since"), "09:50")

            seen = run_watch(13, 5, crash=False)
            self.assertEqual(seen, ["09:50"])
            self.assertEqual(watch.watch_status(root).get("state"), "stopped")

    def test_p1_14_status_lock_and_close_joins_heartbeat_thread(self) -> None:
        import threading
        with tempfile.TemporaryDirectory() as td:
            root = Path(td)
            entered = threading.Event()
            release = threading.Event()
            orig_write = watch.write_json

            def slow_write(path, obj, indent=1):
                if obj.get("state") == "running" and not entered.is_set() and threading.current_thread().name != "MainThread":
                    entered.set()
                    release.wait(2)
                orig_write(path, obj, indent=indent)

            with (
                mock.patch.object(watch, "WATCH_BEAT_SECONDS", 0.01),
                mock.patch.object(watch, "write_json", side_effect=slow_write),
            ):
                st = watch._Status(root, {"state": "running", "since": "09:50"})
                self.assertTrue(entered.wait(2), "heartbeat thread did not start")
                closer = threading.Thread(target=lambda: st.close(state="stopped", reason="done"))
                closer.start()
                closer.join(timeout=0.05)
                # close() 必須等心跳執行緒結束，不可在心跳寫檔途中提早返回
                self.assertTrue(closer.is_alive(), "close() returned before heartbeat thread finished")
                release.set()
                closer.join(timeout=3)
                self.assertFalse(closer.is_alive(), "close() deadlocked")
                self.assertFalse(st._t.is_alive(), "heartbeat thread not joined by close()")
            final = watch.watch_status(root)
            self.assertEqual(final.get("state"), "stopped")
            self.assertEqual(final.get("reason"), "done")

    def test_p1_14_other_watch_exists_uses_windll_access_denied(self) -> None:
        import os
        if os.name != "nt":
            self.skipTest("Windows only")
        host = os.environ.get("COMPUTERNAME", "")
        # System process (PID 4) returns ERROR_ACCESS_DENIED (5) under standard privileges
        self.assertTrue(watch._other_watch_exists({"host": host, "pid": 4}))
        self.assertFalse(watch._other_watch_exists({"host": host, "pid": 0}))

    def test_deliver_worker_copies_immediately_on_start_and_wake_while_main_busy(self) -> None:
        import threading
        import time
        from news_cut import deliver

        day = date(2026, 12, 29)
        with tempfile.TemporaryDirectory() as td:
            root = Path(td) / "root"
            upload = Path(td) / "upload"
            dest_dir = upload / "1230早播"
            dest_dir.mkdir(parents=True)
            cfg = _base_cfg(root)
            cfg["deliver_root"] = str(upload)
            cfg["poll_seconds"] = 30

            clip1 = root / "1229" / "1800" / "合成一.mp4"
            clip2 = root / "1229" / "1800" / "合成二.mp4"
            clip1.parent.mkdir(parents=True)
            clip1.write_bytes(b"CLIP1")
            clip2.write_bytes(b"CLIP2")

            recs = {
                "合成一1800": auto.Record(
                    slug="合成一1800", written="17:50:00", status=auto.DONE, show="1800",
                    title="合成一", start=18 * 3600, end=18 * 3600 + 60, output=str(clip1),
                ),
                "合成二1800": auto.Record(
                    slug="合成二1800", written="17:52:00", status=auto.DONE, show="1800",
                    title="合成二", start=18 * 3600 + 60, end=18 * 3600 + 120, output=str(clip2),
                ),
            }
            auto.save_state(root, day, recs)
            rev_dir = root / "review" / "20261229"
            rev_dir.mkdir(parents=True)
            (rev_dir / "合成一1800.json").write_text(json.dumps({"slug": "合成一1800", "verdict": "對"}), encoding="utf-8")

            main_wake = threading.Event()
            worker = deliver.Worker(root, day, lambda _r: dict(cfg), lambda _m: None,
                                    main_wake=main_wake, wake_poll_seconds=0.05)
            worker.start()
            try:
                deadline = time.monotonic() + 3.0
                while not (dest_dir / "合成一.mp4").is_file() and time.monotonic() < deadline:
                    time.sleep(0.05)
                self.assertTrue((dest_dir / "合成一.mp4").is_file(), "startup clip was not delivered immediately")

                # 第二則於監看忙碌時按下「對」並寫入 .wake，應不需等 30 秒 poll_seconds 即搬移且喚醒主執行緒
                (rev_dir / "合成二1800.json").write_text(json.dumps({"slug": "合成二1800", "verdict": "對"}), encoding="utf-8")
                wake_flag = root / "delivered" / ".wake"
                wake_flag.parent.mkdir(parents=True, exist_ok=True)
                wake_flag.write_text("1", encoding="utf-8")

                deadline = time.monotonic() + 3.0
                while (not (dest_dir / "合成二.mp4").is_file() or not main_wake.is_set()) and time.monotonic() < deadline:
                    time.sleep(0.05)
                self.assertTrue((dest_dir / "合成二.mp4").is_file(), "woken clip was not delivered promptly")
                self.assertTrue(main_wake.is_set(), "main_wake was not set when consuming .wake")
                self.assertFalse(wake_flag.exists(), ".wake flag should be consumed")
            finally:
                worker.close(timeout=3.0)
            self.assertFalse(worker.is_alive(), "deliver worker should exit cleanly on close()")

    def test_deliver_worker_survives_exception_and_retries_on_wake(self) -> None:
        import time
        from news_cut import deliver

        day = date(2026, 12, 29)
        with tempfile.TemporaryDirectory() as td:
            root = Path(td) / "root"
            upload = Path(td) / "upload"
            dest_dir = upload / "1230早播"
            dest_dir.mkdir(parents=True)
            cfg = _base_cfg(root)
            cfg["deliver_root"] = str(upload)
            cfg["poll_seconds"] = 30

            clip = root / "1229" / "1800" / "重試稿.mp4"
            clip.parent.mkdir(parents=True)
            clip.write_bytes(b"RETRY")
            auto.save_state(root, day, {
                "重試稿1800": auto.Record(
                    slug="重試稿1800", written="18:00:00", status=auto.DONE, show="1800",
                    title="重試稿", start=18 * 3600, end=18 * 3600 + 60, output=str(clip),
                ),
            })
            rev_dir = root / "review" / "20261229"
            rev_dir.mkdir(parents=True)
            (rev_dir / "重試稿1800.json").write_text(json.dumps({"slug": "重試稿1800", "verdict": "對"}), encoding="utf-8")

            calls = 0
            logs: list[str] = []

            def flaky_load(_r):
                nonlocal calls
                calls += 1
                if calls == 1:
                    raise RuntimeError("transient config failure")
                return dict(cfg)

            worker = deliver.Worker(root, day, flaky_load, logs.append, wake_poll_seconds=0.05)
            worker.start()
            try:
                deadline = time.monotonic() + 3.0
                while not logs and time.monotonic() < deadline:
                    time.sleep(0.05)
                self.assertTrue(any("複製到上傳資料夾失敗" in m and "transient config failure" in m for m in logs))
                self.assertTrue(worker.is_alive())

                worker.notify()
                deadline = time.monotonic() + 3.0
                while not (dest_dir / "重試稿.mp4").is_file() and time.monotonic() < deadline:
                    time.sleep(0.05)
                self.assertTrue((dest_dir / "重試稿.mp4").is_file())
            finally:
                worker.close(timeout=3.0)

    def test_deliver_run_respects_stop_event_between_jobs(self) -> None:
        import threading
        from news_cut import deliver

        day = date(2026, 12, 29)
        with tempfile.TemporaryDirectory() as td:
            root = Path(td) / "root"
            upload = Path(td) / "upload"
            dest_dir = upload / "1230早播"
            dest_dir.mkdir(parents=True)
            src1 = root / "1229" / "1800" / "甲.mp4"
            src2 = root / "1229" / "1800" / "乙.mp4"
            src1.parent.mkdir(parents=True)
            src1.write_bytes(b"AAA")
            src2.write_bytes(b"BBB")
            recs = {
                "甲1800": {"status": auto.DONE, "output": str(src1), "start": 18 * 3600},
                "乙1800": {"status": auto.DONE, "output": str(src2), "start": 18 * 3600 + 60},
            }
            reviews = {
                "甲1800": {"verdict": "對"},
                "乙1800": {"verdict": "對"},
            }
            stop_ev = threading.Event()
            orig_copy = deliver._copy_with_progress

            def copy_then_stop(*args, **kwargs):
                res = orig_copy(*args, **kwargs)
                stop_ev.set()
                return res

            with mock.patch.object(deliver, "_copy_with_progress", side_effect=copy_then_stop):
                copied = deliver.run(root, day, recs, reviews, str(upload), lambda _m: None, stop_event=stop_ev)

            self.assertEqual(copied, 1)
            self.assertTrue((dest_dir / "甲.mp4").is_file())
            self.assertFalse((dest_dir / "乙.mp4").is_file())
            self.assertFalse((root / "delivered" / "active.json").exists())

    def test_deliver_worker_delivers_prev_day_and_handles_day_rollover(self) -> None:
        from news_cut import deliver

        d_prev = date(2026, 12, 28)
        d_next = date(2026, 12, 29)
        d_day3 = date(2026, 12, 30)
        with tempfile.TemporaryDirectory() as td:
            root = Path(td) / "root"
            upload = Path(td) / "upload"
            (upload / "1229早播").mkdir(parents=True)
            (upload / "1231早播").mkdir(parents=True)
            cfg = _base_cfg(root)
            cfg["deliver_root"] = str(upload)

            clip_prev = root / "1228" / "2400" / "跨夜甲.mp4"
            clip_prev.parent.mkdir(parents=True)
            clip_prev.write_bytes(b"PREV")
            auto.save_state(root, d_prev, {
                "跨夜甲2400": auto.Record(
                    slug="跨夜甲2400", written="24:10:00", status=auto.DONE, show="2400",
                    title="跨夜甲", start=24 * 3600 + 600, end=24 * 3600 + 660, output=str(clip_prev),
                ),
            })
            rev_prev = root / "review" / "20261228"
            rev_prev.mkdir(parents=True)
            (rev_prev / "跨夜甲2400.json").write_text(json.dumps({"slug": "跨夜甲2400", "verdict": "對"}), encoding="utf-8")

            clip_day3 = root / "1230" / "1800" / "換日乙.mp4"
            clip_day3.parent.mkdir(parents=True)
            clip_day3.write_bytes(b"DAY3")
            auto.save_state(root, d_day3, {
                "換日乙1800": auto.Record(
                    slug="換日乙1800", written="18:00:00", status=auto.DONE, show="1800",
                    title="換日乙", start=18 * 3600, end=18 * 3600 + 60, output=str(clip_day3),
                ),
            })
            rev_day3 = root / "review" / "20261230"
            rev_day3.mkdir(parents=True)
            (rev_day3 / "換日乙1800.json").write_text(json.dumps({"slug": "換日乙1800", "verdict": "對"}), encoding="utf-8")

            worker = deliver.Worker(root, d_next, lambda _r: dict(cfg), lambda _m: None)
            worker.step()
            self.assertTrue((upload / "1229早播" / "跨夜甲.mp4").is_file())
            self.assertFalse((upload / "1231早播" / "換日乙.mp4").is_file())

            worker.day0 = d_day3
            worker.step()
            self.assertTrue((upload / "1231早播" / "換日乙.mp4").is_file())


if __name__ == "__main__":
    unittest.main()
