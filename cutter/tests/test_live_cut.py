"""Unit tests for fast LIVE / weather cut-point detection and 2B-to-LIVE fallback."""
from __future__ import annotations

import sys
import tempfile
import unittest
from datetime import date, datetime
from pathlib import Path
from unittest import mock

sys.path.insert(0, str(Path(__file__).resolve().parents[1]))

from news_cut import auto, cutting, sources
from news_cut.index import Row
from news_cut.recording import Segment
from news_cut.rundown import RundownStory


def _row(t: float, bar: str = "", *, has_bar: bool = True, dual: bool = False, credit: str = "") -> Row:
    return Row(t=t, bar=bar if has_bar else "", bar2="" if has_bar else bar,
               blue_tag=False, left_tag=False, has_bar=has_bar, dual=dual, credit=credit)


class _DummyIndex:
    def ensure(self, _segs) -> None:
        return None

    def rows_between(self, _segs, _a, _b):
        return []


def _run_process(slug: str, style: str, *, tape_seconds: int = 0, now_min_after: int = 3):
    day = date(2026, 12, 18)
    written = datetime(2026, 12, 18, 10, 30, 0)
    now = datetime(2026, 12, 18, 10, 30 + now_min_after, 0)
    story = RundownStory(
        slug=slug,
        show="1000",
        style=style,
        tape_seconds=tape_seconds,
        bars=["合成測試標題條文字一二三四五"],
        tops=[],
    )
    ev = sources.WriteEvent(when=written, slug=slug, manual=False, aired=written)
    segs = [Segment(Path("dummy1.mp4"), 10 * 3600 + 20 * 60),
            Segment(Path("dummy2.mp4"), 10 * 3600 + 30 * 60),
            Segment(Path("dummy3.mp4"), 10 * 3600 + 40 * 60),
            Segment(Path("dummy4.mp4"), 10 * 3600 + 50 * 60)]
    called = {"sot": 0, "live": 0}

    def fake_sot(rec, *_a, **_kw):
        called["sot"] += 1
        rec.start, rec.end = 37800.0, 37920.0
        rec.start_clock, rec.end_clock = "10:30:00.000", "10:32:00.000"

    def fake_live(rec, *_a, **_kw):
        called["live"] += 1
        rec.start, rec.end = 37800.0, 37980.0
        rec.start_clock, rec.end_clock = "10:30:00.000", "10:33:00.000"

    with tempfile.TemporaryDirectory() as td:
        cfg = dict(auto.DEFAULTS, output_root=td, render=False, head_clean=False, start_trim_frames=0, tail_check=False)
        with (
            mock.patch.object(sources, "write_events", side_effect=lambda d: [ev] if d == day else []),
            mock.patch.object(sources, "extra_writes", return_value=[]),
            mock.patch.object(sources, "renewed", return_value=set()),
            mock.patch.object(sources, "load_tapes", return_value={}),
            mock.patch.object(sources, "aired", return_value={}),
            mock.patch.object(sources, "prelisted", return_value=set()),
            mock.patch.object(sources, "stories", return_value={}),
            mock.patch.object(sources, "blocked_by_note", return_value={}),
            mock.patch.object(sources, "sections", return_value=[(datetime(2026, 12, 18, 9, 50, 0), "1000")]),
            mock.patch.object(sources, "refresh_signals", return_value={}),
            mock.patch.object(auto, "load_rundowns", return_value={day: {"1000": [story]}}),
            mock.patch.object(auto, "load_tops", return_value={}),
            mock.patch.object(auto, "day_segments", return_value=segs),
            mock.patch.object(auto, "recording_ready", return_value=True),
            mock.patch.object(auto, "cut_points", side_effect=fake_sot),
            mock.patch.object(auto, "cut_live", side_effect=fake_live),
        ):
            recs = auto.process_day(day, cfg, _DummyIndex(), lambda _m: None, now)
    return recs[slug], called


class LiveCutTests(unittest.TestCase):
    def test_early_unconfirmed_returns_before_invoking_transitions(self) -> None:
        bar = "合成直播測試標題內容完整版"
        rows = [_row(1000.0 + i * 3.0, bar) for i in range(15)] + [_row(1050.0, "", has_bar=False)]
        rec = auto.Record(slug="合成直播1000", written="10:00:00")
        texts = cutting.Texts([bar], [])
        cfg = dict(auto.DEFAULTS)
        with mock.patch.object(cutting, "_transitions") as m_trans:
            cutting.cut_live(rec, rows, [], texts, [], 900.0, 1100.0, {}, cfg, early=True)
        m_trans.assert_not_called()
        self.assertIsNone(rec.start)
        self.assertEqual(rec.reason, "")

    def test_early_confirms_on_sustained_commercial_silence(self) -> None:
        bar = "合成戰情連線標題內容完整版"
        # Story bar 1000..1180, then commercials (empty bar) until 1260 (>= chain_gap 60s after 1180).
        rows = (
            [_row(1000.0 + i * 6.0, bar, has_bar=False) for i in range(31)]
            + [_row(1186.0 + i * 6.0, "", has_bar=False) for i in range(13)]
        )
        rec = auto.Record(slug="合成戰情1000", written="10:00:00")
        texts = cutting.Texts([bar], [])
        cfg = dict(auto.DEFAULTS)
        with mock.patch.object(cutting, "_transitions", side_effect=[[(998.0, 998.2, 30.0)], [(1010.0, 1010.2, 30.0)], [(1181.0, 1181.2, 30.0)]]):
            cutting.cut_live(rec, rows, [], texts, [], 900.0, 1100.0, {}, cfg, early=True)
        self.assertIsNotNone(rec.start)
        self.assertAlmostEqual(rec.start, 1010.2 + 1 / 29.97, places=2)
        self.assertAlmostEqual(rec.end, 1181.0, places=2)

    def test_dual_box_found_beyond_40s_and_smooth_exit_without_hard_cut(self) -> None:
        bar = "合成氣象預報標題內容完整版"
        other = "這是完全不同的上一則新聞標題內容"
        next_bar = "這是完全不同的下一則新聞標題內容"
        rows = [
            _row(930.0, other),
            _row(950.0, "", has_bar=True, dual=True),   # 45s before first bar (995.0), after previous story
            _row(951.5, "", has_bar=True, dual=True),
            _row(953.0, "", has_bar=True, dual=False),  # smooth exit from dual-box
            *[_row(995.0 + i * 6.0, bar, has_bar=False) for i in range(25)],
            _row(1145.0, next_bar, has_bar=False),
            _row(1170.0, next_bar, has_bar=False),
        ]
        rec = auto.Record(slug="合成氣象0800", written="08:00:00")
        texts = cutting.Texts([bar], [])
        cfg = dict(auto.DEFAULTS)
        # No hard transition detected around dual-box exit -> falls back to first non-dual row (953.0).
        with mock.patch.object(cutting, "_transitions", side_effect=[[], [], [(1142.0, 1142.2, 30.0)]]):
            cutting.cut_live(rec, rows, [], texts, [], 900.0, 1050.0, {}, cfg, early=True)
        self.assertIsNotNone(rec.start)
        self.assertAlmostEqual(rec.start, 953.0, places=2)
        self.assertAlmostEqual(rec.end, 1142.0, places=2)
        self.assertTrue(any("平滑切換" in n for n in rec.notes))

    def test_dual_box_does_not_cross_previous_story_bar(self) -> None:
        bar = "合成氣象預報標題內容完整版"
        other = "這是完全不同的上一則新聞標題內容"
        next_bar = "這是完全不同的下一則新聞標題內容"
        rows = [
            _row(950.0, "", dual=True),                 # belongs to previous story
            _row(965.0, other),                         # previous story bar separates it from ours
            *[_row(1000.0 + i * 6.0, bar) for i in range(20)],
            _row(1120.0, next_bar),
            _row(1145.0, next_bar),
        ]
        rec = auto.Record(slug="合成氣象0900", written="09:00:00")
        texts = cutting.Texts([bar], [])
        cfg = dict(auto.DEFAULTS)
        with mock.patch.object(cutting, "_transitions", side_effect=[[], [], []]):
            cutting.cut_live(rec, rows, [], texts, [], 900.0, 1050.0, {}, cfg, early=True)
        self.assertIsNotNone(rec.start)
        # Should NOT jump back to 950.0; falls back cleanly to title-bar start 1000.0.
        self.assertAlmostEqual(rec.start, 1000.0, places=2)
        self.assertTrue(any("改從標題條起點開始" in n for n in rec.notes))

    def test_weather_direct_live_style_without_2b_cuts_as_live_even_with_inews_length(self) -> None:
        rec, called = _run_process("合成氣象署1530", "直進", tape_seconds=120, now_min_after=0)
        self.assertEqual(rec.status, auto.CUTTABLE)
        self.assertEqual(called, {"sot": 0, "live": 1})

    def test_weather_blank_style_without_2b_cuts_as_live_even_with_inews_length(self) -> None:
        rec, called = _run_process("合成氣象署1530", "", tape_seconds=120, now_min_after=2)
        self.assertEqual(rec.status, auto.CUTTABLE)
        self.assertEqual(called, {"sot": 0, "live": 1})
        self.assertTrue(any("改照 LIVE 標題條剪" in n for n in rec.notes))

    def test_sl_without_2b_and_without_length_falls_back_to_live_after_grace(self) -> None:
        rec, called = _run_process("合成連線1000", "SL", tape_seconds=0, now_min_after=2)
        self.assertEqual(rec.status, auto.CUTTABLE)
        self.assertEqual(called, {"sot": 0, "live": 1})
        self.assertTrue(any("無 2B 且無 iNEWS 帶長" in n for n in rec.notes))

    def test_sot_without_2b_still_waits_during_2min_scan_grace(self) -> None:
        rec, called = _run_process("合成新聞1000", "SOT", tape_seconds=90, now_min_after=1)
        self.assertEqual(rec.status, auto.WAIT)
        self.assertEqual(called, {"sot": 0, "live": 0})


if __name__ == "__main__":
    unittest.main()
