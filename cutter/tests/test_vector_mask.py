"""Unit tests for NumPy vectorization parity, degraded fallback, and 2B clean-center masks."""
from __future__ import annotations

import random
import sys
import unittest
from pathlib import Path
from unittest import mock

sys.path.insert(0, str(Path(__file__).resolve().parents[1]))

from news_cut import cutting, headmatch
from news_cut.cut_config import DEFAULTS
from news_cut.index import Row
from news_cut.recording import Segment


def _make_gray(w: int, h: int, seed: int) -> bytes:
    rng = random.Random(seed)
    return bytes(rng.randrange(20, 236) for _ in range(w * h))


def _paint_rect(buf: bytearray, w: int, x0: int, y0: int, x1: int, y1: int) -> None:
    for y in range(y0, y1):
        for x in range(x0, x1):
            buf[y * w + x] = 255 if (x + y) % 2 == 0 else 0


class CleanCenterMaskTests(unittest.TestCase):
    def test_headmatch_mask_geometry_and_pixel_count(self) -> None:
        self.assertEqual(len(headmatch.MASK), 164)
        for idx in headmatch.MASK:
            y, x = divmod(idx, headmatch.W)
            self.assertIn(x, range(4, 27))
            self.assertIn(y, range(3, 11))
            self.assertFalse(x < 8 and y < 5)
            self.assertFalse(x >= 23 and y < 6)

    def test_cutting_head_clean_mask_geometry_and_pixel_count(self) -> None:
        self.assertEqual(len(cutting.HEAD_CLEAN_MASK), 958)
        for idx in cutting.HEAD_CLEAN_MASK:
            y, x = divmod(idx, cutting.HEAD_CLEAN_W)
            self.assertIn(x, range(8, 56))
            self.assertIn(y, range(3, 26))
            self.assertFalse(x < 16 and y < 10)
            self.assertFalse(x >= 46 and y < 12)

    def test_headmatch_corr_immune_to_corner_and_edge_overlays(self) -> None:
        base = _make_gray(headmatch.W, headmatch.H, 101)
        overlaid = bytearray(base)
        # Top-left graphic card (x < 8, y < 5) and top-right logo/breaking column (x >= 23, y < 6)
        _paint_rect(overlaid, headmatch.W, 0, 0, 8, 5)
        _paint_rect(overlaid, headmatch.W, 23, 0, headmatch.W, 6)
        # Top header rows, bottom bar/ticker, and L-frame sidebars
        _paint_rect(overlaid, headmatch.W, 0, 0, headmatch.W, 3)
        _paint_rect(overlaid, headmatch.W, 0, 11, headmatch.W, headmatch.H)
        _paint_rect(overlaid, headmatch.W, 0, 0, 4, headmatch.H)
        _paint_rect(overlaid, headmatch.W, 27, 0, headmatch.W, headmatch.H)

        same_score = headmatch.corr(base, bytes(overlaid))
        self.assertGreaterEqual(same_score, 0.95)

        other = _make_gray(headmatch.W, headmatch.H, 202)
        diff_score = headmatch.corr(base, other)
        self.assertLess(diff_score, 0.5)

    def test_cutting_64x36_mask_immune_to_corner_and_edge_overlays(self) -> None:
        base = _make_gray(cutting.HEAD_CLEAN_W, cutting.HEAD_CLEAN_H, 303)
        overlaid = bytearray(base)
        _paint_rect(overlaid, cutting.HEAD_CLEAN_W, 0, 0, 16, 10)
        _paint_rect(overlaid, cutting.HEAD_CLEAN_W, 46, 0, cutting.HEAD_CLEAN_W, 12)
        _paint_rect(overlaid, cutting.HEAD_CLEAN_W, 0, 0, cutting.HEAD_CLEAN_W, 3)
        _paint_rect(overlaid, cutting.HEAD_CLEAN_W, 0, 26, cutting.HEAD_CLEAN_W, cutting.HEAD_CLEAN_H)
        _paint_rect(overlaid, cutting.HEAD_CLEAN_W, 0, 0, 8, cutting.HEAD_CLEAN_H)
        _paint_rect(overlaid, cutting.HEAD_CLEAN_W, 56, 0, cutting.HEAD_CLEAN_W, cutting.HEAD_CLEAN_H)

        va = cutting._extract_head_vec(base)
        vb = cutting._extract_head_vec(bytes(overlaid))
        self.assertGreaterEqual(cutting._vec_corr(va, vb), 0.95)

        other = _make_gray(cutting.HEAD_CLEAN_W, cutting.HEAD_CLEAN_H, 404)
        vc = cutting._extract_head_vec(other)
        self.assertLess(cutting._vec_corr(va, vc), 0.5)


class VectorFallbackAndParityTests(unittest.TestCase):
    def _sample_changes_bytes(self) -> bytes:
        size = cutting.CHANGE_W * cutting.CHANGE_H
        f0 = bytes([0] * size)
        # Alternating 255 and 10 -> tests uint8 subtraction in both directions (10 - 0, 0 - 255).
        f1 = bytes(255 if i % 2 == 0 else 10 for i in range(size))
        f2 = bytes(245 if i % 2 == 0 else 25 for i in range(size))
        return f0 + f1 + f2

    def _sample_transition_frames(self) -> list[tuple[float, bytes]]:
        size = headmatch.W * headmatch.H
        f0 = bytes([10] * size)
        f1 = bytes([250] * size)  # diff = +240
        f2 = bytes([5] * size)    # diff = -245 (underflows uint8 if not cast to int16!)
        return [(100.0, f0), (100.033, f1), (100.067, f2)]

    def _sample_edge_rows(self) -> list[Row]:
        thumb_a = bytes(0 if i % 2 == 0 else 255 for i in range(32 * 18))
        thumb_b = bytes(255 if i % 2 == 0 else 0 for i in range(32 * 18))
        return [
            Row(t=99.0, bar="", blue_tag=False, left_tag=False, has_bar=False, dual=False, thumb=thumb_a.hex()),
            Row(t=100.5, bar="", blue_tag=False, left_tag=False, has_bar=False, dual=False, thumb=thumb_b.hex()),
        ]

    def test_degraded_pure_python_fallback_when_np_is_none(self) -> None:
        a = _make_gray(headmatch.W, headmatch.H, 11)
        b = _make_gray(headmatch.W, headmatch.H, 12)
        with mock.patch.object(headmatch, "np", None):
            self.assertAlmostEqual(headmatch.corr(a, a), 1.0, places=6)
            self.assertEqual(headmatch.corr(bytes([42] * (headmatch.W * headmatch.H)), a), 0.0)
            self.assertLess(abs(headmatch.corr(a, b)), 0.5)

        raw = self._sample_changes_bytes()
        fake_res = mock.Mock(stdout=raw)
        segs = [Segment(Path("dummy.mp4"), 0.0)]
        with (
            mock.patch.object(cutting, "np", None),
            mock.patch.object(cutting, "open_range_args", return_value=["-i", "dummy.mp4"]),
            mock.patch.object(cutting.subprocess, "run", return_value=fake_res),
        ):
            ch = cutting._changes(segs, 10.0, 11.0, Path("."), "ffmpeg")
        self.assertEqual(len(ch), 2)
        self.assertAlmostEqual(ch[0][1], 0.5, places=6)
        self.assertAlmostEqual(ch[1][1], 0.5, places=6)

        frames = self._sample_transition_frames()
        with (
            mock.patch.object(cutting, "np", None),
            mock.patch.object(cutting, "decode", return_value=frames),
        ):
            tr = cutting._transitions(segs, 100.0, 101.0, Path("."), dict(DEFAULTS))
        self.assertEqual(len(tr), 1)
        self.assertAlmostEqual(tr[0][2], 245.0, places=6)

        rows = self._sample_edge_rows()
        with mock.patch.object(cutting, "np", None):
            ec = cutting.edge_change(rows, 100.0, dict(DEFAULTS))
        self.assertAlmostEqual(ec, 255.0, places=6)

    @unittest.skipIf(headmatch.np is None or cutting.np is None, "numpy not installed")
    def test_numpy_vs_pure_python_parity_under_1e6(self) -> None:
        # corr parity across multiple pairs + flat frame
        flat = bytes([128] * (headmatch.W * headmatch.H))
        for s1, s2 in ((1, 2), (7, 7), (19, 43)):
            a = _make_gray(headmatch.W, headmatch.H, s1)
            b = _make_gray(headmatch.W, headmatch.H, s2)
            v_np = headmatch.corr(a, b)
            with mock.patch.object(headmatch, "np", None):
                v_py = headmatch.corr(a, b)
            self.assertLess(abs(v_np - v_py), 1e-6)
        with mock.patch.object(headmatch, "np", None):
            self.assertEqual(headmatch.corr(flat, _make_gray(headmatch.W, headmatch.H, 1)), 0.0)
        self.assertEqual(headmatch.corr(flat, _make_gray(headmatch.W, headmatch.H, 1)), 0.0)

        # _changes parity (including uint8 underflow stress bytes)
        raw = self._sample_changes_bytes()
        segs = [Segment(Path("dummy.mp4"), 0.0)]
        with (
            mock.patch.object(cutting, "open_range_args", return_value=["-i", "dummy.mp4"]),
            mock.patch.object(cutting.subprocess, "run", return_value=mock.Mock(stdout=raw)),
        ):
            ch_np = cutting._changes(segs, 10.0, 11.0, Path("."), "ffmpeg")
            with mock.patch.object(cutting, "np", None):
                ch_py = cutting._changes(segs, 10.0, 11.0, Path("."), "ffmpeg")
        self.assertEqual(len(ch_np), len(ch_py))
        for (t_np, s_np), (t_py, s_py) in zip(ch_np, ch_py):
            self.assertAlmostEqual(t_np, t_py, places=9)
            self.assertLess(abs(s_np - s_py), 1e-6)

        # _transitions parity (including uint8 underflow stress bytes)
        frames = self._sample_transition_frames()
        with mock.patch.object(cutting, "decode", return_value=frames):
            tr_np = cutting._transitions(segs, 100.0, 101.0, Path("."), dict(DEFAULTS))
            with mock.patch.object(cutting, "np", None):
                tr_py = cutting._transitions(segs, 100.0, 101.0, Path("."), dict(DEFAULTS))
        self.assertEqual(len(tr_np), len(tr_py))
        for (a0, a1, ap), (b0, b1, bp) in zip(tr_np, tr_py):
            self.assertAlmostEqual(a0, b0, places=9)
            self.assertAlmostEqual(a1, b1, places=9)
            self.assertLess(abs(ap - bp), 1e-6)

        # edge_change parity
        rows = self._sample_edge_rows()
        ec_np = cutting.edge_change(rows, 100.0, dict(DEFAULTS))
        with mock.patch.object(cutting, "np", None):
            ec_py = cutting.edge_change(rows, 100.0, dict(DEFAULTS))
        self.assertIsNotNone(ec_np)
        self.assertLess(abs(ec_np - ec_py), 1e-6)


if __name__ == "__main__":
    unittest.main()
