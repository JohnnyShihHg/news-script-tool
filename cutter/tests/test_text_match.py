"""Unit tests for Milestone M3 text normalization, S2T mapping, noise stripping, and similarity."""
from __future__ import annotations

import sys
import types
import unittest
from pathlib import Path
from unittest import mock

sys.path.insert(0, str(Path(__file__).resolve().parents[1]))

from news_cut import cutting, locate
from news_cut.cut_config import DEFAULTS
from news_cut.index import Row
from news_cut.locate import _S2T_MAP, _strip_bar_noise, is_signoff, normalize, similarity
from news_cut.rundown import bar_score


def _row(t: float, bar: str) -> Row:
    return Row(t=t, bar=bar, blue_tag=False, left_tag=False, has_bar=True, dual=False)


class TextMatchTests(unittest.TestCase):
    def test_s2t_normalize_and_is_signoff(self) -> None:
        # Unambiguous S2T mapping works for common OCR simplified characters
        self.assertEqual(normalize("独家》台北县新闻实况"), "台北縣新聞實況")
        self.assertTrue(is_signoff("记者陈某某报导"))
        self.assertTrue(is_signoff("综合报尊"))
        self.assertTrue(is_signoff("综合报专"))
        # Ambiguous pairs must NOT be blindly rewritten by _S2T_MAP
        for ch in ("台", "后", "里", "干"):
            self.assertEqual(ch.translate(_S2T_MAP), ch)

    def test_strip_bar_noise_removes_weather_and_stamps_only(self) -> None:
        noisy = "20/26嘉義縣東森新聞LIVE現場連線合成本則藍底黃字新聞標題"
        stripped = normalize(_strip_bar_noise(noisy))
        self.assertEqual(stripped, "合成本則藍底黃字新聞標題")

        noisy_weather = "台北市 22/28 80% 25°C 晴時多雲 51新聞 即時快報 合成強冷空氣來襲"
        self.assertEqual(normalize(_strip_bar_noise(noisy_weather)), "合成強冷空氣來襲")

        # Real headline starting with a city/county name without adjacent weather/stamp stays intact
        real_city_bar = "嘉義縣政府今公布防災演練新措施"
        self.assertEqual(normalize(_strip_bar_noise(real_city_bar)), "嘉義縣政府今公布防災演練新措施")

    def test_similarity_handles_noisy_s2t_bars_and_2char_typos_in_difflib_mode(self) -> None:
        with mock.patch.object(locate, "_fuzz", None):
            title = "合成本則藍底黃字新聞標題"
            noisy_s2t_bar = "20/26 台北县 东森新闻 LIVE 即时快报 合成本则蓝底黄字新闻标题"
            self.assertAlmostEqual(similarity(title, noisy_s2t_bar), 1.0, places=6)

            # 2-char OCR typo on 11-char bar still reaches match_min (0.60)
            self.assertGreaterEqual(similarity("合成測試主標題一二三四", "合成測試主X題一二Y四"), 0.60)

            # Short-string guard
            self.assertEqual(similarity("短", "合成本則新聞標題"), 0.0)
            self.assertEqual(similarity("合成本則新聞標題", "20/26 東森新聞 LIVE"), 0.0)

    def test_short_ocr_fragment_does_not_false_match_long_headline(self) -> None:
        title = "迎2027！台北合成跨年大咖登台 掀粉絲卡位潮"
        for mode_label, fuzz_obj in (
            ("difflib", None),
            ("mock_rapidfuzz", types.SimpleNamespace(partial_ratio=lambda x, y: 100.0 if (x in y or y in x) else 75.0)),
        ):
            with self.subTest(mode=mode_label), mock.patch.object(locate, "_fuzz", fuzz_obj):
                self.assertLess(similarity(title, "2026"), DEFAULTS["match_min"])
                self.assertLess(similarity(title, "2027"), DEFAULTS["match_min"])
                # Real full headline and short headline (len(a) <= len(b)) are unaffected
                self.assertGreaterEqual(similarity(title, "迎2027台北合成跨年大咖登台掀粉絲卡位潮"), 0.99)
                self.assertGreaterEqual(similarity("合成短標", "合成短標現場報導畫面"), 0.99)

    def test_match_margin_discrimination_between_similar_distinct_stories(self) -> None:
        cfg = dict(DEFAULTS)
        story_a = "合成測試主標題內容文字一二三"
        story_b = "合成另一則新聞標題文字內容一二三"
        texts_a = cutting.Texts(bars=[story_a], tops=[])
        texts_b = cutting.Texts(bars=[story_b], tops=[])

        for mode_label, fuzz_obj in (
            ("difflib", None),
            ("mock_rapidfuzz", types.SimpleNamespace(partial_ratio=lambda x, y: 64.3 if x != y else 100.0)),
        ):
            with self.subTest(mode=mode_label), mock.patch.object(locate, "_fuzz", fuzz_obj):
                self.assertLess(similarity(story_a, story_b), cfg["match_min"])
                self.assertLess(bar_score([story_a], story_b), cfg["match_min"])
                # Clear winner margin >= match_margin (0.15)
                sc_a = similarity(story_a, story_a)
                sc_b = similarity(story_b, story_a)
                self.assertGreaterEqual(sc_a - sc_b, cfg["match_margin"])

                rows = [
                    _row(1000.0, story_a),
                    _row(1003.0, story_a),
                    _row(1006.0, story_a),
                    _row(1010.0, story_b),
                    _row(1013.0, story_b),
                ]
                chains_a = cutting.bar_chains(rows, texts_a, [texts_b], cfg)
                self.assertEqual(len(chains_a), 1)
                self.assertEqual([r.t for r in chains_a[0]], [1000.0, 1003.0, 1006.0])

    @unittest.skipUnless(locate._fuzz is not None, "rapidfuzz not installed")
    def test_real_rapidfuzz_noisy_and_distinct_stories(self) -> None:
        story_a = "合成測試主標題內容文字一二三"
        story_b = "合成另一則新聞標題文字內容一二三"
        self.assertAlmostEqual(
            similarity("合成本則藍底黃字新聞標題", "20/26嘉義縣東森新聞LIVE合成本則藍底黃字新聞標題"),
            1.0,
            places=6,
        )
        self.assertLess(similarity(story_a, story_b), DEFAULTS["match_min"])


if __name__ == "__main__":
    unittest.main()
