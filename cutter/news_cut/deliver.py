"""Copy checked clips to the upload folders people already use (12/10).

A clip goes out once a person has vouched for it: marked 「對」 on the 剪輯 page, or re-cut by hand.
Where it goes depends on when it aired (seconds from the day's midnight):
  07:00–14:00            → <deliver_root>\\MMDD晚播 of that day
  14:00–01:00 next day   → <deliver_root>\\MMDD早播 of the next day
`deliver_root` is empty by default (the address lives in E:\\自動剪輯\\config.json, not in the repo).

Never overwrites a file it did not put there: people drop their own cuts in the same folders under the
same title. What was copied is kept in delivered\\YYYYMMDD.json so a re-cut replaces our earlier copy.

Progress and errors are persisted for the 剪輯 page:
  - delivered\\active.json：目前正在搬移的進度（分塊寫入定期更新，結束必清）
  - delivered\\YYYYMMDD.json：每則已搬移／略過／失敗（如對方滿碟）紀錄
  - delivered\\alert.json：目前尚未解除的搬移錯誤摘要（背景輪詢跳 Windows 系統通知用）
"""
from __future__ import annotations

import errno
import os
import shutil
import stat
import threading
import time
import traceback
from datetime import date, datetime, timedelta
from pathlib import Path

from .recording import read_json_dict
from .review import HUMAN, write_json

SPLIT = 14 * 3600          # 14:00: before → that day's 晚播, after → next day's 早播
DONE = "已剪輯"
CHUNK_BYTES = 1024 * 1024          # 1 MB per read/write chunk for responsive progress & cancellation
PROGRESS_INTERVAL = 0.5            # write active.json at most twice a second
FREE_MARGIN_BYTES = 16 * 1024 * 1024  # keep 16 MB safety headroom on destination volume
DEST_MTIME_TOLERANCE_SECONDS = 2.0    # tolerate SMB/NAS/FAT mtime rounding when size matches
DISK_FULL_WINERRORS = {39, 112, 1295, 1816}  # HANDLE_DISK_FULL, DISK_FULL, NOT_ENOUGH_QUOTA
WAKE_FILE = ".wake"
WAKE_POLL_SECONDS = 1.0
ERROR_BACKOFF_SECONDS = 30.0
_DELIVER_LOCK = threading.Lock()
_MISSING: set[str] = set()
_RENAME_FAILED: set[str] = set()


def target_folder(base: Path, day: date, start: float) -> Path:
    if start < SPLIT:
        return base / f"{day:%m%d}晚播"
    return base / f"{day + timedelta(days=1):%m%d}早播"


class _CopyAborted(Exception):
    """Raised when delivery is cancelled mid-copy (UI stop or watch shutdown)."""


def _safe_review_stem(slug: str) -> str:
    """Match Rust day_ops::safe_file_stem so review JSON lookups are O(1)."""
    bad = set(r'\/:*?"<>|')
    out = "".join("_" if (ord(c) < 32 or ord(c) == 127 or c in bad) else c for c in slug)
    out = out.strip(" .\t\r\n")
    return out or "_"


def _load_slug_review(root: Path, day: date, slug: str) -> dict | None:
    folder = root / "review" / f"{day:%Y%m%d}"
    direct = folder / f"{_safe_review_stem(slug)}.json"
    if direct.is_file():
        o = read_json_dict(direct)
        if o.get("slug") == slug:
            return o
    if folder.is_dir():
        for p in folder.glob("*.json"):
            o = read_json_dict(p)
            if o.get("slug") == slug:
                return o
    return None


def vouched(rec: dict | None, review: dict | None) -> str:
    """Why a person stands behind this clip ("" = not yet or stopped)."""
    if not rec or rec.get("status") != DONE or not rec.get("output") or rec.get("start") is None:
        return ""
    if (review or {}).get("deliver") == "stop":
        return ""
    if rec.get("check") == HUMAN:
        return "人工重剪"
    if (review or {}).get("verdict") == "對":
        return "審查對"
    return ""


def _owned_info(entry: dict) -> tuple[str, str]:
    """Return `(owned_dest, owned_dest_stamp)` if `entry` records a file we placed and can fingerprint-verify."""
    if not entry or entry.get("skipped") or entry.get("status") == "skipped":
        return "", ""
    if entry.get("status") == "error":
        return str(entry.get("owned_dest") or ""), str(entry.get("owned_dest_stamp") or "")
    return str(entry.get("dest") or ""), str(entry.get("dest_stamp") or "")


def plan(recs: dict[str, dict], reviews: dict[str, dict], ledger: dict[str, dict], base: Path, day: date,
         stamp_of) -> list[dict]:
    """What to copy this round. `stamp_of(path)` → a string that changes when the file is rewritten
    ("" when it is missing). A clip already copied with the same stamp is skipped."""
    out = []
    for slug, rec in recs.items():
        why = vouched(rec, reviews.get(slug))
        if not why:
            continue
        stamp = stamp_of(rec["output"])
        prev_entry = ledger.get(slug, {})
        local_name = Path(rec["output"]).name
        if not stamp or prev_entry.get("stamp") == stamp:
            continue
        dest = target_folder(base, day, float(rec["start"])) / local_name
        owned_dest, owned_dest_stamp = _owned_info(prev_entry)
        ours = bool(owned_dest and owned_dest == str(dest) and owned_dest_stamp)
        out.append({
            "slug": slug,
            "src": rec["output"],
            "dest": str(dest),
            "stamp": stamp,
            "why": why,
            "ours": ours,
            "owned_dest_stamp": owned_dest_stamp if ours else "",
        })
    return out


def _stamp(path: str) -> str:
    try:
        st = os.stat(path)
    except OSError:
        return ""
    return f"{st.st_size}:{int(st.st_mtime)}"


def _dest_stamp_from_stat(st: os.stat_result) -> str:
    return f"{st.st_size}:{st.st_mtime_ns}"


def _dest_stamp(path: str | Path) -> str:
    try:
        st = os.stat(path)
    except OSError:
        return ""
    return _dest_stamp_from_stat(st)


def _parse_dest_stamp(stamp: str) -> tuple[int, float] | None:
    if not stamp or ":" not in stamp:
        return None
    size_s, ts_s = stamp.split(":", 1)
    try:
        size = int(size_s)
        ts = float(ts_s)
    except ValueError:
        return None
    mtime_sec = ts / 1_000_000_000.0 if abs(ts) >= 1e12 else ts
    return size, mtime_sec


def _dest_stamp_matches(actual: str, expected: str, tolerance: float = DEST_MTIME_TOLERANCE_SECONDS) -> bool:
    """True when destination file size matches and mtime is within `tolerance` seconds (handles NAS/SMB rounding)."""
    a = _parse_dest_stamp(actual)
    e = _parse_dest_stamp(expected)
    if a is None or e is None:
        return False
    return a[0] == e[0] and abs(a[1] - e[1]) <= tolerance


def _is_definitive_missing_error(exc: OSError) -> bool:
    """True only when the OS confirms the file itself is absent (WinError 2 / POSIX ENOENT).

    Excludes network/SMB failures such as WinError 53 (ERROR_BAD_NETPATH) and 67 (ERROR_BAD_NET_NAME),
    which Python 3.11+ also wraps as `FileNotFoundError`.
    """
    werr = getattr(exc, "winerror", None)
    if werr is not None:
        return werr == 2
    return exc.errno == errno.ENOENT


def _probe_dest_file(path: Path) -> tuple[str, os.stat_result | None, OSError | None]:
    """Probe `path` after verifying `path.parent` is a readable directory.

    Returns:
      - `("exists", stat_result, None)` when `path` exists
      - `("missing", None, None)` only when `path.parent` is readable and `path` returns WinError 2 / ENOENT
      - `("error", None, exc)` on SMB disconnect, permission error, or unreadable parent
    """
    try:
        parent_st = os.stat(path.parent)
    except OSError as exc:
        return "error", None, exc
    if not stat.S_ISDIR(parent_st.st_mode):
        return "error", None, FileNotFoundError(errno.ENOTDIR, "Parent is not a directory", str(path.parent))
    try:
        st = os.stat(path)
    except OSError as exc:
        if _is_definitive_missing_error(exc):
            return "missing", None, None
        return "error", None, exc
    return "exists", st, None


def _free_bytes(path: Path) -> int | None:
    try:
        return shutil.disk_usage(path).free
    except OSError:
        return None


def _remove_quiet(path: Path) -> None:
    try:
        path.unlink()
    except OSError:
        pass


def clear_active(root: Path) -> None:
    _remove_quiet(root / "delivered" / "active.json")


def _classify_error(exc: BaseException, dest_dir: Path) -> tuple[str, str]:
    eno = getattr(exc, "errno", None)
    werr = getattr(exc, "winerror", None)
    if eno == errno.ENOSPC or werr in DISK_FULL_WINERRORS:
        return "disk_full", f"上傳資料夾（{dest_dir.name}）空間已滿，搬移中斷，請清理空間"
    if isinstance(exc, PermissionError) or eno == errno.EACCES or werr == 5:
        return "permission", f"沒有寫入上傳資料夾（{dest_dir.name}）的權限"
    if isinstance(exc, FileNotFoundError) or werr in {2, 3, 53, 64, 67, 1231}:
        return "path_error", f"找不到或連不上上傳資料夾（{dest_dir}）"
    return "io_error", f"搬移失敗（{dest_dir.name}）：{exc}"


def _now_iso(ts: float) -> str:
    return datetime.fromtimestamp(ts).strftime("%Y-%m-%dT%H:%M:%S")


def _record_error(ledger: dict[str, dict], slug: str, job: dict, dest: Path,
                  kind: str, message: str, ts: float, *,
                  free_bytes: int | None = None, need_bytes: int | None = None) -> tuple[dict, bool]:
    prev = ledger.get(slug, {})
    same_err = prev.get("status") == "error" and prev.get("error_kind") == kind and prev.get("error") == message
    first_at = prev.get("first_at") if same_err and prev.get("first_at") else _now_iso(ts)
    attempts = int(prev.get("attempts", 0)) + 1 if prev.get("status") == "error" else 1
    owned_dest, owned_dest_stamp = _owned_info(prev)
    entry: dict = {
        "src": job["src"],
        "dest": job["dest"],
        "folder": dest.parent.name,
        "why": job["why"],
        "status": "error",
        "error_kind": kind,
        "error": message,
        "first_at": first_at,
        "at": _now_iso(ts),
        "updated_at": ts,
        "attempts": attempts,
    }
    if owned_dest:
        entry["owned_dest"] = owned_dest
    if owned_dest_stamp:
        entry["owned_dest_stamp"] = owned_dest_stamp
    if free_bytes is not None:
        entry["free_bytes"] = free_bytes
    if need_bytes is not None:
        entry["need_bytes"] = need_bytes
    ledger[slug] = entry
    return entry, not same_err


def _sync_alerts(root: Path, day: date, ledger: dict[str, dict]) -> None:
    alert_path = root / "delivered" / "alert.json"
    day_key = f"{day:%Y%m%d}"
    alerts = read_json_dict(alert_path)
    prefix = f"{day_key}|"
    for k in [k for k in alerts if k.startswith(prefix)]:
        slug = k[len(prefix):]
        if ledger.get(slug, {}).get("status") != "error":
            alerts.pop(k, None)
    for slug, entry in ledger.items():
        if entry.get("status") == "error":
            alerts[f"{day_key}|{slug}"] = {
                "day": day_key,
                "slug": slug,
                "folder": entry.get("folder", ""),
                "dest": entry.get("dest", ""),
                "error_kind": entry.get("error_kind", "io_error"),
                "error": entry.get("error", ""),
                "first_at": entry.get("first_at", ""),
                "at": entry.get("at", ""),
                "updated_at": entry.get("updated_at", 0.0),
                "attempts": entry.get("attempts", 1),
            }
    if alerts:
        write_json(alert_path, alerts)
    else:
        _remove_quiet(alert_path)


def _clear_error_preserving_owner(ledger: dict[str, dict], slug: str) -> bool:
    entry = ledger.get(slug)
    if not entry or entry.get("status") != "error":
        return False
    owned_dest, owned_dest_stamp = _owned_info(entry)
    if owned_dest and owned_dest_stamp:
        ledger[slug] = {
            "status": "stopped",
            "dest": owned_dest,
            "dest_stamp": owned_dest_stamp,
            "folder": Path(owned_dest).parent.name,
        }
    else:
        ledger.pop(slug, None)
    return True


def _copy_with_progress(src: Path, tmp: Path, active_path: Path, meta: dict, *,
                        chunk_bytes: int = CHUNK_BYTES, now_fn=time.time,
                        should_abort=None) -> int:
    if should_abort is not None and should_abort():
        raise _CopyAborted()
    total = src.stat().st_size
    started = float(now_fn())
    last_write = started
    copied = 0

    def emit(now_ts: float) -> None:
        pct = 100 if total <= 0 else min(100, int(copied * 100 // total))
        write_json(active_path, {
            **meta,
            "copied": copied,
            "total": total,
            "percent": pct,
            "started_at": started,
            "updated_at": now_ts,
        })

    emit(started)
    try:
        with src.open("rb") as fin, tmp.open("wb") as fout:
            while True:
                if should_abort is not None and should_abort():
                    raise _CopyAborted()
                buf = fin.read(chunk_bytes)
                if not buf:
                    break
                if should_abort is not None and should_abort():
                    raise _CopyAborted()
                fout.write(buf)
                copied += len(buf)
                now_ts = float(now_fn())
                if now_ts - last_write >= PROGRESS_INTERVAL or copied >= total:
                    emit(now_ts)
                    last_write = now_ts
            fout.flush()
        if should_abort is not None and should_abort():
            raise _CopyAborted()
    except BaseException:
        _remove_quiet(tmp)
        raise
    return copied


def sync_delivered_names(root: Path, day: date, recs: dict[str, dict], base_dir: str, log) -> int:
    """Rename already-delivered clips in `base_dir` when the local clip filename changed (e.g. collab title edit).

    Best-effort: verifies destination fingerprint before renaming, never overwrites another file,
    never overwrites `entry["stamp"]`, and treats SMB/network errors (incl. WinError 53/67) as transient retries.
    """
    if not base_dir:
        return 0
    with _DELIVER_LOCK:
        path = root / "delivered" / f"{day:%Y%m%d}.json"
        ledger = read_json_dict(path)
        if not ledger:
            return 0
        renamed = 0
        dirty = False
        for slug, entry in ledger.items():
            if entry.get("status") != "ok" or entry.get("skipped") or not entry.get("dest"):
                continue
            rec = recs.get(slug)
            if not rec or rec.get("status") != DONE or not rec.get("output"):
                continue
            local_name = Path(rec["output"]).name
            old_dest = Path(entry["dest"])
            if old_dest.name == local_name:
                continue
            if entry.get("rename_skipped") == local_name:
                continue
            new_dest = old_dest.with_name(local_name)
            warn_key = f"{old_dest}->{new_dest}"

            if old_dest.name.lower() != new_dest.name.lower():
                new_state, _, new_err = _probe_dest_file(new_dest)
                if new_state == "error":
                    if warn_key not in _RENAME_FAILED:
                        _RENAME_FAILED.add(warn_key)
                        log(f"上傳資料夾暫時無法檢查目標檔，略過本輪改名 {slug}（下輪再試）：{new_err}")
                    continue
                if new_state == "exists":
                    entry["rename_skipped"] = local_name
                    entry["src"] = rec["output"]
                    log(f"上傳資料夾已有同名檔，不改名 {slug}：{new_dest.name}")
                    dirty = True
                    continue

            old_state, old_st, old_err = _probe_dest_file(old_dest)
            if old_state == "error":
                if warn_key not in _RENAME_FAILED:
                    _RENAME_FAILED.add(warn_key)
                    log(f"上傳資料夾暫時無法讀取原檔，略過本輪改名 {slug}（下輪再試）：{old_err}")
                continue
            if old_state == "missing":
                entry["rename_skipped"] = local_name
                entry["src"] = rec["output"]
                log(f"上傳資料夾原檔已不存在（可能已被搬走），略過改名 {slug}：{old_dest.name}")
                dirty = True
                continue

            expected_dest_stamp = str(entry.get("dest_stamp") or "")
            actual_dest_stamp = _dest_stamp_from_stat(old_st)
            if not _dest_stamp_matches(actual_dest_stamp, expected_dest_stamp):
                entry["rename_skipped"] = local_name
                entry["src"] = rec["output"]
                reason = (
                    "上傳資料夾檔案已被修改或替換，不改名"
                    if expected_dest_stamp
                    else "上傳資料夾紀錄缺少目的檔指紋，無法確認歸屬，不改名"
                )
                log(f"{reason} {slug}：{old_dest.name}")
                dirty = True
                continue

            try:
                os.rename(old_dest, new_dest)
            except FileExistsError:
                entry["rename_skipped"] = local_name
                entry["src"] = rec["output"]
                log(f"上傳資料夾已有同名檔，不改名 {slug}：{new_dest.name}")
                dirty = True
                continue
            except OSError as exc:
                if warn_key not in _RENAME_FAILED:
                    _RENAME_FAILED.add(warn_key)
                    log(f"上傳資料夾改名失敗 {slug}（下輪再試）：{exc}")
                continue
            _RENAME_FAILED.discard(warn_key)
            entry["dest"] = str(new_dest)
            entry["dest_stamp"] = _dest_stamp(new_dest) or actual_dest_stamp
            entry["src"] = rec["output"]
            entry.pop("rename_skipped", None)
            log(f"已依協作文件改名（上傳資料夾）{slug}：{old_dest.name} → {new_dest.name}")
            renamed += 1
            dirty = True
        if dirty:
            write_json(path, ledger)
        return renamed


def run(root: Path, day: date, recs: dict[str, dict], reviews: dict[str, dict], base_dir: str, log, *,
        free_of=_free_bytes, margin_bytes: int = FREE_MARGIN_BYTES,
        chunk_bytes: int = CHUNK_BYTES, now_fn=time.time,
        stop_event: threading.Event | None = None,
        review_loader=None) -> int:
    """Copy what `plan` asks for. Returns how many were copied."""
    if not base_dir:
        return 0
    with _DELIVER_LOCK:
        base = Path(base_dir)
        path = root / "delivered" / f"{day:%Y%m%d}.json"
        active_path = root / "delivered" / "active.json"
        ledger = read_json_dict(path)

        def save_state() -> None:
            write_json(path, ledger)
            _sync_alerts(root, day, ledger)

        # 若使用者撤回「對」、停止搬移或該則已不符交片資格，清掉先前遺留的搬移失敗告警
        stale_errors = [
            slug for slug, entry in list(ledger.items())
            if entry.get("status") == "error" and not vouched(recs.get(slug), reviews.get(slug))
        ]
        if stale_errors:
            for slug in stale_errors:
                _clear_error_preserving_owner(ledger, slug)
            save_state()

        copied = 0
        full_dirs: dict[Path, str] = {}
        day_key = f"{day:%Y%m%d}"
        for job in plan(recs, reviews, ledger, base, day, _stamp):
            if stop_event is not None and stop_event.is_set():
                break
            slug = job["slug"]
            dest = Path(job["dest"])
            prev = ledger.get(slug, {})
            ts = float(now_fn())

            def fail(kind: str, msg: str, *, log_msg: str | None = None, free_bytes: int | None = None,
                     need_bytes: int | None = None, at: float | None = None, emit_log: bool = True) -> None:
                _, is_new = _record_error(ledger, slug, job, dest, kind, msg, ts if at is None else at,
                                          free_bytes=free_bytes, need_bytes=need_bytes)
                if emit_log and is_new:
                    log(log_msg or f"複製到上傳資料夾失敗 {slug}：{msg}")
                save_state()

            def mark_skipped(reason: str, log_msg: str) -> None:
                ledger[slug] = {
                    "src": job["src"],
                    "dest": job["dest"],
                    "folder": dest.parent.name,
                    "stamp": job["stamp"],
                    "why": job["why"],
                    "status": "skipped",
                    "at": _now_iso(float(now_fn())),
                    "skipped": reason,
                }
                log(log_msg)
                save_state()

            try:
                parent_st = os.stat(dest.parent)
                parent_is_dir = stat.S_ISDIR(parent_st.st_mode)
            except OSError as exc:
                werr = getattr(exc, "winerror", None)
                if werr in (2, 3) or (werr is None and exc.errno == errno.ENOENT):
                    msg = f"上傳資料夾不存在（{dest.parent}），建好後將自動重試搬移"
                    first_missing = str(dest.parent) not in _MISSING
                    if first_missing:          # said once; tried again every round
                        _MISSING.add(str(dest.parent))
                        log(f"沒有複製到上傳資料夾 {slug}：{dest.parent} 不存在（資料夾由人建立，建好後自動補）")
                    fail("missing_dir", msg, emit_log=False)
                    continue
                kind, msg = _classify_error(exc, dest.parent)
                fail(kind, msg)
                continue
            if not parent_is_dir:
                kind, msg = _classify_error(FileNotFoundError(errno.ENOTDIR, "Not a directory", str(dest.parent)), dest.parent)
                fail(kind, msg)
                continue

            _MISSING.discard(str(dest.parent))
            dest_state, dest_st, dest_err = _probe_dest_file(dest)
            if dest_state == "error":
                kind, msg = _classify_error(dest_err, dest.parent)
                fail(kind, msg)
                continue

            can_overwrite = False
            if dest_state == "exists":
                actual_dest_stamp = _dest_stamp_from_stat(dest_st)
                if job["ours"] and _dest_stamp_matches(actual_dest_stamp, job["owned_dest_stamp"]):
                    can_overwrite = True
                elif job["ours"]:
                    mark_skipped(
                        "上傳資料夾的檔案已被修改或替換，不覆蓋",
                        f"沒有複製到上傳資料夾 {slug}：{dest.parent.name} 裡的檔案已被修改或替換，不覆蓋",
                    )
                    continue
                else:
                    mark_skipped(
                        "資料夾裡已有同名檔（不是自動剪輯放的），不覆蓋",
                        f"沒有複製到上傳資料夾 {slug}：{dest.parent.name} 已有同名檔，不覆蓋",
                    )
                    continue

            src_path = Path(job["src"])
            try:
                need_bytes = src_path.stat().st_size
            except OSError as exc:
                kind, msg = _classify_error(exc, dest.parent)
                fail(kind, msg)
                continue

            if dest.parent in full_dirs:
                fail("disk_full", full_dirs[dest.parent], need_bytes=need_bytes)
                continue

            free = free_of(dest.parent)
            if free is not None and free < need_bytes + margin_bytes:
                free_mb = free / (1024 * 1024)
                need_mb = (need_bytes + margin_bytes) / (1024 * 1024)
                msg = f"上傳資料夾（{dest.parent.name}）空間不足（剩 {free_mb:.0f} MB，需要約 {need_mb:.0f} MB）"
                full_dirs[dest.parent] = msg
                fail("disk_full", msg, free_bytes=free, need_bytes=need_bytes)
                continue

            tmp = dest.with_name(dest.name + ".part")
            retrying = prev.get("status") == "error"
            meta = {
                "day": day_key,
                "slug": slug,
                "dest": job["dest"],
                "folder": dest.parent.name,
                "retrying": retrying,
            }
            skipped_on_commit = False
            pre_commit_dest_stamp = ""
            copied_bytes = need_bytes

            def _review_aborted(_slug: str = slug) -> bool:
                if review_loader is not None:
                    return not vouched(recs.get(_slug), review_loader(_slug))
                return False

            def _should_abort(_slug: str = slug) -> bool:
                if stop_event is not None and stop_event.is_set():
                    return True
                return _review_aborted(_slug)

            try:
                res_bytes = _copy_with_progress(
                    src_path, tmp, active_path, meta,
                    chunk_bytes=chunk_bytes, now_fn=now_fn, should_abort=_should_abort,
                )
                if isinstance(res_bytes, int) and res_bytes > 0:
                    copied_bytes = res_bytes
                # 已複製完成時，僅在使用者撤回／停止本則搬移才捨棄落檔；watch stop 讓已完成這則正常落檔後再停。
                if _review_aborted():
                    raise _CopyAborted()
                pre_commit_dest_stamp = _dest_stamp(tmp)
                if can_overwrite:
                    post_state, post_st, post_err = _probe_dest_file(dest)
                    if post_state == "error":
                        raise post_err
                    if post_state == "exists" and not _dest_stamp_matches(_dest_stamp_from_stat(post_st), job["owned_dest_stamp"]):
                        _remove_quiet(tmp)
                        mark_skipped(
                            "上傳資料夾的檔案已被修改或替換，不覆蓋",
                            f"沒有複製到上傳資料夾 {slug}：{dest.parent.name} 裡的檔案在搬移期間已被修改或替換，不覆蓋",
                        )
                        skipped_on_commit = True
                    elif post_state == "missing":
                        os.rename(tmp, dest)
                    else:
                        os.replace(tmp, dest)
                else:
                    os.rename(tmp, dest)
            except _CopyAborted:
                _remove_quiet(tmp)
                if stop_event is not None and stop_event.is_set():
                    log(f"搬移中止（同步模式停止）{slug}")
                    break
                _clear_error_preserving_owner(ledger, slug)
                log(f"已取消搬移 {slug}（使用者從介面停止）")
                save_state()
                continue
            except FileExistsError:
                _remove_quiet(tmp)
                mark_skipped(
                    "資料夾裡已有同名檔（不是自動剪輯放的），不覆蓋",
                    f"沒有複製到上傳資料夾 {slug}：{dest.parent.name} 在搬移期間出現同名檔，不覆蓋",
                )
                continue
            except OSError as exc:
                _remove_quiet(tmp)
                kind, msg = _classify_error(exc, dest.parent)
                if kind == "disk_full":
                    full_dirs[dest.parent] = msg
                fail(kind, msg, need_bytes=need_bytes, at=float(now_fn()))
                continue
            finally:
                clear_active(root)

            if skipped_on_commit:
                continue

            dest_stamp = _dest_stamp(dest) or pre_commit_dest_stamp or f"{copied_bytes}:{time.time_ns()}"
            ledger[slug] = {
                "src": job["src"],
                "dest": job["dest"],
                "folder": dest.parent.name,
                "stamp": job["stamp"],
                "dest_stamp": dest_stamp,
                "why": job["why"],
                "status": "ok",
                "at": _now_iso(float(now_fn())),
            }
            copied += 1
            log(f"已複製到上傳資料夾 {slug}（{job['why']}）→ {dest}")
            save_state()
        return copied


class Worker(threading.Thread):
    """Background delivery thread: copies vouched clips without waiting for indexing or cutting."""

    def __init__(
        self,
        root: Path,
        day0: date,
        load_config,
        log,
        *,
        main_wake: threading.Event | None = None,
        wake_poll_seconds: float = WAKE_POLL_SECONDS,
    ):
        super().__init__(name="deliver", daemon=True)
        self.root = Path(root)
        self.day0 = day0
        self.load_config = load_config
        self.log = log
        self.main_wake = main_wake
        self.wake_poll_seconds = max(float(wake_poll_seconds), 0.05)
        self.stop = threading.Event()
        self._notify = threading.Event()

    def notify(self) -> None:
        self._notify.set()

    def close(self, timeout: float = 10.0) -> None:
        self.stop.set()
        self._notify.set()
        self.join(timeout=timeout)

    def _consume_wake_flag(self) -> bool:
        wake_flag = self.root / "delivered" / WAKE_FILE
        if not wake_flag.exists():
            return False
        try:
            wake_flag.unlink()
        except OSError:
            pass
        if self.main_wake is not None:
            self.main_wake.set()
        return True

    def _wait_next(self, poll_seconds: float) -> None:
        deadline = time.monotonic() + max(float(poll_seconds), 1.0)
        while not self.stop.is_set():
            if self._notify.is_set():
                self._notify.clear()
                return
            if self._consume_wake_flag():
                return
            remaining = deadline - time.monotonic()
            if remaining <= 0:
                return
            if self._notify.wait(min(self.wake_poll_seconds, remaining)):
                self._notify.clear()
                return

    def step(self) -> dict:
        from .cut_config import load_state, state_path
        from .review import load_reviews

        self._consume_wake_flag()
        cfg = self.load_config(self.root)
        base_dir = cfg.get("deliver_root", "")
        if not base_dir:
            return cfg
        day = self.day0
        for d_chk in (day - timedelta(days=1), day):
            if self.stop.is_set():
                break
            if d_chk != day and not state_path(self.root, d_chk).exists():
                continue
            st = load_state(self.root, d_chk)
            rv = load_reviews(self.root, d_chk)
            sync_delivered_names(self.root, d_chk, st, base_dir, self.log)
            run(
                self.root, d_chk, st, rv, base_dir, self.log,
                stop_event=self.stop,
                review_loader=lambda s, _d=d_chk: _load_slug_review(self.root, _d, s),
            )
        return cfg

    def run(self) -> None:
        while not self.stop.is_set():
            try:
                cfg = self.step()
                poll_seconds = max(float(cfg.get("poll_seconds", 20)), 1.0)
            except Exception:  # noqa: BLE001 — logged; watch keeps running and retries after backoff
                self.log(f"複製到上傳資料夾失敗\n{traceback.format_exc()}")
                poll_seconds = ERROR_BACKOFF_SECONDS
            self._wait_next(poll_seconds)
