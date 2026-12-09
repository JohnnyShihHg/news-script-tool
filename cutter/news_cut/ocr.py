"""Windows built-in OCR, through a long-lived PowerShell 5.1 worker."""
from __future__ import annotations

import json
import subprocess
from pathlib import Path

WORKER = Path(__file__).with_name("ocr_worker.ps1")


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
            self.proc.stdin.close()
            self.proc.wait(timeout=10)

    def __enter__(self) -> "Ocr":
        return self

    def __exit__(self, *_exc) -> None:
        self.close()
