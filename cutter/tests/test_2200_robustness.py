"""Regression tests for the 22:00 late-night cutting failures (2026-12-20):
1. Multi-day 2B tape lookback (older re-aired tapes from 2-14 days ago) with per-file mtime/size cache.
2. Blank line between `[BAR_大]` and `T2` in rundown card parsing + `rec.title` fallback when `bars` is empty.
3. `Row.text` returning `bar2` when `has_bar=True` and `bar=""`, plus `bar_chains` / `row_score` parity.
"""
from __future__ import annotations

import sys
import tempfile
import unittest
from contextlib import ExitStack
from datetime import date, datetime
from pathlib import Path
from unittest import mock

CUTTER_DIR = Path(__file__).resolve().parents[1]
if str(CUTTER_DIR) not in sys.path:
    sys.path.insert(0, str(CUTTER_DIR))

from news_cut import auto, cutting, sources  # noqa: E402
from news_cut.index import Row  # noqa: E402
from news_cut.recording import Segment  # noqa: E402
from news_cut.rundown import RundownStory, parse_script  # noqa: E402


def _tape_line(rel: str, slug: str, sec: float, mod: str) -> str:
    return f"{rel}\tid\t12:00:00\t{slug}\t{sec:.2f}\t{sec - 5:.2f}\t00:01:30.00\t{mod}\t{mod}\t1000"


class LateNightCuttingRobustnessTests(unittest.TestCase):
    def test_load_tapes_looks_back_multi_day_caches_unchanged_and_picks_newest(self) -> None:
        with tempfile.TemporaryDirectory() as tmp:
            tdir = Path(tmp)
            (tdir / "20261214.txt").write_text(
                _tape_line("20261214\\old_a.mxf", "合成舊帶甲1200", 110.91, "2026-12-14 14:00:07") + "\n",
                encoding="utf-8",
            )
            (tdir / "20261218.txt").write_text(
                _tape_line("20261218\\old_b.mxf", "合成舊帶乙1800", 95.50, "2026-12-18 18:21:41") + "\n"
                + _tape_line("20261218\\older_c.mxf", "合成翻新丙1800", 80.00, "2026-12-18 18:00:00") + "\n",
                encoding="utf-8",
            )
            (tdir / "20261220.txt").write_text(
                _tape_line("20261220\\new_c.mxf", "合成翻新丙1800", 88.00, "2026-12-20 17:30:00") + "\n",
                encoding="utf-8",
            )
            day = date(2026, 12, 20)
            days = [day + auto.timedelta(days=o) for o in range(-sources.TAPE_LOOKBACK_DAYS, 2)]
            with mock.patch.dict(sources._tape_file_cache, {}, clear=True):
                with mock.patch.object(sources, "_parse_tape_file", wraps=sources._parse_tape_file) as spy:
                    tapes1 = sources.load_tapes(days, tdir)
                    self.assertEqual(spy.call_count, 3)
                    # Second round with unchanged files hits cache (0 re-parses).
                    tapes2 = sources.load_tapes(days, tdir)
                    self.assertEqual(spy.call_count, 3)
            aired = datetime(2026, 12, 20, 22, 26, 0)
            self.assertEqual(sources.tape_for(tapes1, "合成舊帶甲1200", aired).file, "20261214\\old_a.mxf")
            self.assertEqual(sources.tape_for(tapes1, "合成舊帶乙1800", aired).file, "20261218\\old_b.mxf")
            # Newer remake wins over older tape for the same slug.
            self.assertEqual(sources.tape_for(tapes2, "合成翻新丙1800", aired).file, "20261220\\new_c.mxf")

    def test_parse_script_allows_blank_line_between_bar_cue_and_t2_without_bleeding(self) -> None:
        info = parse_script(["[<", "[BAR_大]", "", "T2合成餐飲版圖擴張 立足台灣", "", "T2不應收入", ">]"])
        self.assertEqual(info["bars"], ["合成餐飲版圖擴張 立足台灣"])

        bleed = parse_script(["[<", "[BAR_大]", "", "[SUPER右]", "T2不是標題", ">]"])
        self.assertEqual(bleed["bars"], [])

    def test_row_text_and_bar_chains_use_bar2_when_has_bar_is_true_but_bar_is_empty(self) -> None:
        title = "台匠人跨海追漆結合文創激盪新意"
        rows = [
            Row(t=81628.0 + i * 1.5, bar="", blue_tag=False, left_tag=False, has_bar=True, dual=False,
                bar2=f"」○∕{title}", top="")
            for i in range(10)
        ]
        self.assertEqual(rows[0].text, f"」○∕{title}")
        texts = cutting.Texts([title], [])
        cfg = dict(auto.DEFAULTS)
        chains = cutting.bar_chains(rows, texts, [], cfg)
        self.assertEqual(len(chains), 1)
        self.assertEqual(len(chains[0]), 10)

        rec = auto.Record("合成漆藝1600", "22:39:41")
        picked = cutting._pick_bar_chain(rec, rows, texts, [], 81200.0, 81700.0, cfg)
        self.assertIsNotNone(picked)
        self.assertEqual(len(picked), 10)

    def test_pick_bar_chain_does_not_misreport_conflict_when_chain_is_just_short(self) -> None:
        title = "合成短標題測試新聞內容"
        rows = [
            Row(t=81630.0, bar="", blue_tag=False, left_tag=False, has_bar=True, dual=False, bar2=title, top=""),
            Row(t=81631.5, bar="", blue_tag=False, left_tag=False, has_bar=True, dual=False, bar2=title, top=""),
        ]
        rec = auto.Record("合成短鏈1600", "22:39:41")
        picked = cutting._pick_bar_chain(rec, rows, cutting.Texts([title], []), [], 81200.0, 81700.0, dict(auto.DEFAULTS))
        self.assertIsNone(picked)
        self.assertIn("出現太短或不在搜尋時間窗內", rec.reason)
        self.assertNotIn("太像", rec.reason)

    def test_process_day_falls_back_to_rec_title_when_rundown_bars_empty(self) -> None:
        day = date(2026, 12, 20)
        now = datetime(2026, 12, 20, 22, 45, 0)
        with tempfile.TemporaryDirectory() as tmp:
            root = Path(tmp)
            cfg = dict(auto.DEFAULTS, output_root=str(root), render=False, tape_dir="")
            events = [
                sources.WriteEvent(datetime(2026, 12, 20, 22, 32, 4), "合成專題無字卡", False, show="2200"),
            ]
            rundowns = {
                day: {
                    "2200": [
                        RundownStory("合成專題無字卡", "SOT", 120, [], show="2200"),
                    ]
                }
            }
            seg = Segment(path=root / "seg.mp4", start=22 * 3600)
            captured_bars: list[list[str]] = []

            def fake_cut_points(rec, _rows, _segs, texts, *_args, **_kwargs):
                captured_bars.append(list(texts.bars))
                rec.start, rec.end = 81113.0, 81233.0
                rec.start_clock, rec.end_clock = "22:31:53.000", "22:33:53.000"
                rec.status, rec.check = auto.CUTTABLE, "對上"

            with ExitStack() as stack:
                stack.enter_context(mock.patch.object(sources, "write_events", side_effect=lambda d: events if d == day else []))
                stack.enter_context(mock.patch.object(sources, "extra_writes", return_value=[]))
                stack.enter_context(mock.patch.object(sources, "renewed", return_value=set()))
                stack.enter_context(mock.patch.object(sources, "load_tapes", return_value={}))
                stack.enter_context(mock.patch.object(sources, "prelisted", return_value=set()))
                stack.enter_context(mock.patch.object(sources, "stories", return_value={"合成專題無字卡": ("", "最新》合成餐飲版圖擴張")}))
                stack.enter_context(mock.patch.object(sources, "story_video_ids", return_value={}))
                stack.enter_context(mock.patch.object(sources, "read_tool_config", return_value={}))
                stack.enter_context(mock.patch.object(sources, "load_collab_titles", return_value=[]))
                stack.enter_context(mock.patch.object(sources, "blocked_by_note", return_value={}))
                stack.enter_context(mock.patch.object(sources, "sections", return_value=[(datetime(2026, 12, 20, 21, 55, 0), "2200")]))
                stack.enter_context(mock.patch.object(sources, "refresh_signals", return_value={}))
                stack.enter_context(mock.patch.object(sources, "aired", return_value={}))
                stack.enter_context(mock.patch.object(auto, "load_rundowns", return_value=rundowns))
                stack.enter_context(mock.patch.object(auto, "load_tops", return_value={}))
                stack.enter_context(mock.patch.object(auto, "day_segments", return_value=[seg]))
                stack.enter_context(mock.patch.object(auto, "recording_ready", return_value=True))
                stack.enter_context(mock.patch.object(auto, "cut_points", side_effect=fake_cut_points))
                stack.enter_context(mock.patch.object(auto, "skip_dissolve_head"))
                fake_idx = mock.MagicMock()
                fake_idx.rows.return_value = []
                recs = auto.process_day(day, cfg, fake_idx, lambda _m: None, now)

            self.assertEqual(recs["合成專題無字卡"].status, auto.CUTTABLE)
            self.assertEqual(captured_bars, [["合成餐飲版圖擴張"]])
            self.assertTrue(any("改用文稿標題比對畫面" in n for n in recs["合成專題無字卡"].notes))


if __name__ == "__main__":
    unittest.main()
