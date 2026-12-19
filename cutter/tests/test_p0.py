"""Regression tests for P0 cutter fixes: deliver human-file guard, Index multi-day key, ENV_KEYS, stale review invalidation."""
from __future__ import annotations

import errno
import json
import os
import sys
import tempfile
import unittest
from datetime import date
from pathlib import Path
from unittest import mock

sys.path.insert(0, str(Path(__file__).resolve().parents[1]))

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
            with mock.patch.dict(os.environ, {"NEWS_CUT_ROOT": str(root), "NEWS_CUT_DELIVER": r"\\nas\upload"}, clear=False):
                cfg = auto.load_config(root)
            self.assertEqual(cfg["output_root"], str(root))
            self.assertEqual(cfg["deliver_root"], r"\\nas\upload")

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

    def test_deliver_disk_full_preflight_records_error_and_writes_no_part(self) -> None:
        with tempfile.TemporaryDirectory() as td:
            root = Path(td) / "root"
            upload = Path(td) / "upload"
            day = date(2026, 12, 17)
            folder = deliver.target_folder(upload, day, 18 * 3600)
            folder.mkdir(parents=True)
            src = root / "1217" / "1800" / "合成稿.mp4"
            src.parent.mkdir(parents=True)
            src.write_bytes(b"0" * 4096)

            recs = {"合成滿碟1800": {"status": "已剪輯", "check": "對上", "output": str(src), "start": 18 * 3600}}
            reviews = {"合成滿碟1800": {"verdict": "對"}}
            logs: list[str] = []
            copied = deliver.run(root, day, recs, reviews, str(upload), logs.append,
                                 free_of=lambda _p: 1024, margin_bytes=1024)
            self.assertEqual(copied, 0)
            self.assertEqual(list(folder.iterdir()), [], "空間不足時不應寫出 .part 殘檔")
            ledger = json.loads((root / "delivered" / "20261217.json").read_text(encoding="utf-8"))
            self.assertEqual(ledger["合成滿碟1800"]["status"], "error")
            self.assertEqual(ledger["合成滿碟1800"]["error_kind"], "disk_full")
            self.assertNotIn("stamp", ledger["合成滿碟1800"])
            alerts = json.loads((root / "delivered" / "alert.json").read_text(encoding="utf-8"))
            self.assertIn("20261217|合成滿碟1800", alerts)
            self.assertFalse((root / "delivered" / "active.json").exists())

    def test_deliver_midcopy_disk_full_cleans_part_and_recovers_on_retry(self) -> None:
        with tempfile.TemporaryDirectory() as td:
            root = Path(td) / "root"
            upload = Path(td) / "upload"
            day = date(2026, 12, 17)
            folder = deliver.target_folder(upload, day, 18 * 3600)
            folder.mkdir(parents=True)
            src = root / "1217" / "1800" / "合成中途滿碟.mp4"
            src.parent.mkdir(parents=True)
            src.write_bytes(b"A" * 8192)

            recs = {"合成中途1800": {"status": "已剪輯", "check": "對上", "output": str(src), "start": 18 * 3600}}
            reviews = {"合成中途1800": {"verdict": "對"}}
            logs: list[str] = []

            def fail_midcopy(_src, tmp, _active, _meta, **_kw):
                tmp.write_bytes(b"half")
                raise OSError(errno.ENOSPC, "No space left on device")

            with mock.patch.object(deliver, "_copy_with_progress", side_effect=fail_midcopy):
                copied = deliver.run(root, day, recs, reviews, str(upload), logs.append,
                                     free_of=lambda _p: 100 * 1024 * 1024, margin_bytes=0)
            self.assertEqual(copied, 0)
            self.assertEqual(list(folder.iterdir()), [], "中途滿碟後 .part 殘檔必須清掉")
            self.assertTrue((root / "delivered" / "alert.json").exists())
            self.assertFalse((root / "delivered" / "active.json").exists())

            # 清出空間後重試：成功寫入、狀態轉 ok、alert.json 清除
            copied2 = deliver.run(root, day, recs, reviews, str(upload), logs.append,
                                  free_of=lambda _p: 100 * 1024 * 1024, margin_bytes=0, chunk_bytes=2048)
            self.assertEqual(copied2, 1)
            self.assertTrue((folder / "合成中途滿碟.mp4").is_file())
            ledger = json.loads((root / "delivered" / "20261217.json").read_text(encoding="utf-8"))
            self.assertEqual(ledger["合成中途1800"]["status"], "ok")
            self.assertFalse((root / "delivered" / "alert.json").exists())

    def test_deliver_withdraw_verdict_clears_stale_error_alert(self) -> None:
        with tempfile.TemporaryDirectory() as td:
            root = Path(td) / "root"
            upload = Path(td) / "upload"
            day = date(2026, 12, 17)
            folder = deliver.target_folder(upload, day, 18 * 3600)
            folder.mkdir(parents=True)
            src = root / "1217" / "1800" / "合成撤回.mp4"
            src.parent.mkdir(parents=True)
            src.write_bytes(b"B" * 4096)

            recs = {"合成撤回1800": {"status": "已剪輯", "check": "對上", "output": str(src), "start": 18 * 3600}}
            deliver.run(root, day, recs, {"合成撤回1800": {"verdict": "對"}}, str(upload), lambda _m: None,
                        free_of=lambda _p: 100, margin_bytes=1024)
            self.assertTrue((root / "delivered" / "alert.json").exists())

            # 撤回「對」後下一輪自動清掉過期錯誤與 alert.json
            deliver.run(root, day, recs, {}, str(upload), lambda _m: None,
                        free_of=lambda _p: 100, margin_bytes=1024)
            self.assertFalse((root / "delivered" / "alert.json").exists())


if __name__ == "__main__":
    unittest.main()
