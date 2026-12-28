"""Unit tests for news_cut.evening (filtering, grouping, anchor detection helpers, span merging)."""
from __future__ import annotations

import json
import sys
import tempfile
import unittest
from datetime import date
from pathlib import Path

sys.path.insert(0, str(Path(__file__).resolve().parents[1]))
from news_cut.auto import DEFAULTS, Texts
from news_cut.evening import (
    DEFAULT_BLOCKED_STYLES,
    DEFAULT_EXCLUDED_TERMS,
    EveningClip,
    RenderSpan,
    _first_clean_frame_index,
    _is_my_anchor_lead,
    _is_soft_blue,
    clip_offset_in_rendered,
    evening_filename,
    evening_group_sizes,
    evening_output_dir,
    evening_thumb_filename,
    is_evening_excluded,
    is_evening_style_allowed,
    load_evening_items,
    merge_spans,
    parse_gemini_frame_pick,
    pick_headline_clip,
)
from news_cut.index import Row


class EveningLogicTests(unittest.TestCase):
    def test_weather_and_special_exclusions(self) -> None:
        terms = list(DEFAULT_EXCLUDED_TERMS)
        self.assertTrue(is_evening_excluded("氣象主播-測試-3分", "", terms))
        self.assertTrue(is_evening_excluded("測試氣象1700", "", terms))
        self.assertTrue(is_evening_excluded("專題測試1800", "", terms))
        self.assertTrue(is_evening_excluded("一般測試1800", "專", terms))
        # Single-char '專' must not exclude mid-slug words like 專家
        self.assertFalse(is_evening_excluded("醫療專家談1800", "生", terms))
        self.assertFalse(is_evening_excluded("一般新聞1800", "社", terms))

    def test_blocked_styles(self) -> None:
        blocked = list(DEFAULT_BLOCKED_STYLES)
        for bad in ("SL", "sl", "BS", "改BS", "SOBS", "DRY", "乾", "乾稿"):
            self.assertFalse(is_evening_style_allowed(bad, blocked), bad)
        for good in ("SOT", "sot", "短SOT", "短sot", ""):
            self.assertTrue(is_evening_style_allowed(good, blocked), good)

    def test_group_sizes_match_frontend_rule(self) -> None:
        self.assertEqual(evening_group_sizes(0), [])
        self.assertEqual(evening_group_sizes(8), [8])
        self.assertEqual(evening_group_sizes(13), [6, 7])
        self.assertEqual(evening_group_sizes(18), [9, 9])
        self.assertEqual(evening_group_sizes(19), [9, 10])
        self.assertEqual(evening_group_sizes(20), [10, 10])

    def test_load_evening_items_filters_weather_and_bs(self) -> None:
        sample = {
            "date": "2026-12-15",
            "anchor": "合成主播",
            "items": [
                {"slug": "合成新聞甲1800", "style": "SOT", "time": "18:32:00", "group": "社", "included": True},
                {"slug": "氣象主播-合成-3分", "style": "LIVE", "time": "18:42:00", "group": "", "included": True},
                {"slug": "合成新聞乙", "style": "改BS", "time": "19:23:00", "group": "", "included": True},
                {"slug": "合成新聞丙1800", "style": "sot", "time": "18:45:00", "group": "生", "included": True},
            ],
        }
        with tempfile.TemporaryDirectory() as td:
            p = Path(td) / "evening.json"
            p.write_text(json.dumps(sample, ensure_ascii=False), encoding="utf-8")
            day, anchor, kept, dropped = load_evening_items(
                p,
                rules={"blocked_styles": list(DEFAULT_BLOCKED_STYLES), "excluded_terms": list(DEFAULT_EXCLUDED_TERMS)},
            )
            self.assertEqual(day, date(2026, 12, 15))
            self.assertEqual(anchor, "合成主播")
            self.assertEqual([x["slug"] for x in kept], ["合成新聞甲1800", "合成新聞丙1800"])
            self.assertEqual(len(dropped), 2)

    def test_exclusive_blue_badge_recognized_as_own_anchor_lead(self) -> None:
        texts = Texts(bars=["合成標題甲！網夯「合成窗簾」增溫10度"], tops=[])
        row = Row(
            t=69600.0,
            bar="合成標題甲!網夯合成窗簾增溫10度",
            blue_tag=True,
            left_tag=False,
            has_bar=False,
            dual=False,
            credit="EXC",
        )
        self.assertTrue(_is_my_anchor_lead(row, texts, DEFAULTS))
        signoff = Row(
            t=69597.0,
            bar="合成記者南投報導",
            blue_tag=True,
            left_tag=False,
            has_bar=False,
            dual=False,
        )
        self.assertFalse(_is_my_anchor_lead(signoff, texts, DEFAULTS))

    def test_merge_spans_joins_back_to_back_and_splits_on_gap(self) -> None:
        clips = [
            EveningClip("s1", "t1", "SOT", "18:32:00", 1, anchor_start=100.0, sot_start=110.0, sot_end=200.0),
            EveningClip("s2", "t2", "SOT", "18:34:00", 1, anchor_start=200.3, sot_start=215.0, sot_end=310.0),
            EveningClip("s3", "t3", "SOT", "18:46:00", 1, anchor_start=500.0, sot_start=520.0, sot_end=620.0),
        ]
        spans = merge_spans(clips)
        self.assertEqual(len(spans), 2)
        self.assertEqual((spans[0].start, spans[0].end, spans[0].slugs), (100.0, 310.0, ["s1", "s2"]))
        self.assertEqual((spans[1].start, spans[1].end, spans[1].slugs), (500.0, 620.0, ["s3"]))

    def test_output_path_and_filename_hardcoded_folder(self) -> None:
        out_dir = evening_output_dir(Path(r"D:\自動剪輯"), date(2026, 12, 15))
        self.assertEqual(out_dir, Path(r"D:\自動剪輯\1215\晚報"))
        self.assertEqual(evening_filename(date(2026, 12, 15), "合成主播", 1), "1215_合成主播晚報_1.mp4")
        self.assertEqual(evening_filename(date(2026, 12, 15), "", 2), "1215晚報_2.mp4")
        self.assertEqual(evening_thumb_filename(date(2026, 12, 15), "合成主播", 1), "1215_合成主播晚報_1.jpg")

    def test_pick_headline_clip_and_offset(self) -> None:
        c1 = EveningClip("s1", "一般標題甲", "SOT", "18:32:00", 1, anchor_start=100.0, sot_start=110.0, sot_end=200.0)
        c2 = EveningClip("s2", "最新》標題乙", "SOT", "18:34:00", 1, anchor_start=200.2, sot_start=215.0, sot_end=310.0)
        c3 = EveningClip("s3", "獨家》標題丙", "SOT", "18:46:00", 1, anchor_start=500.0, sot_start=520.0, sot_end=620.0)
        self.assertEqual(pick_headline_clip([c1, c2, c3]).slug, "s3")
        self.assertEqual(pick_headline_clip([c1, c2]).slug, "s2")
        self.assertEqual(pick_headline_clip([c1]).slug, "s1")
        spans = [
            RenderSpan(100.0, 310.0, "", "", ["s1", "s2"]),
            RenderSpan(500.0, 620.0, "", "", ["s3"]),
        ]
        off2 = clip_offset_in_rendered(spans, c2)
        self.assertAlmostEqual(off2[0], 100.2, places=6)
        self.assertAlmostEqual(off2[1], 115.0, places=6)
        off3 = clip_offset_in_rendered(spans, c3)
        self.assertAlmostEqual(off3[0], 210.0, places=6)
        self.assertAlmostEqual(off3[1], 230.0, places=6)

    def test_parse_gemini_frame_pick(self) -> None:
        self.assertEqual(parse_gemini_frame_pick('{"pick": 10, "reason": "雙眼睜開微笑自然"}', 12), (9, "雙眼睜開微笑自然"))
        self.assertEqual(parse_gemini_frame_pick('```json\n{"pick": 6, "reason": "清晰"}\n```', 12), (5, "清晰"))
        self.assertEqual(parse_gemini_frame_pick("選 #4 最好", 12)[0], 3)
        self.assertIsNone(parse_gemini_frame_pick('{"pick": 99}', 12)[0])

    def test_advance_past_prev_package_tail_bar_and_dissolve(self) -> None:
        # Already clean studio start -> no shift
        self.assertEqual(_first_clean_frame_index([0.0, 0.0, 0.0]), 0)
        # Leftover previous SOT blue badge (1.0) + 3-frame dissolve (1.0) -> advances to first clean studio frame
        self.assertEqual(_first_clean_frame_index([1.0, 1.0, 1.0, 0.94, 0.50, 0.0, 0.0]), 5)
        # Single-frame glitch dip inside blue bar should not stop prematurely
        self.assertEqual(_first_clean_frame_index([1.0, 0.1, 1.0, 0.0, 0.0]), 3)
        # All-blue window -> stay at 0 rather than blindly jumping
        self.assertEqual(_first_clean_frame_index([1.0, 0.9, 0.8]), 0)
        # Soft-blue pixel check detects both saturated and half-dissolved blue bars, not gray/white studio
        self.assertTrue(_is_soft_blue((20, 40, 210)))
        self.assertTrue(_is_soft_blue((55, 65, 130)))
        self.assertFalse(_is_soft_blue((120, 120, 125)))

    def test_excluded_strips_leading_tag_and_merge_spans_handles_overlap(self) -> None:
        self.assertTrue(is_evening_excluded("(寰)專題報導1800", "", ["專", "氣象"]))
        self.assertTrue(is_evening_excluded("【二】專訪1800", "", ["專", "氣象"]))
        c1 = EveningClip("a", "A", "SOT", "18:30:00", 1, anchor_start=100.0, sot_start=110.0, sot_end=200.0)
        c2 = EveningClip("b", "B", "SOT", "18:31:00", 1, anchor_start=195.0, sot_start=205.0, sot_end=300.0)
        spans = merge_spans([c1, c2])
        self.assertEqual(len(spans), 1)
        self.assertEqual((spans[0].start, spans[0].end), (100.0, 300.0))

    def test_p1_16_unsettled_segment_skips_indexing_and_reports_still_recording(self) -> None:
        from datetime import datetime
        from unittest import mock
        import subprocess
        from news_cut import evening, sources
        from news_cut.recording import Segment

        ev_day = date(2026, 12, 24)
        now = datetime(2026, 12, 24, 19, 35, 0)
        live_start = 19 * 3600 + 31 * 60  # 19:31:00 (unsettled until 19:41:20)

        class _Clock(datetime):
            @classmethod
            def now(cls, tz=None):
                return now

        def run_case(air_times: list[str]):
            with tempfile.TemporaryDirectory() as td:
                root = Path(td)
                items = [
                    {"slug": f"合成晚報{i}", "title": f"合成標題{i}", "style": "SOT", "time": t, "included": True}
                    for i, t in enumerate(air_times)
                ]
                ev_json = root / "evening.json"
                ev_json.write_text(json.dumps({"date": ev_day.isoformat(), "items": items}, ensure_ascii=False), encoding="utf-8")
                segs = [Segment(root / f"seg_{m}.mp4", live_start - 600 * k) for k, m in enumerate(range(8))]
                segs.sort(key=lambda s: s.start)
                for s in segs:
                    s.path.write_bytes(b"x")
                rendered: list[list[str]] = []

                class _FakeIndex:
                    def __init__(self, *_a, **_k):
                        pass

                    def ensure(self, need):
                        if any(s.start == live_start for s in need):
                            raise subprocess.CalledProcessError(1, ["ffmpeg"], stderr="moov atom not found")

                    def rows_between(self, *_a):
                        return []

                    def close(self):
                        pass

                def fake_cut(rec, *_a, **_k):
                    t = evening.parse_clock(rec.written)
                    if t + 60 > live_start:
                        rec.reason = "找不到 SOT 切點"
                    else:
                        rec.start, rec.end = t, t + 60

                rules = {
                    "blocked_styles": [],
                    "excluded_terms": [],
                    "inews_show": "1800",
                    "exclusive_prefix": "",
                    "latest_prefix": "",
                    "window_start": "18:30",
                    "window_end": "19:35",
                }
                cfg = dict(DEFAULTS, output_root=str(root), bar_png="bar.png", recording_settle_seconds=20)
                with (
                    mock.patch.object(evening, "datetime", _Clock),
                    mock.patch.object(evening, "Index", _FakeIndex),
                    mock.patch.object(evening, "cut_points", fake_cut),
                    mock.patch.object(evening, "load_config", lambda _r: dict(cfg)),
                    mock.patch.object(evening, "load_evening_rules", lambda *_: rules),
                    mock.patch.object(evening, "day_segments", lambda *_: segs),
                    mock.patch.object(evening, "load_rundowns", lambda _d: {}),
                    mock.patch.object(evening, "load_tops", lambda *_: {}),
                    mock.patch.object(evening, "skip_dissolve_head", lambda *_: None),
                    mock.patch.object(evening, "check_tail", lambda *_: None),
                    mock.patch.object(evening, "resolve_accel", lambda *_a, **_k: (False, False)),
                    mock.patch.object(evening, "find_anchor_start", lambda t, *_a, **_k: (t - 5, "", [])),
                    mock.patch.object(
                        evening,
                        "render_spans",
                        lambda _s, spans, _b, out, *_a, **_k: rendered.append([x for sp in spans for x in sp.slugs]) or out,
                    ),
                    mock.patch.object(sources, "load_tapes", return_value={}),
                    mock.patch.object(sources, "tape_for", side_effect=lambda _t, s, w: sources.Tape(s, 60.0, w)),
                ):
                    rep = evening.run_evening(ev_day, do_render=True, do_thumb=False, evening_path=ev_json, root=root, log=lambda _m: None)
                return rep, rendered

        # 1) 稿落在未封的 19:31 段：不得索引未封檔、不得輸出少一則的成品、必須回報「還沒錄完」
        rep1, ren1 = run_case(["18:45:00", "19:32:00"])
        self.assertEqual(ren1, [])
        self.assertIn("還沒錄完", rep1.get("warning", ""))
        self.assertTrue(rep1.get("still_recording"))

        # 2) 稿跨進未封的 19:31 段（19:30:40 + 60s）
        rep2, ren2 = run_case(["18:45:00", "19:30:40"])
        self.assertEqual(ren2, [])
        self.assertIn("還沒錄完", rep2.get("warning", ""))

        # 3) 兩則都已錄完、只有未用到的 19:31 還在錄：不索引未封檔且正常輸出兩則
        rep3, ren3 = run_case(["18:35:00", "18:45:00"])
        self.assertEqual(ren3, [["合成晚報0", "合成晚報1"]])
        self.assertEqual(rep3.get("still_recording", []), [])

    def test_render_spans_writes_part_file_atomically_and_cleans_up_on_error(self) -> None:
        from unittest import mock
        from news_cut import evening

        with tempfile.TemporaryDirectory() as tmp:
            root = Path(tmp)
            out = root / "1228_合成晚報_1.mp4"
            part = root / "1228_合成晚報_1.part.mp4"
            spans = [evening.RenderSpan(0.0, 10.0, "00:00:00", "00:00:10", ["合成甲"])]

            seen_targets: list[Path] = []

            def fake_ok(cmd_builder, *_a, **_k):
                cmd = cmd_builder(False, False)
                dst = Path(cmd[-1])
                seen_targets.append(dst)
                dst.write_bytes(b"mp4data")

            with (
                mock.patch.object(evening, "_build_render_spans_cmd", lambda _s, _sp, _b, dst, *_a: ["ffmpeg", str(dst)]),
                mock.patch.object(evening, "run_with_cuda_fallback", fake_ok),
            ):
                evening.render_spans([], spans, "bar.png", out, "ffmpeg")

            self.assertEqual(seen_targets, [part])
            self.assertTrue(out.is_file())
            self.assertEqual(out.read_bytes(), b"mp4data")
            self.assertFalse(part.exists())

            def fake_fail(cmd_builder, *_a, **_k):
                cmd = cmd_builder(False, False)
                Path(cmd[-1]).write_bytes(b"partial")
                raise RuntimeError("ffmpeg killed")

            with (
                mock.patch.object(evening, "_build_render_spans_cmd", lambda _s, _sp, _b, dst, *_a: ["ffmpeg", str(dst)]),
                mock.patch.object(evening, "run_with_cuda_fallback", fake_fail),
            ):
                with self.assertRaises(RuntimeError):
                    evening.render_spans([], spans, "bar.png", out, "ffmpeg")

            self.assertFalse(part.exists(), "失敗時必須清除 .part.mp4 暫存檔")
            self.assertEqual(out.read_bytes(), b"mp4data", "失敗時不得破壞既有成品")


if __name__ == "__main__":
    unittest.main()
