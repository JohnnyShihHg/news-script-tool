"""Unit tests for refresh (抓新) handling in news_cut.sources and news_cut.auto:
1. [別台寫入] cross-show / later refresh events are preserved while quick reinstall duplicates are still dropped.
2. Same-show 抓新 (marked in log or newer 2B tape) re-cuts, archives old mp4 to 舊版/, overwrites output, and is idempotent.
"""
from __future__ import annotations

import sys
import tempfile
import unittest
from datetime import date, datetime
from pathlib import Path
from unittest import mock

sys.path.insert(0, str(Path(__file__).resolve().parents[1]))
from news_cut import auto, sources
from news_cut.recording import Segment
from news_cut.rundown import RundownStory


class RefreshSourcesTests(unittest.TestCase):
    def test_other_pc_write_cross_show_kept_but_quick_same_show_repeat_dropped(self) -> None:
        day = date(2026, 12, 15)
        log_text = "\n".join([
            "2026-12-15 12:05:00 [自動] 節次 1200",
            "2026-12-15 12:10:00 [寫入] 成功：1 則（合成新聞甲1200）｜播出 12:09:30",
            # 14 分鐘後同節重開 App 記的 [別台寫入]（12/09 案例）：仍略過
            "2026-12-15 12:24:00 [別台寫入] 已在文件、不是這台寫的：1 則（合成新聞甲1200）",
            # 跨到 1800 節別台抓新寫入：保留！
            "2026-12-15 18:00:00 [自動] 節次 1800",
            "2026-12-15 18:20:00 [別台寫入] 已在文件、不是這台寫的：1 則（合成新聞甲1200）",
            # 同節 30 分鐘後別台抓新寫入：保留給 auto.py 判斷（有抓新/新帶才重剪）
            "2026-12-15 18:55:00 [別台寫入] 已在文件、不是這台寫的：1 則（合成新聞甲1200）",
        ])
        with tempfile.TemporaryDirectory() as td:
            p = Path(td) / "inews-20261215.log"
            p.write_text(log_text, encoding="utf-8")
            evs = sources.write_events(day, Path(td), start="02:00")
            self.assertEqual([f"{e.when:%H:%M}" for e in evs], ["12:10", "18:20", "18:55"])
            self.assertEqual([e.other for e in evs], [False, True, True])

    def test_other_pc_write_parses_aired_times(self) -> None:
        day = date(2026, 12, 17)
        log_text = "\n".join([
            "2026-12-17 14:50:00 [自動] 節次 1400",
            "2026-12-17 14:50:05 [別台寫入] 已在文件、不是這台寫的：3 則（合成缺時1400、合成新聞甲1400、合成新聞乙1400）｜播出 -、14:10:00、14:15:30",
        ])
        next_day_log = "\n".join([
            "2026-12-18 00:05:00 [自動] 節次 2400",
            "2026-12-18 00:05:10 [別台寫入] 已在文件、不是這台寫的：1 則（合成跨夜2400）｜播出 23:58:00",
        ])
        with tempfile.TemporaryDirectory() as td:
            (Path(td) / "inews-20261217.log").write_text(log_text, encoding="utf-8")
            (Path(td) / "inews-20261218.log").write_text(next_day_log, encoding="utf-8")
            evs = sources.write_events(day, Path(td), start="02:00")
            self.assertEqual(len(evs), 4)
            self.assertEqual([e.slug for e in evs], ["合成缺時1400", "合成新聞甲1400", "合成新聞乙1400", "合成跨夜2400"])
            self.assertEqual([e.other for e in evs], [True, True, True, True])
            self.assertEqual([e.aired for e in evs], [
                None,
                datetime(2026, 12, 17, 14, 10, 0),
                datetime(2026, 12, 17, 14, 15, 30),
                datetime(2026, 12, 17, 23, 58, 0),
            ])
        # rundown 時間略快跨過午夜（23:59 寫入、播出 00:02）應解成隔日 00:02 而非前 24 小時
        self.assertEqual(
            sources._aired_at("00:02:00", datetime(2026, 12, 17, 23, 59, 0)),
            datetime(2026, 12, 18, 0, 2, 0),
        )

    def test_refresh_signals_and_write_event_flag(self) -> None:
        day = date(2026, 12, 15)
        log_text = "\n".join([
            "2026-12-15 18:00:00 [自動] 節次 1800",
            "2026-12-15 18:13:00 [寫入] 成功：1 則（合成抓新甲1800）｜播出 18:12:40",
            "2026-12-15 19:04:00 [校正略過] 合成抓新甲1800：只有抓新行，不改（抓新要用它的時間判斷）",
            "2026-12-15 19:04:28 [寫入] 成功：1 則（合成抓新甲1800）｜播出 19:04:10｜抓新 合成抓新甲1800",
            "2026-12-15 19:10:00 [重播抓新] 合成重播乙1800：文件是抓新行「抓新 合成重播乙1800」，照抓新寫入",
        ])
        with tempfile.TemporaryDirectory() as td:
            (Path(td) / "inews-20261215.log").write_text(log_text, encoding="utf-8")
            evs = sources.write_events(day, Path(td), start="02:00")
            self.assertEqual(len(evs), 2)
            self.assertFalse(evs[0].refresh)
            self.assertTrue(evs[1].refresh)
            sigs = sources.refresh_signals(day, Path(td), start="02:00")
            self.assertTrue(sources.has_refresh_near(sigs, "合成抓新甲1800", datetime(2026, 12, 15, 19, 4, 28)))
            self.assertTrue(sources.has_refresh_near(sigs, "合成重播乙1800", datetime(2026, 12, 15, 19, 10, 5)))
            self.assertFalse(sources.has_refresh_near(sigs, "合成抓新甲1800", datetime(2026, 12, 15, 18, 13, 0)))


class SameShowRefreshAutoTests(unittest.TestCase):
    def test_same_show_refresh_reason_distinguishes_repaste_vs_refresh(self) -> None:
        day = date(2026, 12, 15)
        prev = auto.Record(
            slug="合成新聞1800",
            written="18:13:00",
            status=auto.DONE,
            show="1800",
            tape_file="t1.mxf",
            tape_seconds=120.0,
            tape_modified="2026-12-15 18:00:00",
        )
        same_tp = sources.Tape("t1.mxf", 120.0, datetime(2026, 12, 15, 18, 0, 0))
        newer_tp = sources.Tape("t1.mxf", 123.1, datetime(2026, 12, 15, 18, 44, 0))
        ev_plain = sources.WriteEvent(datetime(2026, 12, 15, 19, 4, 28), "合成新聞1800", False)
        ev_flag = sources.WriteEvent(datetime(2026, 12, 15, 19, 4, 28), "合成新聞1800", False, refresh=True)

        # Plain re-paste with identical tape and no refresh signal -> skip
        self.assertEqual(auto._same_show_refresh_reason(ev_plain, prev, same_tp, {}, day), "")
        # Triggered by log refresh flag alone
        self.assertIn("文稿標記抓新", auto._same_show_refresh_reason(ev_flag, prev, same_tp, {}, day))
        # Triggered by newer 2B tape alone
        self.assertIn("2B 新帶", auto._same_show_refresh_reason(ev_plain, prev, newer_tp, {}, day))
        # Triggered by both
        both = auto._same_show_refresh_reason(ev_flag, prev, newer_tp, {}, day)
        self.assertIn("文稿標記抓新", both)
        self.assertIn("2B 新帶", both)

    def test_process_day_same_show_refresh_overwrites_old_and_archives_to_old_dir(self) -> None:
        day = date(2026, 12, 15)
        slug = "合成抓新新聞1800"
        title = "合成抓新標題"
        with tempfile.TemporaryDirectory() as td:
            root = Path(td)
            cfg = dict(auto.DEFAULTS)
            cfg.update({"output_root": str(root), "render": True, "bar_png": "bar.png", "ffmpeg": "ffmpeg", "start_trim_frames": 0})
            old_mp4 = root / "1215" / "1800" / f"{title}.mp4"
            old_mp4.parent.mkdir(parents=True, exist_ok=True)
            old_mp4.write_bytes(b"OLD_MP4_BYTES")

            # Seed state from earlier 18:13 cut
            old_rec = auto.Record(
                slug=slug,
                written="18:13:00",
                status=auto.DONE,
                show="1800",
                style="SOT",
                title=title,
                tape_file="v1.mxf",
                tape_seconds=115.0,
                tape_modified="2026-12-15 18:00:00",
                start=65600.0,
                end=65710.0,
                start_clock="18:13:20.000",
                end_clock="18:15:10.000",
                output=str(old_mp4),
            )
            auto.save_state(root, day, {slug: old_rec})

            ev1 = sources.WriteEvent(datetime(2026, 12, 15, 18, 13, 0), slug, False)
            ev2 = sources.WriteEvent(datetime(2026, 12, 15, 19, 4, 28), slug, False, refresh=True)
            tp1 = sources.Tape("v1.mxf", 115.0, datetime(2026, 12, 15, 18, 0, 0))
            tp2 = sources.Tape("v1.mxf", 123.1, datetime(2026, 12, 15, 18, 44, 0))
            story = RundownStory(slug=slug, style="SOT", tape_seconds=118, bars=[title], show="1800")

            render_calls: list[Path] = []

            def fake_render(_segs, _s, _e, _bar, out_path, _ff):
                out_path.parent.mkdir(parents=True, exist_ok=True)
                out_path.write_bytes(b"NEW_MP4_BYTES")
                render_calls.append(out_path)
                return out_path

            def fake_cut_points(rec, *_a, **_kw):
                rec.start, rec.end = 68773.253, 68891.538
                rec.start_clock, rec.end_clock = "19:06:13.253", "19:08:11.538"
                rec.check = "對上"

            dummy_index = mock.MagicMock()
            dummy_index.rows_between.return_value = []

            patches = [
                mock.patch.object(sources, "write_events", side_effect=lambda d: [ev1, ev2] if d == day else []),
                mock.patch.object(sources, "extra_writes", return_value=[]),
                mock.patch.object(sources, "renewed", return_value=set()),
                mock.patch.object(sources, "prelisted", return_value=set()),
                mock.patch.object(sources, "stories", return_value={slug: ("", title)}),
                mock.patch.object(sources, "blocked_by_note", return_value={}),
                mock.patch.object(sources, "sections", return_value=[(datetime(2026, 12, 15, 18, 0, 0), "1800")]),
                mock.patch.object(sources, "aired", return_value={}),
                mock.patch.object(sources, "refresh_signals", return_value={slug: [datetime(2026, 12, 15, 19, 4, 28)]}),
                mock.patch.object(sources, "load_tapes", return_value={slug: [tp1, tp2]}),
                mock.patch.object(auto, "load_rundowns", return_value={day: {"1800": [story]}}),
                mock.patch.object(auto, "load_tops", return_value={}),
                mock.patch.object(auto, "day_segments", return_value=[Segment(Path("seg.mp4"), 68400.0)]),
                mock.patch.object(auto, "recording_ready", return_value=True),
                mock.patch.object(auto, "cut_points", side_effect=fake_cut_points),
                mock.patch.object(auto, "skip_dissolve_head"),
                mock.patch.object(auto, "check_tail"),
                mock.patch.object(auto, "render", side_effect=fake_render),
            ]
            import contextlib
            with contextlib.ExitStack() as stack:
                for p in patches:
                    stack.enter_context(p)
                recs = auto.process_day(day, cfg, dummy_index, lambda _m: None, datetime(2026, 12, 15, 19, 20, 0))
                self.assertEqual(len(render_calls), 1)
                self.assertEqual(recs[slug].written, "19:04:28")
                self.assertEqual(recs[slug].status, auto.DONE)
                self.assertEqual(recs[slug].tape_modified, "2026-12-15 18:44:00")
                # New mp4 replaced old_mp4, and old bytes were archived under 1215/舊版/
                self.assertEqual(old_mp4.read_bytes(), b"NEW_MP4_BYTES")
                archived = list((root / "1215" / "舊版").glob(f"{title}_*.mp4"))
                self.assertEqual(len(archived), 1)
                self.assertEqual(archived[0].read_bytes(), b"OLD_MP4_BYTES")

                # Next poll round must be idempotent (no second render)
                recs2 = auto.process_day(day, cfg, dummy_index, lambda _m: None, datetime(2026, 12, 15, 19, 21, 0))
                self.assertEqual(len(render_calls), 1)
                self.assertEqual(recs2[slug].written, "19:04:28")


class OtherWriteSinceAndHintTests(unittest.TestCase):
    def test_stale_other_write_before_since_is_filtered_out(self) -> None:
        day = date(2026, 12, 17)
        # 15:53 重開補掃記進來的 1400 節舊稿（aired 13:55 / 14:41）必須被 since=14:50 濾掉
        old_show_ev = sources.WriteEvent(
            datetime(2026, 12, 17, 15, 53, 33),
            "合成舊節稿1400",
            False,
            aired=datetime(2026, 12, 17, 14, 1, 20),
            other=True,
        )
        # 同輪記進來的 1500 節稿（aired 15:02）應保留
        cur_show_ev = sources.WriteEvent(
            datetime(2026, 12, 17, 15, 53, 33),
            "合成當節稿1500",
            False,
            aired=datetime(2026, 12, 17, 15, 2, 8),
            other=True,
        )
        # 沒附播出時間的舊格式 [別台寫入] 仍照寫入時間判斷
        no_air_ev = sources.WriteEvent(
            datetime(2026, 12, 17, 15, 53, 33),
            "合成舊格式1500",
            False,
            aired=None,
            other=True,
        )
        self.assertFalse(auto._event_in_since(old_show_ev, day, "14:50"))
        self.assertTrue(auto._event_in_since(cur_show_ev, day, "14:50"))
        self.assertTrue(auto._event_in_since(no_air_ev, day, "14:50"))
        # 跨午夜 24 節（00:05 記、23:58 播）相對於 since=23:50 必須通過
        midnight_ev = sources.WriteEvent(
            datetime(2026, 12, 18, 0, 5, 10),
            "合成跨夜2400",
            False,
            aired=datetime(2026, 12, 17, 23, 58, 0),
            other=True,
        )
        self.assertTrue(auto._event_in_since(midnight_ev, day, "23:50"))

    def test_delayed_other_write_uses_aired_hint_up_to_two_hours_and_rundown_show(self) -> None:
        day = date(2026, 12, 17)
        midnight = datetime.combine(day, datetime.min.time())
        cfg = dict(auto.DEFAULTS)
        # 15:02 播出、15:53 才透過 [別台寫入] 記到（晚 51 分鐘 > 預設 30 分鐘）
        ev_1500 = sources.WriteEvent(
            datetime(2026, 12, 17, 15, 53, 33),
            "合成當節晚認1500",
            False,
            aired=datetime(2026, 12, 17, 15, 2, 8),
            other=True,
        )
        hint, air, used_air = auto._resolve_search_hint(ev_1500, {}, midnight, cfg)
        self.assertTrue(used_air)
        self.assertEqual(air, datetime(2026, 12, 17, 15, 2, 8))
        self.assertAlmostEqual(hint, 15 * 3600 + 2 * 60 + 8 + 60.0)

        # 端對端驗證 process_day：since="14:50" 時 1400 舊稿完全不進 state；1500 稿改用 15:02 搜尋且歸類 1500
        ev_1400 = sources.WriteEvent(
            datetime(2026, 12, 17, 15, 53, 33),
            "合成舊節補掃1400",
            False,
            aired=datetime(2026, 12, 17, 14, 1, 20),
            other=True,
        )
        story_1500 = RundownStory(slug="合成當節晚認1500", style="SOT", tape_seconds=60, bars=["合成當節標題"], show="1500")
        tp = sources.Tape("t1.mxf", 65.0, datetime(2026, 12, 17, 14, 50, 0))
        seen_hints: list[tuple[float, float]] = []

        def fake_cut_points(rec, _rows, _segs, _texts, _others, a, b, *_rest):
            seen_hints.append((a, b))
            rec.start, rec.end = 54130.0, 54190.0
            rec.start_clock, rec.end_clock = "15:02:10.000", "15:03:10.000"
            rec.check = "對上"

        dummy_index = mock.MagicMock()
        dummy_index.rows_between.return_value = []
        with tempfile.TemporaryDirectory() as td:
            root = Path(td)
            cfg.update({"output_root": str(root), "render": False, "start_trim_frames": 0})
            import contextlib
            patches = [
                mock.patch.object(sources, "write_events", side_effect=lambda d: [ev_1400, ev_1500] if d == day else []),
                mock.patch.object(sources, "extra_writes", return_value=[]),
                mock.patch.object(sources, "renewed", return_value=set()),
                mock.patch.object(sources, "prelisted", return_value=set()),
                mock.patch.object(sources, "stories", return_value={"合成當節晚認1500": ("", "合成當節標題")}),
                mock.patch.object(sources, "blocked_by_note", return_value={}),
                # 模擬 14:50→15:52 停擺、15:55 已換到 1600 的節次紀錄
                mock.patch.object(sources, "sections", return_value=[
                    (datetime(2026, 12, 17, 14, 50, 0), "1400"),
                    (datetime(2026, 12, 17, 15, 52, 1), "1500"),
                    (datetime(2026, 12, 17, 15, 55, 8), "1600"),
                ]),
                mock.patch.object(sources, "aired", return_value={}),
                mock.patch.object(sources, "refresh_signals", return_value={}),
                mock.patch.object(sources, "load_tapes", return_value={"合成當節晚認1500": [tp]}),
                mock.patch.object(auto, "load_rundowns", return_value={day: {"1500": [story_1500]}}),
                mock.patch.object(auto, "load_tops", return_value={}),
                mock.patch.object(auto, "day_segments", return_value=[Segment(Path("seg.mp4"), 53400.0)]),
                mock.patch.object(auto, "recording_ready", return_value=True),
                mock.patch.object(auto, "cut_points", side_effect=fake_cut_points),
                mock.patch.object(auto, "skip_dissolve_head"),
                mock.patch.object(auto, "check_tail"),
            ]
            with contextlib.ExitStack() as stack:
                for p in patches:
                    stack.enter_context(p)
                recs = auto.process_day(day, cfg, dummy_index, lambda _m: None, datetime(2026, 12, 17, 16, 0, 0), since="14:50")
                self.assertNotIn("合成舊節補掃1400", recs)
                self.assertIn("合成當節晚認1500", recs)
                self.assertEqual(recs["合成當節晚認1500"].show, "1500")
                self.assertEqual(len(seen_hints), 1)
                self.assertLess(seen_hints[0][0], 15 * 3600 + 2 * 60 + 8)
                self.assertGreater(seen_hints[0][1], 15 * 3600 + 2 * 60 + 8)


if __name__ == "__main__":
    unittest.main()
