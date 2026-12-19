"""Unit tests for render-consistent dissolve/interlace ghost detection at clip head."""
from __future__ import annotations

import random
import sys
import tempfile
import unittest
from datetime import date, datetime
from pathlib import Path
from unittest import mock

sys.path.insert(0, str(Path(__file__).resolve().parents[1]))

from news_cut import auto, cutting, headmatch, sources
from news_cut.recording import Segment
from news_cut.rundown import RundownStory

W, H = cutting.HEAD_CLEAN_W, cutting.HEAD_CLEAN_H


def _make_scene_grid(seed: int, *, smooth: bool = True, target_std: float = 50.0) -> list[list[float]]:
    rng = random.Random(seed)
    cw, ch = 120, 60
    grid = [[rng.uniform(20.0, 235.0) for _ in range(cw)] for _ in range(ch)]
    if smooth:
        for _ in range(3):
            nxt = [[0.0] * cw for _ in range(ch)]
            for y in range(ch):
                for x in range(cw):
                    s = 0.0
                    for dy in (-1, 0, 1):
                        for dx in (-1, 0, 1):
                            s += grid[(y + dy) % ch][(x + dx) % cw]
                    nxt[y][x] = s / 9.0
            grid = nxt
    vals = [v for row in grid for v in row]
    mean = sum(vals) / len(vals)
    sd = (sum((v - mean) ** 2 for v in vals) / len(vals)) ** 0.5 or 1.0
    return [[max(5.0, min(250.0, 128.0 + (v - mean) * target_std / sd)) for v in row] for row in grid]


def _sample_shift(grid: list[list[float]], ox: float, oy: float) -> bytes:
    cw, ch = len(grid[0]), len(grid)
    out = bytearray(W * H)
    for y in range(H):
        fy = (y + oy) % ch
        y0 = int(fy)
        y1 = (y0 + 1) % ch
        dy = fy - y0
        for x in range(W):
            fx = (x + ox) % cw
            x0 = int(fx)
            x1 = (x0 + 1) % cw
            dx = fx - x0
            v = (
                grid[y0][x0] * (1.0 - dx) * (1.0 - dy)
                + grid[y0][x1] * dx * (1.0 - dy)
                + grid[y1][x0] * (1.0 - dx) * dy
                + grid[y1][x1] * dx * dy
            )
            out[y * W + x] = max(0, min(255, round(v)))
    return bytes(out)


def _blend(a: bytes, b: bytes, w_a: float) -> bytes:
    return bytes(max(0, min(255, round(w_a * x + (1.0 - w_a) * y))) for x, y in zip(a, b))


def _moving_box(cx: int) -> bytes:
    out = bytearray(W * H)
    for y in range(H):
        for x in range(W):
            out[y * W + x] = 220 if (cx <= x < cx + 10 and 10 <= y < 22) else 40
    return bytes(out)


class _DummyIndex:
    def ensure(self, _segs) -> None:
        return None

    def rows_between(self, _segs, _a, _b):
        return []


class DissolveHeadOffsetTests(unittest.TestCase):
    def setUp(self) -> None:
        self.cfg = dict(auto.DEFAULTS)
        self.grid_a = _make_scene_grid(11, smooth=True)
        self.grid_b = _make_scene_grid(22, smooth=True)
        self.grid_sharp = _make_scene_grid(33, smooth=False)
        self.a = _sample_shift(self.grid_a, 10.0, 10.0)
        self.b = _sample_shift(self.grid_b, 10.0, 10.0)

    def test_faint_20_percent_and_10_percent_anchor_ghost_shifted(self) -> None:
        # Old 32x18 Pearson corr(f0, a) was ~0.24 (< 0.5) for a 20% blend and missed it.
        frames_20 = [self.a] * 5 + [_blend(self.a, self.b, 0.20)] + [self.b] * 10
        self.assertEqual(cutting._find_dissolve_clean_offset(frames_20, 5, self.cfg), 1)

        frames_10 = [self.a] * 5 + [_blend(self.a, self.b, 0.10)] + [self.b] * 10
        self.assertEqual(cutting._find_dissolve_clean_offset(frames_10, 5, self.cfg), 1)

    def test_three_frame_progressive_dissolve_walks_to_clean_frame(self) -> None:
        # 65% -> 30% -> 12% -> 0%: must not stop early at 30% or 12%.
        frames = (
            [self.a] * 5
            + [
                _blend(self.a, self.b, 0.65),
                _blend(self.a, self.b, 0.30),
                _blend(self.a, self.b, 0.12),
            ]
            + [self.b] * 10
        )
        self.assertEqual(cutting._find_dissolve_clean_offset(frames, 5, self.cfg), 3)

    def test_pure_anchor_at_frame0_plus_dissolve_or_hard_cut(self) -> None:
        frames_dissolve = (
            [self.a] * 5
            + [self.a, _blend(self.a, self.b, 0.50), _blend(self.a, self.b, 0.15)]
            + [self.b] * 10
        )
        self.assertEqual(cutting._find_dissolve_clean_offset(frames_dissolve, 5, self.cfg), 3)

        frames_hard = [self.a] * 5 + [self.a] + [self.b] * 10
        self.assertEqual(cutting._find_dissolve_clean_offset(frames_hard, 5, self.cfg), 1)

    def test_early_dissolve_detected_via_back_3_and_4(self) -> None:
        # Dissolve already started at i0 - 2 and i0 - 1; frame i0 still has 18% anchor ghost.
        frames = (
            [self.a] * 3
            + [_blend(self.a, self.b, 0.80), _blend(self.a, self.b, 0.45), _blend(self.a, self.b, 0.18)]
            + [self.b] * 10
        )
        self.assertEqual(cutting._find_dissolve_clean_offset(frames, 5, self.cfg), 1)

    def test_interlaced_weave_and_bob_ghost_detected(self) -> None:
        # Simulated bwdif output where half the pixels weave (0.5 A + 0.5 B) and half bob from field A.
        interlaced = bytes(
            round(0.5 * x + 0.5 * y) if (idx % 2 == 0) else x
            for idx, (x, y) in enumerate(zip(self.a, self.b))
        )
        frames = [self.a] * 5 + [interlaced] + [self.b] * 10
        self.assertEqual(cutting._find_dissolve_clean_offset(frames, 5, self.cfg), 1)

    def test_clean_hard_cut_returns_zero_for_static_and_panning_story(self) -> None:
        static_cut = [self.a] * 5 + [self.b] * 10
        self.assertEqual(cutting._find_dissolve_clean_offset(static_cut, 5, self.cfg), 0)

        pan_b = [_sample_shift(self.grid_b, 10.0 + t * 1.5, 10.0) for t in range(12)]
        pan_cut = [self.a] * 5 + pan_b
        self.assertEqual(cutting._find_dissolve_clean_offset(pan_cut, 5, self.cfg), 0)

    def test_camera_pan_and_moving_object_never_misclassified_as_dissolve(self) -> None:
        for speed in (0.2, 0.5, 1.0, 2.0, 4.0):
            smooth_pan = [_sample_shift(self.grid_b, 10.0 + t * speed, 10.0) for t in range(18)]
            sharp_pan = [_sample_shift(self.grid_sharp, 10.0 + t * speed, 10.0) for t in range(18)]
            self.assertEqual(
                cutting._find_dissolve_clean_offset(smooth_pan, 5, self.cfg), 0, f"smooth pan {speed}"
            )
            self.assertEqual(
                cutting._find_dissolve_clean_offset(sharp_pan, 5, self.cfg), 0, f"sharp pan {speed}"
            )

        moving_seq = [_moving_box(10 + 2 * t) for t in range(18)]
        self.assertEqual(cutting._find_dissolve_clean_offset(moving_seq, 5, self.cfg), 0)
        moving_stop = [_moving_box(10 + 2 * min(t, 7)) for t in range(18)]
        self.assertEqual(cutting._find_dissolve_clean_offset(moving_stop, 5, self.cfg), 0)

    def test_dissolve_into_slowly_panning_story_still_cleaned(self) -> None:
        pan_b = [_sample_shift(self.grid_b, 10.0 + t * 0.4, 10.0) for t in range(12)]
        frames = (
            [self.a] * 5
            + [
                _blend(self.a, pan_b[0], 0.65),
                _blend(self.a, pan_b[1], 0.30),
                _blend(self.a, pan_b[2], 0.12),
            ]
            + pan_b[3:]
        )
        self.assertEqual(cutting._find_dissolve_clean_offset(frames, 5, self.cfg), 3)

    def test_skip_dissolve_head_updates_record_and_honors_switch_and_limit(self) -> None:
        fps = 30000 / 1001
        s0 = 36000.0
        raw_pics = (
            [self.a] * 5
            + [_blend(self.a, self.b, 0.65), _blend(self.a, self.b, 0.30), _blend(self.a, self.b, 0.12)]
            + [self.b] * 8
        )
        timed = [(s0 + (i - 5) / fps, f) for i, f in enumerate(raw_pics)]

        # Enabled: shifts start forward by 3 frames and records a note.
        rec = auto.Record(slug="合成新聞1000", written="10:00:00", start=s0, end=s0 + 60.0)
        with mock.patch.object(cutting, "_decode_head_frames", return_value=timed):
            cutting.skip_dissolve_head(rec, [], self.cfg)
        self.assertAlmostEqual(rec.start, round(s0 + 3 / fps, 3), places=3)
        self.assertTrue(any("往後 3 格" in n for n in rec.notes))

        # Disabled via head_clean=False: does not decode or move start.
        rec_off = auto.Record(slug="合成新聞1000", written="10:00:00", start=s0, end=s0 + 60.0)
        with mock.patch.object(cutting, "_decode_head_frames") as m_dec:
            cutting.skip_dissolve_head(rec_off, [], dict(self.cfg, head_clean=False))
        m_dec.assert_not_called()
        self.assertEqual(rec_off.start, s0)

        # Max frames cap: with head_clean_max_frames=2, a 3-frame dissolve has no clean frame within cap -> 0.
        self.assertEqual(
            cutting._find_dissolve_clean_offset(timed, 5, dict(self.cfg, head_clean_max_frames=2)), 0
        )

    def test_decode_head_frames_uses_bwdif_tff_64x36_and_preserves_headmatch_32x18(self) -> None:
        self.assertEqual((headmatch.W, headmatch.H), (32, 18))
        fake_stdout = bytes([10] * (W * H)) + bytes([20] * (W * H))
        captured_cmd: list[str] = []

        def fake_run(cmd, **_kw):
            captured_cmd[:] = cmd
            res = mock.Mock()
            res.stdout = fake_stdout
            return res

        with (
            mock.patch.object(cutting, "open_range_args", return_value=["-i", "dummy.mp4"]),
            mock.patch.object(cutting.subprocess, "run", side_effect=fake_run),
        ):
            frames = cutting._decode_head_frames([], 100.0, 100.1, Path("."), "ffmpeg")

        self.assertEqual(len(frames), 2)
        self.assertEqual(len(frames[0][1]), 64 * 36)
        self.assertIn("bwdif=mode=send_frame:parity=tff,scale=64:36:flags=area,format=gray", captured_cmd)


class AutoSkipDissolveScopeTests(unittest.TestCase):
    def _run_case(self, slug: str, style: str, *, draft: bool = False) -> int:
        day = date(2026, 12, 19)
        written = datetime(2026, 12, 19, 10, 30, 0)
        now = datetime(2026, 12, 19, 10, 35, 0)
        story = RundownStory(
            slug=slug,
            show="1000",
            style=style,
            tape_seconds=0,
            bars=["合成測試標題條文字一二三四五"],
            tops=[],
        )
        ev = sources.WriteEvent(when=written, slug=slug, manual=False, aired=written)
        segs = [
            Segment(Path("dummy1.mp4"), 10 * 3600 + 20 * 60),
            Segment(Path("dummy2.mp4"), 10 * 3600 + 30 * 60),
            Segment(Path("dummy3.mp4"), 10 * 3600 + 40 * 60),
            Segment(Path("dummy4.mp4"), 10 * 3600 + 50 * 60),
        ]

        def fake_live(rec, *_a, **_kw):
            rec.start, rec.end = 37800.0, 37920.0
            rec.start_clock, rec.end_clock = "10:30:00.000", "10:32:00.000"
            if draft:
                rec.check = auto.DRAFT

        def fake_bs(rec, *_a, **_kw):
            rec.start, rec.end = 37800.0, 37920.0
            rec.start_clock, rec.end_clock = "10:30:00.000", "10:32:00.000"

        with tempfile.TemporaryDirectory() as td:
            cfg = dict(auto.DEFAULTS, output_root=td, render=False, head_clean=True, start_trim_frames=0, tail_check=False)
            with (
                mock.patch.object(sources, "write_events", side_effect=lambda d: [ev] if d == day else []),
                mock.patch.object(sources, "extra_writes", return_value=[]),
                mock.patch.object(sources, "renewed", return_value=set()),
                mock.patch.object(sources, "load_tapes", return_value={}),
                mock.patch.object(sources, "aired", return_value={}),
                mock.patch.object(sources, "prelisted", return_value=set()),
                mock.patch.object(sources, "stories", return_value={}),
                mock.patch.object(sources, "blocked_by_note", return_value={}),
                mock.patch.object(sources, "sections", return_value=[(datetime(2026, 12, 19, 9, 50, 0), "1000")]),
                mock.patch.object(sources, "refresh_signals", return_value={}),
                mock.patch.object(auto, "load_rundowns", return_value={day: {"1000": [story]}}),
                mock.patch.object(auto, "load_tops", return_value={}),
                mock.patch.object(auto, "day_segments", return_value=segs),
                mock.patch.object(auto, "recording_ready", return_value=True),
                mock.patch.object(auto, "cut_live", side_effect=fake_live),
                mock.patch.object(auto, "cut_bs", side_effect=fake_bs),
                mock.patch.object(auto, "skip_dissolve_head") as m_skip,
            ):
                auto.process_day(day, cfg, _DummyIndex(), lambda _m: None, now)
                return m_skip.call_count

    def test_live_without_2b_invokes_skip_dissolve_head(self) -> None:
        self.assertEqual(self._run_case("合成連線1000", "LIVE"), 1)

    def test_bs_never_invokes_skip_dissolve_head(self) -> None:
        self.assertEqual(self._run_case("專題測試1000", "BS"), 0)
        self.assertEqual(self._run_case("氣象BS", ""), 0)

    def test_draft_never_invokes_skip_dissolve_head(self) -> None:
        self.assertEqual(self._run_case("合成連線1000", "LIVE", draft=True), 0)


if __name__ == "__main__":
    unittest.main()
