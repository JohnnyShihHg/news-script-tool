"""Unit tests for Milestone A cutting fixes (P0-1, P0-2, P0-3, P3-4 head_bar_places)."""
from __future__ import annotations

import sys
import unittest
from datetime import datetime
from pathlib import Path
from unittest import mock

sys.path.insert(0, str(Path(__file__).resolve().parents[1]))

from news_cut import auto, cutting, headmatch, sources
from news_cut.cut_config import DEFAULTS, Record
from news_cut.index import Row


def _row(
    t: float,
    bar: str = "",
    *,
    bar2: str = "",
    blue_tag: bool = False,
    left_tag: bool = False,
    has_bar: bool = True,
    dual: bool = False,
    credit: str = "",
    top: str = "",
) -> Row:
    return Row(
        t=t,
        bar=bar,
        bar2=bar2,
        blue_tag=blue_tag,
        left_tag=left_tag,
        has_bar=has_bar,
        dual=dual,
        credit=credit,
        top=top,
    )


class P0CuttingTests(unittest.TestCase):
    # ── P0-1: No-2B iNEWS tape length fallback uses pic_end when cut to studio/other ──

    def test_p0_1_no_2b_shortens_to_pic_end_on_blank_studio_or_other(self) -> None:
        bar = "合成測試主標題內容文字一二三"
        other_bar = "合成另一則新聞標題文字內容一二三"
        texts = cutting.Texts(bars=[bar], tops=[])
        cfg = dict(DEFAULTS, end_from="tape", tail_seconds=[5.0], rise_check=False, edge_change_min=0.0)

        for label, after_row in (
            ("blank_studio", _row(1054.8, "", has_bar=False, blue_tag=False, credit="")),
            ("other_story", _row(1054.8, other_bar, has_bar=True, blue_tag=False, credit="")),
        ):
            with self.subTest(case=label):
                rows = [
                    _row(1002.0, bar, has_bar=True, blue_tag=True),
                    _row(1010.0, bar, has_bar=True, blue_tag=True),
                    _row(1053.5, bar, has_bar=True, blue_tag=True),
                    after_row,
                ]
                rec = Record(slug="合成無帶測試1000", written="10:00:00", tape_file="", tape_seconds=60.0)
                # start = 1000.0 (999.8 + 0.2), pic_end = 1054.2 (1054.3 - 0.1, within end_agree=1.0 of tape_end=1055.0)
                runs = [(999.8, 999.8, True), (1054.3, 1054.3, True)]
                with (
                    mock.patch.object(cutting, "_changes", return_value=[]),
                    mock.patch.object(cutting, "change_runs", return_value=runs),
                    mock.patch.object(cutting, "scene_peaks", return_value=[]),
                ):
                    cutting.cut_points(rec, rows, [], texts, [], 990.0, 1070.0, {}, cfg, tape=None)
                self.assertEqual(rec.tape_file, "")
                self.assertAlmostEqual(rec.start, 1000.0, places=2)
                self.assertAlmostEqual(rec.end, 1054.2, places=2)
                self.assertTrue(any("結尾改採畫面切換點" in n for n in rec.notes))

    def test_p0_1_no_2b_keeps_tape_end_when_still_mine_after_pic_end(self) -> None:
        bar = "合成測試主標題內容文字一二三"
        texts = cutting.Texts(bars=[bar], tops=[])
        cfg = dict(DEFAULTS, end_from="tape", tail_seconds=[5.0], rise_check=False, edge_change_min=0.0)

        for label, after_row in (
            ("blue_tag_active", _row(1054.7, "", has_bar=False, blue_tag=True, credit="")),
            ("signoff_credit", _row(1054.7, "", has_bar=False, blue_tag=False, credit="綜合報導")),
        ):
            with self.subTest(case=label):
                rows = [
                    _row(1002.0, bar, has_bar=True, blue_tag=True),
                    _row(1010.0, bar, has_bar=True, blue_tag=True),
                    _row(1053.5, bar, has_bar=True, blue_tag=True),
                    after_row,
                    _row(1056.0, "", has_bar=False, blue_tag=False, credit=""),
                ]
                rec = Record(slug="合成防誤傷1000", written="10:00:00", tape_file="", tape_seconds=60.0)
                runs = [(999.8, 999.8, True), (1054.3, 1054.3, True)]
                with (
                    mock.patch.object(cutting, "_changes", return_value=[]),
                    mock.patch.object(cutting, "change_runs", return_value=runs),
                    mock.patch.object(cutting, "scene_peaks", return_value=[]),
                ):
                    cutting.cut_points(rec, rows, [], texts, [], 990.0, 1070.0, {}, cfg, tape=None)
                self.assertAlmostEqual(rec.start, 1000.0, places=2)
                self.assertAlmostEqual(rec.end, 1055.0, places=2)
                self.assertFalse(any("結尾改採畫面切換點" in n for n in rec.notes))

    # ── P0-2: LIVE/4G continuation by same reporter credit ──

    def test_p0_2_live_extends_across_second_bar_with_same_reporter_credit(self) -> None:
        bar1 = "合成現場連線第一段標題內容文字"
        bar2 = "合成臨時第二段不在清單的長標題條內容"
        later_other = "合成下一則完全無關的新聞標題條內容"
        texts = cutting.Texts(bars=[bar1], tops=[])
        cfg = dict(DEFAULTS, live_start="story")

        # Compatibility check: 3-arg _other_row still treats bar2 as other story.
        self.assertTrue(cutting._other_row(_row(1031.5, bar2, credit="記者:合成甲/台北"), texts, cfg))

        rows = [
            _row(1000.0, bar1, has_bar=True, credit="記者:合成甲/台北"),
            _row(1015.0, bar1, has_bar=True, credit="記者:合成甲/台北"),
            _row(1030.0, bar1, has_bar=True, credit="記者:合成甲/台北"),
            # Second bar not in rundown, same reporter credit (slight OCR truncation >= 0.55)
            _row(1031.5, bar2, has_bar=True, credit="記者:合成甲/台北"),
            _row(1033.0, bar2, has_bar=True, credit="記者:合成甲/台"),
            # Studio return (blank bar) at 1034.5, then a later story with the same reporter credit should NOT latch
            _row(1034.5, "", has_bar=False, blue_tag=False, credit=""),
            _row(1038.0, later_other, has_bar=True, credit="記者:合成甲/台北"),
        ]
        rec = Record(slug="合成連線測試1000", written="10:00:00")
        trans_calls: list[tuple[float, float]] = []

        def fake_trans(_segs, lo, hi, _work, _cfg, **_kwargs):
            trans_calls.append((lo, hi))
            if len(trans_calls) == 1:
                return [(999.8, 999.9, 30.0)]
            return [(1034.1, 1034.2, 32.0)]

        with mock.patch.object(cutting, "_transitions", side_effect=fake_trans):
            cutting.cut_live(rec, rows, [], texts, [], 990.0, 1050.0, {}, cfg, early=False)

        self.assertIsNotNone(rec.start)
        self.assertAlmostEqual(rec.end, 1034.1, places=2)
        self.assertEqual(len(trans_calls), 2)
        self.assertAlmostEqual(trans_calls[1][0], 1033.0 - 1.6, places=2)
        self.assertAlmostEqual(trans_calls[1][1], 1034.5 + 0.1, places=2)
        self.assertTrue(any("連線記者署名延續至" in n for n in rec.notes))

    def test_p0_2_live_breaks_on_other_story_without_credit_and_ignores_later_same_credit(self) -> None:
        bar1 = "合成現場連線第一段標題內容文字"
        other_no_cred = "合成另一則新聞不同記者無署名標題"
        later_same_cred = "合成更後面又出現相同記者之別則標題"
        texts = cutting.Texts(bars=[bar1], tops=[])
        cfg = dict(DEFAULTS, live_start="story")
        rows = [
            _row(1000.0, bar1, has_bar=True, credit="記者:合成甲/台北"),
            _row(1030.0, bar1, has_bar=True, credit="記者:合成甲/台北"),
            _row(1031.5, other_no_cred, has_bar=True, credit=""),
            _row(1036.0, later_same_cred, has_bar=True, credit="記者:合成甲/台北"),
        ]
        rec = Record(slug="合成防黏連1000", written="10:00:00")
        with mock.patch.object(cutting, "_transitions", side_effect=[[(999.8, 999.9, 30.0)], [(1031.2, 1031.3, 32.0)]]):
            cutting.cut_live(rec, rows, [], texts, [], 990.0, 1050.0, {}, cfg, early=False)
        self.assertAlmostEqual(rec.end, 1031.2, places=2)
        self.assertFalse(any("連線記者署名延續至" in n for n in rec.notes))

    # ── P0-3: shorten_cut_short_tail for 2B cut short on air ──

    def test_p0_3_shorten_cut_short_tail_shortens_at_blank_before_other_bar(self) -> None:
        bar = "合成兩逼短尾測試本則標題內容"
        other = "合成他則新聞已經播出的標題內容"
        texts = cutting.Texts(bars=[bar], tops=[])
        cfg = dict(DEFAULTS)
        rec = Record(
            slug="合成提前切回棚1000",
            written="10:00:00",
            tape_file="20261219\\synth.mxf",
            tape_seconds=105.0,
            start=1000.0,
            end=1100.0,
            start_clock="00:16:40.000",
            end_clock="00:18:20.000",
            check="對不上",
        )
        rows = [
            _row(1002.0, bar, has_bar=True),
            _row(1050.0, bar, has_bar=True),              # prev_mine
            _row(1051.5, "", has_bar=False),              # first blank studio bar -> hi
            _row(1054.5, other, has_bar=True),            # first_other (stable pair >= 0.6)
            _row(1056.0, other, has_bar=True),
        ]
        # Two big transitions: 1051.2 (right before blank bar 1051.5) and 1054.3 (if hi were first_other).
        with mock.patch.object(
            cutting,
            "_transitions",
            return_value=[(1051.2, 1051.3, 35.0), (1054.3, 1054.4, 35.0)],
        ) as m_trans:
            ok = cutting.shorten_cut_short_tail(rec, rows, [], texts, cfg)

        self.assertTrue(ok)
        # Must use hi=1051.5 (first blank bar), not first_other=1054.5
        self.assertAlmostEqual(m_trans.call_args[0][2], 1051.5 + 0.1, places=2)
        self.assertAlmostEqual(rec.end, 1051.2, places=3)
        self.assertEqual(rec.check, "對不上")
        self.assertTrue(any("實播提前切回棚" in n and "請確認" in n for n in rec.notes))

    def test_p0_3_shorten_cut_short_tail_noop_without_consecutive_other_rows(self) -> None:
        bar = "合成兩逼短尾測試本則標題內容"
        other1 = "合成第一則完全不同的短閃標題文字"
        other2 = "另一段不相干氣象數字播報測試字串"
        texts = cutting.Texts(bars=[bar], tops=[])
        cfg = dict(DEFAULTS)
        rec = Record(
            slug="合成不應縮短1000",
            written="10:00:00",
            tape_file="20261219\\synth.mxf",
            tape_seconds=105.0,
            start=1000.0,
            end=1100.0,
            end_clock="00:18:20.000",
            check="對不上",
        )
        # Dissimilar pair (< 0.6) and isolated single _other_row -> never shorten.
        rows = [
            _row(1002.0, bar, has_bar=True),
            _row(1050.0, bar, has_bar=True),
            _row(1053.0, other1, has_bar=True),
            _row(1054.5, other2, has_bar=True),
            _row(1056.0, "", has_bar=False),
        ]
        with mock.patch.object(cutting, "_transitions") as m_trans:
            ok = cutting.shorten_cut_short_tail(rec, rows, [], texts, cfg)

        self.assertFalse(ok)
        m_trans.assert_not_called()
        self.assertAlmostEqual(rec.end, 1100.0, places=3)
        self.assertEqual(rec.notes, [])

    def test_p0_3_shorten_cut_short_tail_guards_and_no_transitions_fallback(self) -> None:
        bar = "合成兩逼短尾測試本則標題內容"
        other = "合成他則新聞已經播出的標題內容"
        texts = cutting.Texts(bars=[bar], tops=[])
        cfg = dict(DEFAULTS)
        rows = [
            _row(1002.0, bar, has_bar=True),
            _row(1050.0, bar, has_bar=True),
            _row(1052.0, "", has_bar=False),
            _row(1054.5, other, has_bar=True),
            _row(1056.0, other, has_bar=True),
        ]
        # Guard: check != "對不上" or no tape_file -> False
        rec_ok = Record(slug="合成已對上1000", written="10:00:00", tape_file="a.mxf", start=1000.0, end=1100.0, check="對上")
        self.assertFalse(cutting.shorten_cut_short_tail(rec_ok, rows, [], texts, cfg))
        rec_no_tape = Record(slug="合成無帶1000", written="10:00:00", tape_file="", start=1000.0, end=1100.0, check="對不上")
        self.assertFalse(cutting.shorten_cut_short_tail(rec_no_tape, rows, [], texts, cfg))

        # No transitions fallback -> min(hi, prev_mine.t + 1.0) = 1051.0
        rec = Record(slug="合成無轉場1000", written="10:00:00", tape_file="a.mxf", start=1000.0, end=1100.0, check="對不上")
        with mock.patch.object(cutting, "_transitions", return_value=[]):
            ok = cutting.shorten_cut_short_tail(rec, rows, [], texts, cfg)
        self.assertTrue(ok)
        self.assertAlmostEqual(rec.end, 1051.0, places=3)
        self.assertEqual(rec.check, "對不上")

    # ── P3-4 Target 2: head_bar_places early=True never exceeds hint_b ──

    def test_p3_4_head_bar_places_early_bounded_by_hint_b_even_when_rows_extend_past_hint_b(self) -> None:
        head = bytes([42] * (headmatch.W * headmatch.H))
        hint_a = 65000.0
        hint_b = 65220.0
        # rows[-1].t (65260.0) > hint_b (65220.0): early=True must still clamp to hint_b.
        rows = [
            _row(65205.5, "合成標題條持續出現中", has_bar=True),
            _row(65260.0, "合成標題條持續出現中", has_bar=True),
        ]
        tape = sources.Tape(
            file="20261219\\synth.mxf",
            seconds=90.0,
            modified=datetime(2026, 12, 19, 18, 0, 0),
            head_offset=0.0,
            head=head,
            head2=None,
            tail_offset=None,
            tail=None,
        )
        texts = cutting.Texts(bars=["合成標題條持續出現中"], tops=[])
        cfg = dict(DEFAULTS, end_snap=False, head_repeat=False)
        calls: list[tuple[float, list[float] | None]] = []

        def fake_find(_rows, _segs, _a, hi_b, _h, _h2, _work, _ff, _cfg, extra=None):
            calls.append((hi_b, list(extra) if extra is not None else None))
            return []

        rec = Record(slug="合成早剪邊界1800", written="18:05:00", tape_file=tape.file, tape_seconds=tape.seconds)
        with mock.patch.object(auto, "find_head", side_effect=fake_find):
            cutting.cut_by_head(rec, rows, [], tape, texts, hint_a, hint_b, {}, cfg, early=True)

        self.assertEqual(len(calls), 2)
        hi_b_retry, extra = calls[1]
        self.assertLessEqual(hi_b_retry, hint_b)
        self.assertTrue(extra)
        self.assertTrue(all(t <= hint_b for t in extra))


if __name__ == "__main__":
    unittest.main()
