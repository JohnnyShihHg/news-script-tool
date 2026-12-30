"""Regression tests for blank/ambiguous rundown style inference in the automatic cutter."""
from __future__ import annotations

import json
import sys
import tempfile
import unittest
from contextlib import ExitStack
from datetime import date, datetime
from pathlib import Path
from unittest import mock

CUTTER_DIR = Path(__file__).resolve().parents[1]
if str(CUTTER_DIR) not in sys.path:
    sys.path.insert(0, str(CUTTER_DIR))

from news_cut import auto, sources  # noqa: E402
from news_cut.recording import Segment  # noqa: E402
from news_cut.rundown import RundownStory, load_json  # noqa: E402


def _make_tape(name: str, seconds: float = 90.0) -> sources.Tape:
    return sources.Tape(
        file=name,
        seconds=seconds,
        modified=datetime(2026, 12, 20, 18, 20, 0),
    )


class BlankStyleInferenceTests(unittest.TestCase):
    def test_infer_style_matches_core_rules_for_slug_video_id_and_ambiguous(self) -> None:
        rules = {
            "slug_style_terms": ["推播", "推稿標=推播", "SLIVE", "SL", "連線"],
            "video_id_styles": ["X5=SL"],
            "ambiguous_styles": {
                "D": {"live_terms": ["DL", "DLIVE", "SL", "連線", "延遲"], "live_style": "DLIVE", "else_style": "DRY"},
            },
        }
        style, note = sources.infer_style("", "合成尾牙宴18SL", video_id="20261220-308-X5", rules=rules)
        self.assertEqual(style, "SL")
        self.assertIn("依 slug 判定為「SL」", note)

        style2, note2 = sources.infer_style("", "合成連線18SLIVE", rules=rules)
        self.assertEqual(style2, "SLIVE")
        self.assertIn("SLIVE", note2)

        style3, note3 = sources.infer_style("", "合成推稿標活動1800", rules=rules)
        self.assertEqual(style3, "推播")
        self.assertIn("推播", note3)

        style4, note4 = sources.infer_style("", "合成無關鍵字1800", video_id="20261220-308-X5", rules=rules)
        self.assertEqual(style4, "SL")
        self.assertIn("20261220-308-X5", note4)

        style5, note5 = sources.infer_style("D", "合成現場1800", editor_note="連線處理", rules=rules)
        self.assertEqual(style5, "DLIVE")
        self.assertIn("DLIVE", note5)

        style6, note6 = sources.infer_style("D", "合成一般1800", editor_note="", rules=rules)
        self.assertEqual(style6, "DRY")
        self.assertIn("DRY", note6)

        style7, note7 = sources.infer_style("SOT", "合成一般1800", rules=rules)
        self.assertEqual((style7, note7), ("SOT", ""))

        style8, note8 = sources.infer_style("", "合成結構列", rules=rules)
        self.assertEqual((style8, note8), ("", ""))

    def test_load_json_and_stories_extract_video_id_and_latest_prefix(self) -> None:
        with tempfile.TemporaryDirectory() as tmp:
            root = Path(tmp)
            rd_path = root / "20261220.json"
            rd_path.write_text(
                json.dumps(
                    {
                        "date": "2026-12-20",
                        "shows": {
                            "1800": [
                                {
                                    "slug": "合成尾牙宴18SL",
                                    "id": "0000ABCD:00001234",
                                    "style": "",
                                    "tape_seconds": 90,
                                    "bars": ["合成標題一"],
                                    "video_id": "20261220-308-X5",
                                }
                            ]
                        },
                    },
                    ensure_ascii=False,
                ),
                encoding="utf-8",
            )
            shows = load_json(rd_path)
            self.assertEqual(shows["1800"][0].video_id, "20261220-308-X5")

            stories_dir = root / "search" / "20261220" / "stories"
            stories_dir.mkdir(parents=True)
            (stories_dir / "sample.nsml").write_text(
                "<nsml><fields>"
                "<string id=\"title\">合成尾牙宴18SL</string>"
                "<string id=\"v-style\"></string>"
                "<string id=\"v-editnote\">最新</string>"
                "<string id=\"video-id\">20261220-308-X5</string>"
                "<date id=\"modify-date\">1797766007</date>"
                "</fields><aeset><ae id=\"0\"><ap>[BAR_最新大]</ap><ap>T2合成尾牙標題</ap></ae></aeset></nsml>",
                encoding="utf-8",
            )
            with mock.patch.object(sources, "TOOL_DIR", root), \
                 mock.patch.dict(sources._story_cache, {}, clear=True), \
                 mock.patch.object(sources, "read_tool_config", return_value={}):
                found = sources.stories(date(2026, 12, 20))
                vids = sources.story_video_ids(date(2026, 12, 20))
            self.assertEqual(found["合成尾牙宴18SL"], ("最新", "最新》合成尾牙標題"))
            self.assertEqual(vids["合成尾牙宴18SL"], "20261220-308-X5")

    def test_process_day_infers_blank_style_sl_and_retries_prior_blank_skip(self) -> None:
        day = date(2026, 12, 20)
        now = datetime(2026, 12, 20, 19, 35, 0)
        with tempfile.TemporaryDirectory() as tmp:
            root = Path(tmp)
            cfg = dict(auto.DEFAULTS, output_root=str(root), render=False, tape_dir="")
            # Pre-seed an earlier SKIP record from before this fix ("類型「空白」不是 SOT").
            state_dir = root / "state"
            state_dir.mkdir(parents=True)
            (state_dir / "20261220.json").write_text(
                json.dumps(
                    {
                        "合成尾牙宴18SL": vars(
                            auto.Record(
                                slug="合成尾牙宴18SL",
                                written="19:25:33",
                                status=auto.SKIP,
                                reason="類型「空白」不是 SOT",
                                show="1800",
                                style="",
                                title="最新》合成尾牙標題",
                            )
                        )
                    },
                    ensure_ascii=False,
                ),
                encoding="utf-8",
            )
            events = [
                sources.WriteEvent(datetime(2026, 12, 20, 19, 25, 33), "合成尾牙宴18SL", False, show="1800"),
                sources.WriteEvent(datetime(2026, 12, 20, 19, 26, 0), "合成無詞1800", False, show="1800"),
                sources.WriteEvent(datetime(2026, 12, 20, 19, 27, 0), "合成推播1800", False, show="1800"),
                sources.WriteEvent(datetime(2026, 12, 20, 19, 28, 0), "合成純空白1800", False, show="1800"),
            ]
            rundowns = {
                day: {
                    "1800": [
                        RundownStory("合成尾牙宴18SL", "", 90, ["合成尾牙標題"], show="1800"),
                        RundownStory("合成無詞1800", "", 80, ["合成影像編號標題"], show="1800", video_id="20261220-309-X5"),
                        RundownStory("合成推播1800", "", 0, ["合成推播標題"], show="1800"),
                        RundownStory("合成純空白1800", "", 60, ["合成純空白標題"], show="1800"),
                    ]
                }
            }
            tapes = {
                "合成尾牙宴18SL": [_make_tape("20261220-308-X5_182057_合成尾牙宴18SL.mxf", 94.83)],
                "合成無詞1800": [_make_tape("20261220-309-X5_182500_合成無詞1800.mxf", 85.0)],
            }
            seg = Segment(path=root / "seg.mp4", start=19 * 3600)

            def fake_cut_points(rec, *_args, **_kwargs):
                rec.start, rec.end = 69946.0, 70036.0
                rec.start_clock, rec.end_clock = "19:25:46.000", "19:27:16.000"
                rec.status, rec.check = auto.CUTTABLE, "對上"

            def fake_live_points(rec, *_args, **_kwargs):
                rec.start, rec.end = 70040.0, 70100.0
                rec.start_clock, rec.end_clock = "19:27:20.000", "19:28:20.000"
                rec.status, rec.check = auto.CUTTABLE, "LIVE"

            with ExitStack() as stack:
                stack.enter_context(mock.patch.object(sources, "write_events", side_effect=lambda d: events if d == day else []))
                stack.enter_context(mock.patch.object(sources, "extra_writes", return_value=[]))
                stack.enter_context(mock.patch.object(sources, "renewed", return_value=set()))
                stack.enter_context(mock.patch.object(sources, "load_tapes", return_value=tapes))
                stack.enter_context(mock.patch.object(sources, "prelisted", return_value=set()))
                stack.enter_context(mock.patch.object(sources, "stories", return_value={}))
                stack.enter_context(mock.patch.object(sources, "story_video_ids", return_value={"合成尾牙宴18SL": "20261220-308-X5"}))
                stack.enter_context(mock.patch.object(sources, "read_tool_config", return_value={}))
                stack.enter_context(mock.patch.object(sources, "load_collab_titles", return_value=[]))
                stack.enter_context(mock.patch.object(sources, "blocked_by_note", return_value={}))
                stack.enter_context(mock.patch.object(sources, "sections", return_value=[(datetime(2026, 12, 20, 17, 45, 0), "1800")]))
                stack.enter_context(mock.patch.object(sources, "refresh_signals", return_value={}))
                stack.enter_context(mock.patch.object(sources, "aired", return_value={}))
                stack.enter_context(mock.patch.object(auto, "load_rundowns", return_value=rundowns))
                stack.enter_context(mock.patch.object(auto, "load_tops", return_value={}))
                stack.enter_context(mock.patch.object(auto, "day_segments", return_value=[seg]))
                stack.enter_context(mock.patch.object(auto, "recording_ready", return_value=True))
                stack.enter_context(mock.patch.object(auto, "cut_points", side_effect=fake_cut_points))
                stack.enter_context(mock.patch.object(auto, "cut_live", side_effect=fake_live_points))
                stack.enter_context(mock.patch.object(auto, "skip_dissolve_head"))
                fake_idx = mock.MagicMock()
                fake_idx.rows.return_value = []
                recs = auto.process_day(day, cfg, fake_idx, lambda _m: None, now)

            self.assertEqual(recs["合成尾牙宴18SL"].style, "SL")
            self.assertEqual(recs["合成尾牙宴18SL"].status, auto.CUTTABLE)
            self.assertTrue(any("依 slug 判定為「SL」" in n for n in recs["合成尾牙宴18SL"].notes))

            self.assertEqual(recs["合成無詞1800"].style, "SL")
            self.assertEqual(recs["合成無詞1800"].status, auto.CUTTABLE)
            self.assertTrue(any("20261220-309-X5" in n for n in recs["合成無詞1800"].notes))

            self.assertEqual(recs["合成推播1800"].style, "推播")
            self.assertEqual(recs["合成推播1800"].status, auto.CUTTABLE)
            self.assertEqual(recs["合成推播1800"].check, "LIVE")

            self.assertEqual(recs["合成純空白1800"].status, auto.SKIP)
            self.assertEqual(recs["合成純空白1800"].reason, "類型「空白」不是 SOT")


class StyleKeyAndDliveTests(unittest.TestCase):
    def test_style_key_and_title_prefix_normalize_hyphens_spaces_and_fullwidth(self) -> None:
        self.assertEqual(sources.style_key("D-LIVE"), "dlive")
        self.assertEqual(sources.style_key("D LIVE"), "dlive")
        self.assertEqual(sources.style_key("DLIVE"), "dlive")
        self.assertEqual(sources.style_key("Ｓ－ＬＩＶＥ"), "slive")
        self.assertEqual(sources.style_key("短-SOT"), "短sot")
        with mock.patch.object(sources, "read_tool_config", return_value={}):
            self.assertEqual(sources.title_prefix("", "D-LIVE", "合成溫泉會談標題"), "最新》")
            self.assertEqual(sources.title_prefix("", "D LIVE", "合成溫泉會談標題"), "最新》")
            self.assertEqual(sources.title_prefix("", "S-LIVE", "合成連線標題"), "最新》")
            self.assertEqual(sources.title_prefix("", "D-LIVE", "最新》已有前綴"), "")

    def test_process_day_cuts_dlive_and_variants_even_with_legacy_config(self) -> None:
        from contextlib import ExitStack
        from datetime import date, datetime
        from pathlib import Path
        import json
        import tempfile
        from unittest import mock
        from news_cut import auto
        from news_cut.recording import Segment
        from news_cut.rundown import RundownStory

        day = date(2026, 12, 30)
        now = datetime(2026, 12, 30, 16, 45, 0)
        with tempfile.TemporaryDirectory() as td:
            root = Path(td)
            cfg = dict(auto.DEFAULTS)
            cfg.update({
                "output_root": str(root),
                "render": False,
                "start_trim_frames": 0,
                # 模擬舊機 config.json：只有 dl，尚未有 dlive
                "sot_styles": ["sot", "短sot", "sl", "dl", "slive"],
            })
            state_dir = root / "state"
            state_dir.mkdir(parents=True, exist_ok=True)
            (state_dir / f"{day:%Y%m%d}.json").write_text(
                json.dumps(
                    {
                        "(寰)合成溫泉會談1000": {
                            "slug": "(寰)合成溫泉會談1000",
                            "written": "16:35:00",
                            "status": auto.SKIP,
                            "reason": "類型「D-LIVE」不是 SOT",
                            "show": "1600",
                            "style": "D-LIVE",
                            "title": "合成溫泉會談標題",
                        },
                    },
                    ensure_ascii=False,
                ),
                encoding="utf-8",
            )
            events = [
                sources.WriteEvent(datetime(2026, 12, 30, 16, 35, 0), "(寰)合成溫泉會談1000", False, show="1600"),
                sources.WriteEvent(datetime(2026, 12, 30, 16, 36, 0), "(寰)合成連線稿1200", False, show="1600"),
                sources.WriteEvent(datetime(2026, 12, 30, 16, 37, 0), "合成連線變體1800", False, show="1600"),
                sources.WriteEvent(datetime(2026, 12, 30, 16, 38, 0), "(寰)合成無帶長1200", False, show="1600"),
            ]
            rundowns = {
                day: {
                    "1600": [
                        RundownStory("(寰)合成溫泉會談1000", "D-LIVE", 61, ["合成溫泉會談標題"], show="1600"),
                        RundownStory("(寰)合成連線稿1200", "D", 90, ["合成連線稿標題"], show="1600"),
                        RundownStory("合成連線變體1800", "S-LIVE", 80, ["合成連線變體標題"], show="1600"),
                        RundownStory("(寰)合成無帶長1200", "D-LIVE", 0, ["合成無帶長標題"], show="1600"),
                    ]
                }
            }
            tapes = {
                "(寰)合成連線稿1200": [_make_tape("20261230-301-X7_162000_合成連線稿1200.mxf", 95.0)],
                "合成連線變體1800": [_make_tape("20261230-302-X5_162100_合成連線變體1800.mxf", 85.0)],
            }
            seg = Segment(path=root / "seg.mp4", start=16 * 3600)
            modes: dict[str, str] = {}

            def fake_cut_points(rec, *_args, **_kwargs):
                modes[rec.slug] = "sot"
                rec.start, rec.end = 59700.0, 59761.0
                rec.start_clock, rec.end_clock = "16:35:00.000", "16:36:01.000"
                rec.status, rec.check = auto.CUTTABLE, "對上"

            def fake_cut_live(rec, *_args, **_kwargs):
                modes[rec.slug] = "live"
                rec.start, rec.end = 59880.0, 59950.0
                rec.start_clock, rec.end_clock = "16:38:00.000", "16:39:10.000"
                rec.status, rec.check = auto.CUTTABLE, "LIVE"

            with ExitStack() as stack:
                stack.enter_context(mock.patch.object(sources, "write_events", side_effect=lambda d: events if d == day else []))
                stack.enter_context(mock.patch.object(sources, "extra_writes", return_value=[]))
                stack.enter_context(mock.patch.object(sources, "renewed", return_value=set()))
                stack.enter_context(mock.patch.object(sources, "load_tapes", return_value=tapes))
                stack.enter_context(mock.patch.object(sources, "prelisted", return_value=set()))
                stack.enter_context(mock.patch.object(sources, "stories", return_value={"(寰)合成連線稿1200": ("DL", "合成連線稿標題")}))
                stack.enter_context(mock.patch.object(sources, "story_video_ids", return_value={}))
                stack.enter_context(mock.patch.object(sources, "read_tool_config", return_value={}))
                stack.enter_context(mock.patch.object(sources, "load_collab_titles", return_value=[]))
                stack.enter_context(mock.patch.object(sources, "blocked_by_note", return_value={}))
                stack.enter_context(mock.patch.object(sources, "sections", return_value=[(datetime(2026, 12, 30, 15, 55, 0), "1600")]))
                stack.enter_context(mock.patch.object(sources, "refresh_signals", return_value={}))
                stack.enter_context(mock.patch.object(sources, "aired", return_value={}))
                stack.enter_context(mock.patch.object(auto, "load_rundowns", return_value=rundowns))
                stack.enter_context(mock.patch.object(auto, "load_tops", return_value={}))
                stack.enter_context(mock.patch.object(auto, "day_segments", return_value=[seg]))
                stack.enter_context(mock.patch.object(auto, "recording_ready", return_value=True))
                stack.enter_context(mock.patch.object(auto, "cut_points", side_effect=fake_cut_points))
                stack.enter_context(mock.patch.object(auto, "cut_live", side_effect=fake_cut_live))
                stack.enter_context(mock.patch.object(auto, "skip_dissolve_head"))
                fake_idx = mock.MagicMock()
                fake_idx.rows.return_value = []
                recs = auto.process_day(day, cfg, fake_idx, lambda _m: None, now)

            self.assertEqual(recs["(寰)合成溫泉會談1000"].status, auto.CUTTABLE)
            self.assertEqual(modes["(寰)合成溫泉會談1000"], "sot")
            self.assertTrue(any("iNEWS 帶長 61 秒" in n for n in recs["(寰)合成溫泉會談1000"].notes))

            self.assertEqual(recs["(寰)合成連線稿1200"].style, "DLIVE")
            self.assertEqual(recs["(寰)合成連線稿1200"].status, auto.CUTTABLE)
            self.assertEqual(modes["(寰)合成連線稿1200"], "sot")

            self.assertEqual(recs["合成連線變體1800"].status, auto.CUTTABLE)
            self.assertEqual(modes["合成連線變體1800"], "sot")

            self.assertEqual(recs["(寰)合成無帶長1200"].status, auto.CUTTABLE)
            self.assertEqual(modes["(寰)合成無帶長1200"], "live")
            self.assertTrue(any("改照 LIVE 標題條剪" in n for n in recs["(寰)合成無帶長1200"].notes))


if __name__ == "__main__":
    unittest.main()
