"""Unit tests for Silero VAD ONNX guardrail, gap-cut scoring, and cutting.py integration."""
from __future__ import annotations

import os
import sys
import tempfile
import unittest
from datetime import datetime
from pathlib import Path
from unittest import mock

sys.path.insert(0, str(Path(__file__).resolve().parents[1]))

from news_cut import auto, cutting, headmatch, sources, vad
from news_cut.cut_config import DEFAULTS, Record
from news_cut.index import Row
from news_cut.recording import FRAME, Segment


def _row(t: float, bar: str = "", *, has_bar: bool = True, blue_tag: bool = False, credit: str = "") -> Row:
    return Row(
        t=t,
        bar=bar,
        blue_tag=blue_tag,
        left_tag=False,
        has_bar=has_bar,
        dual=False,
        credit=credit,
    )


class VadModelDiscoveryAndFallbackTests(unittest.TestCase):
    def test_find_vad_model_priority_and_missing(self) -> None:
        with tempfile.TemporaryDirectory() as td:
            root = Path(td).resolve()
            env_dir = root / "env_models"
            env_dir.mkdir()
            env_model = env_dir / "silero_vad.onnx"
            env_model.write_bytes(b"fake-onnx")
            custom_onnx = root / "custom.onnx"
            custom_onnx.write_bytes(b"custom-onnx")

            with mock.patch.dict(os.environ, {"NEWS_CUT_MODELS": str(env_dir)}, clear=False):
                self.assertEqual(vad.find_vad_model(), env_model)

            with mock.patch.dict(os.environ, {"NEWS_CUT_MODELS": str(custom_onnx)}, clear=False):
                self.assertEqual(vad.find_vad_model(), custom_onnx)

            # Runtime sibling fallback when NEWS_CUT_MODELS is unset
            rt_dir = root / "runtime"
            (rt_dir / "python").mkdir(parents=True)
            (rt_dir / "models").mkdir(parents=True)
            fake_py = rt_dir / "python" / "python.exe"
            fake_py.write_bytes(b"")
            rt_model = rt_dir / "models" / "silero_vad.onnx"
            rt_model.write_bytes(b"rt-onnx")
            with (
                mock.patch.dict(os.environ, {"NEWS_CUT_MODELS": ""}, clear=False),
                mock.patch.object(vad.sys, "executable", str(fake_py)),
            ):
                self.assertEqual(vad.find_vad_model(), rt_model)

            # Missing everywhere -> None
            empty_py = root / "empty" / "python" / "python.exe"
            empty_py.parent.mkdir(parents=True)
            empty_py.write_bytes(b"")
            with (
                mock.patch.dict(os.environ, {"NEWS_CUT_MODELS": str(root / "missing")}, clear=False),
                mock.patch.object(vad.sys, "executable", str(empty_py)),
                mock.patch.object(vad, "__file__", str(root / "pkg" / "news_cut" / "vad.py")),
            ):
                self.assertIsNone(vad.find_vad_model())

    def test_speech_segments_degraded_returns_none_with_zero_ffmpeg_calls(self) -> None:
        segs = [Segment(Path("seg.mp4"), 100.0)]
        with mock.patch.object(vad.subprocess, "run") as m_run:
            self.assertIsNone(vad.speech_segments([], 100.0, 105.0))
            self.assertIsNone(vad.speech_segments(segs, 105.0, 105.0))
            self.assertIsNone(vad.speech_segments(segs, 106.0, 105.0))
            with mock.patch.object(vad, "np", None):
                self.assertIsNone(vad.speech_segments(segs, 100.0, 105.0))
            with mock.patch.object(vad, "ort", None):
                self.assertIsNone(vad.speech_segments(segs, 100.0, 105.0))
            with mock.patch.object(vad, "find_vad_model", return_value=None):
                self.assertIsNone(vad.speech_segments(segs, 100.0, 105.0))
            m_run.assert_not_called()

    def test_speech_segments_handles_ffmpeg_error_cleanly(self) -> None:
        segs = [Segment(Path("seg.mp4"), 100.0)]
        with (
            mock.patch.object(vad, "np", object()),
            mock.patch.object(vad, "ort", object()),
            mock.patch.object(vad, "find_vad_model", return_value=Path("silero_vad.onnx")),
            mock.patch.object(vad, "open_range_args", return_value=["-i", "seg.mp4"]),
        ):
            with mock.patch.object(vad.subprocess, "run", side_effect=OSError("no ffmpeg")):
                self.assertIsNone(vad.speech_segments(segs, 101.0, 105.0))
            with mock.patch.object(vad.subprocess, "run", return_value=mock.Mock(returncode=1, stdout=b"")):
                self.assertIsNone(vad.speech_segments(segs, 101.0, 105.0))
            with mock.patch.object(vad.subprocess, "run", return_value=mock.Mock(returncode=0, stdout=b"")):
                self.assertIsNone(vad.speech_segments(segs, 101.0, 105.0))


class VadLogicAndAnchoringTests(unittest.TestCase):
    def test_merge_speech_probs_hysteresis_and_clamping(self) -> None:
        # 512 samples/window = 0.032s. 100 windows = 3.2s (51200 samples).
        # Brief 2-window dip (< 120ms = 4 windows) stays merged; 5-window silence (>= 120ms) splits.
        probs = [0.05] * 10 + [0.85] * 10 + [0.40] * 2 + [0.80] * 8 + [0.10] * 10 + [0.90] * 2 + [0.10] * 58
        spans = vad._merge_speech_probs(probs, actual_lo=100.0, hi=103.0, n_samples=len(probs) * 512)
        # First burst (windows 10..30) merged despite brief dip; trailing 2-window blip (64ms < 120ms) ignored.
        self.assertEqual(len(spans), 1)
        self.assertAlmostEqual(spans[0][0], 100.32, places=2)
        self.assertAlmostEqual(spans[0][1], 100.96, places=2)

    @unittest.skipIf(vad.np is None, "numpy not installed")
    def test_speech_segments_anchors_actual_lo_and_rolls_64_context(self) -> None:
        segs = [Segment(Path("seg.mp4"), 100.0)]
        # Request lo=98.0 (< seg.start=100.0): actual_lo must clamp to 100.0!
        n_samples = 16000  # 1.0s = 32 windows (last window zero-padded)
        pcm = vad.np.arange(n_samples, dtype=vad.np.float32).tobytes()
        recorded_inputs: list[tuple] = []
        open_calls: list[tuple[float, float]] = []

        class FakeSess:
            def run(self, _out, feed):
                x = feed["input"]
                st = feed["state"]
                sr = feed["sr"]
                recorded_inputs.append((x.shape, str(x.dtype), st.shape, str(st.dtype), int(sr), x.copy()))
                idx = len(recorded_inputs) - 1
                prob = 0.9 if 5 <= idx < 15 else 0.05
                return vad.np.array([[prob]], dtype=vad.np.float32), st

        fake_ort = mock.Mock()
        fake_ort.InferenceSession.return_value = FakeSess()

        def fake_open_range(_segs, a, b, _work, **_kw):
            open_calls.append((a, b))
            return ["-i", "seg.mp4"]

        with (
            mock.patch.object(vad, "ort", fake_ort),
            mock.patch.object(vad, "find_vad_model", return_value=Path("silero_vad.onnx")),
            mock.patch.object(vad, "open_range_args", side_effect=fake_open_range),
            mock.patch.object(vad.subprocess, "run", return_value=mock.Mock(returncode=0, stdout=pcm)),
        ):
            spans = vad.speech_segments(segs, 98.0, 101.0, "ffmpeg")

        self.assertEqual(len(open_calls), 1)
        self.assertAlmostEqual(open_calls[0][0], 100.0, places=6)
        self.assertAlmostEqual(open_calls[0][1], 101.0, places=6)
        self.assertGreater(len(recorded_inputs), 1)
        self.assertEqual(recorded_inputs[0][0], (1, 576))
        self.assertEqual(recorded_inputs[0][1], "float32")
        self.assertEqual(recorded_inputs[0][2], (2, 1, 128))
        self.assertEqual(recorded_inputs[0][3], "float32")
        self.assertEqual(recorded_inputs[0][4], 16000)
        # Window 1's leading 64 context samples must equal window 0's trailing 64 samples.
        self.assertTrue(vad.np.allclose(recorded_inputs[1][5][0, :64], recorded_inputs[0][5][0, -64:]))
        self.assertEqual(len(spans), 1)
        self.assertAlmostEqual(spans[0][0], 100.0 + (5 * 512) / 16000, places=2)
        self.assertAlmostEqual(spans[0][1], 100.0 + (15 * 512) / 16000, places=2)

        # Mid-frame lo > seg.start snaps to exact FRAME grid matching open_range_args
        raw_lo = 100.0 + 300 * FRAME + 0.004
        expected_lo = 100.0 + 300 * FRAME
        open_calls.clear()
        with (
            mock.patch.object(vad, "ort", fake_ort),
            mock.patch.object(vad, "find_vad_model", return_value=Path("silero_vad.onnx")),
            mock.patch.object(vad, "open_range_args", side_effect=fake_open_range),
            mock.patch.object(vad.subprocess, "run", return_value=mock.Mock(returncode=0, stdout=pcm)),
        ):
            vad.speech_segments(segs, raw_lo, raw_lo + 1.0, "ffmpeg")
        self.assertAlmostEqual(open_calls[0][0], expected_lo, places=6)

    def test_pick_gap_cut_prefers_non_speech_and_falls_back(self) -> None:
        spans = [(100.0, 102.0), (103.0, 105.0)]
        # 101.2 is closer to target 101.3, but 102.4 is in a silent gap.
        self.assertEqual(vad.pick_gap_cut([101.2, 102.4], spans, target=101.3), 102.4)
        # pick="last" prefers last gap cut over later mid-speech cut
        self.assertEqual(vad.pick_gap_cut([101.0, 102.5, 104.0], spans, pick="last"), 102.5)
        # Fallback when spans is None or all candidates are inside speech
        self.assertEqual(vad.pick_gap_cut([101.2, 103.8], None, target=101.3), 101.2)
        self.assertEqual(vad.pick_gap_cut([101.2, 103.8], spans, target=101.3), 101.2)
        self.assertEqual(vad.pick_gap_cut([101.2, 103.8], spans, pick="last"), 103.8)

    def test_guard_end_tail_all_scenarios(self) -> None:
        # 1. Mid-speech tail extend + note
        new_end, delta = vad.guard_end_tail(100.0, [(98.0, 100.45)], hard_ceiling=101.0)
        self.assertAlmostEqual(new_end, 100.6, places=3)
        self.assertAlmostEqual(delta, 0.6, places=3)

        # 2. hard_ceiling collision blocks extend
        new_end, delta = vad.guard_end_tail(100.0, [(98.0, 100.45)], hard_ceiling=100.5)
        self.assertEqual((new_end, delta), (100.0, 0.0))

        # 3. Continuous speech > 0.8s blocks extend (e.g. foreign voiceover)
        new_end, delta = vad.guard_end_tail(100.0, [(98.0, 102.5)], hard_ceiling=105.0)
        self.assertEqual((new_end, delta), (100.0, 0.0))

        # 4. Outside speech / spans is None / tiny delta (< 0.05s) -> no change
        self.assertEqual(vad.guard_end_tail(100.0, None), (100.0, 0.0))
        self.assertEqual(vad.guard_end_tail(100.0, [(98.0, 99.9)]), (100.0, 0.0))
        self.assertEqual(vad.guard_end_tail(100.0, [(98.0, 100.01)]), (100.0, 0.0))

    def test_guard_end_tail_exact_float_boundaries_rollover_and_ceiling(self) -> None:
        # Exact s1 - end == 0.8 at 24:00 rollover (86400.8 - 86400.0 has +2.9e-12 IEEE-754 drift)
        self.assertEqual(vad.guard_end_tail(86400.0, [(86398.0, 86400.8)]), (86400.8, 0.8))
        # Exact hard_ceiling == s1 + pad (100.45 + 0.15 == 100.60000000000001)
        self.assertEqual(
            vad.guard_end_tail(100.0, [(98.0, 100.45)], hard_ceiling=100.6),
            (100.6, 0.6),
        )


class CuttingVadIntegrationTests(unittest.TestCase):
    def _dummy_tape(self, seconds: float = 65.0) -> sources.Tape:
        return sources.Tape(
            file="20261219\\synth.mxf",
            seconds=seconds,
            modified=datetime(2026, 12, 19, 10, 0, 0),
            head_offset=0.0,
            head=bytes([42] * (headmatch.W * headmatch.H)),
        )

    def test_cut_by_head_vad_extend_ceiling_and_gap_pick(self) -> None:
        segs = [Segment(Path("seg.mp4"), 900.0)]
        tape = self._dummy_tape(65.0)  # start=1000.0 -> default end=1060.0, tape_cap=1065.0
        texts = cutting.Texts(bars=["合成測試標題"], tops=[])
        rows = [_row(1002.0, "合成測試標題")]
        cfg = dict(DEFAULTS, head_repeat=False, end_snap=True)

        # Scenario 1: mid-speech tail extend + note
        rec1 = Record(slug="合成護欄延伸1000", written="10:00:00", tape_file=tape.file, tape_seconds=tape.seconds)
        with (
            mock.patch.object(auto, "find_head", return_value=[headmatch.HeadMatch(1000.0, 0.99, -1.0, -1.0)]),
            mock.patch.object(cutting, "_changes", return_value=[]),
            mock.patch.object(cutting, "change_runs", return_value=[]),
            mock.patch.object(cutting.vad, "speech_segments", return_value=[(1058.5, 1060.45)]) as m_vad,
        ):
            ok = cutting.cut_by_head(rec1, rows, segs, tape, texts, 990.0, 1020.0, {}, cfg)
        self.assertTrue(ok)
        self.assertEqual(m_vad.call_count, 1)
        self.assertAlmostEqual(rec1.end, 1060.6, places=3)
        self.assertIn("語音護欄微調 +0.6s，避免削尾音", rec1.notes)

        # Scenario 2: start + length_max hard_ceiling blocks extend into NOCLIP
        long_tape = self._dummy_tape(seconds=335.0)  # default end = 1000 + 330 = 1330 = start + length_max
        rec2 = Record(slug="合成上限擋住1000", written="10:00:00", tape_file=long_tape.file, tape_seconds=long_tape.seconds)
        with (
            mock.patch.object(auto, "find_head", return_value=[headmatch.HeadMatch(1000.0, 0.99, -1.0, -1.0)]),
            mock.patch.object(cutting, "_changes", return_value=[]),
            mock.patch.object(cutting, "change_runs", return_value=[]),
            mock.patch.object(cutting.vad, "speech_segments", return_value=[(1328.0, 1330.3)]),
        ):
            ok2 = cutting.cut_by_head(rec2, rows, segs, long_tape, texts, 990.0, 1020.0, {}, cfg)
        self.assertTrue(ok2)
        self.assertEqual(rec2.reason, "")
        self.assertAlmostEqual(rec2.end, 1330.0, places=3)
        self.assertFalse(any("語音護欄微調" in n for n in rec2.notes))

        # Scenario 3: multi-candidate end_snap picks silent gap cut (1060.6 instead of mid-speech 1059.9)
        rec3 = Record(slug="合成多候選挑停頓1000", written="10:00:00", tape_file=tape.file, tape_seconds=tape.seconds)
        runs = [(1060.0, 1060.0, True), (1060.7, 1060.7, True)]  # cuts = [1059.9, 1060.6]
        with (
            mock.patch.object(auto, "find_head", return_value=[headmatch.HeadMatch(1000.0, 0.99, -1.0, -1.0)]),
            mock.patch.object(cutting, "_changes", return_value=[]),
            mock.patch.object(cutting, "change_runs", return_value=runs),
            mock.patch.object(cutting.vad, "speech_segments", return_value=[(1058.5, 1060.3)]) as m_vad3,
        ):
            ok3 = cutting.cut_by_head(rec3, rows, segs, tape, texts, 990.0, 1020.0, {}, cfg)
        self.assertTrue(ok3)
        self.assertEqual(m_vad3.call_count, 1)
        self.assertAlmostEqual(rec3.end, 1060.6, places=3)

    def test_cut_points_vad_gap_pick_and_tail_guard(self) -> None:
        bar = "合成測試標題條內容一二三四"
        segs = [Segment(Path("seg.mp4"), 900.0)]
        texts = cutting.Texts(bars=[bar], tops=[])
        rows = [_row(1002.0, bar), _row(1010.0, bar), _row(1053.0, bar)]
        cfg = dict(DEFAULTS, end_from="picture", tail_seconds=[5.0], rise_check=False, edge_change_min=0.0)
        # start=1000.0, want=1055.0; candidate end cuts [1054.8, 1055.6], where 1054.8 is mid-speech and 1055.6 is silent.
        runs = [(999.8, 999.8, True), (1054.9, 1054.9, True), (1055.7, 1055.7, True)]
        rec = Record(slug="合成標題條選停頓1000", written="10:00:00", tape_file="", tape_seconds=60.0)
        with (
            mock.patch.object(cutting, "_changes", return_value=[]),
            mock.patch.object(cutting, "change_runs", return_value=runs),
            mock.patch.object(cutting, "scene_peaks", return_value=[]),
            mock.patch.object(cutting.vad, "speech_segments", return_value=[(1053.5, 1055.2)]),
        ):
            cutting.cut_points(rec, rows, segs, texts, [], 990.0, 1070.0, {}, cfg, tape=None)
        self.assertAlmostEqual(rec.end, 1055.6, places=3)

        # Single picture cut at 1055.0 mid-speech [(1053.5, 1055.4)] -> guarded to 1055.55 (+0.6s)
        rec2 = Record(slug="合成標題條護欄1000", written="10:00:00", tape_file="", tape_seconds=60.0)
        runs2 = [(999.8, 999.8, True), (1055.1, 1055.1, True)]
        with (
            mock.patch.object(cutting, "_changes", return_value=[]),
            mock.patch.object(cutting, "change_runs", return_value=runs2),
            mock.patch.object(cutting, "scene_peaks", return_value=[]),
            mock.patch.object(cutting.vad, "speech_segments", return_value=[(1053.5, 1055.4)]),
        ):
            cutting.cut_points(rec2, rows, segs, texts, [], 990.0, 1070.0, {}, cfg, tape=None)
        self.assertAlmostEqual(rec2.end, 1055.55, places=3)
        self.assertIn("語音護欄微調 +0.6s，避免削尾音", rec2.notes)

    def test_cut_live_vad_gap_pick_and_tail_guard(self) -> None:
        bar = "合成現場連線標題內容測試"
        other = "合成下一則完全無關新聞標題"
        segs = [Segment(Path("seg.mp4"), 900.0)]
        texts = cutting.Texts(bars=[bar], tops=[])
        cfg = dict(DEFAULTS, live_start="story")
        rows = [
            _row(1000.0, bar),
            _row(1030.0, bar),
            _row(1036.0, other),
        ]
        rec = Record(slug="合成連線護欄1000", written="10:00:00")
        # Two big cuts at end: 1034.0 (silent gap) and 1035.2 (mid-speech), then next story bar at hi=1036.0.
        with (
            mock.patch.object(
                cutting,
                "_transitions",
                side_effect=[[(999.8, 999.9, 30.0)], [(1034.0, 1034.1, 32.0), (1035.2, 1035.3, 32.0)]],
            ),
            mock.patch.object(cutting.vad, "speech_segments", return_value=[(1034.5, 1035.7)]),
        ):
            cutting.cut_live(rec, rows, segs, texts, [], 990.0, 1050.0, {}, cfg, early=False)
        self.assertAlmostEqual(rec.end, 1034.0, places=3)

        # Single cut at 1034.2 inside speech (1032.5, 1034.6), hi=1036.0 -> guarded to 1034.75 (+0.6s)
        rec2 = Record(slug="合成連線微調1000", written="10:00:00")
        with (
            mock.patch.object(
                cutting,
                "_transitions",
                side_effect=[[(999.8, 999.9, 30.0)], [(1034.2, 1034.3, 32.0)]],
            ),
            mock.patch.object(cutting.vad, "speech_segments", return_value=[(1032.5, 1034.6)]),
        ):
            cutting.cut_live(rec2, rows, segs, texts, [], 990.0, 1050.0, {}, cfg, early=False)
        self.assertAlmostEqual(rec2.end, 1034.75, places=3)
        self.assertIn("語音護欄微調 +0.6s，避免削尾音", rec2.notes)

        # Ceiling at hi=1036.0 blocks extension if new_end > hi
        rec3 = Record(slug="合成連線撞天花板1000", written="10:00:00")
        with (
            mock.patch.object(
                cutting,
                "_transitions",
                side_effect=[[(999.8, 999.9, 30.0)], [(1035.6, 1035.7, 32.0)]],
            ),
            mock.patch.object(cutting.vad, "speech_segments", return_value=[(1033.0, 1036.1)]),
        ):
            cutting.cut_live(rec3, rows, segs, texts, [], 990.0, 1050.0, {}, cfg, early=False)
        self.assertAlmostEqual(rec3.end, 1035.6, places=3)
        self.assertFalse(any("語音護欄微調" in n for n in rec3.notes))


class RealSileroVadSmokeTests(unittest.TestCase):
    @unittest.skipUnless(
        vad.np is not None and vad.ort is not None and vad.find_vad_model() is not None,
        "silero_vad.onnx / onnxruntime / numpy not available",
    )
    def test_real_silero_vad_onnx_inference_smoke(self) -> None:
        model = vad.find_vad_model()
        sess = vad.ort.InferenceSession(str(model), providers=["CPUExecutionProvider"])
        x = vad.np.zeros((1, vad.CONTEXT_SAMPLES + vad.WINDOW_SAMPLES), dtype=vad.np.float32)
        state = vad.np.zeros(vad.STATE_SHAPE, dtype=vad.np.float32)
        sr = vad.np.array(vad.SAMPLE_RATE, dtype=vad.np.int64)
        out, next_state = sess.run(None, {"input": x, "state": state, "sr": sr})
        prob = float(vad.np.asarray(out).reshape(-1)[0])
        self.assertGreaterEqual(prob, 0.0)
        self.assertLessEqual(prob, 1.0)
        self.assertEqual(tuple(next_state.shape), vad.STATE_SHAPE)


if __name__ == "__main__":
    unittest.main()
