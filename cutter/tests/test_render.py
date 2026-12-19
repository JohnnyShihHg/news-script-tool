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


if __name__ == "__main__":
    unittest.main()
