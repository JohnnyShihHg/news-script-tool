"""Unit tests for credit-card draft verification against 2B tail frames in news_cut.auto.

Reproduces the 2026-12-19 case where an early write before actual airing found no head frame
and no headline bar, and `credit_spans` blindly matched an unrelated story's reporter credit
15 minutes earlier even though 2B `check_tail` rejected it (`對不上`).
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


class _FakeIndex:
    def ensure(self, _segs) -> None:
        return None

    def rows_between(self, _segs, _a: float, _b: float):
        return []


def _base_cfg(root: Path) -> dict:
    cfg = dict(auto.DEFAULTS)
    cfg.update({
        "output_root": str(root),
        "render": True,
        "bar_png": "bar.png",
        "ffmpeg": "ffmpeg",
        "start_trim_frames": 0,
        "collab_title_sync": False,
        "window_back_to_show": False,
    })
    return cfg


class CreditDraftTailVerificationTests(unittest.TestCase):
    def _run_case(
        self,
        *,
        events: list[sources.WriteEvent],
        tape: sources.Tape | None,
        spans: list[tuple[float, float]],
        tail_verdicts: dict[float, tuple[str, str]],
        guess: float | None = None,
        existing_state: dict[str, auto.Record] | None = None,
        cut_hit_on_event: dict[str, tuple[float, float]] | None = None,
    ) -> tuple[dict[str, auto.Record], list[tuple[float, float, Path]]]:
        day = date(2026, 12, 19)
        slug = "合成花牆測試1200"
        title = "合成花牆標題"
        segs = [Segment(Path("fake.mp4"), 13 * 3600 + 50 * 60)]
        story = RundownStory(slug=slug, style="SOT", tape_seconds=113, bars=[title], show="1400")
        rendered: list[tuple[float, float, Path]] = []

        def fake_cut_points(rec, _rows, _segs, _texts, _others, _a, _b, _claimed, _cfg, _tp, _early=False):
            if cut_hit_on_event and rec.written in cut_hit_on_event:
                s, e = cut_hit_on_event[rec.written]
                rec.start, rec.end = s, e
                rec.start_clock, rec.end_clock = auto.format_clock(s), auto.format_clock(e)
                rec.score = 1.0
                return
            rec.guess = guess
            rec.reason = "寫入時間附近的 ch04 畫面找不到這則的標題條"

        def fake_check_tail(rec, _segs, _tp, _cfg):
            verdict, note = tail_verdicts.get(rec.start, ("對不上", "片尾幀對不上：前後 3 秒都找不到（最像 0.13）"))
            rec.check = verdict
            if note:
                rec.notes.append(note)

        def fake_render(_segs, s, e, _bar, out_path, _ff):
            out_path.parent.mkdir(parents=True, exist_ok=True)
            out_path.write_bytes(b"MP4")
            rendered.append((s, e, out_path))

        with tempfile.TemporaryDirectory() as td:
            root = Path(td)
            cfg = _base_cfg(root)
            if existing_state:
                auto.save_state(root, day, existing_state)
            tapes = {slug: [tape]} if tape is not None else {}
            secs = [(datetime(2026, 12, 19, 13, 55, 0), "1400")]
            with mock.patch.object(auto.sources, "write_events", side_effect=lambda d: events if d == day else []), \
                 mock.patch.object(auto.sources, "extra_writes", return_value=[]), \
                 mock.patch.object(auto.sources, "renewed", return_value=set()), \
                 mock.patch.object(auto.sources, "load_tapes", return_value=tapes), \
                 mock.patch.object(auto.sources, "aired", return_value={}), \
                 mock.patch.object(auto.sources, "prelisted", return_value=set()), \
                 mock.patch.object(auto.sources, "stories", return_value={slug: ("", title)}), \
                 mock.patch.object(auto.sources, "blocked_by_note", return_value={}), \
                 mock.patch.object(auto.sources, "sections", return_value=secs), \
                 mock.patch.object(auto.sources, "refresh_signals", return_value={}), \
                 mock.patch.object(auto, "load_rundowns", return_value={day: {"1400": [story]}}), \
                 mock.patch.object(auto, "load_tops", return_value={}), \
                 mock.patch.object(auto, "day_segments", return_value=segs), \
                 mock.patch.object(auto, "recording_ready", return_value=True), \
                 mock.patch.object(auto, "cut_points", side_effect=fake_cut_points), \
                 mock.patch.object(auto, "credit_spans", return_value=spans), \
                 mock.patch.object(auto, "check_tail", side_effect=fake_check_tail), \
                 mock.patch.object(auto, "skip_dissolve_head"), \
                 mock.patch.object(auto, "render", side_effect=fake_render):
                recs = auto.process_day(day, cfg, _FakeIndex(), lambda _m: None, datetime(2026, 12, 19, 15, 0, 0))
                return recs, rendered

    def test_blind_credit_draft_rejected_when_2b_tail_mismatches_and_retries_on_later_write(self) -> None:
        slug = "合成花牆測試1200"
        tp = sources.Tape(
            "t1.mxf", 118.49, datetime(2026, 12, 19, 13, 23, 0),
            head_offset=0.5, head=b"\x01" * 16, head2=b"\x02" * 16,
            tail_offset=113.49, tail=b"\x03" * 16, tail2=b"\x04" * 16,
        )
        early_ev = sources.WriteEvent(
            datetime(2026, 12, 19, 14, 30, 51), slug, False,
            aired=datetime(2026, 12, 19, 14, 19, 23), refresh=True,
        )
        bogus_span = (14 * 3600 + 2 * 60 + 39.723, 14 * 3600 + 4 * 60 + 33.213)

        # Round 1: early write before actual airing -> credit_spans hits unrelated 14:02 clip,
        # 2B tail check says 對不上 -> must become NOCLIP (NOT_SEEN), NOT a bogus draft mp4.
        recs1, rendered1 = self._run_case(
            events=[early_ev],
            tape=tp,
            spans=[bogus_span],
            tail_verdicts={bogus_span[0]: ("對不上", "片尾幀對不上：前後 3 秒都找不到（最像 0.13）")},
        )
        self.assertEqual(rendered1, [])
        r1 = recs1[slug]
        self.assertEqual(r1.status, auto.NOCLIP)
        self.assertTrue(r1.reason.startswith(auto.NOT_SEEN), r1.reason)
        self.assertIsNone(r1.start)
        self.assertEqual(r1.output, "")

        # Round 2: real airing write arrives later -> NOT_SEEN triggers automatic retry and cuts cleanly.
        real_ev = sources.WriteEvent(
            datetime(2026, 12, 19, 14, 47, 14), slug, False,
            aired=datetime(2026, 12, 19, 14, 46, 11), refresh=True,
        )
        real_start = 14 * 3600 + 47 * 60 + 3.764
        real_end = real_start + 113.5
        recs2, rendered2 = self._run_case(
            events=[early_ev, real_ev],
            tape=tp,
            spans=[bogus_span],
            tail_verdicts={
                bogus_span[0]: ("對不上", "片尾幀對不上"),
                real_start: ("對上", "片尾幀對上（相似 1.00，偏 +0.00 秒）"),
            },
            existing_state={slug: r1},
            cut_hit_on_event={"14:47:14": (real_start, real_end)},
        )
        self.assertEqual(len(rendered2), 1)
        r2 = recs2[slug]
        self.assertEqual(r2.status, auto.DONE)
        self.assertEqual(r2.check, "對上")
        self.assertAlmostEqual(r2.start, real_start, places=3)

    def test_blind_credit_picks_candidate_that_matches_2b_tail(self) -> None:
        slug = "合成花牆測試1200"
        tp = sources.Tape(
            "t1.mxf", 118.49, datetime(2026, 12, 19, 13, 23, 0),
            head_offset=0.5, head=b"\x01" * 16, head2=b"\x02" * 16,
            tail_offset=113.49, tail=b"\x03" * 16, tail2=b"\x04" * 16,
        )
        ev = sources.WriteEvent(datetime(2026, 12, 19, 14, 30, 0), slug, False)
        closer_wrong = (14 * 3600 + 27 * 60, 14 * 3600 + 28 * 60 + 53.49)
        further_right = (14 * 3600 + 22 * 60, 14 * 3600 + 23 * 60 + 53.49)

        recs, rendered = self._run_case(
            events=[ev],
            tape=tp,
            spans=[closer_wrong, further_right],
            tail_verdicts={
                closer_wrong[0]: ("對不上", "片尾幀對不上（最像 0.13）"),
                further_right[0]: ("對上", "片尾幀對上（相似 0.94，偏 +0.02 秒）"),
            },
        )
        self.assertEqual(len(rendered), 1)
        r = recs[slug]
        self.assertEqual(r.status, auto.DONE)
        self.assertEqual(r.check, "對上")
        self.assertAlmostEqual(r.start, further_right[0], places=3)
        self.assertNotIn("待確認", r.output)

    def test_no_2b_tape_and_guess_present_still_emit_draft(self) -> None:
        slug = "合成花牆測試1200"
        ev = sources.WriteEvent(datetime(2026, 12, 19, 14, 30, 0), slug, False)
        span = (14 * 3600 + 27 * 60, 14 * 3600 + 28 * 60 + 53.0)

        # Case A: No 2B tape (iNEWS length fallback) -> tail is None -> still emits draft.
        recs_no_2b, rendered_no_2b = self._run_case(
            events=[ev],
            tape=None,
            spans=[span],
            tail_verdicts={},
        )
        self.assertEqual(len(rendered_no_2b), 1)
        self.assertEqual(recs_no_2b[slug].status, auto.DONE)
        self.assertEqual(recs_no_2b[slug].check, auto.DRAFT)

        # Case B: 2B tape with bar guess present -> still emits draft even if tail mismatches (cut short).
        tp = sources.Tape(
            "t1.mxf", 118.49, datetime(2026, 12, 19, 13, 23, 0),
            head_offset=0.5, head=b"\x01" * 16, head2=b"\x02" * 16,
            tail_offset=113.49, tail=b"\x03" * 16, tail2=b"\x04" * 16,
        )
        recs_guess, rendered_guess = self._run_case(
            events=[ev],
            tape=tp,
            spans=[span],
            tail_verdicts={span[0]: ("對不上", "片尾幀對不上")},
            guess=span[0] + 10.0,
        )
        self.assertEqual(len(rendered_guess), 1)
        self.assertEqual(recs_guess[slug].status, auto.DONE)
        self.assertEqual(recs_guess[slug].check, auto.DRAFT)

    def test_tail_decode_failure_keeps_draft_instead_of_dropping(self) -> None:
        slug = "合成花牆測試1200"
        tp = sources.Tape(
            "t1.mxf", 118.49, datetime(2026, 12, 19, 13, 23, 0),
            head_offset=0.5, head=b"\x01" * 16, head2=b"\x02" * 16,
            tail_offset=113.49, tail=b"\x03" * 16, tail2=b"\x04" * 16,
        )
        ev = sources.WriteEvent(datetime(2026, 12, 19, 14, 30, 0), slug, False)
        span = (14 * 3600 + 27 * 60, 14 * 3600 + 28 * 60 + 53.49)
        recs, rendered = self._run_case(
            events=[ev],
            tape=tp,
            spans=[span],
            tail_verdicts={span[0]: ("", "片尾幀檢查：讀不到 ch04 畫面")},
        )
        self.assertEqual(len(rendered), 1)
        self.assertEqual(recs[slug].status, auto.DONE)
        self.assertEqual(recs[slug].check, auto.DRAFT)


if __name__ == "__main__":
    unittest.main()
