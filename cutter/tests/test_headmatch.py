"""Unit tests for 2B tail-to-head reverse lookup and extended bar lead-in search."""
from __future__ import annotations

import sys
import unittest
from datetime import datetime
from pathlib import Path
from unittest import mock

sys.path.insert(0, str(Path(__file__).resolve().parents[1]))

from news_cut import auto, headmatch, sources
from news_cut.index import Row


def _make_thumb(seed: int) -> bytes:
    """Deterministic 32x18 gray frame; distinct seeds are uncorrelated over headmatch.MASK."""
    import random
    rng = random.Random(seed)
    return bytes(rng.randrange(256) for _ in range(headmatch.W * headmatch.H))


class TailToHeadTests(unittest.TestCase):
    def test_tail_head_places_back_projects_and_filters_window(self) -> None:
        tail = _make_thumb(7)
        near_tail = bytes(min(255, b + (10 if i % 2 else 0)) for i, b in enumerate(tail))
        other = _make_thumb(2)
        rows = [
            Row(t=100.0, bar="", blue_tag=False, left_tag=False, has_bar=False, dual=False, thumb=tail.hex()),
            Row(t=65327.2, bar="", blue_tag=False, left_tag=False, has_bar=False, dual=False, thumb=tail.hex()),
            Row(t=65328.7, bar="", blue_tag=False, left_tag=False, has_bar=False, dual=False, thumb=near_tail.hex()),
            Row(t=65310.0, bar="", blue_tag=False, left_tag=False, has_bar=False, dual=False, thumb=other.hex()),
        ]
        cfg = dict(auto.DEFAULTS)
        places = headmatch.tail_head_places(
            rows,
            a=65000.0,
            b=65300.0,
            tail=tail,
            tail2=None,
            tail_offset=89.73,
            head_offset=0.5,
            cfg=cfg,
        )
        # 100.0 is outside [a + delta - 5, b + delta + 5]; 65327.2 & 65328.7 dedup within 4 s.
        self.assertEqual(len(places), 1)
        self.assertAlmostEqual(places[0], 65327.2 - (89.73 - 0.5), places=3)

    def test_tail_head_places_returns_empty_when_delta_non_positive(self) -> None:
        tail = _make_thumb(3)
        rows = [Row(t=500.0, bar="", blue_tag=False, left_tag=False, has_bar=False, dual=False, thumb=tail.hex())]
        self.assertEqual(headmatch.tail_head_places(rows, 400.0, 600.0, tail, None, 0.0, 0.0, dict(auto.DEFAULTS)), [])

    def test_cut_by_head_uses_tail_reverse_lookup_when_coarse_misses(self) -> None:
        head = _make_thumb(1)
        head2 = _make_thumb(4)
        tail = _make_thumb(9)
        rows = [
            Row(t=65205.5, bar="測試標題條文字", blue_tag=False, left_tag=False, has_bar=True, dual=False, thumb=_make_thumb(2).hex()),
            Row(t=65327.2, bar="", blue_tag=True, left_tag=False, has_bar=False, dual=False, thumb=tail.hex()),
        ]
        tape = sources.Tape(
            file="20261217\\test.mxf",
            seconds=94.73,
            modified=datetime(2026, 12, 17, 17, 45, 17),
            head_offset=0.0,
            head=head,
            head2=head2,
            tail_offset=89.73,
            tail=tail,
        )
        rec = auto.Record(slug="槍殺遭棄屍1800", written="18:05:55", tape_file=tape.file, tape_seconds=tape.seconds)
        texts = auto.Texts(bars=["測試標題條文字"], tops=[])
        cfg = dict(auto.DEFAULTS, end_snap=False, head_repeat=False)
        extras_seen: list[list[float] | None] = []

        def fake_find_head(_rows, _segs, _a, _b, _h, _h2, _work, _ff, _cfg, extra=None):
            extras_seen.append(extra)
            if extra is None:
                return [headmatch.HeadMatch(65100.0, 0.42, 0.06, -1.0)]
            return [headmatch.HeadMatch(65238.17, 1.0, 1.0, -1.0)]

        with mock.patch.object(auto, "find_head", side_effect=fake_find_head):
            ok = auto.cut_by_head(rec, rows, [], tape, texts, 65000.0, 65275.0, {}, cfg, early=False)

        self.assertTrue(ok)
        self.assertAlmostEqual(rec.start, 65238.17, places=2)
        self.assertAlmostEqual(rec.end, 65238.17 + 89.73, places=2)
        self.assertIn("首幀由片尾幀反推找到", rec.notes)
        self.assertEqual(len(extras_seen), 2)
        self.assertIsNotNone(extras_seen[1])
        self.assertAlmostEqual(extras_seen[1][0], 65327.2 - 89.73, places=2)

    def test_cut_by_head_bar_places_covers_long_lead_in_and_respects_early_bound(self) -> None:
        head = _make_thumb(5)
        rows = [
            Row(t=65205.5, bar="我殺人了男轟三光幫前幫主2槍棄屍荒地投案", blue_tag=False, left_tag=False, has_bar=True, dual=False, thumb=_make_thumb(2).hex()),
            Row(t=65230.0, bar="我殺人了男轟三光幫前幫主2槍棄屍荒地投案", blue_tag=False, left_tag=False, has_bar=True, dual=False, thumb=_make_thumb(2).hex()),
        ]
        tape = sources.Tape(
            file="20261217\\test.mxf",
            seconds=94.73,
            modified=datetime(2026, 12, 17, 17, 45, 17),
            head_offset=0.0,
            head=head,
            head2=None,
            tail_offset=None,
            tail=None,
        )
        texts = auto.Texts(bars=["我殺人了男轟三光幫前幫主2槍棄屍荒地投案"], tops=[])
        cfg = dict(auto.DEFAULTS, end_snap=False, head_repeat=False)

        # Full mode: covers beyond 25 s (up to 60 s) so a 33 s anchor lead-in is searched.
        seen_full: list[list[float]] = []

        def fake_find_full(_rows, _segs, _a, _b, _h, _h2, _work, _ff, _cfg, extra=None):
            if extra is not None:
                seen_full.append(list(extra))
                return [headmatch.HeadMatch(65238.2, 0.98, -1.0, -1.0)]
            return []

        rec = auto.Record(slug="長導言1800", written="18:05:55", tape_file=tape.file, tape_seconds=tape.seconds)
        with mock.patch.object(auto, "find_head", side_effect=fake_find_full):
            ok = auto.cut_by_head(rec, rows, [], tape, texts, 65000.0, 65275.0, {}, cfg, early=False)
        self.assertTrue(ok)
        self.assertTrue(any(p >= 65205.5 + 36.0 for p in seen_full[0]))
        self.assertIn("首幀在標題條出現後找到", rec.notes)

        # Early mode: never asks ffmpeg to decode past rows[-1].t (65230.0).
        seen_early: list[list[float]] = []

        def fake_find_early(_rows, _segs, _a, _b, _h, _h2, _work, _ff, _cfg, extra=None):
            if extra is not None:
                seen_early.append(list(extra))
            return []

        rec2 = auto.Record(slug="長導言1800", written="18:05:55", tape_file=tape.file, tape_seconds=tape.seconds)
        with mock.patch.object(auto, "find_head", side_effect=fake_find_early):
            auto.cut_by_head(rec2, rows, [], tape, texts, 65000.0, 65275.0, {}, cfg, early=True)
        self.assertTrue(seen_early and all(p <= 65230.0 for p in seen_early[0]))


if __name__ == "__main__":
    unittest.main()
