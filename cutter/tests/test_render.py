"""Unit tests for GPU CUDA render pipeline, automatic CPU fallback, and multi-span evening render."""
from __future__ import annotations

import subprocess
import sys
import tempfile
import unittest
from pathlib import Path
from unittest import mock

sys.path.insert(0, str(Path(__file__).resolve().parents[1]))

from news_cut import evening, render
from news_cut.recording import Segment


class RenderPipelineTests(unittest.TestCase):
    def setUp(self) -> None:
        render.has_nvenc.cache_clear()
        render.has_cuda_pipeline.cache_clear()

    def tearDown(self) -> None:
        render.has_nvenc.cache_clear()
        render.has_cuda_pipeline.cache_clear()

    def test_resolve_accel_prefers_cuda_without_extra_nvenc_probe(self) -> None:
        with mock.patch.object(render, "has_cuda_pipeline", return_value=True) as m_cuda, \
             mock.patch.object(render, "has_nvenc", return_value=True) as m_nv:
            self.assertEqual(render.resolve_accel("ffmpeg"), (True, True))
            m_cuda.assert_called_once_with("ffmpeg")
            m_nv.assert_not_called()

    def test_resolve_accel_falls_back_to_cpu_nvenc_or_x264(self) -> None:
        with mock.patch.object(render, "has_cuda_pipeline", return_value=False), \
             mock.patch.object(render, "has_nvenc", return_value=True):
            self.assertEqual(render.resolve_accel("ffmpeg"), (True, False))
        with mock.patch.object(render, "has_cuda_pipeline", return_value=False), \
             mock.patch.object(render, "has_nvenc", return_value=False):
            self.assertEqual(render.resolve_accel("ffmpeg"), (False, False))
        self.assertEqual(render.resolve_accel("ffmpeg", nvenc=False), (False, False))

    def test_build_render_cmd_cuda_and_cpu_shapes(self) -> None:
        with tempfile.TemporaryDirectory() as td:
            work = Path(td)
            segs = [Segment(work / "seg1.mp4", 3600.0)]
            out = work / "out.mp4"

            cmd_cuda = render._build_render_cmd(segs, 3610.0, 3630.0, "bar.png", out, work, "ffmpeg", 0, True, True)
            self.assertIn("-hwaccel", cmd_cuda)
            self.assertIn("cuda", cmd_cuda)
            self.assertNotIn("-pix_fmt", cmd_cuda)
            self.assertIn("p3", cmd_cuda)
            self.assertIn("21", cmd_cuda)
            graph_cuda = cmd_cuda[cmd_cuda.index("-filter_complex") + 1]
            self.assertIn("scale_cuda=format=yuv420p,bwdif_cuda=mode=send_frame:parity=tff", graph_cuda)
            self.assertLess(graph_cuda.index("scale_cuda=format=yuv420p"), graph_cuda.index("bwdif_cuda="))
            self.assertIn("overlay_cuda=eof_action=repeat", graph_cuda)

            cmd_cpu = render._build_render_cmd(segs, 3610.0, 3630.0, "bar.png", out, work, "ffmpeg", 0, True, False)
            self.assertNotIn("-hwaccel", cmd_cpu)
            self.assertIn("-pix_fmt", cmd_cpu)
            self.assertIn("p3", cmd_cpu)
            graph_cpu = cmd_cpu[cmd_cpu.index("-filter_complex") + 1]
            self.assertIn("bwdif=mode=send_frame:parity=tff", graph_cpu)
            self.assertIn("overlay=eof_action=repeat:format=yuv420", graph_cpu)

            cmd_x264 = render._build_render_cmd(segs, 3610.0, 3630.0, "bar.png", out, work, "ffmpeg", 0, False, False)
            self.assertIn("libx264", cmd_x264)

    def test_render_runtime_fallback_from_cuda_to_cpu(self) -> None:
        with tempfile.TemporaryDirectory() as td:
            work = Path(td)
            segs = [Segment(work / "seg1.mp4", 3600.0)]
            out = work / "out.mp4"
            seen_cmds: list[list[str]] = []

            def fake_run(cmd, **kwargs):
                seen_cmds.append(list(cmd))
                if len(seen_cmds) == 1:
                    raise subprocess.CalledProcessError(1, cmd)
                return mock.Mock(returncode=0)

            with mock.patch.object(render, "has_cuda_pipeline", return_value=True), \
                 mock.patch.object(render, "has_nvenc", return_value=True), \
                 mock.patch.object(render.subprocess, "run", side_effect=fake_run):
                render.render(segs, 3610.0, 3630.0, "bar.png", out, ffmpeg="ffmpeg")

            self.assertEqual(len(seen_cmds), 2)
            self.assertIn("-hwaccel", seen_cmds[0])
            self.assertNotIn("-hwaccel", seen_cmds[1])
            self.assertIn("h264_nvenc", seen_cmds[1])

    def test_evening_render_spans_cuda_concat_and_fallback(self) -> None:
        with tempfile.TemporaryDirectory() as td:
            work = Path(td)
            segs = [Segment(work / "seg1.mp4", 66000.0)]
            spans = [
                evening.RenderSpan(66010.0, 66040.0, "18:20:10", "18:20:40", ["a"]),
                evening.RenderSpan(66100.0, 66130.0, "18:21:40", "18:22:10", ["b"]),
            ]
            out = work / "evening.mp4"

            cmd = evening._build_render_spans_cmd(segs, spans, "bar.png", out, work, "ffmpeg", 0, True, True)
            self.assertEqual(cmd.count("-hwaccel"), 2)
            self.assertNotIn("-pix_fmt", cmd)
            graph = cmd[cmd.index("-filter_complex") + 1]
            self.assertEqual(graph.count("scale_cuda=format=yuv420p,bwdif_cuda=mode=send_frame:parity=tff"), 2)
            self.assertIn("concat=n=2:v=1:a=1[vc][ac]", graph)
            self.assertIn("[vc][b]overlay_cuda=eof_action=repeat[o]", graph)

            seen_cmds: list[list[str]] = []

            def fake_run(c, **kwargs):
                seen_cmds.append(list(c))
                if len(seen_cmds) == 1:
                    raise subprocess.CalledProcessError(1, c)
                Path(c[-1]).write_bytes(b"ok")
                return mock.Mock(returncode=0)

            with mock.patch.object(render, "has_cuda_pipeline", return_value=True), \
                 mock.patch.object(render, "has_nvenc", return_value=True), \
                 mock.patch.object(evening.subprocess, "run", side_effect=fake_run):
                evening.render_spans(segs, spans, "bar.png", out, ffmpeg="ffmpeg")

            self.assertEqual(len(seen_cmds), 2)
            self.assertIn("-hwaccel", seen_cmds[0])
            self.assertNotIn("-hwaccel", seen_cmds[1])

    def test_cuda_probe_uses_scale_before_bwdif_to_avoid_1088_padding_leak(self) -> None:
        # NVDEC surfaces are 16-aligned (1920x1088); running bwdif_cuda before scale_cuda
        # leaks the 1088 hw_frames_ctx height through overlay_cuda (DAR 30:17, 8 black bottom rows).
        seen: list[list[str]] = []

        def fake_run(cmd, **kwargs):
            seen.append(list(cmd))
            return mock.Mock(returncode=0)

        with mock.patch.object(render.subprocess, "run", side_effect=fake_run):
            self.assertTrue(render.has_cuda_pipeline("ffmpeg"))

        self.assertEqual(len(seen), 1)
        graph = seen[0][seen[0].index("-filter_complex") + 1]
        self.assertIn("scale_cuda=format=yuv420p,bwdif_cuda=mode=send_frame:parity=tff", graph)
        self.assertLess(graph.index("scale_cuda=format=yuv420p"), graph.index("bwdif_cuda="))


class FfmpegTimeoutTests(unittest.TestCase):
    def setUp(self) -> None:
        render.has_nvenc.cache_clear()
        render.has_cuda_pipeline.cache_clear()

    def tearDown(self) -> None:
        render.has_nvenc.cache_clear()
        render.has_cuda_pipeline.cache_clear()

    def _make_fake_popen(self, behave):
        procs = []

        class _FakePopen:
            def __init__(self, args, **kw):
                self.args = [str(a) for a in args]
                self.mode = behave(self.args)
                self.killed = False
                self.reaped = False
                self.timeouts: list[float] = []
                self.returncode = None if self.mode == "hang" else self.mode
                if self.returncode == 0 and self.args[-1].endswith(".mp4"):
                    Path(self.args[-1]).write_bytes(b"OK")
                procs.append(self)

            def _wait_or_timeout(self, timeout):
                if self.returncode is None:
                    if timeout is None:
                        self.kill()
                        raise AssertionError(f"missing timeout for {self.args[:4]}")
                    self.timeouts.append(timeout)
                    raise subprocess.TimeoutExpired(self.args, timeout)
                self.reaped = True

            def communicate(self, input=None, timeout=None):
                self._wait_or_timeout(timeout)
                return ("", "")

            def wait(self, timeout=None):
                self._wait_or_timeout(timeout)
                return self.returncode

            def poll(self):
                return self.returncode

            def kill(self):
                if self.returncode is None:
                    self.killed = True
                    self.returncode = 1

            terminate = kill

            def __enter__(self):
                return self

            def __exit__(self, *_):
                if self.returncode is None:
                    self.kill()
                self.reaped = True

        return _FakePopen, procs

    def test_p1_13_render_timeout_scales_with_duration_and_cleans_up_temp(self) -> None:
        with tempfile.TemporaryDirectory() as td:
            root = Path(td)
            tmp_dir = root / "tmp"
            tmp_dir.mkdir()
            segs = [
                Segment(root / "a.mp4", 36000.0),
                Segment(root / "b.mp4", 36600.0),
                Segment(root / "c.mp4", 37200.0),
            ]
            for s in segs:
                s.path.write_bytes(b"x")

            def measure(sec: float) -> float:
                fake_popen, procs = self._make_fake_popen(lambda cmd: 1 if "lavfi" in cmd else "hang")
                with mock.patch("subprocess.Popen", fake_popen), mock.patch.object(tempfile, "tempdir", str(tmp_dir)):
                    with self.assertRaises(subprocess.TimeoutExpired):
                        render.render(segs, 36010.0, 36010.0 + sec, "bar.png", root / "out.mp4", ffmpeg="ff_scale/ffmpeg.exe")
                hung = [p for p in procs if p.mode == "hang"]
                self.assertTrue(hung)
                for p in hung:
                    self.assertTrue(p.killed and p.reaped)
                self.assertEqual(list(tmp_dir.iterdir()), [])
                return max(hung[-1].timeouts)

            t30 = measure(30.0)
            t900 = measure(900.0)
            self.assertGreaterEqual(t30, 60.0)
            self.assertGreaterEqual(t900, 300.0)
            self.assertGreater(t900, t30)

    def test_p1_13_cuda_timeout_falls_back_to_cpu(self) -> None:
        with tempfile.TemporaryDirectory() as td:
            root = Path(td)
            segs = [Segment(root / "a.mp4", 36000.0)]
            segs[0].path.write_bytes(b"x")
            fake_popen, procs = self._make_fake_popen(
                lambda cmd: 0 if "lavfi" in cmd else ("hang" if "cuda" in cmd else 0)
            )
            with mock.patch("subprocess.Popen", fake_popen):
                out = render.render(segs, 36010.0, 36040.0, "bar.png", root / "out.mp4", ffmpeg="ff_cuda/ffmpeg.exe")
            self.assertEqual(out.read_bytes(), b"OK")
            hung = [p for p in procs if p.mode == "hang"]
            self.assertEqual(len(hung), 1)
            self.assertTrue(hung[0].killed and hung[0].reaped)

    def test_p1_13_preview_marks_timeout_kills_both_children_and_cleans_wave(self) -> None:
        from news_cut import review
        with tempfile.TemporaryDirectory() as td:
            root = Path(td)
            clip = root / "pv.mp4"
            clip.write_bytes(b"x")
            wave = root / "pv.wave.png"
            wave.write_bytes(b"existing-valid")
            seen_wave_tmp: list[Path] = []
            fake_popen, procs = self._make_fake_popen(lambda _cmd: "hang")

            def fake_popen_writing_tmp(cmd, *args, **kwargs):
                if "showwavespic" in " ".join(str(c) for c in cmd):
                    tmp_target = Path(cmd[-1])
                    tmp_target.write_bytes(b"partial")
                    seen_wave_tmp.append(tmp_target)
                return fake_popen(cmd, *args, **kwargs)

            with mock.patch("subprocess.Popen", fake_popen_writing_tmp):
                with self.assertRaises(subprocess.TimeoutExpired):
                    review.preview_marks(clip, "ffmpeg")
            self.assertEqual(len(procs), 2)
            for p in procs:
                self.assertTrue(p.killed and p.reaped)
                self.assertTrue(p.timeouts and max(p.timeouts) <= 7200)
            self.assertTrue(seen_wave_tmp and seen_wave_tmp[0].name.endswith(".part.wave.png"))
            self.assertEqual(list(root.glob("*.part.wave.png")), [])
            self.assertEqual(wave.read_bytes(), b"existing-valid")

    def test_p1_13_index_and_proxy_timeouts_have_sufficient_floor_and_clean_up(self) -> None:
        from news_cut import index, proxy
        with tempfile.TemporaryDirectory() as td:
            root = Path(td)
            seg = Segment(root / "ch04---2026_12_24---10_00_00---.mp4", 36000.0)
            seg.path.write_bytes(b"x")
            tmp_dir = root / "tmp"
            tmp_dir.mkdir()
            fake_popen, procs = self._make_fake_popen(lambda _cmd: "hang")
            with mock.patch("subprocess.Popen", fake_popen), mock.patch.object(tempfile, "tempdir", str(tmp_dir)):
                with self.assertRaises(subprocess.TimeoutExpired):
                    index.index_segment(seg, root / "cache", lambda _p: "", "ff_idx/ffmpeg.exe")
            self.assertEqual(list(tmp_dir.iterdir()), [])
            self.assertEqual(list((root / "cache").glob("*.json")) if (root / "cache").exists() else [], [])
            idx_ff = [p for p in procs if "10_00_00" in " ".join(p.args) and "ffmpeg" in p.args[0]]
            self.assertTrue(idx_ff and max(idx_ff[0].timeouts) >= 120)

            fake_popen2, procs2 = self._make_fake_popen(lambda cmd: 1 if "lavfi" in cmd else "hang")
            with mock.patch("subprocess.Popen", fake_popen2):
                with self.assertRaises(subprocess.TimeoutExpired):
                    proxy.make(seg, root / "p.mp4", "ff_px/ffmpeg.exe")
            px_ff = [p for p in procs2 if p.mode == "hang"]
            self.assertTrue(px_ff and max(px_ff[0].timeouts) >= 180)
            self.assertFalse((root / "p.part.mp4").exists())


if __name__ == "__main__":
    unittest.main()
