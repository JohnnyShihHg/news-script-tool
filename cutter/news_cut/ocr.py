"""OCR engines: RapidOCR (ONNX Runtime, resident thread-safe) with Windows OCR fallback."""
from __future__ import annotations

import json
import subprocess
import sys
import threading
from pathlib import Path

from PIL import Image

WORKER = Path(__file__).with_name("ocr_worker.ps1")


def has_rapidocr() -> bool:
    """True when rapidocr_onnxruntime (and its runtime dependencies) can be imported."""
    try:
        from rapidocr_onnxruntime import RapidOCR  # noqa: F401
        return True
    except (ImportError, ModuleNotFoundError, RuntimeError, OSError):
        return False


class RapidOcr:
    """Resident thread-safe RapidOCR reader supporting color crops and non-ASCII paths."""

    handles_color = True

    def __init__(self) -> None:
        from rapidocr_onnxruntime import RapidOCR
        try:
            self._engine = RapidOCR(use_angle_cls=False)
        except TypeError:
            self._engine = RapidOCR()
        self._tune_onnx_sessions()
        self._lock = threading.Lock()

    def _tune_onnx_sessions(self) -> None:
        """Bound ONNX Runtime CPU threads per inference to avoid core oversubscription in worker pools."""
        try:
            import onnxruntime as ort
        except (ImportError, ModuleNotFoundError):
            return
        for attr in ("text_detector", "text_recognizer", "text_cls"):
            comp = getattr(self._engine, attr, None)
            if comp is None:
                continue
            for holder_name in ("infer", "session"):
                holder = getattr(comp, holder_name, None)
                sess = getattr(holder, "session", None)
                model_path = getattr(sess, "_model_path", None)
                if not isinstance(model_path, (str, Path)):
                    continue
                so = ort.SessionOptions()
                so.log_severity_level = 4
                so.enable_cpu_mem_arena = False
                so.intra_op_num_threads = 1
                so.inter_op_num_threads = 1
                so.add_session_config_entry("session.intra_op.allow_spinning", "0")
                holder.session = ort.InferenceSession(
                    str(model_path), sess_options=so, providers=["CPUExecutionProvider"]
                )

    def read(self, image: Path | str) -> str:
        import numpy as np
        with Image.open(image) as img:
            arr = np.asarray(img.convert("RGB"))
        with self._lock:
            out = self._engine(arr)
        result = out[0] if isinstance(out, tuple) else out
        if not result:
            return ""
        return " ".join(str(item[1]) for item in result if len(item) >= 2 and item[1])

    def close(self) -> None:
        self._engine = None

    def __enter__(self) -> "RapidOcr":
        return self

    def __exit__(self, *_exc) -> None:
        self.close()


class Ocr:
    def __init__(self, lang: str = "zh-Hant-TW"):
        self.proc = subprocess.Popen(
            ["powershell.exe", "-NoProfile", "-NonInteractive", "-ExecutionPolicy", "Bypass",
             "-File", str(WORKER), "-Lang", lang],
            stdin=subprocess.PIPE, stdout=subprocess.PIPE, stderr=subprocess.PIPE,
            encoding="utf-8", errors="replace", bufsize=1,
            creationflags=subprocess.CREATE_NO_WINDOW,
        )
        first = self.proc.stdout.readline()
        if '"ready"' not in first:
            raise RuntimeError(f"OCR worker failed to start: {first}{self.proc.stderr.read()}")

    def read(self, image: Path | str) -> str:
        self.proc.stdin.write(str(image) + "\n")
        self.proc.stdin.flush()
        line = self.proc.stdout.readline()
        if not line:
            raise RuntimeError("OCR worker exited")
        return json.loads(line).get("text", "")

    def close(self) -> None:
        if self.proc.poll() is None:
            try:
                if self.proc.stdin is not None:
                    self.proc.stdin.close()
            except OSError:
                pass
            try:
                self.proc.wait(timeout=10)
            except subprocess.TimeoutExpired:
                self.proc.kill()
                try:
                    self.proc.wait(timeout=5)
                except subprocess.TimeoutExpired:
                    pass

    def __enter__(self) -> "Ocr":
        return self

    def __exit__(self, *_exc) -> None:
        self.close()


def create_ocr(log=None) -> RapidOcr | Ocr:
    """Create RapidOcr when available, otherwise fall back to Windows built-in Ocr."""
    try:
        return RapidOcr()
    except (ImportError, ModuleNotFoundError, RuntimeError, OSError) as e:
        msg = f"[OCR] rapidocr_onnxruntime 無法使用（{e}），改用 Windows OCR"
        if callable(log):
            log(msg)
        else:
            print(msg, file=sys.stderr)
        return Ocr()
