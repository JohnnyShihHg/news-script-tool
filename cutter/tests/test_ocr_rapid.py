"""Unit tests for Milestone M3 RapidOCR, fallback, Index v9 color crops, and check_machine."""
from __future__ import annotations

import json
import sys
import tempfile
import types
import unittest
from pathlib import Path
from unittest import mock

from PIL import Image

sys.path.insert(0, str(Path(__file__).resolve().parents[1]))

from news_cut import __main__ as cli_main
from news_cut import index, ocr
from news_cut.index import INDEX_VERSION, Index, Row, index_segment, load_index
from news_cut.ocr import RapidOcr, create_ocr, has_rapidocr
from news_cut.recording import Segment


class _FakeArray:
    def __init__(self, shape: tuple[int, ...], mode: str = "RGB") -> None:
        self.shape = shape
        self.mode = mode


def _install_fake_rapid_modules(engine_cls) -> dict[str, types.ModuleType]:
    fake_rapid = types.ModuleType("rapidocr_onnxruntime")
    fake_rapid.RapidOCR = engine_cls
    fake_np = types.ModuleType("numpy")
    fake_np.asarray = lambda im: _FakeArray((*im.size, 3), im.mode)
    return {"rapidocr_onnxruntime": fake_rapid, "numpy": fake_np}


class RapidOcrTests(unittest.TestCase):
    def test_rapidocr_reads_unicode_path_via_pil_and_parses_result(self) -> None:
        seen_inputs: list[object] = []

        class FakeRapidOCR:
            def __call__(self, arr):
                seen_inputs.append(arr)
                return ([[[0, 0], "合成新聞標題", 0.99], [[1, 1], "記者測試", 0.95]], [0.1])

        mods = _install_fake_rapid_modules(FakeRapidOCR)
        with tempfile.TemporaryDirectory() as td:
            img_path = Path(td) / "自動剪輯測試" / "中文路徑圖檔.jpg"
            img_path.parent.mkdir(parents=True)
            Image.new("RGB", (64, 32), (240, 210, 40)).save(img_path)

            with mock.patch.dict(sys.modules, mods):
                with RapidOcr() as engine:
                    self.assertTrue(engine.handles_color)
                    text = engine.read(img_path)
                self.assertIsNone(engine._engine)

        self.assertEqual(text, "合成新聞標題 記者測試")
        self.assertEqual(len(seen_inputs), 1)
        self.assertIsInstance(seen_inputs[0], _FakeArray)
        self.assertEqual(seen_inputs[0].mode, "RGB")

    def test_rapidocr_empty_result_returns_empty_string(self) -> None:
        class EmptyRapidOCR:
            def __call__(self, _arr):
                return (None, None)

        mods = _install_fake_rapid_modules(EmptyRapidOCR)
        with tempfile.TemporaryDirectory() as td:
            img_path = Path(td) / "empty.jpg"
            Image.new("RGB", (32, 16), (0, 0, 0)).save(img_path)
            with mock.patch.dict(sys.modules, mods):
                with RapidOcr() as engine:
                    self.assertEqual(engine.read(img_path), "")

    def test_has_rapidocr_and_create_ocr_fallback_on_missing_or_broken(self) -> None:
        with mock.patch.dict(sys.modules, {"rapidocr_onnxruntime": None}):
            self.assertFalse(has_rapidocr())

        fake_win_ocr = mock.MagicMock()
        for exc in (ImportError("no rapidocr"), ModuleNotFoundError("no onnx"), RuntimeError("dll fail"), OSError("bad dll")):
            logs: list[str] = []
            with (
                mock.patch.object(ocr, "RapidOcr", side_effect=exc),
                mock.patch.object(ocr, "Ocr", return_value=fake_win_ocr) as m_ocr,
            ):
                got = create_ocr(log=logs.append)
            self.assertIs(got, fake_win_ocr)
            m_ocr.assert_called_once()
            self.assertEqual(len(logs), 1)
            self.assertIn("[OCR] rapidocr_onnxruntime 無法使用", logs[0])
            self.assertIn("改用 Windows OCR", logs[0])

    def test_index_color_mode_uses_4_raw_crops_and_dedup(self) -> None:
        self.assertEqual(INDEX_VERSION, 9)
        with tempfile.TemporaryDirectory() as td:
            td_path = Path(td)
            seg_file = td_path / "seg_1000.mp4"
            seg_file.write_bytes(b"synthetic-color")
            seg = Segment(seg_file, 1000.0)
            cache = td_path / "cache"
            cache.mkdir()

            ffmpeg_cmds: list[list[str]] = []

            def fake_ffmpeg(cmd, **_kw):
                ffmpeg_cmds.append(list(cmd))
                work = Path(cmd[-1]).parent
                for n in (1, 2):
                    Image.new("RGB", index.SMALL, (20, 40, 200)).save(work / f"s{n:05d}.jpg")
                    # Identical bar image on frame 1 and frame 2 -> deduplicated by _bar_key
                    Image.new("RGB", (64, 16), (220, 200, 30)).save(work / f"b{n:05d}.jpg")
                    Image.new("RGB", (32, 16), (255, 255, 255)).save(work / f"c{n:05d}.jpg")
                    Image.new("RGB", (32, 16), (255, 255, 255)).save(work / f"t{n:05d}.jpg")

            class FakeColorOcr:
                handles_color = True

                def __init__(self) -> None:
                    self.calls: list[str] = []

                def read(self, path: Path) -> str:
                    self.calls.append(path.name)
                    if path.name.startswith("b"):
                        return "藍底黃字 彩色直接辨識"
                    if path.name.startswith("c"):
                        return "記者甲/台北"
                    if path.name.startswith("t"):
                        return "天標文字"
                    return ""

            fake_ocr = FakeColorOcr()
            with (
                mock.patch.object(index.subprocess, "run", side_effect=fake_ffmpeg),
                mock.patch.object(index, "keyframe_times", return_value=[0.0, 1.5]),
            ):
                rows = index_segment(seg, cache, fake_ocr, ffmpeg="ffmpeg", threads=1)

        self.assertEqual(len(rows), 2)
        self.assertEqual(len(ffmpeg_cmds), 1)
        fc = " ".join(ffmpeg_cmds[0])
        self.assertIn("split=4", fc)
        self.assertNotIn("w%05d.jpg", fc)
        self.assertEqual(rows[0].bar, "藍底黃字彩色直接辨識")
        self.assertEqual(rows[1].bar, "藍底黃字彩色直接辨識")
        self.assertEqual(rows[0].bar2, "")
        # Deduplication: only 1 bar, 1 credit, 1 top OCR read for 2 identical keyframes
        self.assertEqual(len(fake_ocr.calls), 3)

    def test_v8_to_v9_fast_upgrade_vs_suspicious_reindex_and_corrupt_json(self) -> None:
        with tempfile.TemporaryDirectory() as td:
            td_path = Path(td)
            cache = td_path / "cache"
            cache.mkdir()

            # Clean v8 -> fast metadata upgrade to v9 without ffmpeg/OCR
            clean_seg = Segment(td_path / "clean_v8.mp4", 100.0)
            clean_seg.path.write_bytes(b"clean-v8")
            clean_cache = index.cache_path(cache, clean_seg)
            clean_row = {
                "t": 100.0, "bar": "合成正常標題超過八個字", "blue_tag": True, "left_tag": False,
                "has_bar": True, "dual": False, "credit": "", "bar2": "", "top": "", "thumb": "",
            }
            clean_cache.write_text(
                json.dumps({"version": 8, "size": clean_seg.path.stat().st_size, "rows": [clean_row]}),
                encoding="utf-8",
            )
            with mock.patch.object(index.subprocess, "run") as m_run:
                got = index_segment(clean_seg, cache, lambda _p: "", ffmpeg="ffmpeg")
            m_run.assert_not_called()
            self.assertEqual(len(got), 1)
            self.assertEqual(json.loads(clean_cache.read_text(encoding="utf-8"))["version"], 9)

            # Suspicious v8 (has_bar=True, effective len < 8, bar2="") -> re-index
            bad_seg = Segment(td_path / "bad_v8.mp4", 200.0)
            bad_seg.path.write_bytes(b"bad-v8")
            bad_cache = index.cache_path(cache, bad_seg)
            bad_row = {
                "t": 200.0, "bar": "22/28", "blue_tag": False, "left_tag": False,
                "has_bar": True, "dual": False, "credit": "", "bar2": "", "top": "", "thumb": "",
            }
            bad_cache.write_text(
                json.dumps({"version": 8, "size": bad_seg.path.stat().st_size, "rows": [bad_row]}),
                encoding="utf-8",
            )

            def fake_ffmpeg(cmd, **_kw):
                work = Path(cmd[-1]).parent
                Image.new("RGB", index.SMALL, (230, 210, 30)).save(work / "s00001.jpg")
                for prefix in ("b", "w", "c", "t"):
                    Image.new("L", (64, 16), 120).save(work / f"{prefix}00001.jpg")

            with (
                mock.patch.object(index.subprocess, "run", side_effect=fake_ffmpeg) as m_run2,
                mock.patch.object(index, "keyframe_times", return_value=[0.0]),
            ):
                got_bad = index_segment(bad_seg, cache, lambda p: "重建標題文字超過八字" if p.name.startswith("b") else "", ffmpeg="ffmpeg")
            m_run2.assert_called_once()
            self.assertEqual(got_bad[0].bar, "重建標題文字超過八字")
            self.assertEqual(json.loads(bad_cache.read_text(encoding="utf-8"))["version"], 9)

            # Corrupt JSON -> safely re-indexes without crashing
            corrupt_seg = Segment(td_path / "corrupt.mp4", 300.0)
            corrupt_seg.path.write_bytes(b"corrupt")
            corrupt_cache = index.cache_path(cache, corrupt_seg)
            corrupt_cache.write_text("{not valid json", encoding="utf-8")
            with (
                mock.patch.object(index.subprocess, "run", side_effect=fake_ffmpeg) as m_run3,
                mock.patch.object(index, "keyframe_times", return_value=[0.0]),
            ):
                got_corrupt = index_segment(corrupt_seg, cache, lambda _p: "修復重索引標題", ffmpeg="ffmpeg")
            m_run3.assert_called_once()
            self.assertEqual(got_corrupt[0].bar, "修復重索引標題")
            self.assertEqual(json.loads(corrupt_cache.read_text(encoding="utf-8"))["version"], 9)

            # v6 -> v9 retimes fixed-GOP timestamps without re-running ffmpeg/OCR
            v6_seg = Segment(td_path / "v6.mp4", 400.0)
            v6_seg.path.write_bytes(b"v6-seg")
            v6_cache = index.cache_path(cache, v6_seg)
            v6_row = {
                "t": 400.0, "bar": "舊版時間校正測試標題", "blue_tag": True, "left_tag": False,
                "has_bar": True, "dual": False, "credit": "", "bar2": "", "top": "", "thumb": "",
            }
            v6_cache.write_text(
                json.dumps({"version": 6, "size": v6_seg.path.stat().st_size, "rows": [v6_row]}),
                encoding="utf-8",
            )
            with (
                mock.patch.object(index.subprocess, "run") as m_run4,
                mock.patch.object(index, "keyframe_times", return_value=[0.25]),
            ):
                got_v6 = index_segment(v6_seg, cache, lambda _p: "", ffmpeg="ffmpeg")
            m_run4.assert_not_called()
            self.assertAlmostEqual(got_v6[0].t, 400.25, places=3)
            self.assertEqual(json.loads(v6_cache.read_text(encoding="utf-8"))["version"], 9)

    def test_index_lazy_init_shared_rapidocr_and_load_index(self) -> None:
        with tempfile.TemporaryDirectory() as td:
            td_path = Path(td)
            cache = td_path / "cache"
            cache.mkdir()
            seg = Segment(td_path / "cached.mp4", 100.0)
            seg.path.write_bytes(b"cached")
            index.cache_path(cache, seg).write_text(
                json.dumps({
                    "version": 9,
                    "size": seg.path.stat().st_size,
                    "rows": [{"t": 100.0, "bar": "快取標題", "blue_tag": False, "left_tag": False,
                              "has_bar": True, "dual": False, "credit": "", "bar2": "", "top": "", "thumb": ""}],
                }),
                encoding="utf-8",
            )

            # 1. __init__ and cache-hit ensure() must NOT call create_ocr
            with mock.patch.object(index, "create_ocr") as m_create:
                pool = Index(cache, "ffmpeg", 1, lambda _m: None, ocr_workers=4)
                pool.ensure([seg])
                pool.close()
            m_create.assert_not_called()

            # 2. Cache miss uses a single shared RapidOcr when handles_color=True
            miss_seg = Segment(td_path / "miss.mp4", 200.0)
            miss_seg.path.write_bytes(b"miss")
            shared_rapid = mock.MagicMock()
            shared_rapid.handles_color = True
            shared_rapid.read.return_value = "共享RapidOCR讀出"

            def fake_ffmpeg(cmd, **_kw):
                work = Path(cmd[-1]).parent
                Image.new("RGB", index.SMALL, (20, 40, 200)).save(work / "s00001.jpg")
                for prefix in ("b", "c", "t"):
                    Image.new("RGB", (64, 16), 120).save(work / f"{prefix}00001.jpg")

            with (
                mock.patch.object(index, "create_ocr", return_value=shared_rapid) as m_create2,
                mock.patch.object(index.subprocess, "run", side_effect=fake_ffmpeg),
                mock.patch.object(index, "keyframe_times", return_value=[0.0]),
            ):
                pool2 = Index(cache, "ffmpeg", 1, lambda _m: None, ocr_workers=4)
                pool2.ensure([miss_seg])
                self.assertEqual(pool2.rows_between([miss_seg], 200.0, 210.0)[0].bar, "共享RapidOCR讀出")
                pool2.close()
            m_create2.assert_called_once()
            shared_rapid.close.assert_called_once()

            # 3. Degraded fallback mode: create_ocr returns Windows Ocr (handles_color=False) -> uses 5-output filter and pool
            win_seg = Segment(td_path / "win.mp4", 300.0)
            win_seg.path.write_bytes(b"win")
            win_ocr = mock.MagicMock()
            win_ocr.handles_color = False
            win_ocr.read.return_value = "降級WindowsOCR讀出"

            def fake_ffmpeg_win(cmd, **_kw):
                work = Path(cmd[-1]).parent
                Image.new("RGB", index.SMALL, (230, 210, 30)).save(work / "s00001.jpg")
                for prefix in ("b", "w", "c", "t"):
                    Image.new("L", (64, 16), 120).save(work / f"{prefix}00001.jpg")

            with (
                mock.patch.object(index, "create_ocr", return_value=win_ocr) as m_create_win,
                mock.patch.object(index.subprocess, "run", side_effect=fake_ffmpeg_win),
                mock.patch.object(index, "keyframe_times", return_value=[0.0]),
            ):
                pool_win = Index(cache, "ffmpeg", 1, lambda _m: None, ocr_workers=1)
                pool_win.ensure([win_seg])
                self.assertEqual(pool_win.rows_between([win_seg], 300.0, 310.0)[0].bar, "降級WindowsOCR讀出")
                pool_win.close()
            m_create_win.assert_called_once()
            win_ocr.close.assert_called_once()

            # 4. load_index uses create_ocr()
            with mock.patch.object(index, "create_ocr", return_value=shared_rapid) as m_create3:
                loaded = load_index([seg], cache, ffmpeg="ffmpeg")
            m_create3.assert_called_once()
            self.assertEqual(len(loaded), 1)

    def test_check_machine_reports_rapidocr_vs_windows_ocr(self) -> None:
        class _FakeRapid:
            handles_color = True
            def __enter__(self): return self
            def __exit__(self, *_a): return None

        class _FakeWin:
            handles_color = False
            def __enter__(self): return self
            def __exit__(self, *_a): return None

        with tempfile.TemporaryDirectory() as td:
            cfg = {
                "ffmpeg": "ffmpeg", "recording_root": "", "tape_dir": "",
                "rundown_url": "", "bar_png": "", "deliver_root": "",
            }
            fake_ff = mock.MagicMock(returncode=0, stdout="ffmpeg version test")
            with (
                mock.patch("news_cut.auto.DEFAULTS", {"output_root": td}),
                mock.patch("news_cut.auto.load_config", return_value=cfg),
                mock.patch.object(cli_main.subprocess, "run", return_value=fake_ff),
                mock.patch("news_cut.ocr.create_ocr", return_value=_FakeRapid()),
            ):
                rep_rapid = cli_main.check_machine()
            ocr_item = next(i for i in rep_rapid["items"] if "文字辨識" in i["name"])
            self.assertEqual(ocr_item["name"], "繁中文字辨識（RapidOCR）")
            self.assertTrue(ocr_item["ok"])

            with (
                mock.patch("news_cut.auto.DEFAULTS", {"output_root": td}),
                mock.patch("news_cut.auto.load_config", return_value=cfg),
                mock.patch.object(cli_main.subprocess, "run", return_value=fake_ff),
                mock.patch("news_cut.ocr.create_ocr", return_value=_FakeWin()),
            ):
                rep_win = cli_main.check_machine()
            win_item = next(i for i in rep_win["items"] if "文字辨識" in i["name"])
            self.assertEqual(win_item["name"], "繁中文字辨識（RapidOCR）")
            self.assertFalse(win_item["ok"])
            self.assertFalse(win_item["need"])
            self.assertIn("Windows OCR", win_item["detail"])

    def test_rapidocr_disables_angle_cls_when_supported(self) -> None:
        seen_kwargs: list[dict] = []

        class KwargRapidOCR:
            def __init__(self, **kwargs) -> None:
                seen_kwargs.append(kwargs)

            def __call__(self, _arr):
                return (None, None)

        mods = _install_fake_rapid_modules(KwargRapidOCR)
        with mock.patch.dict(sys.modules, mods):
            with RapidOcr():
                pass
        self.assertEqual(seen_kwargs, [{"use_angle_cls": False}])

    @unittest.skipUnless(index.np is not None, "numpy not installed")
    def test_features_numpy_matches_pure_python_and_1080p_color_dedup_skips_weather_and_blanks(self) -> None:
        from PIL import ImageDraw

        with tempfile.TemporaryDirectory() as td:
            td_path = Path(td)
            # 1. features() parity across yellow bar, blue tag, left tag, dual seam
            small_path = td_path / "s_dual.jpg"
            img = Image.new("RGB", index.SMALL, (30, 30, 30))
            px = img.load()
            for y in range(206, 214):
                for x in range(2, 28):
                    px[x, y] = (10, 20, 210)
            for y in range(220, 240):
                for x in range(120, 470):
                    px[x, y] = (230, 210, 30)
            for y in range(40, 195):
                px[index.SEAM_X, y] = (240, 240, 240)
                px[index.SEAM_X - 8, y] = (30, 30, 30)
                px[index.SEAM_X + 8, y] = (30, 30, 30)
            img.save(small_path)

            f_np = index.features(small_path)
            saved_np = index.np
            try:
                index.np = None
                f_py = index.features(small_path)
            finally:
                index.np = saved_np
            self.assertEqual(f_np, f_py)
            self.assertTrue(f_np["has_bar"])
            self.assertTrue(f_np["blue_tag"])
            self.assertTrue(f_np["dual"])

            # 2. 1080p color dedup: rotating left weather box (x<420) dedupes b; blank/sky c and blank t skip OCR
            seg_file = td_path / "seg_hd.mp4"
            seg_file.write_bytes(b"hd-synthetic")
            seg = Segment(seg_file, 500.0)
            cache = td_path / "cache"
            cache.mkdir()

            def fake_ffmpeg(cmd, **_kw):
                work = Path(cmd[-1]).parent
                for n in (1, 2):
                    Image.new("RGB", index.SMALL, (230, 210, 30)).save(work / f"s{n:05d}.jpg")
                    # b: identical headline region (x>=420), different left weather box (x<420)
                    b_img = Image.new("RGB", (1920, 90), (230, 210, 30))
                    bd = ImageDraw.Draw(b_img)
                    bd.rectangle([450, 20, 1500, 70], fill=(20, 40, 180))
                    bd.rectangle([100, 15, 380, 75], fill=(20, 180, 40) if n == 1 else (200, 40, 40))
                    b_img.save(work / f"b{n:05d}.jpg")
                    # c: frame 1 is solid bright sky (>35% white, 0 text edges -> skipped); frame 2 has sharp white stripes
                    c_img = Image.new("RGB", (1050, 48), (245, 245, 245) if n == 1 else (30, 30, 30))
                    if n == 2:
                        cd = ImageDraw.Draw(c_img)
                        for x in range(80, 480, 14):
                            cd.rectangle([x, 10, x + 5, 36], fill=(250, 250, 250))
                    c_img.save(work / f"c{n:05d}.jpg")
                    # t: frame 1 is uniform dark (0 edges -> skipped); frame 2 has bright text stripes
                    t_img = Image.new("RGB", (1100, 130), (25, 25, 25))
                    if n == 2:
                        tdraw = ImageDraw.Draw(t_img)
                        for x in range(100, 520, 16):
                            tdraw.rectangle([x, 20, x + 6, 90], fill=(240, 240, 240))
                    t_img.save(work / f"t{n:05d}.jpg")

            calls: list[str] = []

            class FakeHDColorOcr:
                handles_color = True

                def read(self, path: Path) -> str:
                    calls.append(path.name)
                    if path.name.startswith("b"):
                        return "合成本則HD標題文字"
                    if path.name.startswith("c"):
                        return "記者甲/台北"
                    if path.name.startswith("t"):
                        return "合成天標文字"
                    return ""

            with (
                mock.patch.object(index.subprocess, "run", side_effect=fake_ffmpeg),
                mock.patch.object(index, "keyframe_times", return_value=[0.0, 1.5]),
            ):
                rows = index_segment(seg, cache, FakeHDColorOcr(), ffmpeg="ffmpeg", threads=2)

            self.assertEqual(len(rows), 2)
            # Only 1 b read (frame 2 deduped despite weather box change), 1 c read (frame 1 sky skipped), 1 t read (frame 1 blank skipped)
            self.assertEqual(sorted(calls), ["b00001.jpg", "c00002.jpg", "t00002.jpg"])
            self.assertEqual(rows[0].bar, "合成本則HD標題文字")
            self.assertEqual(rows[1].bar, "合成本則HD標題文字")
            self.assertEqual(rows[0].credit, "")
            self.assertEqual(rows[1].credit, "記者甲/台北")
            self.assertEqual(rows[0].top, "")
            self.assertEqual(rows[1].top, "合成天標文字")

    @unittest.skipUnless(index.np is not None, "numpy not installed")
    def test_p1_no_false_dedup_or_false_skip_on_1080p_c_and_t_crops(self) -> None:
        from PIL import ImageDraw

        with tempfile.TemporaryDirectory() as td:
            td_path = Path(td)
            seg_file = td_path / "seg_p1.mp4"
            seg_file.write_bytes(b"p1-synthetic")
            seg = Segment(seg_file, 600.0)
            cache = td_path / "cache"
            cache.mkdir()

            def fake_ffmpeg(cmd, **_kw):
                work = Path(cmd[-1]).parent
                for n in (1, 2, 3, 4):
                    Image.new("RGB", index.SMALL, (230, 210, 30)).save(work / f"s{n:05d}.jpg")
                    b_img = Image.new("RGB", (1920, 90), (230, 210, 30))
                    ImageDraw.Draw(b_img).rectangle([450, 20, 1500, 70], fill=(20, 40, 180))
                    b_img.save(work / f"b{n:05d}.jpg")

                # c1: 4-char credit at x=80..176; c2: distinct 4-char credit at x=240..336 (MUST NOT dedup!)
                c1 = Image.new("RGB", (1050, 48), (20, 20, 20))
                for x in range(80, 176, 12):
                    ImageDraw.Draw(c1).rectangle([x, 10, x + 4, 34], fill=(250, 250, 250))
                c1.save(work / "c00001.jpg")

                c2 = Image.new("RGB", (1050, 48), (20, 20, 20))
                for x in range(240, 336, 12):
                    ImageDraw.Draw(c2).rectangle([x, 10, x + 4, 34], fill=(250, 250, 250))
                c2.save(work / "c00002.jpg")

                # c3: bright-background (>30% bright pixels) with short 3-char dark credit (MUST NOT skip!)
                c3 = Image.new("RGB", (1050, 48), (240, 240, 240))
                for x in range(60, 130, 12):
                    ImageDraw.Draw(c3).rectangle([x, 10, x + 4, 34], fill=(35, 35, 35))
                c3.save(work / "c00003.jpg")

                # c4: duplicate of c3 (same position and pixels) -> MAY dedup
                c3.save(work / "c00004.jpg")

                # t1 & t2: two distinct 5-char tops at different positions (MUST NOT dedup!)
                t1 = Image.new("RGB", (1100, 130), (20, 20, 120))
                for x in range(90, 240, 18):
                    ImageDraw.Draw(t1).rectangle([x, 20, x + 6, 80], fill=(220, 220, 220))
                t1.save(work / "t00001.jpg")

                t2 = Image.new("RGB", (1100, 130), (20, 20, 120))
                for x in range(280, 430, 18):
                    ImageDraw.Draw(t2).rectangle([x, 20, x + 6, 80], fill=(220, 220, 220))
                t2.save(work / "t00002.jpg")

                # t3: darker/colored top (luma <= 175 throughout) (MUST NOT skip!)
                t3 = Image.new("RGB", (1100, 130), (20, 40, 130))  # luma ~44
                for x in range(100, 300, 18):
                    ImageDraw.Draw(t3).rectangle([x, 20, x + 6, 80], fill=(160, 70, 30))  # luma ~93 <= 175
                t3.save(work / "t00003.jpg")

                # t4: uniform dark frame (no text edges -> SHOULD skip)
                Image.new("RGB", (1100, 130), (25, 25, 25)).save(work / "t00004.jpg")

            calls: list[str] = []

            class FakeOcr:
                handles_color = True

                def read(self, path: Path) -> str:
                    calls.append(path.name)
                    return f"讀出_{path.stem}"

            with (
                mock.patch.object(index.subprocess, "run", side_effect=fake_ffmpeg),
                mock.patch.object(index, "keyframe_times", return_value=[0.0, 1.5, 3.0, 4.5]),
            ):
                rows = index_segment(seg, cache, FakeOcr(), ffmpeg="ffmpeg", threads=2)

        self.assertEqual(len(rows), 4)
        self.assertIn("c00001.jpg", calls)
        self.assertIn("c00002.jpg", calls)
        self.assertIn("c00003.jpg", calls)
        self.assertNotIn("c00004.jpg", calls)
        self.assertIn("t00001.jpg", calls)
        self.assertIn("t00002.jpg", calls)
        self.assertIn("t00003.jpg", calls)
        self.assertNotIn("t00004.jpg", calls)
        self.assertEqual(rows[0].credit, "讀出_c00001")
        self.assertEqual(rows[1].credit, "讀出_c00002")
        self.assertEqual(rows[2].credit, "讀出_c00003")
        self.assertEqual(rows[3].credit, "讀出_c00003")
        self.assertEqual(rows[0].top, "讀出_t00001")
        self.assertEqual(rows[1].top, "讀出_t00002")
        self.assertEqual(rows[2].top, "讀出_t00003")
        self.assertEqual(rows[3].top, "")

    def test_index_pools_real_rapidocr_instances_up_to_cap(self) -> None:
        created: list[object] = []

        class FakePooledRapid(RapidOcr):
            def __init__(self) -> None:
                self._engine = lambda _arr: ([[[0, 0], "池化辨識", 0.99]], [0.1])
                self._lock = __import__("threading").Lock()
                created.append(self)

            def read(self, _image) -> str:
                import time
                time.sleep(0.03)
                return "池化辨識"

            def close(self) -> None:
                self._engine = None

        with tempfile.TemporaryDirectory() as td:
            td_path = Path(td)
            cache = td_path / "cache"
            cache.mkdir()
            pool = Index(cache, "ffmpeg", 1, lambda _m: None, ocr_workers=3)
            with (
                mock.patch.object(index, "create_ocr", side_effect=lambda _log=None: FakePooledRapid()),
                mock.patch.object(index, "RapidOcr", FakePooledRapid),
            ):
                from concurrent.futures import ThreadPoolExecutor
                with ThreadPoolExecutor(3) as ex:
                    res = list(ex.map(lambda i: pool.read(td_path / f"{i}.jpg"), range(6)))
            self.assertEqual(res, ["池化辨識"] * 6)
            self.assertGreaterEqual(len(created), 2)
            self.assertLessEqual(len(created), 3)
            pool.close()
            self.assertTrue(all(c._engine is None for c in created))
            self.assertTrue(pool.idle.empty())

    def test_index_close_drains_idle_and_allows_clean_reuse(self) -> None:
        instances: list[object] = []

        class _ReusableRapid(RapidOcr):
            def __init__(self) -> None:
                self._engine = object()
                self.closed = False
                instances.append(self)

            def read(self, _image) -> str:
                if self.closed or self._engine is None:
                    raise RuntimeError("used closed worker")
                return "重用成功"

            def close(self) -> None:
                self.closed = True
                self._engine = None

        with tempfile.TemporaryDirectory() as td:
            td_path = Path(td)
            pool = Index(td_path / "cache", "ffmpeg", 1, lambda _m: None, ocr_workers=2)
            with (
                mock.patch.object(index, "create_ocr", side_effect=lambda _log=None: _ReusableRapid()),
                mock.patch.object(index, "RapidOcr", _ReusableRapid),
            ):
                self.assertEqual(pool.read(td_path / "a.jpg"), "重用成功")
                self.assertEqual(len(instances), 1)
                pool.close()
                self.assertTrue(pool.idle.empty())
                self.assertEqual(pool.ocrs, [])
                self.assertTrue(instances[0].closed)

                # Reusing the Index after close() must spawn a fresh worker, not pop the closed one
                self.assertEqual(pool.read(td_path / "b.jpg"), "重用成功")
                self.assertEqual(len(instances), 2)
                self.assertFalse(instances[1].closed)
                pool.close()
                self.assertTrue(pool.idle.empty())

    def test_p1_12_all_ocr_workers_crash_does_not_deadlock_waiters(self) -> None:
        import threading
        import time

        def run_case(workers: int, waiters: int, respawn: bool):
            gate = threading.Event()
            made: list[object] = []

            class _FlakyOcr:
                handles_color = False

                def __init__(self, *_a):
                    if len(made) >= workers and not respawn:
                        raise RuntimeError("OCR worker failed to start")
                    self.idx = len(made)
                    made.append(self)

                def read(self, p):
                    if self.idx < workers:
                        gate.wait(5)
                        raise RuntimeError("OCR worker exited")
                    return f"OK:{p}"

                def close(self):
                    pass

            with tempfile.TemporaryDirectory() as td:
                pool = Index(Path(td), "ffmpeg", 1, lambda _m: None, ocr_workers=workers)
                got: dict[int, object] = {}

                def work(i: int) -> None:
                    try:
                        got[i] = pool.read(f"img_{i}")
                    except Exception as exc:  # noqa: BLE001
                        got[i] = exc

                with (
                    mock.patch.object(index, "create_ocr", lambda _log=None: _FlakyOcr()),
                    mock.patch.object(index, "Ocr", _FlakyOcr),
                ):
                    ts = [threading.Thread(target=work, args=(i,), daemon=True) for i in range(workers + waiters)]
                    for t in ts:
                        t.start()
                    time.sleep(0.15)
                    gate.set()
                    deadline = time.time() + 2.0
                    for t in ts:
                        t.join(max(deadline - time.time(), 0.0))
                    self.assertEqual(len(got), len(ts), f"threads deadlocked: {len(ts) - len(got)} still waiting")
                    if respawn:
                        self.assertEqual(pool.read("after"), "OK:after")
                    else:
                        self.assertTrue(all(isinstance(v, Exception) for v in got.values()), got)
                pool.close()

        run_case(workers=1, waiters=3, respawn=True)
        run_case(workers=2, waiters=2, respawn=False)

    def test_p1_12_ocr_close_kills_process_on_wait_timeout(self) -> None:
        import subprocess

        fake_proc = mock.MagicMock()
        fake_proc.poll.return_value = None
        fake_proc.wait.side_effect = [subprocess.TimeoutExpired(["powershell.exe"], 10), 1]

        inst = ocr.Ocr.__new__(ocr.Ocr)
        inst.proc = fake_proc
        inst.close()

        fake_proc.stdin.close.assert_called_once()
        fake_proc.kill.assert_called_once()
        self.assertEqual(fake_proc.wait.call_count, 2)

    @unittest.skipUnless(has_rapidocr(), "rapidocr_onnxruntime not installed")
    def test_real_rapidocr_smoke_unicode_path(self) -> None:
        with tempfile.TemporaryDirectory() as td:
            img_path = Path(td) / "繁中測試目錄" / "合成條.jpg"
            img_path.parent.mkdir(parents=True)
            Image.new("RGB", (320, 90), (240, 210, 30)).save(img_path)
            with RapidOcr() as engine:
                det_opts = engine._engine.text_detector.infer.session.get_session_options()
                rec_opts = engine._engine.text_recognizer.session.session.get_session_options()
                self.assertEqual(det_opts.intra_op_num_threads, 1)
                self.assertEqual(rec_opts.intra_op_num_threads, 1)
                self.assertEqual(det_opts.inter_op_num_threads, 1)
                self.assertEqual(rec_opts.inter_op_num_threads, 1)
                res = engine.read(img_path)
            self.assertIsInstance(res, str)


if __name__ == "__main__":
    unittest.main()
