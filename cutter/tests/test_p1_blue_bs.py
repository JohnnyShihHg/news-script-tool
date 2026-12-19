"""Unit tests for Milestone B fixes (P1-1 blue-bg yellow-text bar OCR, P1-2 intro-bar SOT/BS cuts)."""
from __future__ import annotations

import json
import sys
import tempfile
import unittest
from pathlib import Path
from unittest import mock

from PIL import Image

sys.path.insert(0, str(Path(__file__).resolve().parents[1]))

from news_cut import cutting, index
from news_cut.cut_config import DEFAULTS, DRAFT, Record
from news_cut.index import INDEX_VERSION, Row, _effective_bar_len, features, index_segment
from news_cut.recording import Segment, format_clock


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
    thumb: str = "",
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
        thumb=thumb,
    )


def _make_bar_small_image(path: Path, *, bg_rgb: tuple[int, int, int], text_rgb: tuple[int, int, int] | None = None) -> None:
    img = Image.new("RGB", index.SMALL, (30, 30, 30))
    px = img.load()
    # Wide bar region inspected by features(): (120, 220, 470, 240)
    for y in range(220, 240):
        for x in range(120, 470):
            if text_rgb is not None and (x + y) % 2 == 0:
                px[x, y] = text_rgb
            else:
                px[x, y] = bg_rgb
    img.save(path)


class P1BlueBarAndIntroCutTests(unittest.TestCase):
    # ── P1-1: features() distinguishes yellow-bg vs blue-bg yellow-text ──

    def test_p1_1_features_distinguishes_yellow_bg_and_blue_bg_yellow_text(self) -> None:
        with tempfile.TemporaryDirectory() as td:
            yellow_bg = Path(td) / "yellow.png"
            blue_yellow = Path(td) / "blue_yellow.png"
            _make_bar_small_image(yellow_bg, bg_rgb=(230, 210, 30))
            # Saturated blue background (50%) + bright yellow text (50%): yellow > 0.3 AND blue >= 0.35
            _make_bar_small_image(blue_yellow, bg_rgb=(10, 20, 210), text_rgb=(230, 210, 30))

            fy = features(yellow_bg)
            fb = features(blue_yellow)

        self.assertEqual(set(fy.keys()), {"blue_tag", "left_tag", "has_bar", "dual"})
        self.assertEqual(set(fb.keys()), {"blue_tag", "left_tag", "has_bar", "dual"})
        self.assertTrue(fy["has_bar"])
        self.assertFalse(fb["has_bar"])
        # Exact 4 keys must unpack cleanly into Row(**f)
        self.assertEqual(Row(t=0.0, bar="合成測試", **fb).has_bar, False)

    # ── P1-1: _effective_bar_len & index_segment Pass 2 white-bar fallback ──

    def test_p1_1_effective_bar_len_strips_weather_noise(self) -> None:
        self.assertEqual(_effective_bar_len("台北市 22/28 80% 25°C 晴時多雲"), 0)
        self.assertEqual(_effective_bar_len("新北市 19℃/24℃ 降雨機率30%"), 0)
        self.assertGreaterEqual(_effective_bar_len("合成藍底黃字深度報導標題內容"), 8)

    def test_p1_1_index_segment_runs_w_only_when_has_bar_effective_len_lt_8(self) -> None:
        with tempfile.TemporaryDirectory() as td:
            td_path = Path(td)
            seg_file = td_path / "seg_1000.mp4"
            seg_file.write_bytes(b"synthetic-segment")
            seg = Segment(seg_file, 1000.0)
            cache = td_path / "cache"
            cache.mkdir()

            def fake_ffmpeg(cmd, **_kw):
                out_pattern = Path(cmd[-1])
                work = out_pattern.parent
                # Frame 1: has_bar=True, BAR_CROP only reads rotating weather ("台北市 22/28") -> triggers w
                _make_bar_small_image(work / "s00001.jpg", bg_rgb=(230, 210, 30))
                Image.new("L", (64, 16), 200).save(work / "b00001.jpg")
                Image.new("L", (64, 16), 50).save(work / "w00001.jpg")
                # Frame 2: has_bar=True, BAR_CROP reads normal >=8-char headline -> skips w
                _make_bar_small_image(work / "s00002.jpg", bg_rgb=(230, 210, 30))
                Image.new("L", (64, 16), 120).save(work / "b00002.jpg")
                Image.new("L", (64, 16), 180).save(work / "w00002.jpg")
                for n in (1, 2):
                    Image.new("L", (32, 16), 255).save(work / f"c{n:05d}.jpg")
                    Image.new("L", (32, 16), 255).save(work / f"t{n:05d}.jpg")

            ocr_calls: list[str] = []

            def fake_ocr(path: Path) -> str:
                ocr_calls.append(path.name)
                if path.name == "b00001.jpg":
                    return "台北市 22/28"
                if path.name == "w00001.jpg":
                    return "合成藍底黃字專題報導標題內容"
                if path.name == "b00002.jpg":
                    return "合成正常黃底新聞標題超過八個字"
                if path.name == "w00002.jpg":
                    return "不應被呼叫的w讀取"
                return ""

            with (
                mock.patch.object(index.subprocess, "run", side_effect=fake_ffmpeg),
                mock.patch.object(index, "keyframe_times", return_value=[0.0, 1.5]),
            ):
                rows = index_segment(seg, cache, fake_ocr, ffmpeg="ffmpeg", threads=1)

        self.assertEqual(len(rows), 2)
        self.assertIn("w00001.jpg", ocr_calls)
        self.assertNotIn("w00002.jpg", ocr_calls)
        self.assertEqual(rows[0].bar, "台北市22/28")
        self.assertEqual(rows[0].bar2, "合成藍底黃字專題報導標題內容")
        self.assertEqual(rows[0].text, "合成藍底黃字專題報導標題內容")
        self.assertEqual(rows[1].bar, "合成正常黃底新聞標題超過八個字")
        self.assertEqual(rows[1].bar2, "")
        self.assertEqual(rows[1].text, "合成正常黃底新聞標題超過八個字")

    # ── P1-1: Row.text & row_score() behavior ──

    def test_p1_1_row_text_and_row_score_prefer_valid_bar2_without_degrading_yellow_or_red(self) -> None:
        cfg = dict(DEFAULTS)
        texts = cutting.Texts(bars=["合成藍底黃字專題報導標題內容"], tops=[])

        blue_bg_missed = _row(10.0, "台北市22/28", bar2="合成藍底黃字專題報導標題內容", has_bar=True)
        self.assertEqual(blue_bg_missed.text, "合成藍底黃字專題報導標題內容")
        self.assertGreaterEqual(cutting.row_score(texts, blue_bg_missed, cfg), cfg["match_min"])

        # Even if bar is longer in raw noise, row_score evaluates both bar and bar2
        noisy_bar = _row(11.0, "雜訊字元一二三四五六七八九十", bar2="合成藍底黃字專題報導標題內容", has_bar=True)
        self.assertGreaterEqual(cutting.row_score(texts, noisy_bar, cfg), cfg["match_min"])

        # Normal yellow bar (no bar2) and red/white bar (has_bar=False) remain unchanged
        yellow_texts = cutting.Texts(bars=["合成一般黃底新聞標題測試文字"], tops=[])
        yellow_row = _row(12.0, "合成一般黃底新聞標題測試文字", bar2="", has_bar=True)
        self.assertEqual(yellow_row.text, "合成一般黃底新聞標題測試文字")
        self.assertGreaterEqual(cutting.row_score(yellow_texts, yellow_row, cfg), cfg["match_min"])

        red_texts = cutting.Texts(bars=["合成紅底白字新聞標題測試文字"], tops=[])
        red_row = _row(13.0, "紅底誤讀雜訊", bar2="合成紅底白字新聞標題測試文字", has_bar=False)
        self.assertEqual(red_row.text, "合成紅底白字新聞標題測試文字")
        self.assertGreaterEqual(cutting.row_score(red_texts, red_row, cfg), cfg["match_min"])

    # ── P1-1: INDEX_VERSION = 8 fast-upgrade vs suspicious v7 re-index ──

    def test_p1_1_index_version_8_fast_upgrade_and_suspicious_v7_reindex(self) -> None:
        self.assertEqual(INDEX_VERSION, 8)
        with tempfile.TemporaryDirectory() as td:
            td_path = Path(td)
            cache = td_path / "cache"
            cache.mkdir()

            # Clean v7 segment -> fast metadata upgrade without ffmpeg/OCR
            clean_seg = Segment(td_path / "clean.mp4", 100.0)
            clean_seg.path.write_bytes(b"clean-v7")
            clean_cache = index.cache_path(cache, clean_seg)
            clean_rows = [
                {
                    "t": 100.0,
                    "bar": "合成正常黃底新聞標題超過八個字",
                    "blue_tag": True,
                    "left_tag": False,
                    "has_bar": True,
                    "dual": False,
                    "credit": "",
                    "bar2": "",
                    "top": "",
                    "thumb": "",
                }
            ]
            clean_cache.write_text(
                json.dumps({"version": 7, "size": clean_seg.path.stat().st_size, "rows": clean_rows}),
                encoding="utf-8",
            )
            with mock.patch.object(index.subprocess, "run") as m_run:
                got_clean = index_segment(clean_seg, cache, lambda _p: "", ffmpeg="ffmpeg")
            m_run.assert_not_called()
            self.assertEqual(len(got_clean), 1)
            self.assertEqual(json.loads(clean_cache.read_text(encoding="utf-8"))["version"], 8)

            # Suspicious v7 segment (has_bar=True, effective bar < 8, bar2="") -> re-index
            bad_seg = Segment(td_path / "suspicious.mp4", 200.0)
            bad_seg.path.write_bytes(b"suspicious-v7")
            bad_cache = index.cache_path(cache, bad_seg)
            bad_rows = [
                {
                    "t": 200.0,
                    "bar": "22/28",
                    "blue_tag": False,
                    "left_tag": False,
                    "has_bar": True,
                    "dual": False,
                    "credit": "",
                    "bar2": "",
                    "top": "",
                    "thumb": "",
                }
            ]
            bad_cache.write_text(
                json.dumps({"version": 7, "size": bad_seg.path.stat().st_size, "rows": bad_rows}),
                encoding="utf-8",
            )

            def fake_ffmpeg(cmd, **_kw):
                work = Path(cmd[-1]).parent
                _make_bar_small_image(work / "s00001.jpg", bg_rgb=(230, 210, 30))
                for prefix in ("b", "w", "c", "t"):
                    Image.new("L", (64, 16), 120).save(work / f"{prefix}00001.jpg")

            def fake_ocr(path: Path) -> str:
                if path.name.startswith("b"):
                    return "22/28"
                if path.name.startswith("w"):
                    return "合成重建藍底黃字有效標題內容"
                return ""

            with (
                mock.patch.object(index.subprocess, "run", side_effect=fake_ffmpeg) as m_run2,
                mock.patch.object(index, "keyframe_times", return_value=[0.0]),
            ):
                got_bad = index_segment(bad_seg, cache, fake_ocr, ffmpeg="ffmpeg")
            m_run2.assert_called_once()
            self.assertEqual(got_bad[0].bar2, "合成重建藍底黃字有效標題內容")
            self.assertEqual(json.loads(bad_cache.read_text(encoding="utf-8"))["version"], 8)

    # ── P1-2: Intro-bar no-2B SOT with quiet=False cut near b1, inside lead_win, and rec.guess ──

    def test_p1_2_intro_bar_relaxed_b1_quiet_false_cut_and_inside_lead_win(self) -> None:
        bar = "合成深度報導導言專用標題條內容"
        texts = cutting.Texts(bars=[bar], tops=[])
        cfg = dict(DEFAULTS, end_from="picture", tail_seconds=[5.0], rise_check=False, edge_change_min=20.0)
        # Anchor intro shows bar from b0=1000.0 to b1=1090.0 (90s > lead_max=75s), then cuts into package
        # without a quiet pre-cut window (quiet=False at last=1091.0 -> start=1091.2, end=1146.2).
        rows = [
            _row(1000.0, bar, has_bar=True, thumb="00" * (32 * 18)),
            _row(1045.0, bar, has_bar=True),
            _row(1090.0, bar, has_bar=True, thumb="00" * (32 * 18)),
            _row(1092.0, "", has_bar=False, thumb="00" * (32 * 18)),  # low edge_change fallback test
        ]
        rec = Record(slug="合成深度報導1000", written="10:00:00", tape_file="", tape_seconds=60.0)
        runs = [
            (1090.8, 1091.0, False),   # near b1, quiet=False -> rejected by try_lead, accepted by relaxed_b1
            (1146.3, 1146.4, True),    # end cut: 1146.2 - 1091.2 = 55.0s == 60.0 - 5.0
        ]
        with (
            mock.patch.object(cutting, "_changes", return_value=[]),
            mock.patch.object(cutting, "change_runs", return_value=runs),
            mock.patch.object(cutting, "scene_peaks", return_value=[]),
        ):
            cutting.cut_points(rec, rows, [], texts, [], 990.0, 1200.0, {}, cfg, tape=None)

        self.assertAlmostEqual(rec.start, 1091.2, places=2)
        self.assertAlmostEqual(rec.end, 1146.2, places=2)
        self.assertEqual(rec.check, "")
        self.assertTrue(
            any(f"標題條結束後放寬靜止限制，從 {format_clock(1091.2)[:8]} 切入正片" in n for n in rec.notes)
        )

    def test_p1_2_relaxed_b1_widened_end_agree_marks_draft(self) -> None:
        bar = "合成深度報導放寬容許誤差標題內容"
        texts = cutting.Texts(bars=[bar], tops=[])
        cfg = dict(DEFAULTS, end_from="picture", tail_seconds=[5.0], rise_check=False, edge_change_min=0.0)
        rows = [
            _row(1000.0, bar, has_bar=True),
            _row(1020.0, bar, has_bar=True),
        ]
        rec = Record(slug="合成放寬草稿1000", written="10:00:00", tape_file="", tape_seconds=60.0)
        # start = 1021.2, want = 1076.2; pic_end = 1078.2 (diff=2.0 > end_agree=1.0, <= 2.5)
        runs = [
            (1020.8, 1021.0, False),
            (1078.3, 1078.4, True),
        ]
        with (
            mock.patch.object(cutting, "_changes", return_value=[]),
            mock.patch.object(cutting, "change_runs", return_value=runs),
            mock.patch.object(cutting, "scene_peaks", return_value=[]),
        ):
            cutting.cut_points(rec, rows, [], texts, [], 990.0, 1100.0, {}, cfg, tape=None)

        self.assertAlmostEqual(rec.start, 1021.2, places=2)
        self.assertAlmostEqual(rec.end, 1078.2, places=2)
        self.assertEqual(rec.check, DRAFT)
        self.assertTrue(any("標題條結束後放寬靜止限制" in n for n in rec.notes))

    def test_p1_2_b1_starts_without_pairs_sets_rec_guess_to_b1_not_b0(self) -> None:
        bar = "合成深度報導草稿起點修正標題內容"
        texts = cutting.Texts(bars=[bar], tops=[])
        cfg = dict(DEFAULTS, tail_seconds=[5.0], rise_check=False, edge_change_min=0.0)
        rows = [
            _row(1000.0, bar, has_bar=True),
            _row(1030.0, bar, has_bar=True),
        ]
        rec = Record(slug="合成草稿對準b1_1000", written="10:00:00", tape_file="", tape_seconds=60.0)
        # Quiet=False start at 1031.2 near b1=1030.0, but NO end cut anywhere near 1086.2.
        runs = [(1030.8, 1031.0, False)]
        with (
            mock.patch.object(cutting, "_changes", return_value=[]),
            mock.patch.object(cutting, "change_runs", return_value=runs),
            mock.patch.object(cutting, "scene_peaks", return_value=[]),
        ):
            cutting.cut_points(rec, rows, [], texts, [], 990.0, 1100.0, {}, cfg, tape=None)

        self.assertIsNone(rec.start)
        self.assertAlmostEqual(rec.guess, 1031.2, places=2)
        cutting.draft_points(rec, 990.0, cfg)
        self.assertAlmostEqual(rec.start, 1031.2, places=2)
        self.assertEqual(rec.check, DRAFT)

    def test_p1_2_wide_lead_uses_draft_lead_max_for_inside_check(self) -> None:
        bar = "合成長導言放寬一百八十秒標題內容"
        texts = cutting.Texts(bars=[bar], tops=[])
        cfg = dict(
            DEFAULTS,
            end_from="picture",
            tail_seconds=[5.0],
            lead_max=75.0,
            draft_lead_max=180.0,
            rise_check=False,
            edge_change_min=0.0,
        )
        # Intro bar runs b0=1000.0..b1=1110.0; quiet start is at 1110.2 (110.2s after b0, > lead_max=75s).
        rows = [
            _row(1000.0, bar, has_bar=True),
            _row(1050.0, bar, has_bar=True),
            _row(1110.0, bar, has_bar=True),
        ]
        rec = Record(slug="合成長導言1000", written="10:00:00", tape_file="", tape_seconds=60.0)
        runs = [
            (1109.8, 1110.0, True),
            (1165.3, 1165.4, True),
        ]
        with (
            mock.patch.object(cutting, "_changes", return_value=[]),
            mock.patch.object(cutting, "change_runs", return_value=runs),
            mock.patch.object(cutting, "scene_peaks", return_value=[]),
        ):
            cutting.cut_points(rec, rows, [], texts, [], 990.0, 1200.0, {}, cfg, tape=None)

        self.assertAlmostEqual(rec.start, 1110.2, places=2)
        self.assertAlmostEqual(rec.end, 1165.2, places=2)
        self.assertEqual(rec.check, DRAFT)
        self.assertNotIn("標題條大多在剪輯範圍外", rec.reason)


if __name__ == "__main__":
    unittest.main()
