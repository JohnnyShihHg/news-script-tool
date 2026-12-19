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

    def test_preview_not_ready_reason_reports_unsettled_and_missing_segments(self) -> None:
        from datetime import date, datetime
        day = date(2026, 12, 19)
        seg = Segment(Path("split836.mp4"), 21 * 3600 + 21 * 60)  # 21:21:00 ～ 21:31:00
        lo, hi = 21 * 3600 + 22 * 60 + 37, 21 * 3600 + 23 * 60 + 23
        # 21:28:45 還在錄影中（要到 21:31:30 才封檔穩定）
        msg = review.preview_not_ready_reason([seg], lo, hi, day, datetime(2026, 12, 19, 21, 28, 45), settle=30)
        self.assertIn("還沒有資料", msg)
        self.assertIn("21:31", msg)
        # 21:31:35 已封檔穩定 → 準備好（回空字串）
        self.assertEqual(review.preview_not_ready_reason([seg], lo, hi, day, datetime(2026, 12, 19, 21, 31, 35), settle=30), "")
        # 跨午夜 24 節（00:01:00 ～ 00:11:00）於 00:05 尚未封檔 → 顯示 00:11
        seg_24 = Segment(Path("split_24.mp4"), 24 * 3600 + 60)
        msg_24 = review.preview_not_ready_reason(
            [seg_24], 24 * 3600 + 120, 24 * 3600 + 180, day, datetime(2026, 12, 20, 0, 5, 0), settle=30
        )
        self.assertIn("還沒有資料", msg_24)
        self.assertIn("00:11", msg_24)
        # 尚無涵蓋檔案但屬即時時段 → 提示尚未錄完封檔
        self.assertIn("尚未錄完封檔", review.preview_not_ready_reason([], lo, hi, day, datetime(2026, 12, 19, 21, 28, 45), settle=30))
        # 較早時段缺檔 → 提示找不到涵蓋錄影檔
        self.assertIn("找不到涵蓋", review.preview_not_ready_reason([], lo, hi, day, datetime(2026, 12, 19, 23, 0, 0), settle=30))

    def test_preview_and_thumbs_translate_ffmpeg_moov_error_to_friendly_message(self) -> None:
        import subprocess
        with tempfile.TemporaryDirectory() as td:
            work = Path(td)
            segs = [Segment(work / "seg1.mp4", 68400.0)]
            err = subprocess.CalledProcessError(
                1, ["ffmpeg.exe", "-i", "seg1.mp4"], stderr="[mov,mp4,m4a] moov atom not found\nseg1.mp4: Invalid data found when processing input\n"
            )
            with mock.patch.object(review, "has_nvenc", return_value=False), \
                 mock.patch.object(review, "open_range_args", return_value=["-i", "in.mp4"]), \
                 mock.patch.object(review.subprocess, "run", side_effect=err):
                with self.assertRaises(RuntimeError) as cm1:
                    review.preview(segs, 68500.0, 68530.0, work / "pv.mp4", ffmpeg="ffmpeg")
                self.assertIn("還沒有完整資料", str(cm1.exception))
                self.assertNotIn("Command '[", str(cm1.exception))
                with self.assertRaises(RuntimeError) as cm2:
                    review.thumbs(segs, 68500.0, 68530.0, 12, work / "th", ffmpeg="ffmpeg")
                self.assertIn("還沒有完整資料", str(cm2.exception))
                self.assertNotIn("Command '[", str(cm2.exception))


if __name__ == "__main__":
    unittest.main()
