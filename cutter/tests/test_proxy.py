"""Unit tests for short-GOP CUDA proxy encoding and keyframe-aligned frame-exact preview_copy."""
from __future__ import annotations

import subprocess
import sys
import tempfile
import unittest
from pathlib import Path
from unittest import mock

sys.path.insert(0, str(Path(__file__).resolve().parents[1]))

from news_cut import proxy, render, review
from news_cut.recording import FRAME, Segment


class ProxyEncodeTests(unittest.TestCase):
    def setUp(self) -> None:
        render.has_nvenc.cache_clear()
        render.has_cuda_pipeline.cache_clear()

    def tearDown(self) -> None:
        render.has_nvenc.cache_clear()
        render.has_cuda_pipeline.cache_clear()

    def test_build_make_cmd_cuda_cpu_and_x264(self) -> None:
        seg = Segment(Path("ch04_seg.mp4"), 36000.0)
        part = Path("out.part.mp4")

        cmd_cuda = proxy._build_make_cmd(seg, part, "ffmpeg", 32, True, True)
        self.assertIn("-hwaccel", cmd_cuda)
        self.assertIn("cuda", cmd_cuda)
        vf_cuda = cmd_cuda[cmd_cuda.index("-vf") + 1]
        self.assertIn("scale_cuda=format=yuv420p,bwdif_cuda=mode=send_frame:parity=tff,scale_cuda=960:540", vf_cuda)
        self.assertIn("h264_nvenc", cmd_cuda)
        self.assertIn("p3", cmd_cuda)
        self.assertEqual(cmd_cuda[cmd_cuda.index("-bf") + 1], "0")
        self.assertEqual(cmd_cuda[cmd_cuda.index("-g") + 1], str(proxy.PROXY_GOP))
        self.assertEqual(cmd_cuda[cmd_cuda.index("-cq") + 1], "32")
        self.assertEqual(cmd_cuda[cmd_cuda.index("-b:v") + 1], "0")

        cmd_cpu = proxy._build_make_cmd(seg, part, "ffmpeg", 36, True, False)
        self.assertNotIn("-hwaccel", cmd_cpu)
        self.assertEqual(cmd_cpu[cmd_cpu.index("-vf") + 1], proxy.VIDEO_FILTER)
        self.assertIn("h264_nvenc", cmd_cpu)
        self.assertEqual(cmd_cpu[cmd_cpu.index("-cq") + 1], "36")
        self.assertEqual(cmd_cpu[cmd_cpu.index("-g") + 1], str(proxy.PROXY_GOP))

        cmd_x264 = proxy._build_make_cmd(seg, part, "ffmpeg", 32, False, False)
        self.assertIn("libx264", cmd_x264)
        self.assertEqual(cmd_x264[cmd_x264.index("-bf") + 1], "0")
        self.assertEqual(cmd_x264[cmd_x264.index("-crf") + 1], "28")
        self.assertEqual(cmd_x264[cmd_x264.index("-g") + 1], str(proxy.PROXY_GOP))
        self.assertEqual(cmd_x264[cmd_x264.index("-keyint_min") + 1], str(proxy.PROXY_GOP))

    def test_make_falls_back_from_cuda_to_cpu_and_replaces_atomically(self) -> None:
        with tempfile.TemporaryDirectory() as td:
            work = Path(td)
            seg = Segment(work / "in.mp4", 36000.0)
            out = work / "proxy" / "in.mp4"
            seen: list[list[str]] = []

            def fake_run(cmd, **kwargs):
                seen.append(list(cmd))
                part = Path(cmd[-1])
                part.write_bytes(b"partial")
                if len(seen) == 1:
                    raise subprocess.CalledProcessError(1, cmd)
                part.write_bytes(b"final-proxy")
                return mock.Mock(returncode=0)

            with mock.patch.object(render, "has_cuda_pipeline", return_value=True), \
                 mock.patch.object(render, "has_nvenc", return_value=True), \
                 mock.patch.object(proxy.subprocess, "run", side_effect=fake_run):
                proxy.make(seg, out, "ffmpeg", nvenc=True, cq=32)

            self.assertEqual(len(seen), 2)
            self.assertIn("-hwaccel", seen[0])
            self.assertNotIn("-hwaccel", seen[1])
            self.assertTrue(out.exists())
            self.assertEqual(out.read_bytes(), b"final-proxy")
            self.assertFalse(out.with_name(out.stem + ".part.mp4").exists())

    def test_make_cleans_part_file_on_failure(self) -> None:
        with tempfile.TemporaryDirectory() as td:
            work = Path(td)
            seg = Segment(work / "in.mp4", 36000.0)
            out = work / "proxy" / "in.mp4"

            def fake_run(cmd, **kwargs):
                Path(cmd[-1]).write_bytes(b"broken")
                raise subprocess.CalledProcessError(1, cmd)

            with mock.patch.object(proxy.subprocess, "run", side_effect=fake_run):
                with self.assertRaises(subprocess.CalledProcessError):
                    proxy.make(seg, out, "ffmpeg", nvenc=False, cq=32, cuda=False)

            self.assertFalse(out.exists())
            self.assertFalse(out.with_name(out.stem + ".part.mp4").exists())


class PreviewCopyAlignmentTests(unittest.TestCase):
    def test_preview_copy_snaps_back_to_g15_keyframe_and_reports_first_pts(self) -> None:
        with tempfile.TemporaryDirectory() as td:
            work = Path(td)
            seg = Segment(work / "seg1.mp4", 36000.0)
            out = work / "pv.mp4"
            a = 36000.0 + 37 * FRAME
            b = a + 100 * FRAME
            k30 = 30 * FRAME
            ff_cmds: list[list[str]] = []

            def fake_run(cmd, **kwargs):
                ff_cmds.append(list(cmd))
                return mock.Mock(returncode=0)

            with mock.patch.object(review, "ffprobe_keyframes", return_value=[0.0, 15 * FRAME, k30, 45 * FRAME]), \
                 mock.patch.object(review, "first_video_pts", return_value=0.019), \
                 mock.patch.object(review.subprocess, "run", side_effect=fake_run):
                res = review.preview_copy([seg], a, b, out, "ffmpeg")

            self.assertEqual(res["out"], out)
            self.assertAlmostEqual(res["start"], 36000.0 + k30, places=5)
            # 37 - 30 = 7 extra leading frames + 100 requested frames
            self.assertEqual(res["frames"], 107)
            self.assertEqual(res["first_pts"], 0.019)
            self.assertEqual(len(ff_cmds), 1)
            self.assertEqual(ff_cmds[0][ff_cmds[0].index("-frames:v") + 1], "107")

    def test_preview_copy_old_g1_proxy_adds_zero_leading_frames(self) -> None:
        with tempfile.TemporaryDirectory() as td:
            work = Path(td)
            seg = Segment(work / "seg1.mp4", 36000.0)
            out = work / "pv.mp4"
            a = 36000.0 + 37 * FRAME
            b = a + 90 * FRAME

            with mock.patch.object(review, "ffprobe_keyframes", return_value=[36 * FRAME, 37 * FRAME, 38 * FRAME]), \
                 mock.patch.object(review, "first_video_pts", return_value=0.0), \
                 mock.patch.object(review.subprocess, "run", return_value=mock.Mock(returncode=0)) as m_run:
                res = review.preview_copy([seg], a, b, out, "ffmpeg")

            self.assertAlmostEqual(res["start"], a, places=5)
            self.assertEqual(res["frames"], 90)
            self.assertEqual(res["first_pts"], 0.0)
            cmd = m_run.call_args.args[0]
            self.assertEqual(cmd[cmd.index("-frames:v") + 1], "90")

    def test_preview_copy_at_segment_start_skips_ffprobe_keyframes(self) -> None:
        with tempfile.TemporaryDirectory() as td:
            work = Path(td)
            seg = Segment(work / "seg1.mp4", 36000.0)
            out = work / "pv.mp4"
            a = 36000.0
            b = a + 60 * FRAME

            with mock.patch.object(review, "ffprobe_keyframes") as m_kf, \
                 mock.patch.object(review, "first_video_pts", return_value=0.0), \
                 mock.patch.object(review.subprocess, "run", return_value=mock.Mock(returncode=0)):
                res = review.preview_copy([seg], a, b, out, "ffmpeg")

            m_kf.assert_not_called()
            self.assertEqual(res["start"], 36000.0)
            self.assertEqual(res["frames"], 60)

    def test_preview_copy_falls_back_to_reencode_when_ffprobe_unavailable(self) -> None:
        with tempfile.TemporaryDirectory() as td:
            work = Path(td)
            seg = Segment(work / "seg1.mp4", 36000.0)
            out = work / "pv.mp4"
            a = 36000.0 + 37 * FRAME
            b = a + 90 * FRAME

            with mock.patch.object(review, "ffprobe_keyframes", side_effect=FileNotFoundError("ffprobe")), \
                 mock.patch.object(review, "preview", return_value=out) as m_prev:
                res = review.preview_copy([seg], a, b, out, "ffmpeg")

            m_prev.assert_called_once_with([seg], a, b, out, "ffmpeg")
            self.assertEqual(res["out"], out)
            self.assertAlmostEqual(res["start"], a, places=5)
            self.assertEqual(res["frames"], 90)
            self.assertEqual(res["first_pts"], 0.0)

    def test_first_video_pts_and_preview_marks_offset(self) -> None:
        fake_probe = mock.Mock(stdout="0.019000\n0.052367\n")
        with mock.patch.object(review.subprocess, "run", return_value=fake_probe):
            self.assertEqual(review.first_video_pts(Path("pv.mp4"), r"C:\tools\ffmpeg.exe"), 0.019)

        with mock.patch.object(review.subprocess, "run", side_effect=FileNotFoundError("ffprobe")):
            self.assertEqual(review.first_video_pts(Path("pv.mp4"), "ffmpeg"), 0.0)

        # Scene cut at frame 10 with first_pts=0.019 -> pts_time = 0.019 + 10 * FRAME should map to frame 10 (not 11)
        t10 = 0.019 + 10 * FRAME
        p_scene = mock.Mock(communicate=mock.Mock(return_value=("", f"[Parsed_showinfo] n:10 pts_time:{t10:.6f}\n")))
        p_wave = mock.Mock(communicate=mock.Mock(return_value=(b"", b"")), returncode=0)
        with mock.patch.object(review.subprocess, "Popen", side_effect=[p_scene, p_wave]), \
             mock.patch.object(review, "first_video_pts", return_value=0.019):
            marks = review.preview_marks(Path("pv.mp4"), "ffmpeg")
        self.assertEqual(marks["cuts"], [10])


if __name__ == "__main__":
    unittest.main()
