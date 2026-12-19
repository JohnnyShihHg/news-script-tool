"""Unit tests for cross-segment preview/thumbs ffmpeg forwarding and keyframe_before ffprobe handling."""
from __future__ import annotations

import sys
import tempfile
import unittest
from pathlib import Path
from unittest import mock

sys.path.insert(0, str(Path(__file__).resolve().parents[1]))

from news_cut import recording, review
from news_cut.recording import Segment


class ThumbsFfprobeTests(unittest.TestCase):
    def test_preview_forwards_ffmpeg_to_open_range_args(self) -> None:
        custom_ffmpeg = r"C:\custom\ffmpeg\bin\ffmpeg.exe"
        with tempfile.TemporaryDirectory() as td:
            work = Path(td)
            segs = [
                Segment(work / "seg1.mp4", 68400.0),
                Segment(work / "seg2.mp4", 69000.0),
            ]
            out = work / "preview.mp4"
            with mock.patch.object(review, "has_nvenc", return_value=False), \
                 mock.patch.object(review, "open_range_args", return_value=["-i", "in.mp4"]) as m_open, \
                 mock.patch.object(review.subprocess, "run", return_value=mock.Mock(returncode=0)) as m_run:
                res = review.preview(segs, 68906.118, 69063.309, out, ffmpeg=custom_ffmpeg)

            self.assertEqual(res, out)
            m_open.assert_called_once_with(segs, 68906.118, 69063.309, mock.ANY, skip_ahead=True, ffmpeg=custom_ffmpeg)
            m_run.assert_called_once()
            self.assertEqual(m_run.call_args.args[0][0], custom_ffmpeg)

    def test_thumbs_forwards_ffmpeg_to_open_range_args(self) -> None:
        custom_ffmpeg = r"C:\custom\ffmpeg\bin\ffmpeg.exe"
        with tempfile.TemporaryDirectory() as td:
            work = Path(td)
            segs = [
                Segment(work / "seg1.mp4", 68400.0),
                Segment(work / "seg2.mp4", 69000.0),
            ]
            out_dir = work / "thumbs"
            with mock.patch.object(review, "open_range_args", return_value=["-i", "in.mp4"]) as m_open, \
                 mock.patch.object(review.subprocess, "run", return_value=mock.Mock(returncode=0)) as m_run:
                items = review.thumbs(segs, 68906.118, 69063.309, 24, out_dir, ffmpeg=custom_ffmpeg)

            self.assertEqual(items, [])
            m_open.assert_called_once_with(segs, 68906.118, 69063.309, mock.ANY, skip_ahead=True, ffmpeg=custom_ffmpeg)
            m_run.assert_called_once()
            self.assertEqual(m_run.call_args.args[0][0], custom_ffmpeg)

    def test_keyframe_before_invokes_sibling_ffprobe(self) -> None:
        custom_ffmpeg = r"C:\custom\ffmpeg\bin\ffmpeg.exe"
        expected_probe = str(Path(custom_ffmpeg).with_name("ffprobe.exe"))
        fake_res = mock.Mock(stdout="40.000,\n43.500\n46.000\n")
        with mock.patch.object(recording.subprocess, "run", return_value=fake_res) as m_run:
            kf = recording.keyframe_before(Path("seg1.mp4"), 45.0, ffmpeg=custom_ffmpeg)

        self.assertEqual(kf, 43.5)
        m_run.assert_called_once()
        cmd = m_run.call_args.args[0]
        self.assertEqual(cmd[0], expected_probe)

    def test_keyframe_before_returns_zero_when_ffprobe_missing(self) -> None:
        with mock.patch.object(
            recording.subprocess,
            "run",
            side_effect=FileNotFoundError(2, "The system cannot find the file specified", "ffprobe"),
        ):
            kf = recording.keyframe_before(Path("seg1.mp4"), 45.0, ffmpeg="ffmpeg")

        self.assertEqual(kf, 0.0)

    def test_open_range_args_cross_segment_forwards_ffmpeg_to_keyframe_before(self) -> None:
        custom_ffmpeg = r"C:\custom\ffmpeg\bin\ffmpeg.exe"
        expected_probe = str(Path(custom_ffmpeg).with_name("ffprobe.exe"))
        fake_res = mock.Mock(stdout="500.000\n")
        with tempfile.TemporaryDirectory() as td:
            work = Path(td)
            segs = [
                Segment(work / "seg1.mp4", 68400.0),
                Segment(work / "seg2.mp4", 69000.0),
            ]
            with mock.patch.object(recording.subprocess, "run", return_value=fake_res) as m_run:
                args = recording.open_range_args(segs, 68906.118, 69063.309, work, skip_ahead=True, ffmpeg=custom_ffmpeg)

        m_run.assert_called_once()
        self.assertEqual(m_run.call_args.args[0][0], expected_probe)
        self.assertEqual(args[:4], ["-f", "concat", "-safe", "0"])


if __name__ == "__main__":
    unittest.main()
