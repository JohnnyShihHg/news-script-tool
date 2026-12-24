"""Silero VAD (ONNX) guardrail and gap-cut scoring for speech-safe clip endings."""
from __future__ import annotations

import os
import subprocess
import sys
import tempfile
import threading
from pathlib import Path

try:
    import numpy as np
except ImportError:
    np = None

try:
    import onnxruntime as ort
except ImportError:
    ort = None

from .recording import DEFAULT_FFMPEG, FRAME, NO_WINDOW, Segment, ffmpeg_timeout, open_range_args, segments_between

SAMPLE_RATE = 16000
WINDOW_SAMPLES = 512
CONTEXT_SAMPLES = 64
STATE_SHAPE = (2, 1, 128)

_SESSION_LOCK = threading.Lock()
_SESSION_KEY: tuple[int, str] | None = None
_SESSION = None


def find_vad_model() -> Path | None:
    """Locate `silero_vad.onnx` via NEWS_CUT_MODELS, runtime sibling `models/`, or repo fallback."""
    candidates: list[Path] = []
    env = os.environ.get("NEWS_CUT_MODELS", "").strip()
    if env:
        p = Path(env)
        candidates.append(p if p.suffix.lower() == ".onnx" else p / "silero_vad.onnx")
    candidates.append(Path(sys.executable).resolve().parent.parent / "models" / "silero_vad.onnx")
    candidates.append(Path(__file__).resolve().parents[2] / "models" / "silero_vad.onnx")
    for cand in candidates:
        if cand.is_file():
            return cand
    return None


def _get_session(model_path: Path):
    global _SESSION_KEY, _SESSION
    key = (id(ort.InferenceSession), str(model_path))
    with _SESSION_LOCK:
        if _SESSION is None or _SESSION_KEY != key:
            try:
                _SESSION = ort.InferenceSession(str(model_path), providers=["CPUExecutionProvider"])
            except TypeError:
                _SESSION = ort.InferenceSession(str(model_path))
            _SESSION_KEY = key
        return _SESSION


def speech_segments(
    segs: list[Segment],
    lo: float,
    hi: float,
    ffmpeg: str = DEFAULT_FFMPEG,
    *,
    threshold: float = 0.5,
    min_silence_ms: int = 120,
    min_speech_ms: int = 120,
) -> list[tuple[float, float]] | None:
    """Return active speech intervals `[(s0, s1), ...]` within `[lo, hi]`, or None when VAD is unavailable."""
    if not segs or hi <= lo or np is None or ort is None:
        return None
    model_path = find_vad_model()
    if model_path is None:
        return None
    chosen = segments_between(segs, lo, hi)
    if not chosen:
        return None
    actual_lo = chosen[0].start + round(max(lo - chosen[0].start, 0.0) / FRAME) * FRAME
    if hi <= actual_lo:
        return None
    try:
        with tempfile.TemporaryDirectory(prefix="vad_") as td:
            in_args = open_range_args(segs, actual_lo, hi, Path(td), skip_ahead=True, ffmpeg=ffmpeg)
            cmd = [
                ffmpeg, "-hide_banner", "-loglevel", "error",
                *in_args,
                "-vn", "-ar", str(SAMPLE_RATE), "-ac", "1",
                "-f", "f32le", "-acodec", "pcm_f32le", "-",
            ]
            proc = subprocess.run(
                cmd, capture_output=True,
                timeout=ffmpeg_timeout(hi - actual_lo, minimum=60.0, factor=2.0, overhead=30.0, maximum=600.0),
                creationflags=NO_WINDOW,
            )
    except (OSError, subprocess.SubprocessError):
        return None
    if isinstance(proc.returncode, int) and proc.returncode != 0:
        return None
    raw = proc.stdout
    if not raw:
        return None
    n_samples = len(raw) // 4
    if n_samples <= 0:
        return None
    audio = np.frombuffer(raw[:n_samples * 4], dtype=np.float32)

    try:
        session = _get_session(model_path)
    except Exception:
        return None

    state = np.zeros(STATE_SHAPE, dtype=np.float32)
    context = np.zeros((1, CONTEXT_SAMPLES), dtype=np.float32)
    sr = np.array(SAMPLE_RATE, dtype=np.int64)

    probs: list[float] = []
    for pos in range(0, n_samples, WINDOW_SAMPLES):
        chunk = audio[pos:pos + WINDOW_SAMPLES]
        if len(chunk) < WINDOW_SAMPLES:
            chunk = np.pad(chunk, (0, WINDOW_SAMPLES - len(chunk)))
        x = np.concatenate([context, chunk.reshape(1, WINDOW_SAMPLES)], axis=1)
        out, state = session.run(None, {"input": x, "state": state, "sr": sr})
        probs.append(float(np.asarray(out).reshape(-1)[0]))
        context = x[:, -CONTEXT_SAMPLES:]

    return _merge_speech_probs(
        probs,
        actual_lo,
        hi,
        n_samples,
        threshold=threshold,
        min_silence_ms=min_silence_ms,
        min_speech_ms=min_speech_ms,
    )


def _merge_speech_probs(
    probs: list[float],
    actual_lo: float,
    hi: float,
    n_samples: int,
    *,
    threshold: float = 0.5,
    min_silence_ms: int = 120,
    min_speech_ms: int = 120,
) -> list[tuple[float, float]]:
    """Merge per-512-sample VAD probabilities with hysteresis into clamped `[(s0, s1), ...]`."""
    neg_threshold = max(threshold - 0.15, 0.01)
    min_silence_samples = int(min_silence_ms * SAMPLE_RATE / 1000)
    min_speech_samples = int(min_speech_ms * SAMPLE_RATE / 1000)

    spans_samples: list[tuple[int, int]] = []
    triggered = False
    speech_start = 0
    temp_end = 0
    for idx, prob in enumerate(probs):
        cur = idx * WINDOW_SAMPLES
        if not triggered:
            if prob >= threshold:
                triggered = True
                speech_start = cur
                temp_end = 0
            continue
        if prob >= threshold:
            temp_end = 0
        elif prob < neg_threshold:
            if temp_end == 0:
                temp_end = cur
            if cur - temp_end >= min_silence_samples:
                if temp_end - speech_start >= min_speech_samples:
                    spans_samples.append((speech_start, temp_end))
                triggered = False
                temp_end = 0

    if triggered:
        end_sample = temp_end if temp_end > 0 else n_samples
        if end_sample - speech_start >= min_speech_samples:
            spans_samples.append((speech_start, end_sample))

    out_spans: list[tuple[float, float]] = []
    for s_samp, e_samp in spans_samples:
        s_t = max(actual_lo, round(actual_lo + s_samp / SAMPLE_RATE, 3))
        e_t = min(hi, round(actual_lo + e_samp / SAMPLE_RATE, 3))
        if e_t > s_t:
            out_spans.append((s_t, e_t))
    return out_spans


def pick_gap_cut(
    candidates: list[float],
    spans: list[tuple[float, float]] | None,
    target: float | None = None,
    *,
    pick: str = "nearest",
) -> float:
    """Prefer candidate cut points outside active speech `(s0, s1)`; fall back when spans is None or all in speech."""
    if not candidates:
        raise ValueError("candidates must be non-empty")
    pool = candidates
    if spans:
        quiet = [c for c in candidates if not any(s0 < c < s1 for s0, s1 in spans)]
        if quiet:
            pool = quiet
    if pick == "last":
        return pool[-1]
    if pick == "first":
        return pool[0]
    if target is not None:
        return min(pool, key=lambda c: abs(c - target))
    return pool[0]


def guard_end_tail(
    end: float,
    spans: list[tuple[float, float]] | None,
    *,
    max_extend: float = 0.8,
    pad: float = 0.15,
    hard_ceiling: float | None = None,
) -> tuple[float, float]:
    """Extend `end` slightly to protect a finishing word when cut mid-speech and safe under `hard_ceiling`."""
    if not spans:
        return end, 0.0
    hit = next(((s0, s1) for s0, s1 in spans if s0 + 0.05 < end < s1 - 0.02), None)
    if hit is None:
        return end, 0.0
    _, s1 = hit
    if s1 - end > max_extend + 1e-6:
        return end, 0.0
    new_end = round(min(s1 + pad, end + max_extend), 3)
    if hard_ceiling is not None and new_end > hard_ceiling + 1e-6:
        return end, 0.0
    delta = round(new_end - end, 3)
    if delta < 0.05:
        return end, 0.0
    return new_end, delta
