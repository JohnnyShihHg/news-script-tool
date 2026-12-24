"""Unit tests for always_cut_terms (e.g. 氣象 slug cut regardless of style)."""
from __future__ import annotations

import sys
import tempfile
import unittest
from datetime import date, datetime
from pathlib import Path
from unittest import mock

sys.path.insert(0, str(Path(__file__).resolve().parents[1]))

from news_cut import auto, sources
from news_cut.recording import Segment
from news_cut.rundown import RundownStory


class _DummyIndex:
    def ensure(self, _segs) -> None:
        return None

    def rows_between(self, _segs, _a, _b):
        return []


def _run_one(
    slug: str,
    style: str,
    *,
    tape: sources.Tape | None = None,
    tape_seconds: int = 0,
    now_min_after: int = 10,
):
    day = date(2026, 12, 17)
    written = datetime(2026, 12, 17, 18, 47, 19)
    now = datetime(2026, 12, 17, 18, 47 + now_min_after, 19)
    story = RundownStory(
        slug=slug,
        show="1800",
        style=style,
        tape_seconds=tape_seconds,
        bars=["今季風全台濕涼！ 周末「強冷空氣」襲 有感降溫"],
        tops=[],
    )
    ev = sources.WriteEvent(when=written, slug=slug, manual=False, aired=written)
    tapes = {slug: [tape]} if tape is not None else {}
    segs = [Segment(Path("dummy.mp4"), 18 * 3600 + 30 * 60), Segment(Path("dummy2.mp4"), 18 * 3600 + 40 * 60),
            Segment(Path("dummy3.mp4"), 18 * 3600 + 50 * 60), Segment(Path("dummy4.mp4"), 19 * 3600)]
    called = {"sot": 0, "live": 0, "bs": 0}

    def fake_cut_points(rec, *_a, **_kw):
        called["sot"] += 1
        rec.start, rec.end = 67518.3, 67648.0
        rec.start_clock, rec.end_clock = "18:45:18.300", "18:47:28.000"

    def fake_cut_live(rec, *_a, **_kw):
        called["live"] += 1
        rec.start, rec.end = 67518.3, 67648.0
        rec.start_clock, rec.end_clock = "18:45:18.300", "18:47:28.000"

    def fake_cut_bs(rec, *_a, **_kw):
        called["bs"] += 1
        rec.start, rec.end = 67518.3, 67580.0
        rec.start_clock, rec.end_clock = "18:45:18.300", "18:46:20.000"

    with tempfile.TemporaryDirectory() as td:
        cfg = dict(auto.DEFAULTS, output_root=td, render=False, head_clean=False, start_trim_frames=0, tail_check=False)
        with (
            mock.patch.object(sources, "write_events", side_effect=lambda d: [ev] if d == day else []),
            mock.patch.object(sources, "extra_writes", return_value=[]),
            mock.patch.object(sources, "renewed", return_value=set()),
            mock.patch.object(sources, "load_tapes", return_value=tapes),
            mock.patch.object(sources, "aired", return_value={}),
            mock.patch.object(sources, "prelisted", return_value=set()),
            mock.patch.object(sources, "stories", return_value={}),
            mock.patch.object(sources, "blocked_by_note", return_value={}),
            mock.patch.object(sources, "sections", return_value=[(datetime(2026, 12, 17, 17, 50, 0), "1800")]),
            mock.patch.object(sources, "refresh_signals", return_value={}),
            mock.patch.object(auto, "load_rundowns", return_value={day: {"1800": [story]}}),
            mock.patch.object(auto, "load_tops", return_value={}),
            mock.patch.object(auto, "day_segments", return_value=segs),
            mock.patch.object(auto, "recording_ready", return_value=True),
            mock.patch.object(auto, "cut_points", side_effect=fake_cut_points),
            mock.patch.object(auto, "cut_live", side_effect=fake_cut_live),
            mock.patch.object(auto, "cut_bs", side_effect=fake_cut_bs),
        ):
            recs = auto.process_day(day, cfg, _DummyIndex(), lambda _m: None, now)
    return recs[slug], called


class WeatherAlwaysCutTests(unittest.TestCase):
    def test_weather_prerecorded_with_2b_tape_cuts_via_sot(self) -> None:
        tape = sources.Tape("20261217\\氣象主播-合成甲-二分.mxf", 134.4, datetime(2026, 12, 17, 17, 30, 28))
        rec, called = _run_one("氣象主播-合成甲-二分", "預錄", tape=tape)
        self.assertEqual(rec.status, auto.CUTTABLE)
        self.assertEqual(called, {"sot": 1, "live": 0, "bs": 0})
        self.assertEqual(rec.tape_seconds, 134.4)
        self.assertTrue(any("含「氣象」" in n for n in rec.notes))

    def test_weather_blank_style_without_2b_falls_back_to_live_after_grace(self) -> None:
        rec, called = _run_one("氣象主播-合成乙-二分", "", tape=None, tape_seconds=0, now_min_after=6)
        self.assertEqual(rec.status, auto.CUTTABLE)
        self.assertEqual(called, {"sot": 0, "live": 1, "bs": 0})
        self.assertTrue(any("改照 LIVE 標題條剪" in n for n in rec.notes))

    def test_weather_bs_blank_style_cuts_via_bs(self) -> None:
        rec, called = _run_one("氣象BS", "", tape=None, tape_seconds=0)
        self.assertEqual(rec.status, auto.CUTTABLE)
        self.assertEqual(called, {"sot": 0, "live": 0, "bs": 1})

    def test_non_weather_prerecorded_still_skipped(self) -> None:
        tape = sources.Tape("20261217\\一般預錄.mxf", 90.0, datetime(2026, 12, 17, 17, 30, 0))
        rec, called = _run_one("一般預錄稿1800", "預錄", tape=tape)
        self.assertEqual(rec.status, auto.SKIP)
        self.assertIn("預錄", rec.reason)
        self.assertEqual(called, {"sot": 0, "live": 0, "bs": 0})


if __name__ == "__main__":
    unittest.main()
