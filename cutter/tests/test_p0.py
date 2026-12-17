"""Regression tests for P0 cutter fixes: deliver human-file guard, Index multi-day key, ENV_KEYS, stale review invalidation."""
from __future__ import annotations

import json
import os
import tempfile
import unittest
from datetime import date
from pathlib import Path
from unittest import mock

from news_cut import auto, deliver, review
from news_cut.index import Row
from news_cut.recording import Segment


class P0CutterTests(unittest.TestCase):
    def test_deliver_plan_does_not_mark_skipped_human_file_as_ours(self) -> None:
        with tempfile.TemporaryDirectory() as td:
            base = Path(td) / "upload"
            src = Path(td) / "clip.mp4"
            src.write_bytes(b"v2")
            day = date(2026, 12, 15)
            dest = deliver.target_folder(base, day, 18 * 3600 + 30 * 60) / src.name
            ledger = {
                "測試稿1800": {
                    "src": str(src),
                    "dest": str(dest),
                    "stamp": "1:100",
                    "why": "自動對上",
                    "skipped": "資料夾裡已有同名檔（不是自動剪輯放的），不覆蓋",
                }
            }
            recs = {
                "測試稿1800": {
                    "status": "已剪輯",
                    "check": "對上",
                    "output": str(src),
                    "start": 18 * 3600 + 30 * 60,
                }
            }
            jobs = deliver.plan(recs, {"測試稿1800": {"verdict": "對"}}, ledger, base, day, lambda p: "2:200")
            self.assertEqual(len(jobs), 1)
            self.assertFalse(jobs[0]["ours"])

    def test_load_config_honors_news_cut_root_env_over_saved_config_json(self) -> None:
        with tempfile.TemporaryDirectory() as td:
            root = Path(td)
            (root / "config.json").write_text(
                json.dumps({"output_root": r"E:\舊硬碟", "config_version": auto.CONFIG_VERSION}),
                encoding="utf-8",
            )
            with mock.patch.dict(os.environ, {"NEWS_CUT_ROOT": str(root)}, clear=False):
                cfg = auto.load_config(root)
            self.assertEqual(cfg["output_root"], str(root))

    def test_index_rows_keyed_by_path_and_day_offset(self) -> None:
        with tempfile.TemporaryDirectory() as td:
            seg_path = Path(td) / "seg_0000.mp4"
            seg_path.write_bytes(b"x")
            pool = auto.Index(Path(td) / "cache", "ffmpeg", 1, lambda m: None, 1)
            seg_next_day = Segment(seg_path, 86400.0)
            seg_same_day = Segment(seg_path, 0.0)
            fake_rows = [Row(t=10.0, bar="測試", blue_tag=False, left_tag=False, has_bar=True, dual=False)]
            with mock.patch.object(auto, "index_segment", return_value=fake_rows):
                pool.ensure([seg_next_day])
                pool.ensure([seg_same_day])
            got_next = pool.rows_between([seg_next_day], 86400.0, 86450.0)
            got_same = pool.rows_between([seg_same_day], 0.0, 50.0)
            self.assertEqual([r.t for r in got_next], [86410.0])
            self.assertEqual([r.t for r in got_same], [10.0])

    def test_invalidate_stale_review_removes_only_matching_key(self) -> None:
        with tempfile.TemporaryDirectory() as td:
            root = Path(td)
            day = date(2026, 12, 15)
            folder = root / "review" / "20261215"
            folder.mkdir(parents=True)
            f1 = folder / "a.json"
            f2 = folder / "b.json"
            f1.write_text(json.dumps({"slug": "抓新稿1800", "verdict": "對"}), encoding="utf-8")
            f2.write_text(json.dumps({"slug": "其他稿1800", "verdict": "對"}), encoding="utf-8")
            self.assertTrue(auto._invalidate_stale_review(root, day, "抓新稿1800"))
            self.assertFalse(f1.exists())
            self.assertTrue(f2.exists())

    def test_preview_range_cap_is_1200_seconds(self) -> None:
        with tempfile.TemporaryDirectory() as td:
            out = Path(td) / "pv.mp4"
            with self.assertRaisesRegex(ValueError, "1200"):
                review.preview([], 0.0, 1201.0, out, "ffmpeg")
            with self.assertRaisesRegex(ValueError, "1200"):
                review.preview_copy([], 0.0, 1201.0, out, "ffmpeg")
            # 1200 秒以內應通過範圍檢查（無代理檔時進入 FileNotFoundError，而非 ValueError）
            with self.assertRaises(FileNotFoundError):
                review.preview_copy([], 0.0, 1200.0, out, "ffmpeg")


if __name__ == "__main__":
    unittest.main()
