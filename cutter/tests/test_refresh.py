"""Unit tests for refresh (抓新) handling in news_cut.sources and news_cut.auto:
1. [別台寫入] cross-show / later refresh events are preserved while quick reinstall duplicates are still dropped.
2. Same-show 抓新 (marked in log or newer 2B tape) re-cuts, archives old mp4 to 舊版/, overwrites output, and is idempotent.
"""
from __future__ import annotations

import json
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


class PostSwitchBackfillShowTests(unittest.TestCase):
    def test_write_events_resolves_show_from_logged_ranges_and_midnight_crossing(self) -> None:
        day = date(2026, 12, 19)
        log_text = "\n".join([
            "2026-12-19 16:56:39 [自動] 節次 1700（提前換節）｜範圍 16:55:00（硬時間）～ 17:43:30（1800 硬時間）｜補掃 1600：範圍 15:55:00（硬時間）～ 16:55:00（1700 硬時間），納入 1 則，最後一則 16:52:00 合成舊節1600",
            "2026-12-19 17:26:42 [別台寫入] 已在文件、不是這台寫的：1 則（合成跨節稿1200）｜播出 17:25:31",
            # 17:45:01 提前換節 1700→1800 後，同輪補寫 1700 節的稿，並同時寫 1800 首則與 1600 補掃
            "2026-12-19 17:45:01 [自動] 節次 1800（提前換節）｜範圍 17:43:30（硬時間）～ 19:55:00（2000 硬時間）｜換節 1700 → 1800",
            "2026-12-19 17:45:09 [寫入] 成功：1 則（合成跨節稿1200）｜分隔線 ==== 17 ====｜播出 17:25:31｜抓新 合成跨節稿1200",
            "2026-12-19 17:45:09 [寫入] 成功：2 則（合成17尾稿1700、合成18首稿1800）｜播出 17:43:20、17:43:30",
            "2026-12-19 17:45:12 [別台寫入] 已在文件、不是這台寫的：1 則（合成補掃稿1600）｜播出 16:50:00",
            # 跨節點重開 App 造成的 15 分鐘內重複 [別台寫入]（同一 1700 節播出時間）：仍應去重
            "2026-12-19 17:46:00 [別台寫入] 已在文件、不是這台寫的：1 則（合成17尾稿1700）｜播出 17:43:20",
            "2026-12-19 23:56:00 [自動] 節次 2400（提前換節）｜範圍 23:55:00（硬時間）～ 01:00:00（沒有下一節）",
            "2026-12-19 23:59:00 [寫入] 成功：1 則（合成跨夜甲2400）｜播出 23:58:00",
        ])
        next_day_log = "\n".join([
            "2026-12-20 00:06:00 [寫入] 成功：1 則（合成跨夜乙2400）｜播出 00:05:00",
        ])
        with tempfile.TemporaryDirectory() as td:
            (Path(td) / "inews-20261219.log").write_text(log_text, encoding="utf-8")
            (Path(td) / "inews-20261220.log").write_text(next_day_log, encoding="utf-8")
            evs = sources.write_events(day, Path(td), start="02:00")
            self.assertEqual(
                [(e.slug, e.show) for e in evs],
                [
                    ("合成跨節稿1200", "1700"),
                    ("合成跨節稿1200", "1700"),
                    ("合成17尾稿1700", "1700"),
                    ("合成18首稿1800", "1800"),
                    ("合成補掃稿1600", "1600"),
                    ("合成跨夜甲2400", "2400"),
                    ("合成跨夜乙2400", "2400"),
                ],
            )

    def test_same_show_refresh_skips_repaste_of_same_airing_but_allows_later_airing_or_newer_tape(self) -> None:
        day = date(2026, 12, 19)
        prev = auto.Record(
            slug="合成跨節稿1200",
            written="17:26:42",
            status=auto.DONE,
            show="1700",
            tape_file="t1.mxf",
            tape_seconds=113.58,
            tape_modified="2026-12-19 11:23:04",
            start=62783.294,
            end=62891.441,
            start_clock="17:26:23.294",
            end_clock="17:28:11.441",
        )
        same_tp = sources.Tape("t1.mxf", 113.58, datetime(2026, 12, 19, 11, 23, 4))
        newer_tp = sources.Tape("t1.mxf", 118.0, datetime(2026, 12, 19, 17, 40, 0))
        # 同一次播出（17:25:31）於 20 分鐘後被重貼且帶 抓新、但 2B 帶子相同 → 應略過
        ev_same_airing = sources.WriteEvent(
            datetime(2026, 12, 19, 17, 45, 9),
            "合成跨節稿1200",
            False,
            aired=datetime(2026, 12, 19, 17, 25, 31),
            refresh=True,
            show="1700",
        )
        self.assertEqual(auto._same_show_refresh_reason(ev_same_airing, prev, same_tp, {}, day), "")
        # 同一次播出但 2B 換了新帶 → 仍應重剪
        self.assertIn("2B 新帶", auto._same_show_refresh_reason(ev_same_airing, prev, newer_tp, {}, day))
        # 同節次較晚再次播出（17:40:00 > prev.end 17:28:11）且帶 抓新 → 仍應重剪
        ev_later_airing = sources.WriteEvent(
            datetime(2026, 12, 19, 17, 41, 0),
            "合成跨節稿1200",
            False,
            aired=datetime(2026, 12, 19, 17, 40, 0),
            refresh=True,
            show="1700",
        )
        self.assertIn("文稿標記抓新", auto._same_show_refresh_reason(ev_later_airing, prev, same_tp, {}, day))

    def test_post_switch_local_backfill_does_not_create_next_show_key_or_overwrite_prev_cut(self) -> None:
        """重現 12/19：17:45:01 提前換節 1700→1800 後，17:45:09 本台補寫 1700 節（播出 17:25:31、帶抓新）。
        不可開出 `slug｜1800`，也不可重剪覆蓋已經剪好的 `slug｜1700`（全天與重開 since 模式皆同）。"""
        day = date(2026, 12, 19)
        slug = "合成跨節稿1200"
        title = "合成跨節標題"
        secs = [
            (datetime(2026, 12, 19, 11, 40, 0), "1200"),
            (datetime(2026, 12, 19, 16, 56, 39), "1700"),
            (datetime(2026, 12, 19, 17, 45, 1), "1800"),
        ]
        tp = sources.Tape("v1.mxf", 113.58, datetime(2026, 12, 19, 11, 23, 4))
        story_1200 = RundownStory(slug=slug, style="SOT", tape_seconds=108, bars=[title], show="1200")
        story_1700 = RundownStory(slug=slug, style="SOT", tape_seconds=108, bars=[title], show="1700")

        for ev_show_from_log in ("1700", ""):
            for since_mode in ("", "17:30"):
                with self.subTest(ev_show_from_log=ev_show_from_log, since=since_mode):
                    with tempfile.TemporaryDirectory() as td:
                        root = Path(td)
                        cfg = dict(auto.DEFAULTS)
                        cfg.update({"output_root": str(root), "render": True, "bar_png": "bar.png", "ffmpeg": "ffmpeg", "start_trim_frames": 0})
                        mp4_1200 = root / "1219" / "1200" / f"{title}.mp4"
                        mp4_1700 = root / "1219" / "1700" / f"{title}.mp4"
                        for p, payload in ((mp4_1200, b"MP4_1200"), (mp4_1700, b"MP4_1700")):
                            p.parent.mkdir(parents=True, exist_ok=True)
                            p.write_bytes(payload)

                        rec_1200 = auto.Record(
                            slug=slug, written="12:19:15", status=auto.DONE, show="1200", style="SOT", title=title,
                            tape_file="v1.mxf", tape_seconds=113.58, tape_modified="2026-12-19 11:23:04",
                            start=44398.475, end=44506.522, start_clock="12:19:58.475", end_clock="12:21:46.522",
                            output=str(mp4_1200), check="對上",
                        )
                        rec_1700 = auto.Record(
                            slug=slug, written="17:26:42", status=auto.DONE, show="1700", style="SOT", title=title,
                            tape_file="v1.mxf", tape_seconds=113.58, tape_modified="2026-12-19 11:23:04",
                            start=62783.294, end=62891.441, start_clock="17:26:23.294", end_clock="17:28:11.441",
                            output=str(mp4_1700), check="對上",
                        )
                        auto.save_state(root, day, {slug: rec_1200, f"{slug}｜1700": rec_1700})

                        ev_1200 = sources.WriteEvent(
                            datetime(2026, 12, 19, 12, 19, 15), slug, False,
                            aired=datetime(2026, 12, 19, 12, 19, 8), other=True, show="1200" if ev_show_from_log else "",
                        )
                        ev_1700 = sources.WriteEvent(
                            datetime(2026, 12, 19, 17, 26, 42), slug, False,
                            aired=datetime(2026, 12, 19, 17, 25, 31), other=True, show=ev_show_from_log,
                        )
                        ev_1700_backfill = sources.WriteEvent(
                            datetime(2026, 12, 19, 17, 45, 9), slug, False,
                            aired=datetime(2026, 12, 19, 17, 25, 31), refresh=True, other=False, show=ev_show_from_log,
                        )
                        # 另加一則 17:43:20 播、17:45:09 寫（晚不到 3 分鐘、used_air=False）的 1700 尾稿（有 log range 時仍歸 1700）
                        tail_slug = "合成17尾稿1700"
                        story_tail = RundownStory(slug=tail_slug, style="SOT", tape_seconds=60, bars=["合成17尾標"], show="1700")
                        ev_tail = sources.WriteEvent(
                            datetime(2026, 12, 19, 17, 45, 9), tail_slug, False,
                            aired=datetime(2026, 12, 19, 17, 43, 20), other=False, show=ev_show_from_log,
                        )

                        render_calls: list[Path] = []
                        def fake_render(_segs, _s, _e, _bar, out_path, _ff):
                            out_path.parent.mkdir(parents=True, exist_ok=True)
                            out_path.write_bytes(b"RENDERED")
                            render_calls.append(out_path)
                            return out_path

                        def fake_cut_points(rec, *_a, **_kw):
                            rec.start, rec.end = 63800.0, 63860.0
                            rec.start_clock, rec.end_clock = "17:43:20.000", "17:44:20.000"
                            rec.check = "對上"

                        dummy_index = mock.MagicMock()
                        dummy_index.rows_between.return_value = []
                        import contextlib
                        patches = [
                            mock.patch.object(sources, "write_events", side_effect=lambda d: [ev_1200, ev_1700, ev_1700_backfill, ev_tail] if d == day else []),
                            mock.patch.object(sources, "extra_writes", return_value=[]),
                            mock.patch.object(sources, "renewed", return_value=set()),
                            mock.patch.object(sources, "prelisted", return_value=set()),
                            mock.patch.object(sources, "stories", return_value={slug: ("", title), tail_slug: ("", "合成17尾標")}),
                            mock.patch.object(sources, "blocked_by_note", return_value={}),
                            mock.patch.object(sources, "sections", return_value=secs),
                            mock.patch.object(sources, "aired", return_value={}),
                            mock.patch.object(sources, "refresh_signals", return_value={slug: [datetime(2026, 12, 19, 17, 45, 9)]}),
                            mock.patch.object(sources, "load_tapes", return_value={slug: [tp], tail_slug: [tp]}),
                            mock.patch.object(auto, "load_rundowns", return_value={day: {"1200": [story_1200], "1700": [story_1700, story_tail]}}),
                            mock.patch.object(auto, "load_tops", return_value={}),
                            mock.patch.object(auto, "day_segments", return_value=[Segment(Path("seg.mp4"), 62400.0)]),
                            mock.patch.object(auto, "recording_ready", return_value=True),
                            mock.patch.object(auto, "cut_points", side_effect=fake_cut_points),
                            mock.patch.object(auto, "skip_dissolve_head"),
                            mock.patch.object(auto, "check_tail"),
                            mock.patch.object(auto, "render", side_effect=fake_render),
                        ]
                        with contextlib.ExitStack() as stack:
                            for p in patches:
                                stack.enter_context(p)
                            recs = auto.process_day(
                                day, cfg, dummy_index, lambda _m: None,
                                datetime(2026, 12, 19, 17, 46, 0),
                                since=since_mode,
                            )
                        self.assertNotIn(f"{slug}｜1800", recs)
                        self.assertIn(f"{slug}｜1700", recs)
                        self.assertEqual(recs[f"{slug}｜1700"].show, "1700")
                        self.assertEqual(recs[f"{slug}｜1700"].written, "17:26:42")
                        self.assertEqual(mp4_1700.read_bytes(), b"MP4_1700")
                        self.assertFalse((root / "1219" / "舊版").exists())
                        if ev_show_from_log:
                            self.assertEqual(recs[tail_slug].show, "1700")


    def test_all_dropped_in_doc_write_is_parsed_as_other_and_deduped_with_followup(self) -> None:
        day = date(2026, 12, 19)
        log_text = "\n".join([
            "2026-12-19 18:32:15 [自動] 節次 1800｜範圍 17:43:30（硬時間）～ 19:55:00（2000 硬時間）",
            "2026-12-19 18:32:21 [寫入] 整批都已經在文件裡，沒有寫入：1 則（合成搶寫稿1800）｜分隔線 ==== 18 ====｜播出 18:31:44",
            # 下一輪前端若補記 [別台寫入]（15 分鐘內、同節次）：應去重不重複觸發
            "2026-12-19 18:33:56 [別台寫入] 已在文件、不是這台寫的：1 則（合成搶寫稿1800）｜播出 18:33:28",
        ])
        with tempfile.TemporaryDirectory() as td:
            (Path(td) / "inews-20261219.log").write_text(log_text, encoding="utf-8")
            evs = sources.write_events(day, Path(td), start="02:00")
            self.assertEqual(len(evs), 1)
            self.assertEqual(evs[0].slug, "合成搶寫稿1800")
            self.assertTrue(evs[0].other)
            self.assertEqual(evs[0].show, "1800")
            self.assertEqual(evs[0].aired, datetime(2026, 12, 19, 18, 31, 44))


class DualTrackJsonlTests(unittest.TestCase):
    def test_jsonl_sources_manual_refresh_and_sibling_events_dir(self) -> None:
        day = date(2026, 12, 19)
        with tempfile.TemporaryDirectory() as td:
            base = Path(td)
            log_dir = base / "logs"
            ev_dir = base / "aired-events"
            log_dir.mkdir()
            ev_dir.mkdir()
            # 缺 show 時可利用 log 的節次範圍反推，且可透過 log_dir.parent / "aired-events" 自動找到 JSONL
            (log_dir / "inews-20261219.log").write_text(
                "\n".join([
                    "2026-12-19 17:55:00 [自動] 節次 1800｜範圍 17:43:30（硬時間）～ 19:55:00（2000 硬時間）",
                    "2026-12-19 18:10:00 [自動] 節次 1800",
                ]),
                encoding="utf-8",
            )
            rows = [
                # local + manual=False + refresh=False
                {"v": 1, "ts": "2026-12-19 18:12:00", "slug": "合成自寫甲1800", "show": "1800", "aired": "18:11:30", "source": "local", "manual": False, "refresh": False},
                # dropped_in_doc -> other=True
                {"v": 1, "ts": "2026-12-19 18:15:00", "slug": "合成搶寫乙1800", "show": "1800", "aired": "18:14:20", "source": "dropped_in_doc", "manual": False, "refresh": False},
                # 2 分鐘後同一節次 other（非抓新）應與 dropped_in_doc 去重
                {"v": 1, "ts": "2026-12-19 18:17:00", "slug": "合成搶寫乙1800", "show": "1800", "aired": "18:14:20", "source": "other", "manual": False, "refresh": False},
                # 同節次抓新 other（refresh=True）不可去重，且要納入 refresh_signals
                {"v": 1, "ts": "2026-12-19 18:20:00", "slug": "合成搶寫乙1800", "show": "1800", "aired": "18:19:10", "source": "other", "manual": False, "refresh": True},
                # manual=True + ISO UTC 時間（10:30:00Z -> 18:30:00 UTC+8）+ 缺 show 時退回 section_for_aired
                {"v": 1, "ts": "2026-12-19T10:30:00Z", "slug": "合成手動丙1800", "show": "", "aired": "18:28:00", "source": "local", "manual": True, "refresh": False},
            ]
            (ev_dir / "20261219.jsonl").write_text(
                "\n".join(json.dumps(r, ensure_ascii=False) for r in rows) + "\n",
                encoding="utf-8",
            )
            evs = sources.write_events(day, log_dir, start="02:00")
            self.assertEqual(
                [(e.slug, e.other, e.manual, e.refresh, e.show, e.when, e.aired) for e in evs],
                [
                    ("合成自寫甲1800", False, False, False, "1800", datetime(2026, 12, 19, 18, 12, 0), datetime(2026, 12, 19, 18, 11, 30)),
                    ("合成搶寫乙1800", True, False, False, "1800", datetime(2026, 12, 19, 18, 15, 0), datetime(2026, 12, 19, 18, 14, 20)),
                    ("合成搶寫乙1800", True, False, True, "1800", datetime(2026, 12, 19, 18, 20, 0), datetime(2026, 12, 19, 18, 19, 10)),
                    ("合成手動丙1800", False, True, False, "1800", datetime(2026, 12, 19, 18, 30, 0), datetime(2026, 12, 19, 18, 28, 0)),
                ],
            )
            sigs = sources.refresh_signals(day, log_dir, start="02:00")
            self.assertTrue(sources.has_refresh_near(sigs, "合成搶寫乙1800", datetime(2026, 12, 19, 18, 20, 0)))
            self.assertFalse(sources.has_refresh_near(sigs, "合成自寫甲1800", datetime(2026, 12, 19, 18, 12, 0)))

    def test_jsonl_midnight_2400_show(self) -> None:
        day = date(2026, 12, 19)
        with tempfile.TemporaryDirectory() as td:
            base = Path(td)
            log_dir = base / "logs"
            ev_dir = base / "custom-events"
            log_dir.mkdir()
            ev_dir.mkdir()
            rows = [
                {"v": 1, "ts": "2026-12-19 23:59:10", "slug": "合成跨夜甲2400", "show": "2400", "aired": "23:58:00", "source": "local", "manual": False, "refresh": False},
                {"v": 1, "ts": "2026-12-20 00:06:00", "slug": "合成跨夜乙2400", "show": "2400", "aired": "00:05:00", "source": "other", "manual": False, "refresh": False},
                {"v": 1, "ts": "2026-12-20 00:10:00", "slug": "合成跨夜丙2400", "show": "2400", "aired": "24:09:00", "source": "local", "manual": False, "refresh": True},
            ]
            (ev_dir / "20261219.jsonl").write_text(
                "\n".join(json.dumps(r, ensure_ascii=False) for r in rows) + "\n",
                encoding="utf-8",
            )
            evs = sources.write_events(day, log_dir, start="02:00", events_dir=ev_dir)
            self.assertEqual([e.slug for e in evs], ["合成跨夜甲2400", "合成跨夜乙2400", "合成跨夜丙2400"])
            self.assertEqual([e.show for e in evs], ["2400", "2400", "2400"])
            self.assertEqual([e.aired for e in evs], [
                datetime(2026, 12, 19, 23, 58, 0),
                datetime(2026, 12, 20, 0, 5, 0),
                datetime(2026, 12, 20, 0, 9, 0),
            ])
            sigs = sources.refresh_signals(day, log_dir, start="02:00", events_dir=ev_dir)
            self.assertTrue(sources.has_refresh_near(sigs, "合成跨夜丙2400", datetime(2026, 12, 20, 0, 10, 0)))

    def test_jsonl_corrupt_and_empty_tolerance_with_warning_logs(self) -> None:
        day = date(2026, 12, 19)
        with tempfile.TemporaryDirectory() as td:
            base = Path(td)
            log_dir = base / "logs"
            ev_dir = base / "aired-events"
            log_dir.mkdir()
            ev_dir.mkdir()
            (log_dir / "inews-20261219.log").write_text(
                "\n".join([
                    "2026-12-19 12:00:00 [自動] 節次 1200｜範圍 11:55:00（硬時間）～ 12:55:00（1300 硬時間）",
                    "2026-12-19 12:10:00 [寫入] 成功：1 則（合成舊日誌備援1200）｜播出 12:09:00",
                ]),
                encoding="utf-8",
            )
            jsonl_path = ev_dir / "20261219.jsonl"
            # 1) 混合空行、多種壞行與 1 筆合法事件
            jsonl_path.write_text(
                "\n".join([
                    "",
                    "   ",
                    "{broken json",
                    "[1, 2, 3]",
                    json.dumps({"v": 2, "ts": "2026-12-19 12:20:00", "slug": "錯版", "source": "local"}),
                    json.dumps({"v": True, "ts": "2026-12-19 12:20:00", "slug": "布林版", "source": "local"}),
                    json.dumps({"v": 1, "ts": "2026-12-19 12:20:00", "slug": "  ", "source": "local"}),
                    json.dumps({"v": 1, "ts": "not-a-ts", "slug": "壞時間", "source": "local"}),
                    json.dumps({"v": 1, "ts": "2026-12-19 12:20:00", "slug": "壞來源", "source": "unknown"}),
                    json.dumps({"v": 1, "ts": "2026-12-19 12:20:00", "slug": "合成有效事件1200", "show": "1200", "aired": "12:19:30", "source": "local", "manual": False, "refresh": False}, ensure_ascii=False),
                ]),
                encoding="utf-8",
            )
            with self.assertLogs("news_cut.sources", level="WARNING") as cm:
                evs = sources.write_events(day, log_dir, start="02:00", events_dir=ev_dir)
            self.assertEqual(len(cm.output), 7)
            self.assertEqual([e.slug for e in evs], ["合成舊日誌備援1200", "合成有效事件1200"])

            # 2) 全空檔應退回讀取完整 old log
            jsonl_path.write_text("\n\n", encoding="utf-8")
            evs_empty = sources.write_events(day, log_dir, start="02:00", events_dir=ev_dir)
            self.assertEqual([e.slug for e in evs_empty], ["合成舊日誌備援1200"])

            # 3) 全為壞行（0 筆有效）亦應記警告並退回 old log
            jsonl_path.write_text("{corrupt\n", encoding="utf-8")
            with self.assertLogs("news_cut.sources", level="WARNING") as cm2:
                evs_all_bad = sources.write_events(day, log_dir, start="02:00", events_dir=ev_dir)
            self.assertEqual(len(cm2.output), 1)
            self.assertEqual([e.slug for e in evs_all_bad], ["合成舊日誌備援1200"])

    def test_midday_upgrade_backfills_without_boundary_duplicates_and_falls_back_when_absent(self) -> None:
        day = date(2026, 12, 19)
        with tempfile.TemporaryDirectory() as td:
            base = Path(td)
            log_dir = base / "logs"
            ev_dir = base / "aired-events"
            log_dir.mkdir()
            ev_dir.mkdir()
            log_text = "\n".join([
                "2026-12-19 11:55:00 [自動] 節次 1200｜範圍 11:55:00（硬時間）～ 12:55:00（1300 硬時間）",
                "2026-12-19 12:10:00 [寫入] 成功：1 則（合成上午甲1200）｜播出 12:09:00",
                "2026-12-19 14:55:00 [自動] 節次 1500｜範圍 14:55:00（硬時間）～ 15:55:00（1600 硬時間）",
                # 14:59:59 與 JSONL 第一筆 15:00:02 屬同一筆交界寫入（相差 3 秒 <= 5 秒），應只保留 JSONL 那筆
                "2026-12-19 14:59:59 [寫入] 成功：1 則（合成交界乙1500）｜播出 14:59:30",
                # 15:00:00 不同 slug 在 jsonl_first_ts 之前，應保留補齊
                "2026-12-19 15:00:00 [寫入] 成功：1 則（合成交界不同丙1500）｜播出 14:59:45",
                # >= jsonl_first_ts 的 log 寫入（含同 slug 不同 show 交界測試不適用此處，應全由 JSONL 主導）
                "2026-12-19 15:05:00 [別台寫入] 已在文件、不是這台寫的：1 則（合成僅舊日誌不重複1500）｜播出 15:04:00",
            ])
            (log_dir / "inews-20261219.log").write_text(log_text, encoding="utf-8")

            # 先測無 JSONL 時完整退回舊 log
            evs_no_jsonl = sources.write_events(day, log_dir, start="02:00", events_dir=ev_dir)
            self.assertEqual(
                [e.slug for e in evs_no_jsonl],
                ["合成上午甲1200", "合成交界乙1500", "合成交界不同丙1500", "合成僅舊日誌不重複1500"],
            )

            # 盤中升級建立 JSONL（15:00:02 起）
            jsonl_rows = [
                {"v": 1, "ts": "2026-12-19 15:00:02", "slug": "合成交界乙1500", "show": "1500", "aired": "14:59:30", "source": "local", "manual": False, "refresh": False},
                # 12:18:00 若有同節 other 重複於補齊後 15 分鐘內會去重；此處在 15:10:00 為新事件
                {"v": 1, "ts": "2026-12-19 15:10:00", "slug": "合成下午丁1500", "show": "1500", "aired": "15:09:30", "source": "other", "manual": False, "refresh": False},
            ]
            (ev_dir / "20261219.jsonl").write_text(
                "\n".join(json.dumps(r, ensure_ascii=False) for r in jsonl_rows) + "\n",
                encoding="utf-8",
            )
            evs_mixed = sources.write_events(day, log_dir, start="02:00", events_dir=ev_dir)
            self.assertEqual(
                [(e.slug, e.when, e.show, e.other) for e in evs_mixed],
                [
                    ("合成上午甲1200", datetime(2026, 12, 19, 12, 10, 0), "1200", False),
                    ("合成交界不同丙1500", datetime(2026, 12, 19, 15, 0, 0), "1500", False),
                    ("合成交界乙1500", datetime(2026, 12, 19, 15, 0, 2), "1500", False),
                    ("合成下午丁1500", datetime(2026, 12, 19, 15, 10, 0), "1500", True),
                ],
            )

    def test_jsonl_boundary_cross_show_unified_dedup_and_quiet_since(self) -> None:
        day = date(2026, 12, 19)
        with tempfile.TemporaryDirectory() as td:
            base = Path(td)
            log_dir = base / "logs"
            ev_dir = base / "aired-events"
            log_dir.mkdir()
            ev_dir.mkdir()
            log_text = "\n".join([
                "2026-12-19 14:50:00 [自動] 節次 1400｜範圍 13:55:00（硬時間）～ 14:55:00（1500 硬時間）",
                "2026-12-19 14:54:00 [寫入] 成功：1 則（合成舊日誌同節1400）｜播出 14:53:30",
                "2026-12-19 14:57:00 [自動] 節次 1400",
                "2026-12-19 14:59:59 [寫入] 成功：1 則（合成跨節交界）｜播出 14:54:50",
                # 6 分鐘靜默停擺（15:00:00 -> 15:06:00）
                "2026-12-19 15:00:00 [自動] 節次 1500｜範圍 14:55:00（硬時間）～ 15:55:00（1600 硬時間）",
                "2026-12-19 15:06:00 [自動] 節次 1500",
            ])
            (log_dir / "inews-20261219.log").write_text(log_text, encoding="utf-8")
            jsonl_rows = [
                # 同 slug 但節次不同（1500 != 1400），即使在 5 秒內仍保留
                {"v": 1, "ts": "2026-12-19 15:00:02", "slug": "合成跨節交界", "show": "1500", "aired": "14:59:30", "source": "local", "manual": False, "refresh": False},
                # 與 backfill 14:54:00 同節(1400)且 15 分鐘內的 other（無 refresh）應由統一 last_seen 去重
                {"v": 1, "ts": "2026-12-19 15:02:00", "slug": "合成舊日誌同節1400", "show": "1400", "aired": "14:53:30", "source": "other", "manual": False, "refresh": False},
                # 無 aired 時對照 log quiet_gaps 取得 quiet_since
                {"v": 1, "ts": "2026-12-19 15:07:00", "slug": "合成停擺補寫1500", "show": "1500", "aired": "", "source": "local", "manual": False, "refresh": False},
            ]
            (ev_dir / "20261219.jsonl").write_text(
                "\n".join(json.dumps(r, ensure_ascii=False) for r in jsonl_rows) + "\n",
                encoding="utf-8",
            )
            evs = sources.write_events(day, log_dir, start="02:00", events_dir=ev_dir)
            self.assertEqual(
                [(e.slug, e.show, e.when, e.quiet_since) for e in evs],
                [
                    ("合成舊日誌同節1400", "1400", datetime(2026, 12, 19, 14, 54, 0), None),
                    ("合成跨節交界", "1400", datetime(2026, 12, 19, 14, 59, 59), None),
                    ("合成跨節交界", "1500", datetime(2026, 12, 19, 15, 0, 2), None),
                    ("合成停擺補寫1500", "1500", datetime(2026, 12, 19, 15, 7, 0), datetime(2026, 12, 19, 15, 0, 0)),
                ],
            )

    def test_jsonl_utf8_bom_on_line_1_parsed_without_warning(self) -> None:
        day = date(2026, 12, 19)
        with tempfile.TemporaryDirectory() as td:
            base = Path(td)
            log_dir = base / "logs"
            ev_dir = base / "aired-events"
            log_dir.mkdir()
            ev_dir.mkdir()
            rows = [
                {"v": 1, "ts": "2026-12-19 18:05:00", "slug": "合成BOM首行1800", "show": "1800", "aired": "18:04:30", "source": "local", "manual": False, "refresh": True},
                {"v": 1, "ts": "2026-12-19 18:06:00", "slug": "合成BOM次行1800", "show": "1800", "aired": "18:05:30", "source": "other", "manual": False, "refresh": False},
            ]
            payload = ("\n".join(json.dumps(r, ensure_ascii=False) for r in rows) + "\n").encode("utf-8")
            (ev_dir / "20261219.jsonl").write_bytes(b"\xef\xbb\xbf" + payload)
            with self.assertNoLogs("news_cut.sources", level="WARNING"):
                evs = sources.write_events(day, log_dir, start="02:00", events_dir=ev_dir)
                sigs = sources.refresh_signals(day, log_dir, start="02:00", events_dir=ev_dir)
            self.assertEqual([e.slug for e in evs], ["合成BOM首行1800", "合成BOM次行1800"])
            self.assertTrue(evs[0].refresh)
            self.assertTrue(sources.has_refresh_near(sigs, "合成BOM首行1800", datetime(2026, 12, 19, 18, 5, 0)))


class RerunRefreshCutTests(unittest.TestCase):
    def _run_refresh_case(
        self,
        *,
        slug: str,
        title: str,
        events: list[sources.WriteEvent],
        story: RundownStory,
        tapes: list[sources.Tape],
        initial_state: dict[str, auto.Record] | None = None,
        refresh_sigs: dict[str, list[datetime]] | None = None,
        now: datetime | None = None,
    ) -> tuple[dict[str, auto.Record], list[Path], Path]:
        import contextlib
        day = date(2026, 12, 30)
        td = tempfile.TemporaryDirectory()
        self.addCleanup(td.cleanup)
        root = Path(td.name)
        cfg = dict(auto.DEFAULTS)
        cfg.update({"output_root": str(root), "render": True, "bar_png": "bar.png", "ffmpeg": "ffmpeg", "start_trim_frames": 0})
        if initial_state:
            auto.save_state(root, day, initial_state)
        render_calls: list[Path] = []

        def fake_render(_segs, _s, _e, _bar, out_path, _ff):
            out_path.parent.mkdir(parents=True, exist_ok=True)
            out_path.write_bytes(b"NEW_MP4_BYTES")
            render_calls.append(out_path)
            return out_path

        def fake_cut_points(rec, *_a, **_kw):
            rec.start, rec.end = 49151.0, 49250.0
            rec.start_clock, rec.end_clock = "13:39:11.000", "13:40:50.000"
            rec.check = "對上"

        dummy_index = mock.MagicMock()
        dummy_index.rows_between.return_value = []
        with contextlib.ExitStack() as stack:
            for p in (
                mock.patch.object(sources, "write_events", side_effect=lambda d: events if d == day else []),
                mock.patch.object(sources, "extra_writes", return_value=[]),
                mock.patch.object(sources, "renewed", return_value=set()),
                mock.patch.object(sources, "prelisted", return_value=set()),
                mock.patch.object(sources, "stories", return_value={slug: ("", title)}),
                mock.patch.object(sources, "blocked_by_note", return_value={}),
                mock.patch.object(sources, "sections", return_value=[(datetime(2026, 12, 30, 11, 40, 0), "1200")]),
                mock.patch.object(sources, "aired", return_value={}),
                mock.patch.object(sources, "refresh_signals", return_value=refresh_sigs or {}),
                mock.patch.object(sources, "load_tapes", return_value={slug: tapes}),
                mock.patch.object(auto, "load_rundowns", return_value={day: {"1200": [story]}}),
                mock.patch.object(auto, "load_tops", return_value={}),
                mock.patch.object(auto, "day_segments", return_value=[Segment(Path("seg.mp4"), 48600.0)]),
                mock.patch.object(auto, "recording_ready", return_value=True),
                mock.patch.object(auto, "cut_points", side_effect=fake_cut_points),
                mock.patch.object(auto, "skip_dissolve_head"),
                mock.patch.object(auto, "check_tail"),
                mock.patch.object(auto, "render", side_effect=fake_render),
            ):
                stack.enter_context(p)
            recs = auto.process_day(day, cfg, dummy_index, lambda _m: None, now or datetime(2026, 12, 30, 13, 50, 0))
            if len(render_calls) == 1:
                recs2 = auto.process_day(day, cfg, dummy_index, lambda _m: None, datetime(2026, 12, 30, 13, 51, 0))
                self.assertEqual(len(render_calls), 1)
                self.assertEqual(recs2[slug].status, auto.DONE)
        return recs, render_calls, root

    def test_rerun_style_refresh_recuts_and_archives_old_clip(self) -> None:
        day = date(2026, 12, 30)
        slug = "合成生肖強運1200"
        title = "合成強運標題"
        with tempfile.TemporaryDirectory() as td:
            old_root = Path(td)
            old_mp4 = old_root / "1230" / "1200" / f"{title}.mp4"
            old_mp4.parent.mkdir(parents=True, exist_ok=True)
            old_mp4.write_bytes(b"OLD_MP4_BYTES")
            cfg = dict(auto.DEFAULTS)
            cfg.update({"output_root": str(old_root), "render": True, "bar_png": "bar.png", "ffmpeg": "ffmpeg", "start_trim_frames": 0})
            old_rec = auto.Record(
                slug=slug,
                written="12:27:20",
                status=auto.DONE,
                show="1200",
                style="SOT",
                title=title,
                tape_file="v1.mxf",
                tape_seconds=104.0,
                tape_modified="2026-12-30 12:00:00",
                start=44800.0,
                end=44899.0,
                start_clock="12:26:40.000",
                end_clock="12:28:19.000",
                output=str(old_mp4),
            )
            auto.save_state(old_root, day, {slug: old_rec})
            ev1 = sources.WriteEvent(datetime(2026, 12, 30, 12, 27, 20), slug, False, aired=datetime(2026, 12, 30, 12, 26, 40))
            ev2 = sources.WriteEvent(datetime(2026, 12, 30, 13, 40, 57), slug, False, aired=datetime(2026, 12, 30, 13, 39, 11), refresh=True)
            tp1 = sources.Tape("v1.mxf", 104.0, datetime(2026, 12, 30, 12, 0, 0))
            tp2 = sources.Tape("v1.mxf", 104.0, datetime(2026, 12, 30, 13, 25, 0))
            story = RundownStory(slug=slug, style="重播", tape_seconds=104, bars=[title], show="1200")
            render_calls: list[Path] = []

            def fake_render(_segs, _s, _e, _bar, out_path, _ff):
                out_path.parent.mkdir(parents=True, exist_ok=True)
                out_path.write_bytes(b"NEW_MP4_BYTES")
                render_calls.append(out_path)
                return out_path

            def fake_cut_points(rec, *_a, **_kw):
                rec.start, rec.end = 49151.0, 49250.0
                rec.start_clock, rec.end_clock = "13:39:11.000", "13:40:50.000"
                rec.check = "對上"

            import contextlib
            dummy_index = mock.MagicMock()
            dummy_index.rows_between.return_value = []
            with contextlib.ExitStack() as stack:
                for p in (
                    mock.patch.object(sources, "write_events", side_effect=lambda d: [ev1, ev2] if d == day else []),
                    mock.patch.object(sources, "extra_writes", return_value=[]),
                    mock.patch.object(sources, "renewed", return_value=set()),
                    mock.patch.object(sources, "prelisted", return_value=set()),
                    mock.patch.object(sources, "stories", return_value={slug: ("", title)}),
                    mock.patch.object(sources, "blocked_by_note", return_value={}),
                    mock.patch.object(sources, "sections", return_value=[(datetime(2026, 12, 30, 11, 40, 0), "1200")]),
                    mock.patch.object(sources, "aired", return_value={}),
                    mock.patch.object(sources, "refresh_signals", return_value={slug: [datetime(2026, 12, 30, 13, 40, 52)]}),
                    mock.patch.object(sources, "load_tapes", return_value={slug: [tp1, tp2]}),
                    mock.patch.object(auto, "load_rundowns", return_value={day: {"1200": [story]}}),
                    mock.patch.object(auto, "load_tops", return_value={}),
                    mock.patch.object(auto, "day_segments", return_value=[Segment(Path("seg.mp4"), 48600.0)]),
                    mock.patch.object(auto, "recording_ready", return_value=True),
                    mock.patch.object(auto, "cut_points", side_effect=fake_cut_points),
                    mock.patch.object(auto, "skip_dissolve_head"),
                    mock.patch.object(auto, "check_tail"),
                    mock.patch.object(auto, "render", side_effect=fake_render),
                ):
                    stack.enter_context(p)
                recs = auto.process_day(day, cfg, dummy_index, lambda _m: None, datetime(2026, 12, 30, 13, 50, 0))
                self.assertEqual(len(render_calls), 1)
                self.assertEqual(recs[slug].status, auto.DONE)
                self.assertEqual(recs[slug].written, "13:40:57")
                self.assertEqual(recs[slug].style, "重播")
                self.assertEqual(old_mp4.read_bytes(), b"NEW_MP4_BYTES")
                archived = list((old_root / "1230" / "舊版").glob(f"{title}_*.mp4"))
                self.assertEqual(len(archived), 1)
                self.assertEqual(archived[0].read_bytes(), b"OLD_MP4_BYTES")
                recs2 = auto.process_day(day, cfg, dummy_index, lambda _m: None, datetime(2026, 12, 30, 13, 51, 0))
                self.assertEqual(len(render_calls), 1)
                self.assertEqual(recs2[slug].status, auto.DONE)

    def test_saved_skip_for_rerun_style_is_rejudged_after_upgrade(self) -> None:
        slug = "合成舊跳過重播1200"
        title = "合成舊跳過標題"
        old_skip = auto.Record(
            slug=slug,
            written="13:40:57",
            status=auto.SKIP,
            reason="類型「重播」不是 SOT",
            show="1200",
            style="重播",
            title=title,
        )
        ev1 = sources.WriteEvent(datetime(2026, 12, 30, 12, 27, 20), slug, False, aired=datetime(2026, 12, 30, 12, 26, 40))
        ev2 = sources.WriteEvent(datetime(2026, 12, 30, 13, 40, 57), slug, False, aired=datetime(2026, 12, 30, 13, 39, 11), refresh=True)
        story = RundownStory(slug=slug, style="重播", tape_seconds=104, bars=[title], show="1200")
        tp = sources.Tape("v1.mxf", 104.0, datetime(2026, 12, 30, 13, 25, 0))
        recs, render_calls, _ = self._run_refresh_case(
            slug=slug,
            title=title,
            events=[ev1, ev2],
            story=story,
            tapes=[tp],
            initial_state={slug: old_skip},
            refresh_sigs={slug: [datetime(2026, 12, 30, 13, 40, 52)]},
        )
        self.assertEqual(len(render_calls), 1)
        self.assertEqual(recs[slug].status, auto.DONE)

    def test_non_weather_prerecorded_with_refresh_is_cut(self) -> None:
        slug = "合成抓新預錄1200"
        title = "合成預錄標題"
        ev = sources.WriteEvent(datetime(2026, 12, 30, 13, 40, 57), slug, False, aired=datetime(2026, 12, 30, 13, 39, 11), refresh=True)
        story = RundownStory(slug=slug, style="預錄", tape_seconds=100, bars=[title], show="1200")
        tp = sources.Tape("v2.mxf", 100.0, datetime(2026, 12, 30, 13, 25, 0))
        recs, render_calls, _ = self._run_refresh_case(
            slug=slug,
            title=title,
            events=[ev],
            story=story,
            tapes=[tp],
            refresh_sigs={slug: [datetime(2026, 12, 30, 13, 40, 52)]},
        )
        self.assertEqual(len(render_calls), 1)
        self.assertEqual(recs[slug].status, auto.DONE)

    def test_same_show_refresh_non_blocked_skip_restores_prev_done(self) -> None:
        day = date(2026, 12, 30)
        slug = "合成抓新誤跳過1200"
        title = "合成誤跳過標題"
        with tempfile.TemporaryDirectory() as td:
            root = Path(td)
            old_mp4 = root / "1230" / "1200" / f"{title}.mp4"
            old_mp4.parent.mkdir(parents=True, exist_ok=True)
            old_mp4.write_bytes(b"OLD_MP4_BYTES")
            cfg = dict(auto.DEFAULTS)
            cfg.update({"output_root": str(root), "render": True, "bar_png": "bar.png", "ffmpeg": "ffmpeg", "start_trim_frames": 0})
            old_rec = auto.Record(
                slug=slug,
                written="12:27:20",
                status=auto.DONE,
                show="1200",
                style="SOT",
                title=title,
                tape_file="v1.mxf",
                tape_seconds=104.0,
                tape_modified="2026-12-30 12:00:00",
                output=str(old_mp4),
            )
            auto.save_state(root, day, {slug: old_rec})
            ev1 = sources.WriteEvent(datetime(2026, 12, 30, 12, 27, 20), slug, False, aired=datetime(2026, 12, 30, 12, 26, 40))
            ev2 = sources.WriteEvent(datetime(2026, 12, 30, 13, 40, 57), slug, False, aired=datetime(2026, 12, 30, 13, 39, 11), refresh=True)
            story = RundownStory(slug=slug, style="奇怪樣式", tape_seconds=104, bars=[title], show="1200")
            tp = sources.Tape("v1.mxf", 104.0, datetime(2026, 12, 30, 13, 25, 0))
            import contextlib
            dummy_index = mock.MagicMock()
            with contextlib.ExitStack() as stack:
                for p in (
                    mock.patch.object(sources, "write_events", side_effect=lambda d: [ev1, ev2] if d == day else []),
                    mock.patch.object(sources, "extra_writes", return_value=[]),
                    mock.patch.object(sources, "renewed", return_value=set()),
                    mock.patch.object(sources, "prelisted", return_value=set()),
                    mock.patch.object(sources, "stories", return_value={slug: ("", title)}),
                    mock.patch.object(sources, "blocked_by_note", return_value={}),
                    mock.patch.object(sources, "sections", return_value=[(datetime(2026, 12, 30, 11, 40, 0), "1200")]),
                    mock.patch.object(sources, "aired", return_value={}),
                    mock.patch.object(sources, "refresh_signals", return_value={slug: [datetime(2026, 12, 30, 13, 40, 52)]}),
                    mock.patch.object(sources, "load_tapes", return_value={slug: [tp]}),
                    mock.patch.object(auto, "load_rundowns", return_value={day: {"1200": [story]}}),
                    mock.patch.object(auto, "load_tops", return_value={}),
                    mock.patch.object(auto, "day_segments", return_value=[Segment(Path("seg.mp4"), 48600.0)]),
                ):
                    stack.enter_context(p)
                recs = auto.process_day(day, cfg, dummy_index, lambda _m: None, datetime(2026, 12, 30, 13, 50, 0))
            self.assertEqual(recs[slug].status, auto.DONE)
            self.assertEqual(recs[slug].written, "12:27:20")
            self.assertTrue(any("保留原版成品" in n for n in recs[slug].notes))


if __name__ == "__main__":
    unittest.main()
