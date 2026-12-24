"""Headline selection, contact-sheet extraction, and Gemini Vision cover picking for evening videos."""
from __future__ import annotations

import base64
import json
import math
import os
import re
import shutil
import subprocess
import tempfile
import urllib.error
import urllib.request
from pathlib import Path
from typing import TYPE_CHECKING

from PIL import Image, ImageDraw

from . import sources
from .recording import DEFAULT_FFMPEG, NO_WINDOW

if TYPE_CHECKING:
    from .evening import EveningClip, RenderSpan


def pick_headline_clip(
    clips: list[EveningClip],
    exclusive_prefix: str = "獨家》",
    latest_prefix: str = "最新》",
) -> EveningClip | None:
    """Same headline priority as app/src/logic.js pickHeadline: 獨家》 -> 最新》 -> first clip."""
    located = [c for c in clips if c.anchor_start is not None and c.sot_start is not None]
    if not located:
        return None
    for prefix in (exclusive_prefix, latest_prefix):
        if prefix:
            hit = next((c for c in located if (c.title or "").strip().startswith(prefix)), None)
            if hit is not None:
                return hit
    return located[0]


def clip_offset_in_rendered(spans: list[RenderSpan], clip: EveningClip) -> tuple[float, float] | None:
    """Return (anchor_offset_sec, sot_offset_sec) of `clip` inside the concatenated group mp4."""
    if clip.anchor_start is None or clip.sot_start is None:
        return None
    acc = 0.0
    for sp in spans:
        if clip.slug in sp.slugs:
            return acc + max(0.0, clip.anchor_start - sp.start), acc + max(0.0, clip.sot_start - sp.start)
        acc += max(0.0, sp.end - sp.start)
    return None


def load_gemini_settings(config_path: Path | None = None) -> tuple[str, str]:
    """Return (api_key, model) from env + config.toml `[gemini]`."""
    api_key = (os.environ.get("NEWS_CUT_GEMINI_KEY") or os.environ.get("GEMINI_API_KEY") or "").strip()
    model = str(sources.read_tool_config(config_path).get("gemini", {}).get("model") or "").strip()
    return api_key, model or "gemini-3.5-flash-lite"


def parse_gemini_frame_pick(text: str, count: int) -> tuple[int | None, str]:
    """Parse Gemini's JSON or plain-text frame choice (1..count) into (0-based index, reason)."""
    raw = str(text or "").strip()
    if raw.startswith("```"):
        raw = re.sub(r"^```[a-zA-Z]*\s*|\s*```$", "", raw).strip()
    try:
        obj = json.loads(raw)
        if isinstance(obj, dict) and "pick" in obj:
            n = int(obj["pick"])
            if 1 <= n <= count:
                return n - 1, str(obj.get("reason") or "").strip()
    except (ValueError, TypeError):
        pass
    m = re.search(r"\b(\d{1,2})\b", raw)
    if m:
        n = int(m.group(1))
        if 1 <= n <= count:
            return n - 1, raw[:120]
    return None, f"無法解析 Gemini 回覆：{raw[:100]}"


def pick_best_frame_gemini(
    sheet_path: Path,
    count: int,
    api_key: str,
    model: str = "gemini-3.5-flash-lite",
    timeout: int = 30,
) -> tuple[int, str]:
    """Ask Gemini Vision to pick the best anchor thumbnail frame (1..count) from a numbered contact sheet."""
    if not api_key:
        raise ValueError("未提供 Gemini API key（請設 NEWS_CUT_GEMINI_KEY 或 GEMINI_API_KEY）")
    b64 = base64.b64encode(sheet_path.read_bytes()).decode("ascii")
    prompt = (
        f"這是一張包含 #{1} 到 #{count} 編號的新聞主播導讀截圖網格，要做為 YouTube 晚報影片封面。\n"
        "請選出「最棒的一張」編號，評選標準（依重要性排序）：\n"
        "1. 主播雙眼清楚睜開、眼神自然看鏡頭（絕對不可選閉眼、半閉眼或眨眼）；\n"
        "2. 嘴型與表情自然端莊（優先選閉口微笑或自然神情，避開張大嘴、咧嘴或說話歪嘴）；\n"
        "3. 背景已經完整出現新聞主圖與底部標題條（避開剛進場、過場動畫或還沒上標題條的畫面）；\n"
        "4. 畫面清晰無動態模糊。\n"
        f"請只回傳 JSON：{{\"pick\": 1到{count}之間的整數, \"reason\": \"20字內簡述原因\"}}。"
    )
    payload = {
        "contents": [{
            "parts": [
                {"text": prompt},
                {"inline_data": {"mime_type": "image/jpeg", "data": b64}},
            ]
        }],
        "generationConfig": {
            "temperature": 0.1,
            "responseMimeType": "application/json",
        },
    }
    url = f"https://generativelanguage.googleapis.com/v1beta/models/{model}:generateContent"
    req = urllib.request.Request(
        url,
        data=json.dumps(payload).encode("utf-8"),
        headers={"Content-Type": "application/json", "x-goog-api-key": api_key},
        method="POST",
    )
    with urllib.request.urlopen(req, timeout=timeout) as resp:
        data = json.loads(resp.read().decode("utf-8"))
    cands = data.get("candidates")
    if not isinstance(cands, list) or not cands:
        raise ValueError("Gemini 未回傳候選結果（可能被安全過濾）")
    parts = (cands[0] or {}).get("content", {}).get("parts", [])
    text = "".join(p.get("text", "") for p in parts if isinstance(p, dict))
    idx, reason = parse_gemini_frame_pick(text, count)
    if idx is None:
        raise ValueError(reason)
    return idx, reason


def generate_evening_thumbnail(
    mp4_path: Path,
    spans: list[RenderSpan],
    clips: list[EveningClip],
    out_jpg: Path,
    ffmpeg: str = DEFAULT_FFMPEG,
    api_key: str = "",
    model: str = "gemini-3.5-flash-lite",
    count: int = 12,
    exclusive_prefix: str = "獨家》",
    latest_prefix: str = "最新》",
    log=lambda m: print(m, flush=True),
) -> dict | None:
    """Extract BAR-overlaid anchor frames from the group's headline clip and pick the best cover via Gemini."""
    head = pick_headline_clip(clips, exclusive_prefix=exclusive_prefix, latest_prefix=latest_prefix)
    if head is None:
        return None
    offsets = clip_offset_in_rendered(spans, head)
    if offsets is None:
        return None
    a, b = offsets
    span_len = b - a
    if span_len <= 0.5:
        times = [max(0.0, a)]
    else:
        lo = a + min(1.2, span_len * 0.15)
        hi = max(lo, b - min(0.8, span_len * 0.1))
        n = max(1, min(count, int(max(span_len * 1.5, 1))))
        times = [lo + (hi - lo) * i / max(n - 1, 1) for i in range(n)] if n > 1 else [(lo + hi) / 2]

    work = Path(tempfile.mkdtemp(prefix="evthumb_"))
    try:
        frames: list[Path] = []
        w, h, pad = 480, 270, 24
        cols = 3
        rows_n = math.ceil(len(times) / cols)
        sheet = Image.new("RGB", (cols * w, rows_n * (h + pad)), (15, 15, 15))
        draw = ImageDraw.Draw(sheet)
        for idx, t in enumerate(times):
            jpg = work / f"cand_{idx + 1:02d}.jpg"
            subprocess.run(
                [ffmpeg, "-hide_banner", "-loglevel", "error", "-y", "-ss", f"{t:.3f}",
                 "-i", str(mp4_path), "-frames:v", "1", "-q:v", "2", str(jpg)],
                check=True, timeout=30.0, creationflags=NO_WINDOW,
            )
            frames.append(jpg)
            im = Image.open(jpg).resize((w, h))
            r_i, c_i = divmod(idx, cols)
            x, y = c_i * w, r_i * (h + pad)
            sheet.paste(im, (x, y + pad))
            draw.text((x + 8, y + 4), f"#{idx + 1}  t={t:.2f}s", fill=(255, 255, 80))
        sheet_path = work / "sheet.jpg"
        sheet.save(sheet_path, quality=92)

        picked_idx = len(frames) * 2 // 3
        method = "fallback"
        reason = ""
        if api_key and len(frames) > 1:
            try:
                picked_idx, reason = pick_best_frame_gemini(sheet_path, len(frames), api_key, model)
                method = f"gemini:{model}"
            except (urllib.error.URLError, TimeoutError, ValueError, KeyError, OSError) as e:
                reason = f"Gemini 挑圖失敗，改用後段預設格（{e}）"
                log(f"[晚報] 封面挑圖警告：{reason}")
        elif not api_key:
            reason = "未設 Gemini API key，改用後段預設格"
            log(f"[晚報] 封面挑圖提示：{reason}")

        out_jpg.parent.mkdir(parents=True, exist_ok=True)
        shutil.copyfile(frames[picked_idx], out_jpg)
        log(f"[晚報] 封面已輸出：{out_jpg.name}（主標 {head.slug}，選 #{picked_idx + 1}/{len(frames)}，{method}）")
        return {
            "output": str(out_jpg),
            "headline_slug": head.slug,
            "headline_title": head.title,
            "picked": picked_idx + 1,
            "candidates": len(frames),
            "offset_seconds": round(times[picked_idx], 3),
            "method": method,
            "reason": reason,
        }
    finally:
        shutil.rmtree(work, ignore_errors=True)
