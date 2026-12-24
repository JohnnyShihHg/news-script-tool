"""Unit tests for syncing edited collab-doc titles to clip filenames (local + upload folder)."""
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

from news_cut import auto, deliver, sources
from news_cut.recording import Segment
from news_cut.rundown import RundownStory


class _DummyIndex:
    def ensure(self, _segs) -> None:
        return None

    def rows_between(self, _segs, _a, _b):
        return []


class CollabTitleSyncTests(unittest.TestCase):
    def test_collab_title_for_matches_prefixes_and_avoids_partial_slug_collision(self) -> None:
        entries = [
            {"header": "氣象署預報1015 4G 10:17:04", "title": "氣象署原始標題", "show_hour": "10", "changed_at": 100},
            {"header": "00 合成氣象0822 LIVE 08:21:52", "title": "【合成氣象】第一版標題", "show_hour": "08", "changed_at": 200},
            {"header": "(抓新)合成氣象0822 LIVE 12:11:11", "title": "【合成氣象】午間改版標題", "show_hour": "12", "changed_at": 300},
        ]
        # Partial substring "氣象" must NOT match "氣象署預報1015".
        self.assertIsNone(sources.collab_title_for(entries, "氣象", "1000"))
        # Matches show 08 specifically when show is "0800".
        self.assertEqual(sources.collab_title_for(entries, "合成氣象0822", "0800"), ("【合成氣象】第一版標題", 200.0))
        # Matches show 12 specifically when show is "1200".
        self.assertEqual(sources.collab_title_for(entries, "合成氣象0822", "1200"), ("【合成氣象】午間改版標題", 300.0))

    def test_sync_collab_titles_waits_for_settle_then_renames_local_and_retries_locked(self) -> None:
        with tempfile.TemporaryDirectory() as td:
            p = Path(td) / "0800" / "原始標題.mp4"
            p.parent.mkdir(parents=True)
            p.write_bytes(b"video")
            rec = auto.Record(slug="合成氣象0822", written="08:21:52", status=auto.DONE, show="0800",
                              title="原始標題", output=str(p))
            recs = {"合成氣象0822": rec}
            entries = [{"header": "00 合成氣象0822 LIVE 08:21:52", "title": "【合成氣象】人工修正標題",
                        "show_hour": "08", "changed_at": 1000}]
            logs: list[str] = []

            # Still within 20s settle window -> do NOT rename mid-typing.
            self.assertFalse(auto.sync_collab_titles(recs, entries, logs.append, now_ts=1010.0, settle_seconds=20.0))
            self.assertTrue(p.exists())
            self.assertEqual(rec.title, "原始標題")

            # Transient OSError (file open in player) -> keeps old title/output and retries next round.
            with mock.patch.object(auto.os, "rename", side_effect=PermissionError("in use")):
                self.assertFalse(auto.sync_collab_titles(recs, entries, logs.append, now_ts=1030.0, settle_seconds=20.0))
            self.assertEqual(rec.title, "原始標題")
            self.assertEqual(rec.output, str(p))

            # Unlocked on next round -> renames cleanly and updates rec.title + rec.output.
            self.assertTrue(auto.sync_collab_titles(recs, entries, logs.append, now_ts=1050.0, settle_seconds=20.0))
            expected = p.with_name("【合成氣象】人工修正標題.mp4")
            self.assertFalse(p.exists())
            self.assertTrue(expected.exists())
            self.assertEqual(rec.title, "【合成氣象】人工修正標題")
            self.assertEqual(rec.output, str(expected))

    def test_sync_collab_titles_does_not_overwrite_existing_sibling_file(self) -> None:
        with tempfile.TemporaryDirectory() as td:
            d = Path(td) / "0800"
            d.mkdir(parents=True)
            p1 = d / "原檔.mp4"
            p2 = d / "同名既存在.mp4"
            p1.write_bytes(b"v1")
            p2.write_bytes(b"other")
            rec = auto.Record(slug="合成稿0800", written="08:00:00", status=auto.DONE, show="0800",
                              title="原檔", output=str(p1))
            entries = [{"header": "合成稿0800 SOT 08:00:00", "title": "同名既存在", "show_hour": "08", "changed_at": 100}]
            self.assertFalse(auto.sync_collab_titles({"合成稿0800": rec}, entries, lambda _m: None, now_ts=200.0))
            self.assertEqual(p2.read_bytes(), b"other")
            self.assertEqual(rec.output, str(p1))

    def test_deliver_sync_delivered_names_renames_twice_and_never_recopies(self) -> None:
        with tempfile.TemporaryDirectory() as td:
            root = Path(td) / "root"
            upload = Path(td) / "upload"
            day = date(2026, 12, 18)
            local = root / "1218" / "0800" / "原始標題.mp4"
            local.parent.mkdir(parents=True)
            local.write_bytes(b"clip-bytes")
            folder = deliver.target_folder(upload, day, 8 * 3600 + 22 * 60)
            folder.mkdir(parents=True)

            recs = {"合成氣象0822": {"status": "已剪輯", "check": "人工", "output": str(local), "start": 8 * 3600 + 22 * 60}}
            reviews = {"合成氣象0822": {"verdict": "對"}}
            logs: list[str] = []
            self.assertEqual(deliver.run(root, day, recs, reviews, str(upload), logs.append), 1)
            uploaded1 = folder / "原始標題.mp4"
            self.assertTrue(uploaded1.is_file())

            # Local clip renamed after collab title edit #1
            local2 = local.with_name("【合成氣象】第一版.mp4")
            os.rename(local, local2)
            recs["合成氣象0822"]["output"] = str(local2)
            self.assertEqual(deliver.sync_delivered_names(root, day, recs, str(upload), logs.append), 1)
            uploaded2 = folder / "【合成氣象】第一版.mp4"
            self.assertFalse(uploaded1.exists())
            self.assertTrue(uploaded2.is_file())
            # deliver.run must NOT re-copy after rename (stamp matches!)
            self.assertEqual(deliver.run(root, day, recs, reviews, str(upload), logs.append), 0)

            # Second edit #2 -> renames uploaded file again cleanly
            local3 = local.with_name("【合成氣象】第二版.mp4")
            os.rename(local2, local3)
            recs["合成氣象0822"]["output"] = str(local3)
            self.assertEqual(deliver.sync_delivered_names(root, day, recs, str(upload), logs.append), 1)
            self.assertTrue((folder / "【合成氣象】第二版.mp4").is_file())
            ledger = json.loads((root / "delivered" / "20261218.json").read_text(encoding="utf-8"))
            self.assertEqual(Path(ledger["合成氣象0822"]["dest"]).name, "【合成氣象】第二版.mp4")

    def test_deliver_sync_delivered_names_guards_human_file_and_missing_upload(self) -> None:
        with tempfile.TemporaryDirectory() as td:
            root = Path(td) / "root"
            upload = Path(td) / "upload"
            day = date(2026, 12, 18)
            folder = deliver.target_folder(upload, day, 8 * 3600)
            folder.mkdir(parents=True)

            # Case 1: target name already exists in upload folder (human file) -> never overwrite
            local1 = root / "1218" / "0800" / "改名衝突.mp4"
            local1.parent.mkdir(parents=True)
            local1.write_bytes(b"ours")
            old_up1 = folder / "原名1.mp4"
            old_up1.write_bytes(b"ours")
            human_up = folder / "改名衝突.mp4"
            human_up.write_bytes(b"human")

            # Case 2: old uploaded file already moved away by colleague -> skip without re-copy
            local2 = root / "1218" / "0800" / "已搬走新名.mp4"
            local2.write_bytes(b"ours2")

            ledger_path = root / "delivered" / "20261218.json"
            ledger_path.parent.mkdir(parents=True)
            ledger_path.write_text(json.dumps({
                "稿1": {"status": "ok", "src": str(local1), "dest": str(old_up1), "stamp": deliver._stamp(str(local1))},
                "稿2": {"status": "ok", "src": str(local2), "dest": str(folder / "已消失.mp4"), "stamp": deliver._stamp(str(local2))},
            }), encoding="utf-8")
            recs = {
                "稿1": {"status": "已剪輯", "check": "對上", "output": str(local1), "start": 8 * 3600},
                "稿2": {"status": "已剪輯", "check": "對上", "output": str(local2), "start": 8 * 3600},
            }
            logs: list[str] = []
            self.assertEqual(deliver.sync_delivered_names(root, day, recs, str(upload), logs.append), 0)
            self.assertEqual(human_up.read_bytes(), b"human")
            # Neither should trigger a re-copy in deliver.run
            self.assertEqual(deliver.run(root, day, recs, {"稿1": {"verdict": "對"}, "稿2": {"verdict": "對"}}, str(upload), logs.append), 0)

    def test_process_day_uses_collab_title_before_rendering_new_clip(self) -> None:
        day = date(2026, 12, 18)
        written = datetime(2026, 12, 18, 8, 22, 0)
        now = datetime(2026, 12, 18, 8, 35, 0)
        story = RundownStory(slug="合成氣象0822", show="0800", style="LIVE", bars=["原始氣象標題"])
        ev = sources.WriteEvent(when=written, slug="合成氣象0822", manual=False, aired=written)
        segs = [Segment(Path("d1.mp4"), 8 * 3600 + 10 * 60), Segment(Path("d2.mp4"), 8 * 3600 + 20 * 60),
                Segment(Path("d3.mp4"), 8 * 3600 + 30 * 60), Segment(Path("d4.mp4"), 8 * 3600 + 40 * 60)]
        collab_entries = [{"header": "00 合成氣象0822 LIVE 08:22:00", "title": "【合成氣象】最新》人工修改版標題",
                           "show_hour": "08", "changed_at": 100}]

        def fake_live(rec, *_a, **_kw):
            rec.start, rec.end = 8 * 3600 + 22 * 60, 8 * 3600 + 26 * 60
            rec.start_clock, rec.end_clock = "08:22:00.000", "08:26:00.000"

        with tempfile.TemporaryDirectory() as td:
            cfg = dict(auto.DEFAULTS, output_root=td, render=False, head_clean=False, start_trim_frames=0, tail_check=False)
            with (
                mock.patch.object(sources, "write_events", side_effect=lambda d: [ev] if d == day else []),
                mock.patch.object(sources, "extra_writes", return_value=[]),
                mock.patch.object(sources, "renewed", return_value=set()),
                mock.patch.object(sources, "load_tapes", return_value={}),
                mock.patch.object(sources, "aired", return_value={}),
                mock.patch.object(sources, "prelisted", return_value=set()),
                mock.patch.object(sources, "stories", return_value={"合成氣象0822": ("", "原始氣象標題")}),
                mock.patch.object(sources, "load_collab_titles", return_value=collab_entries),
                mock.patch.object(sources, "blocked_by_note", return_value={}),
                mock.patch.object(sources, "sections", return_value=[(datetime(2026, 12, 18, 7, 50, 0), "0800")]),
                mock.patch.object(sources, "refresh_signals", return_value={}),
                mock.patch.object(auto, "load_rundowns", return_value={day: {"0800": [story]}}),
                mock.patch.object(auto, "load_tops", return_value={}),
                mock.patch.object(auto, "day_segments", return_value=segs),
                mock.patch.object(auto, "recording_ready", return_value=True),
                mock.patch.object(auto, "cut_live", side_effect=fake_live),
            ):
                recs = auto.process_day(day, cfg, _DummyIndex(), lambda _m: None, now)
        self.assertEqual(recs["合成氣象0822"].title, "【合成氣象】最新》人工修改版標題")
        self.assertTrue(any("標題採協作文件修改版" in n for n in recs["合成氣象0822"].notes))

    def test_p0_3_same_round_recut_and_collab_rename_uploads_v2_under_new_name(self) -> None:
        with tempfile.TemporaryDirectory() as td:
            root = Path(td) / "root"
            upload = Path(td) / "upload"
            day = date(2026, 12, 24)
            folder = deliver.target_folder(upload, day, 8 * 3600)
            folder.mkdir(parents=True)
            local_v1 = root / "1224" / "0800" / "原標題.mp4"
            local_v1.parent.mkdir(parents=True)
            local_v1.write_bytes(b"V1_CONTENT")

            recs = {"合成同輪0800": {"status": "已剪輯", "check": "人工", "output": str(local_v1), "start": 8 * 3600}}
            self.assertEqual(deliver.run(root, day, recs, {}, str(upload), lambda _m: None), 1)
            self.assertEqual((folder / "原標題.mp4").read_bytes(), b"V1_CONTENT")

            # 同輪重剪 V2 並因協作標題修改而改名
            local_v2 = local_v1.with_name("新標題.mp4")
            local_v1.write_bytes(b"V2_RECUT_NEW_CONTENT")
            os.rename(local_v1, local_v2)
            recs["合成同輪0800"]["output"] = str(local_v2)

            logs: list[str] = []
            self.assertEqual(deliver.sync_delivered_names(root, day, recs, str(upload), logs.append), 1)
            self.assertFalse((folder / "原標題.mp4").exists())
            self.assertTrue((folder / "新標題.mp4").is_file())
            # 緊接著 deliver.run() 必須補傳 V2，不可被 sync_delivered_names 吃掉
            self.assertEqual(deliver.run(root, day, recs, {}, str(upload), logs.append), 1)
            self.assertEqual((folder / "新標題.mp4").read_bytes(), b"V2_RECUT_NEW_CONTENT")
            # 下一輪不重傳
            self.assertEqual(deliver.run(root, day, recs, {}, str(upload), logs.append), 0)

    def test_deliver_sync_delivered_names_smb_winerror_53_67_retries_without_skipping(self) -> None:
        with tempfile.TemporaryDirectory() as td:
            root = Path(td) / "root"
            upload = Path(td) / "upload"
            day = date(2026, 12, 24)
            folder = deliver.target_folder(upload, day, 8 * 3600)
            folder.mkdir(parents=True)
            local = root / "1224" / "0800" / "網芳原名.mp4"
            local.parent.mkdir(parents=True)
            local.write_bytes(b"V1_SMB")

            recs = {"網芳稿0800": {"status": "已剪輯", "check": "人工", "output": str(local), "start": 8 * 3600}}
            self.assertEqual(deliver.run(root, day, recs, {}, str(upload), lambda _m: None), 1)

            local_new = local.with_name("網芳新名.mp4")
            os.rename(local, local_new)
            recs["網芳稿0800"]["output"] = str(local_new)

            real_stat = os.stat
            real_exists = Path.exists
            for winerr in (53, 67):
                with self.subTest(winerror=winerr):
                    def smb_down_stat(path, *args, **kwargs):
                        p = Path(path)
                        if str(p).startswith(str(folder)):
                            raise FileNotFoundError(errno.ENOENT, "The network path was not found", str(p), winerr)
                        return real_stat(path, *args, **kwargs)

                    def smb_down_exists(self_path, *args, **kwargs):
                        if str(self_path).startswith(str(folder)):
                            return False  # Python Path.exists() 吞掉 WinError 53/67 回 False
                        return real_exists(self_path, *args, **kwargs)

                    with (
                        mock.patch("os.stat", side_effect=smb_down_stat),
                        mock.patch.object(Path, "exists", smb_down_exists),
                    ):
                        self.assertEqual(deliver.sync_delivered_names(root, day, recs, str(upload), lambda _m: None), 0)
                    ledger = json.loads((root / "delivered" / "20261224.json").read_text(encoding="utf-8"))
                    self.assertNotIn("rename_skipped", ledger["網芳稿0800"], f"WinError {winerr} 絕不可寫入 rename_skipped")

            # 網路恢復後自動成功改名
            self.assertEqual(deliver.sync_delivered_names(root, day, recs, str(upload), lambda _m: None), 1)
            self.assertTrue((folder / "網芳新名.mp4").is_file())
            self.assertFalse((folder / "網芳原名.mp4").exists())


if __name__ == "__main__":
    unittest.main()
