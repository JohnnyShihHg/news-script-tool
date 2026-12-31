"""Regression tests for P0 cutter fixes: deliver human-file guard, Index multi-day key, ENV_KEYS, stale review invalidation."""
from __future__ import annotations

import errno
import json
import os
import sys
import tempfile
import unittest
from datetime import date, datetime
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

    def test_deliver_stop_human_recut_preserves_owner_and_clears_alert(self) -> None:
        with tempfile.TemporaryDirectory() as td:
            root = Path(td) / "root"
            upload = Path(td) / "upload"
            day = date(2026, 12, 17)
            folder = deliver.target_folder(upload, day, 18 * 3600)
            folder.mkdir(parents=True)
            src = root / "1217" / "1800" / "合成人工停止.mp4"
            src.parent.mkdir(parents=True)
            src.write_bytes(b"V1_CONTENT")

            slug = "合成人工停止1800"
            recs = {slug: {"status": "已剪輯", "check": "人工", "output": str(src), "start": 18 * 3600}}
            # 先交片 V1（人工重剪）建立歸屬指紋
            self.assertEqual(deliver.run(root, day, recs, {slug: {"verdict": "重剪"}},
                                         str(upload), lambda _m: None,
                                         free_of=lambda _p: 100 * 1024 * 1024, margin_bytes=0), 1)
            dest = folder / "合成人工停止.mp4"
            self.assertEqual(dest.read_bytes(), b"V1_CONTENT")

            # 更新成 V2 後遭遇滿碟錯誤（ledger 記 error 並保留 owned_dest/owned_dest_stamp）
            src.write_bytes(b"V2_LONGER_CONTENT")
            self.assertEqual(deliver.run(root, day, recs, {slug: {"verdict": "重剪"}},
                                         str(upload), lambda _m: None,
                                         free_of=lambda _p: 100, margin_bytes=1024), 0)
            self.assertTrue((root / "delivered" / "alert.json").exists())

            # 使用者停止搬移：vouched() 回空、plan() 略過、alert 清除，且保留 V1 歸屬指紋
            stopped_rev = {slug: {"verdict": "重剪", "deliver": "stop"}}
            self.assertEqual(deliver.vouched(recs[slug], stopped_rev[slug]), "")
            self.assertEqual(deliver.run(root, day, recs, stopped_rev,
                                         str(upload), lambda _m: None,
                                         free_of=lambda _p: 100, margin_bytes=1024), 0)
            self.assertFalse((root / "delivered" / "alert.json").exists())
            ledger = json.loads((root / "delivered" / "20261217.json").read_text(encoding="utf-8"))
            self.assertEqual(ledger[slug]["status"], "stopped")
            self.assertEqual(ledger[slug]["dest"], str(dest))
            self.assertTrue(ledger[slug].get("dest_stamp"))

            # 清出空間並恢復搬移：能安全覆寫 V1
            resumed_rev = {slug: {"verdict": "重剪"}}
            self.assertEqual(deliver.run(root, day, recs, resumed_rev,
                                         str(upload), lambda _m: None,
                                         free_of=lambda _p: 100 * 1024 * 1024, margin_bytes=0), 1)
            self.assertEqual(dest.read_bytes(), b"V2_LONGER_CONTENT")

    def test_deliver_mid_copy_abort_for_human_recut_and_verdict_withdraw(self) -> None:
        for case_name, check, init_rev, abort_rev in (
            ("human_stop", "人工", {"verdict": "重剪"}, {"verdict": "重剪", "deliver": "stop"}),
            ("right_withdraw", "對上", {"verdict": "對"}, None),
        ):
            with self.subTest(case=case_name), tempfile.TemporaryDirectory() as td:
                root = Path(td) / "root"
                upload = Path(td) / "upload"
                day = date(2026, 12, 17)
                folder = deliver.target_folder(upload, day, 18 * 3600)
                folder.mkdir(parents=True)
                src = root / "1217" / "1800" / f"{case_name}.mp4"
                src.parent.mkdir(parents=True)
                src.write_bytes(b"X" * 4096)

                slug = f"{case_name}1800"
                recs = {slug: {"status": "已剪輯", "check": check, "output": str(src), "start": 18 * 3600}}
                rev_dir = root / "review" / "20261217"
                rev_dir.mkdir(parents=True)
                rev_path = rev_dir / f"{slug}.json"
                rev_path.write_text(json.dumps({"slug": slug, **init_rev}, ensure_ascii=False), encoding="utf-8")

                calls = 0

                def loader(s: str):
                    nonlocal calls
                    calls += 1
                    # 模擬第 1 個 chunk 讀取前仍有效，之後使用者在 UI 按下停止／撤回
                    if calls >= 3:
                        if abort_rev is None:
                            if rev_path.exists():
                                rev_path.unlink()
                        else:
                            rev_path.write_text(json.dumps({"slug": slug, **abort_rev}, ensure_ascii=False), encoding="utf-8")
                    return deliver._load_slug_review(root, day, s)

                copied = deliver.run(
                    root, day, recs, {slug: init_rev}, str(upload), lambda _m: None,
                    free_of=lambda _p: 100 * 1024 * 1024, margin_bytes=0, chunk_bytes=1024,
                    review_loader=loader,
                )
                self.assertEqual(copied, 0)
                self.assertEqual(list(folder.iterdir()), [], "中止後不可留下目的檔或 .part 殘檔")
                self.assertFalse((root / "delivered" / "active.json").exists(), "中止後必清 active.json")
                self.assertFalse((root / "delivered" / "alert.json").exists(), "使用者主動停止不可記錯誤告警")

    def test_apply_requests_clears_deliver_stop_only_on_success(self) -> None:
        with tempfile.TemporaryDirectory() as td:
            root = Path(td) / "root"
            upload = Path(td) / "upload"
            day = date(2026, 12, 24)
            now = datetime(2026, 12, 24, 18, 40, 0)
            folder = deliver.target_folder(upload, day, 18 * 3600 + 10 * 60)
            folder.mkdir(parents=True)
            slug = "合成重剪解鎖1800"
            clip = root / "1224" / "1800" / "合成重剪解鎖.mp4"
            clip.parent.mkdir(parents=True)
            clip.write_bytes(b"V1_CLIP")

            rec = auto.Record(
                slug=slug, written="18:10:00", status=auto.DONE, show="1800",
                title="合成重剪解鎖", start=65400.0, end=65460.0,
                start_clock="18:10:00.000", end_clock="18:11:00.000",
                check="人工", output=str(clip),
            )
            auto.save_state(root, day, {slug: rec})
            rev_dir = root / "review" / "20261224"
            rev_dir.mkdir(parents=True)
            rev_path = rev_dir / f"{slug}.json"
            rev_path.write_text(
                json.dumps({"slug": slug, "verdict": "重剪", "deliver": "stop"}, ensure_ascii=False),
                encoding="utf-8",
            )
            cfg = dict(auto.DEFAULTS, output_root=str(root), recording_root=str(Path(td) / "rec"),
                       bar_png="bar.png", ffmpeg="ffmpeg")

            req_dir = root / "requests" / "20261224"
            req_dir.mkdir(parents=True)
            (req_dir / f"{slug}__1.json").write_text(
                json.dumps({"slug": slug, "start": 65405.0, "end": 65455.0, "at": "18:35:00", "by": "測試員"}),
                encoding="utf-8",
            )
            # 渲染失敗：維持 deliver: "stop"，不得誤搬 V1
            with (
                mock.patch.object(auto, "day_segments", return_value=[Segment(Path("seg.mp4"), 65400.0)]),
                mock.patch.object(auto, "recording_ready", return_value=True),
                mock.patch.object(review, "render", side_effect=RuntimeError("boom")),
            ):
                self.assertEqual(review.apply_requests(root, cfg, lambda _m: None, now, days_back=1), 0)
            self.assertEqual(json.loads(rev_path.read_text(encoding="utf-8")).get("deliver"), "stop")
            self.assertEqual(deliver.run(root, day, auto.load_state(root, day), review.load_reviews(root, day),
                                         str(upload), lambda _m: None), 0)

            # 渲染成功：自動清掉 deliver: "stop"，保留 verdict: "重剪"，下一輪順利搬移 V2
            (req_dir / f"{slug}__2.json").write_text(
                json.dumps({"slug": slug, "start": 65405.0, "end": 65455.0, "at": "18:36:00", "by": "測試員"}),
                encoding="utf-8",
            )
            def ok_render(_segs, _s, _e, _bar, out_path, _ff):
                out_path.parent.mkdir(parents=True, exist_ok=True)
                out_path.write_bytes(b"V2_CLIP")

            with (
                mock.patch.object(auto, "day_segments", return_value=[Segment(Path("seg.mp4"), 65400.0)]),
                mock.patch.object(auto, "recording_ready", return_value=True),
                mock.patch.object(review, "render", side_effect=ok_render),
                mock.patch.object(review, "frame_check", return_value={"result": "對上"}),
            ):
                self.assertEqual(review.apply_requests(root, cfg, lambda _m: None, now, days_back=1), 1)
            saved_rev = json.loads(rev_path.read_text(encoding="utf-8"))
            self.assertEqual(saved_rev.get("verdict"), "重剪")
            self.assertNotIn("deliver", saved_rev)
            self.assertEqual(deliver.run(root, day, auto.load_state(root, day), review.load_reviews(root, day),
                                         str(upload), lambda _m: None), 1)
            self.assertEqual((folder / "合成重剪解鎖.mp4").read_bytes(), b"V2_CLIP")

    def test_p0_1_apply_requests_render_failure_keeps_old_clip_and_deliver_skips(self) -> None:
        with tempfile.TemporaryDirectory() as td:
            root = Path(td) / "root"
            upload = Path(td) / "upload"
            day = date(2026, 12, 24)
            now = datetime(2026, 12, 24, 18, 40, 0)
            slug = "合成重剪失敗1800"
            old_clip = root / "1224" / "1800" / "合成舊標題.mp4"
            old_clip.parent.mkdir(parents=True)
            old_clip.write_bytes(b"OLD_VALID_V1_CLIP")

            folder = deliver.target_folder(upload, day, 18 * 3600 + 10 * 60)
            folder.mkdir(parents=True)
            rec = auto.Record(
                slug=slug, written="18:10:00", status=auto.DONE, show="1800",
                title="合成舊標題", start=65400.0, end=65460.0,
                start_clock="18:10:00.000", end_clock="18:11:00.000",
                check="對上", output=str(old_clip),
            )
            auto.save_state(root, day, {slug: rec})
            reviews = {slug: {"verdict": "對"}}
            self.assertEqual(deliver.run(root, day, auto.load_state(root, day), reviews, str(upload), lambda _m: None), 1)
            uploaded = folder / "合成舊標題.mp4"
            self.assertEqual(uploaded.read_bytes(), b"OLD_VALID_V1_CLIP")

            req_dir = root / "requests" / "20261224"
            req_dir.mkdir(parents=True)
            (req_dir / f"{slug}__1.json").write_text(
                json.dumps({"slug": slug, "start": 65405.0, "end": 65455.0, "at": "18:35:00", "by": "測試員"}),
                encoding="utf-8",
            )
            cfg = dict(auto.DEFAULTS, output_root=str(root), recording_root=str(Path(td) / "rec"),
                       bar_png="bar.png", ffmpeg="ffmpeg")

            def fail_half_render(_segs, _s, _e, _bar, out_path, _ff):
                out_path.parent.mkdir(parents=True, exist_ok=True)
                out_path.write_bytes(b"CORRUPT_HALF_MP4")
                raise RuntimeError("ffmpeg crashed mid-encode")

            with (
                mock.patch.object(auto, "day_segments", return_value=[Segment(Path("seg.mp4"), 65400.0)]),
                mock.patch.object(auto, "recording_ready", return_value=True),
                mock.patch.object(review, "render", side_effect=fail_half_render),
            ):
                cut = review.apply_requests(root, cfg, lambda _m: None, now, days_back=1)

            self.assertEqual(cut, 0)
            self.assertTrue(old_clip.is_file(), "重剪失敗後舊成品必須留在原位")
            self.assertEqual(old_clip.read_bytes(), b"OLD_VALID_V1_CLIP", "舊成品不可被半寫檔覆蓋")
            self.assertFalse(old_clip.with_name("合成舊標題.new.mp4").exists(), "暫存新片必須清掉")
            self.assertFalse((root / "1224" / "舊版").exists(), "渲染失敗不應封存舊片")
            # 同輪緊接著 deliver.run() 也不得覆寫上傳夾
            copied = deliver.run(root, day, auto.load_state(root, day), reviews, str(upload), lambda _m: None)
            self.assertEqual(copied, 0)
            self.assertEqual(uploaded.read_bytes(), b"OLD_VALID_V1_CLIP")

    def test_apply_requests_replace_locked_rolls_back_archived_old_clip(self) -> None:
        with tempfile.TemporaryDirectory() as td:
            root = Path(td) / "root"
            day = date(2026, 12, 24)
            now = datetime(2026, 12, 24, 18, 40, 0)
            slug = "合成鎖檔回滾1800"
            old_clip = root / "1224" / "1800" / "合成鎖檔片.mp4"
            old_clip.parent.mkdir(parents=True)
            old_clip.write_bytes(b"OLD_VALID_V1")

            rec = auto.Record(
                slug=slug, written="18:10:00", status=auto.DONE, show="1800",
                title="合成鎖檔片", start=65400.0, end=65460.0,
                start_clock="18:10:00.000", end_clock="18:11:00.000",
                check="對上", output=str(old_clip),
            )
            auto.save_state(root, day, {slug: rec})
            req_dir = root / "requests" / "20261224"
            req_dir.mkdir(parents=True)
            (req_dir / f"{slug}__1.json").write_text(
                json.dumps({"slug": slug, "start": 65405.0, "end": 65455.0, "at": "18:35:00", "by": "測試員"}),
                encoding="utf-8",
            )
            cfg = dict(auto.DEFAULTS, output_root=str(root), recording_root=str(Path(td) / "rec"),
                       bar_png="bar.png", ffmpeg="ffmpeg")

            def ok_render(_segs, _s, _e, _bar, out_path, _ff):
                out_path.parent.mkdir(parents=True, exist_ok=True)
                out_path.write_bytes(b"NEW_V2_TMP")
                return out_path

            real_replace = os.replace

            def locked_swap(src, dst):
                if Path(src).name.endswith(".new.mp4") and Path(dst) == old_clip:
                    raise PermissionError("locked by player")
                return real_replace(src, dst)

            with (
                mock.patch.object(auto, "day_segments", return_value=[Segment(Path("seg.mp4"), 65400.0)]),
                mock.patch.object(auto, "recording_ready", return_value=True),
                mock.patch.object(review, "render", side_effect=ok_render),
                mock.patch("os.replace", side_effect=locked_swap),
            ):
                cut = review.apply_requests(root, cfg, lambda _m: None, now, days_back=1)

            self.assertEqual(cut, 0)
            self.assertTrue(old_clip.is_file(), "os.replace 失敗時必須把封存的舊片還原回原路徑")
            self.assertEqual(old_clip.read_bytes(), b"OLD_VALID_V1")
            self.assertFalse(old_clip.with_name("合成鎖檔片.new.mp4").exists(), "暫存新片必須清除")
            old_dir = root / "1224" / "舊版"
            self.assertEqual(list(old_dir.iterdir()) if old_dir.exists() else [], [])

    def test_p0_2_deliver_first_move_race_does_not_overwrite_colleague_file(self) -> None:
        with tempfile.TemporaryDirectory() as td:
            root = Path(td) / "root"
            upload = Path(td) / "upload"
            day = date(2026, 12, 24)
            folder = deliver.target_folder(upload, day, 18 * 3600)
            folder.mkdir(parents=True)
            src = root / "1224" / "1800" / "合成競態.mp4"
            src.parent.mkdir(parents=True)
            src.write_bytes(b"OUR_AUTO_CLIP")
            dest = folder / "合成競態.mp4"

            recs = {"合成競態1800": {"status": "已剪輯", "check": "對上", "output": str(src), "start": 18 * 3600}}
            reviews = {"合成競態1800": {"verdict": "對"}}

            def race_copy(_src, tmp, _active, _meta, **_kw):
                tmp.write_bytes(b"OUR_AUTO_CLIP")
                # 複製途中同事放進同名人工檔
                dest.write_bytes(b"COLLEAGUE_MANUAL_CLIP")
                return len(b"OUR_AUTO_CLIP")

            with mock.patch.object(deliver, "_copy_with_progress", side_effect=race_copy):
                copied = deliver.run(root, day, recs, reviews, str(upload), lambda _m: None,
                                     free_of=lambda _p: 100 * 1024 * 1024, margin_bytes=0)

            self.assertEqual(copied, 0)
            self.assertEqual(dest.read_bytes(), b"COLLEAGUE_MANUAL_CLIP", "首次搬移落檔不可覆蓋同事同名檔")
            self.assertFalse(dest.with_name(dest.name + ".part").exists(), ".part 暫存檔必須清掉")
            ledger = json.loads((root / "delivered" / "20261224.json").read_text(encoding="utf-8"))
            self.assertEqual(ledger["合成競態1800"]["status"], "skipped")
            self.assertTrue(ledger["合成競態1800"].get("skipped"))

    def test_p1_15_deliver_recut_v2_preserves_ownership_across_transient_error(self) -> None:
        with tempfile.TemporaryDirectory() as td:
            root = Path(td) / "root"
            upload = Path(td) / "upload"
            day = date(2026, 12, 24)
            folder = deliver.target_folder(upload, day, 18 * 3600)
            folder.mkdir(parents=True)
            src = root / "1224" / "1800" / "合成重剪歸屬.mp4"
            src.parent.mkdir(parents=True)
            src.write_bytes(b"V1_CLIP")
            dest = folder / "合成重剪歸屬.mp4"

            recs = {"合成歸屬1800": {"status": "已剪輯", "check": "人工", "output": str(src), "start": 18 * 3600}}
            reviews: dict[str, dict] = {}
            self.assertEqual(deliver.run(root, day, recs, reviews, str(upload), lambda _m: None,
                                         free_of=lambda _p: 100 * 1024 * 1024, margin_bytes=0), 1)
            self.assertEqual(dest.read_bytes(), b"V1_CLIP")

            # 重剪 V2，本輪遇滿碟暫時錯誤
            src.write_bytes(b"V2_RECUT_LONGER_CLIP")
            copied_fail = deliver.run(root, day, recs, reviews, str(upload), lambda _m: None,
                                      free_of=lambda _p: 16, margin_bytes=1024)
            self.assertEqual(copied_fail, 0)
            self.assertEqual(dest.read_bytes(), b"V1_CLIP")
            ledger_err = json.loads((root / "delivered" / "20261224.json").read_text(encoding="utf-8"))
            self.assertEqual(ledger_err["合成歸屬1800"]["status"], "error")

            # 恢復空間後下一輪必須仍認得 V1 是我們放的，並成功以 V2 覆蓋
            copied_ok = deliver.run(root, day, recs, reviews, str(upload), lambda _m: None,
                                    free_of=lambda _p: 100 * 1024 * 1024, margin_bytes=0)
            self.assertEqual(copied_ok, 1)
            self.assertEqual(dest.read_bytes(), b"V2_RECUT_LONGER_CLIP")
            ledger_ok = json.loads((root / "delivered" / "20261224.json").read_text(encoding="utf-8"))
            self.assertEqual(ledger_ok["合成歸屬1800"]["status"], "ok")
            self.assertFalse((root / "delivered" / "alert.json").exists())

    def test_n1_colleague_replaced_upload_never_overwritten_or_renamed(self) -> None:
        with tempfile.TemporaryDirectory() as td:
            root = Path(td) / "root"
            upload = Path(td) / "upload"
            day = date(2026, 12, 24)
            folder = deliver.target_folder(upload, day, 18 * 3600)
            folder.mkdir(parents=True)

            # 1) 同事替換檔案（改變大小）後，本機重剪 V2 不可覆蓋
            src1 = root / "1224" / "1800" / "合成替換一.mp4"
            src1.parent.mkdir(parents=True)
            src1.write_bytes(b"V1_OURS")
            recs = {"替換一1800": {"status": "已剪輯", "check": "人工", "output": str(src1), "start": 18 * 3600}}
            self.assertEqual(deliver.run(root, day, recs, {}, str(upload), lambda _m: None), 1)
            up1 = folder / "合成替換一.mp4"
            up1.write_bytes(b"COLLEAGUE_REPLACED_VERSION")

            src1.write_bytes(b"V2_OURS_LONGER")
            self.assertEqual(deliver.run(root, day, recs, {}, str(upload), lambda _m: None), 0)
            self.assertEqual(up1.read_bytes(), b"COLLEAGUE_REPLACED_VERSION", "同事替換後不可覆蓋")
            ledger = json.loads((root / "delivered" / "20261224.json").read_text(encoding="utf-8"))
            self.assertEqual(ledger["替換一1800"]["status"], "skipped")

            # 2) 同事替換檔案（同大小但改了時間）後，協作改名不可幫同事的檔改名
            src2 = root / "1224" / "1800" / "合成原名二.mp4"
            src2.write_bytes(b"V1_SAME")
            recs["替換二1800"] = {"status": "已剪輯", "check": "人工", "output": str(src2), "start": 18 * 3600}
            self.assertEqual(deliver.run(root, day, recs, {}, str(upload), lambda _m: None), 1)
            up2 = folder / "合成原名二.mp4"
            st_before = up2.stat()
            up2.write_bytes(b"CO_SAME")
            os.utime(up2, (st_before.st_atime, st_before.st_mtime + 10))

            src2_new = src2.with_name("合成新名二.mp4")
            os.rename(src2, src2_new)
            recs["替換二1800"]["output"] = str(src2_new)
            self.assertEqual(deliver.sync_delivered_names(root, day, recs, str(upload), lambda _m: None), 0)
            self.assertTrue(up2.is_file(), "不可替同事的版本改名")
            self.assertEqual(up2.read_bytes(), b"CO_SAME")
            self.assertFalse((folder / "合成新名二.mp4").exists())

    def test_legacy_ledger_without_dest_stamp_no_reupload_and_no_blind_overwrite(self) -> None:
        with tempfile.TemporaryDirectory() as td:
            root = Path(td) / "root"
            upload = Path(td) / "upload"
            day = date(2026, 12, 24)
            folder = deliver.target_folder(upload, day, 18 * 3600)
            folder.mkdir(parents=True)

            # A：舊帳本且未重剪 → 不重傳
            local_a = root / "1224" / "1800" / "舊帳未改.mp4"
            local_a.parent.mkdir(parents=True)
            local_a.write_bytes(b"LOCAL_A_V1")
            up_a = folder / "舊帳未改.mp4"
            up_a.write_bytes(b"UPLOAD_A_V1")

            # B：舊帳本（無 dest_stamp）但本地已重剪 → 無法證明歸屬，不可覆蓋上傳夾既有檔
            local_b = root / "1224" / "1800" / "舊帳重剪.mp4"
            local_b.write_bytes(b"LOCAL_B_V2_NEW")
            up_b = folder / "舊帳重剪.mp4"
            up_b.write_bytes(b"EXISTING_UPLOAD_B")

            ledger_path = root / "delivered" / "20261224.json"
            ledger_path.parent.mkdir(parents=True)
            ledger_path.write_text(json.dumps({
                "舊甲1800": {"status": "ok", "src": str(local_a), "dest": str(up_a), "stamp": deliver._stamp(str(local_a))},
                "舊乙1800": {"status": "ok", "src": str(local_b), "dest": str(up_b), "stamp": "1:100"},
            }), encoding="utf-8")

            recs = {
                "舊甲1800": {"status": "已剪輯", "check": "對上", "output": str(local_a), "start": 18 * 3600},
                "舊乙1800": {"status": "已剪輯", "check": "人工", "output": str(local_b), "start": 18 * 3600},
            }
            reviews = {"舊甲1800": {"verdict": "對"}}
            copied = deliver.run(root, day, recs, reviews, str(upload), lambda _m: None)
            self.assertEqual(copied, 0)
            self.assertEqual(up_a.read_bytes(), b"UPLOAD_A_V1", "未重剪者不可重傳")
            self.assertEqual(up_b.read_bytes(), b"EXISTING_UPLOAD_B", "缺 dest_stamp 時不可盲目覆蓋既有檔")
            ledger_after = json.loads(ledger_path.read_text(encoding="utf-8"))
            self.assertEqual(ledger_after["舊乙1800"]["status"], "skipped")

    def test_dest_stamp_tolerates_2s_rounding_and_post_upload_stat_blip(self) -> None:
        with tempfile.TemporaryDirectory() as td:
            root = Path(td) / "root"
            upload = Path(td) / "upload"
            day = date(2026, 12, 24)
            folder = deliver.target_folder(upload, day, 10 * 3600)
            folder.mkdir(parents=True)
            src = root / "1224" / "1000" / "合成指紋.mp4"
            src.parent.mkdir(parents=True)
            src.write_bytes(b"V1_BYTES" * 10)
            dest = folder / "合成指紋.mp4"

            recs = {"指紋1000": {"status": "已剪輯", "check": "人工", "output": str(src), "start": 10 * 3600}}
            real_stat = os.stat
            real_rename = os.rename
            blip = {"left": 0}

            def blip_rename(a, b):
                real_rename(a, b)
                if Path(b) == dest:
                    blip["left"] = 1

            def blip_stat(path, *a, **kw):
                if blip["left"] and not isinstance(path, int) and Path(path) == dest:
                    blip["left"] -= 1
                    raise OSError(22, "network name deleted", str(path), 64)
                return real_stat(path, *a, **kw)

            with mock.patch("os.stat", side_effect=blip_stat), mock.patch("os.rename", side_effect=blip_rename):
                self.assertEqual(deliver.run(root, day, recs, {}, str(upload), lambda _m: None), 1)
            ledger = json.loads((root / "delivered" / "20261224.json").read_text(encoding="utf-8"))
            self.assertTrue(ledger["指紋1000"].get("dest_stamp"), "上傳後 stat 抖動不可存空 dest_stamp")

            # 模擬 NAS/SMB 將 mtime 取整到秒（差距 <= 2 秒）→ 仍視為我方檔案可覆蓋 V2
            st = dest.stat()
            os.utime(dest, ns=(st.st_atime_ns, st.st_mtime_ns // 10**9 * 10**9))
            src.write_bytes(b"V2_NEW_BYTES" * 10)
            self.assertEqual(deliver.run(root, day, recs, {}, str(upload), lambda _m: None), 1)
            self.assertEqual(dest.read_bytes(), b"V2_NEW_BYTES" * 10)

    def test_render_atomic_failed_rollback_logs_old_clip_location(self) -> None:
        with tempfile.TemporaryDirectory() as td:
            root = Path(td) / "root"
            day = date(2026, 12, 24)
            old_clip = root / "1224" / "1000" / "合成還原失敗.mp4"
            old_clip.parent.mkdir(parents=True)
            old_clip.write_bytes(b"OLD_V1")
            rec = auto.Record(
                slug="還原失敗1000", written="10:00:00", status=auto.DONE, show="1000",
                title="合成還原失敗", start=36000.0, end=36060.0,
                start_clock="10:00:00.000", end_clock="10:01:00.000",
                check="對上", output=str(old_clip),
            )
            auto.save_state(root, day, {"還原失敗1000": rec})
            req_dir = root / "requests" / "20261224"
            req_dir.mkdir(parents=True)
            (req_dir / "r__1.json").write_text(
                json.dumps({"slug": "還原失敗1000", "start": 36005.0, "end": 36055.0}),
                encoding="utf-8",
            )
            cfg = dict(auto.DEFAULTS, output_root=str(root), recording_root=str(root / "rec"),
                       bar_png="bar.png", ffmpeg="ffmpeg")
            real_replace = os.replace

            def locked_dst(src, dst):
                if Path(dst) == old_clip:
                    raise PermissionError(13, "locked", str(dst))
                return real_replace(src, dst)

            logs: list[str] = []
            with (
                mock.patch.object(auto, "day_segments", return_value=[Segment(Path("s.mp4"), 36000.0)]),
                mock.patch.object(auto, "recording_ready", return_value=True),
                mock.patch.object(review, "render", side_effect=lambda _s, _a, _b, _p, out, _f: (Path(out).write_bytes(b"V2"), out)[1]),
                mock.patch("os.replace", side_effect=locked_dst),
            ):
                cut = review.apply_requests(root, cfg, logs.append, datetime(2026, 12, 24, 11, 0), days_back=1)
            self.assertEqual(cut, 0)
            self.assertIn("舊版", "\n".join(logs), "還原失敗時必須在紀錄寫出舊片所在位置")


if __name__ == "__main__":
    unittest.main()
