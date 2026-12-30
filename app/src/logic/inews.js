/**
 * Pure decision logic for iNEWS auto-refresh, sync/rewrite tracking,
 * divider placement, write-session snapshots, and status bar formatting.
 */
(function (root, factory) {
  const deps = typeof module === "object" && module.exports ? require("./script.js") : (root.AppLogic || {});
  const api = factory(deps);
  if (typeof module === "object" && module.exports) module.exports = api;
  else root.AppLogic = Object.assign(root.AppLogic || {}, api);
})(typeof self !== "undefined" ? self : globalThis, function ({
  fieldsOf,
  formatAiredPart,
  isOutputBucket,
  canOutputBucket,
  isNoUpload,
  isTelStyle,
  isRefreshItem,
  itemFromDto,
  cardSlug,
}) {
  /** UI items for an `import_inews` result, keyed by story key so cards keep edits across polls. */
  function inewsItemsFromSummary(summary) {
    const meta = summary.inews ?? { stories: [], show: "" };
    const byFile = new Map((meta.stories ?? []).map((s) => [s.file_name, s]));
    return (summary.entries ?? []).map((dto, index) => {
      const item = itemFromDto(dto, index);
      const fields = dto[item.kind] ?? dto;
      const story = byFile.get(fields.file_name);
      if (story) {
        item.id = `inews-${story.key}`;
        item.inews = {
          key: story.key,
          version: story.version,
          show: story.show ?? meta.show,
          hold: story.hold ?? null,
          recheck: !!story.recheck,
        };
      }
      return item;
    });
  }

  /** What a poll changed against the versions seen last time: new stories and edited ones. */
  function diffInewsVersions(previous, stories) {
    const added = [];
    const changed = [];
    for (const s of stories ?? []) {
      const was = previous?.get(s.key);
      if (was === undefined) added.push(s.key);
      else if (was !== s.version) changed.push(s.key);
    }
    return { added, changed };
  }

  function writtenKey(item) {
    return item.inews ? `${item.inews.key}|${item.inews.version}` : null;
  }

  /** 正規化播出時間為 "HH:MM:SS"（1 位數小時補零；允許 24:MM:SS；無效格式一律回 ""）。 */
  function normalizeAiredTime(raw) {
    const t = String(raw ?? "").trim();
    const m = /^(\d{1,2}):([0-5]\d):([0-5]\d)$/.exec(t);
    if (!m) return "";
    const hh = Number(m[1]);
    if (hh > 25) return "";
    return `${String(hh).padStart(2, "0")}:${m[2]}:${m[3]}`;
  }

  /**
   * 寫入腳本 10 秒逾時未確認後，下一輪重讀協作文件時核對：
   * 依 `writtenKey` 或 `(show, slug)`（含資料夾無 `inews` 的 `show === ""`）匹配卡片；
   * 確認已進文件者（`alreadyInDoc`、`removed && docInShow === true`、或帶標記/`prelisted` 且非 `crossDay` 之 `removed`）回傳於 `confirmed`；
   * 仍為 `to_cut`（無 `matchedLine`）或 `keep_refresh` 等未進文件者回傳於 `cleared` 讓本輪重寫。
   */
  function reconcileUnconfirmedWrites(unconfirmed, items, slugOf) {
    const confirmed = [];
    const cleared = [];
    const list = items ?? [];
    for (const u of unconfirmed ?? []) {
      if (!u) continue;
      const item =
        (u.key ? list.find((i) => writtenKey(i) === u.key) : null) ??
        list.find((i) => (i.inews?.show ?? "") === (u.show ?? "") && slugOf(i) === u.slug);
      if (!item) {
        cleared.push({ entry: u, item: null });
        continue;
      }
      const hasMarker = Boolean(u.hasMarker || item.prelisted);
      const inDoc =
        Boolean(item.alreadyInDoc) ||
        (item.matchStatus === "removed" && item.docInShow === true) ||
        (hasMarker && item.matchStatus === "removed" && !item.crossDay);
      if (inDoc) {
        confirmed.push({ entry: u, item });
      } else {
        cleared.push({ entry: u, item });
      }
    }
    return { confirmed, cleared };
  }

  /**
   * 工具寫過但文件找不到的稿：連續 `rounds` 輪對不到才處理。
   * 尚未確認推上伺服器者放行重寫（sync 遺失）；已確認同步後才消失者視為人工刪除，放入 `deleted` 不重寫。
   */
  function vanishedWrites(items, writtenKeys, streaks, rounds, sync) {
    const next = new Map();
    const release = [];
    const deleted = [];
    for (const i of items ?? []) {
      const key = writtenKey(i);
      if (!key || !writtenKeys?.has(key) || next.has(key) || release.includes(key) || deleted.includes(key)) continue;
      if (sync?.deleted?.has(key) || (sync?.slugOf && sync.deletedSlugs?.has(sync.slugOf(i)))) continue;
      if (i.matchStatus !== "to_cut" || i.matchedLine) continue;
      const n = (streaks?.get(key) ?? 0) + 1;
      if (n >= rounds) (sync?.synced?.has(key) ? deleted : release).push(key);
      else next.set(key, n);
    }
    return { release, deleted, streaks: next };
  }

  /** 推送完成後要再看到「已同步」多久，才算這次寫入真的推上伺服器（毫秒）。 */
  const SYNC_CONFIRM_MARGIN_MS = 3000;

  /** 寫入（自動或手動）後記下時間，作廢舊的同步／刪除／別台寫入狀態以便重新確認。 */
  function noteWriteTimes(written, now, sync, slugOf) {
    for (const i of written ?? []) {
      const key = writtenKey(i);
      if (key) {
        sync.writtenAt.set(key, now);
        sync.synced.delete(key);
        sync.deleted.delete(key);
        sync.otherKeys?.delete(key);
      }
      if (slugOf) sync.deletedSlugs?.delete(slugOf(i));
      delete i.deletedFromDoc;
    }
  }

  /**
   * 找出已符合同步時間窗（寫入後推送成功且推送後「已同步」超過 MARGIN）
   * 卻尚未確認進 `sync.synced` 或 `sync.deleted` 的卡片，供寫入後短延遲靜默確認使用。
   */
  function hasReadySyncWindow(items, sync, guard) {
    const syncedAt = Number(guard?.syncedAt) || 0;
    const pushedAt = Number(guard?.pushedAt) || 0;
    if (!syncedAt || !pushedAt) return [];
    const out = [];
    for (const i of items ?? []) {
      const key = writtenKey(i);
      if (!key || sync?.synced?.has(key) || sync?.deleted?.has(key) || !sync?.writtenAt?.has(key)) continue;
      const at = sync.writtenAt.get(key);
      if (pushedAt >= at && syncedAt >= pushedAt + SYNC_CONFIRM_MARGIN_MS) out.push(i);
    }
    return out;
  }

  /**
   * 確認寫入的稿已推上伺服器（文件找得到且守門員推送後已同步超過 MARGIN）。
   * 若同批（同 `writtenAt`）已有至少一則在文件裡確認同步，代表同一筆 `insertText` 已推送成功，
   * 同批另一則即使在輪詢間隔內被同事速刪，也一併視為已同步，避免被誤判成同步遺失而重複寫入。
   */
  function confirmSynced(items, sync, guard) {
    const syncedAt = Number(guard?.syncedAt) || 0;
    const pushedAt = Number(guard?.pushedAt) || 0;
    const confirmed = [];
    if (!syncedAt || !pushedAt) return confirmed;
    const confirmedBatches = new Set();
    for (const i of items ?? []) {
      const key = writtenKey(i);
      if (!key || sync.synced.has(key) || !sync.writtenAt.has(key)) continue;
      if (i.matchStatus === "to_cut" && !i.matchedLine) continue;
      const at = sync.writtenAt.get(key);
      if (pushedAt >= at && syncedAt >= pushedAt + SYNC_CONFIRM_MARGIN_MS) {
        sync.synced.add(key);
        confirmed.push(key);
        confirmedBatches.add(at);
      }
    }
    if (confirmedBatches.size > 0) {
      for (const i of items ?? []) {
        const key = writtenKey(i);
        if (!key || sync.synced.has(key) || !sync.writtenAt.has(key)) continue;
        const at = sync.writtenAt.get(key);
        if (confirmedBatches.has(at) && pushedAt >= at && syncedAt >= pushedAt + SYNC_CONFIRM_MARGIN_MS) {
          sync.synced.add(key);
          confirmed.push(key);
        }
      }
    }
    return confirmed;
  }

  /**
   * 別台已寫入協作文件且本台已在 `[別台寫入]` 紀錄確認過的項目：
   * 納入 `writtenKeys` + `sync.synced` + `sync.otherKeys`，讓同事刪掉後走 3 輪 `[被刪除]` 保護而不直接重寫；
   * 若文件出現 `(抓新)`（`isRefreshItem`）則自動從 `otherKeys`／`writtenKeys`／`sync.synced` 解除，照常重寫。
   */
  function noteOtherSynced(items, writtenKeys, sync, loggedShowKeys, slugOf) {
    const added = [];
    if (!items?.length) return added;
    for (const i of items) {
      const key = writtenKey(i);
      if (!key) continue;
      if (isRefreshItem(i)) {
        if (sync?.otherKeys?.has(key)) {
          writtenKeys?.delete(key);
          sync.synced?.delete(key);
          sync.otherKeys.delete(key);
        }
        continue;
      }
      if (sync?.writtenAt?.has(key) || sync?.deleted?.has(key)) continue;
      const slug = slugOf ? slugOf(i) : cardSlug(i);
      if (!slug || i.crossDay || i.prelisted || i.inews?.hold || !isOutputBucket(i.bucket)) continue;
      const inDocThisShow = i.alreadyInDoc
        ? i.docInShow !== false
        : i.matchStatus === "removed" && i.docInShow === true;
      if (!inDocThisShow) continue;
      const showKey = i.inews?.show ? `${i.inews.show}|${slug}` : slug;
      if (!loggedShowKeys?.has(showKey) && !loggedShowKeys?.has(slug)) continue;
      if (writtenKeys?.has(key) && sync?.synced?.has(key)) continue;
      writtenKeys?.add(key);
      sync?.synced?.add(key);
      sync?.otherKeys?.add(key);
      added.push(key);
    }
    return added;
  }

  /** 被人刪掉的稿（同 slug 換 key/版本也不自動寫）；文件出現「抓新」或人工勾選時放行。 */
  function holdDeleted(items, deletedSlugs, slugOf) {
    const held = [];
    if (!deletedSlugs?.size) return held;
    for (const i of items ?? []) {
      if (!deletedSlugs.has(slugOf(i)) || i.alreadyInDoc) continue;
      if (i.matchStatus !== "to_cut" || i.userIncluded !== undefined) continue;
      i.included = false;
      i.deletedFromDoc = true;
      held.push(i);
    }
    return held;
  }

  function matchLabelOf(item) {
    if (item.alreadyInDoc) return "已在文件中";
    if (item.prelisted) return "預列(X)";
    if (item.deletedFromDoc && item.matchStatus === "to_cut") return "被刪除";
    return { to_cut: "待處理", keep_refresh: "要重貼", removed: "已剔除" }[item.matchStatus];
  }

  /** 放行重寫時必須一併重置 defaultIncluded/included/alreadyInDoc，否則下輪比對仍保持不勾選。 */
  function reopenForRewrite(item) {
    if (!item) return;
    item.defaultIncluded = true;
    item.included = true;
    item.alreadyInDoc = false;
    delete item.userIncluded;
  }

  /** 放行重寫時一併清除 key、內容指紋與 writtenSlugs（避免 freshForWrite 靜默擋下導致整節卡住）。 */
  function releaseForRewrite(key, item, rec, slugOf) {
    rec.writtenKeys.delete(key);
    if (item) {
      rec.writtenPrints.delete(contentPrint(item));
      rec.writtenSlugs.delete(slugOf(item));
      rec.writtenSlugs.delete(`${slugOf(item)}|${item.inews?.version ?? ""}`);
    }
    reopenForRewrite(item);
  }

  /** 這一輪有稿在等卻沒寫時，逐則說明卡住原因；僅列待寫且本輪不在 ready 中的稿。 */
  function stuckReasons(items, ready, writtenKeys, opts = {}) {
    const inReady = new Set(ready ?? []);
    const why = (i) =>
      i.inews?.hold === "suspect" ? "可疑稿，等人工確認"
      : i.inews?.hold === "cooldown" ? "rundown 時間異常，暫停"
      : i.inews?.hold ? "等下一輪確認"
      : i.matchStatus == null ? "等比對"
      : i.keywordStatus === "loading" ? "關鍵字產生中"
      : i.keywordStatus === "error" ? `關鍵字失敗：${String(i.keywordError ?? "").slice(0, 80)}`
      : (i.keywords ?? "").trim() !== "" ? "等寫入"
      : !opts.hasApiKey ? "沒有 Gemini API key"
      : opts.cooldownSeconds > 0 ? "等關鍵字（額度冷卻中）"
      : "等關鍵字";
    return (items ?? [])
      .filter((i) => isPendingWrite(i, writtenKeys) && !inReady.has(i) && !(opts.skip && opts.skip(i)))
      .map((i) => ({ slug: String(fieldsOf(i).slug ?? i.slug ?? ""), why: why(i) }));
  }

  /** 什麼都沒寫、也不是在等上一節收尾時，組合有稿在等的決策紀錄行。 */
  function stuckLine(items, ready, writtenKeys, opts = {}) {
    const list = stuckReasons(items, ready, writtenKeys, opts);
    if (!list.length) return "";
    return `[等待寫入] ${list.length} 則還沒寫：` + list.map((r) => `${r.slug}（${r.why}）`).join("、");
  }

  /** 下一節的稿被上一節擋住時寫進決策紀錄的一行（原因統一由 stuckReasons 決定）。 */
  function heldReasonLine(held, ready, items, writtenKeys, ctx) {
    const show = ctx.lastShow;
    const heldShows = [...new Set((held ?? []).map((i) => i.inews?.show))].join("、");
    const n = (held ?? []).length;
    if (!ctx.closed?.has(show)) return `[等待寫入] ${n} 則 ${heldShows} 的稿等 ${show} 節延遲補掃完成`;
    const sameShow = (items ?? []).filter(
      (i) => i.inews?.show === show && i.inews.hold !== "suspect" && !i.inews.recheck && !i.inews.manual
    );
    const list = stuckReasons(sameShow, ready, writtenKeys, { hasApiKey: ctx.hasApiKey, cooldownSeconds: ctx.cooldownSeconds });
    return (
      `[等待寫入] ${n} 則 ${heldShows} 的稿等 ${show} 節收尾：` +
      (list.length ? list.map((r) => `${r.slug}（${r.why}）`).join("、") : "沒有找到在等的稿")
    );
  }

  /** `07:00` → 420；格式不對（含空白）→ null。 */
  function hhmmToMinutes(text) {
    const m = /^(\d{1,2}):(\d{2})$/.exec(String(text ?? "").trim());
    return m ? Number(m[1]) * 60 + Number(m[2]) : null;
  }

  /** 播出日裡的第幾分鐘（設定損毀時退回 02:00；正式預設值在後端）。 */
  function broadcastMinute(minutes, dayStartText) {
    const dayStart = hhmmToMinutes(dayStartText) ?? 120;
    return (((minutes - dayStart) % 1440) + 1440) % 1440;
  }

  function writeStartMinute(cfg) {
    const start = hhmmToMinutes(cfg?.write_start);
    return start === null ? null : broadcastMinute(start, cfg?.broadcast_day_start);
  }

  function isBeforeWriteStart(nowMinutes, cfg) {
    const start = writeStartMinute(cfg);
    return start !== null && broadcastMinute(nowMinutes, cfg?.broadcast_day_start) < start;
  }

  function isBeforeWriteStartShow(item, cfg) {
    const start = writeStartMinute(cfg);
    const show = item?.inews?.show ?? "";
    if (start === null || !/^\d{4}$/.test(show) || item.inews?.manual) return false;
    return broadcastMinute(Number(show.slice(0, 2)) * 60 + Number(show.slice(2)), cfg?.broadcast_day_start) < start;
  }

  /** 換節後移掉早於 write_start 的舊節次（以免永遠卡在待寫清單），手動載入與目前節次保留。 */
  function dropBeforeWriteStartShows(items, cfg, currentShow) {
    return (items ?? []).filter((i) => i?.inews?.show === currentShow || !isBeforeWriteStartShow(i, cfg));
  }

  /** 已收尾的節次是否仍欠分隔線（即使沒有稿要一起寫）。 */
  function isDividerOwed(items, writtenKeys, state, divider, toText) {
    if (!state?.lastShow || !state.closed?.has(state.lastShow)) return false;
    const pending = pendingShows(items, [], writtenKeys);
    return composeInewsWrite([], { lastShow: state.lastShow, closed: state.closed, pending, programs: state.programs }, divider, toText).text.trim() !== "";
  }

  function needsPrelist(wanted, day, doneFor) {
    return !!wanted && !!day && doneFor !== day;
  }

  /** 寫入成功才記錄已補過預列（寫入未就緒／失敗則維持原狀，下一輪再補）。 */
  function prelistDoneAfterWrite(doneFor, attemptedFor, wrote) {
    return wrote && attemptedFor ? attemptedFor : doneFor;
  }

  function applyPrelist(list, outgoing, slugOf) {
    const slugs = new Set((list ?? []).map((p) => String(p.slug ?? "").trim()));
    for (const i of outgoing ?? []) if (slugs.has(String(slugOf(i) ?? "").trim())) i.prelisted = true;
    return (list ?? []).map((p) => `(X)${p.slug}${p.style ? `\t${p.style}` : ""}`);
  }

  function slugGuardReport(ready, fresh, writtenPrints, slugOf) {
    const kept = new Set(fresh ?? []);
    const dropped = (ready ?? []).filter((i) => !kept.has(i));
    if (!dropped.length) return "";
    const known = (i) => {
      const p = contentPrint(i);
      return p && writtenPrints?.has(p) ? "指紋也認得" : "指紋認不出";
    };
    return `[驗證] slug｜版本擋下 ${dropped.length} 則：` + dropped.map((i) => `${slugOf(i)}（${known(i)}）`).join("、");
  }

  function freshForWrite(ready, writtenKeys, writtenSlugs, slugOf) {
    return (ready ?? []).filter(
      (i) =>
        isPendingWrite(i, writtenKeys) &&
        (isRefreshItem(i) || !writtenSlugs.has(`${slugOf(i)}|${i.inews?.version ?? ""}`))
    );
  }

  /**
   * 自動／手動寫入後的共用狀態更新：
   * 全部卡片同步標為已在文件；但寫入前重比對因別台已寫而 `dropped` 的稿不記為本台自寫
   * （不進 writtenKeys／writtenSlugs／writtenStories／writtenPrints），避免下一輪漏記 `[別台寫入]`。
   * 回傳實際由本台寫入的項目清單。
   */
  function recordAutoWrite(written, rec, slugOf, dropped = []) {
    const droppedSet = new Set(dropped ?? []);
    const actual = [];
    for (const i of written ?? []) {
      const slug = slugOf(i);
      i.included = false;
      i.defaultIncluded = false;
      delete i.userIncluded;
      i.alreadyInDoc = true;
      if (droppedSet.has(slug)) continue;
      actual.push(i);
      const key = writtenKey(i);
      if (key) rec.writtenKeys.add(key);
      rec.writtenSlugs.add(slug);
      rec.writtenSlugs.add(`${slug}|${i.inews?.version ?? ""}`);
      if (i.inews) rec.writtenStories.set(i.inews.key, { slug, show: i.inews.show });
      const print = contentPrint(i);
      if (print && rec.writtenPrints) rec.writtenPrints.add(print);
      if (rec.writtenRefreshCounts) {
        const showKey = i.inews?.show ? `${i.inews.show}|${slug}` : slug;
        const prior = Number(i.docRefreshCount) || 0;
        if (isRefreshItem(i)) {
          const prevCount = rec.writtenRefreshCounts.get(showKey) ?? 0;
          rec.writtenRefreshCounts.set(showKey, Math.max(prevCount + 1, prior + 1));
        } else if (!rec.writtenRefreshCounts.has(showKey)) {
          rec.writtenRefreshCounts.set(showKey, prior);
        }
      }
    }
    return actual;
  }

  /** 寫進決策紀錄的一行：幾則、哪些 slug、分隔線、播出時間（`WRITE_RE` 依此定位）。 */
  function writeLogNote(written, dividers, dateHeader, slugOf, timeOf) {
    const slugs = (written ?? []).map(slugOf);
    const refreshed = (written ?? []).filter((i) => isRefreshItem(i)).map(slugOf).filter(Boolean);
    return (
      `${slugs.length} 則` +
      (slugs.length ? `（${slugs.join("、")}）` : "") +
      ((dividers ?? []).length ? `｜分隔線 ${dividers.join("、")}` : "") +
      (dateHeader ? `｜日期分隔線 ${dateHeader}` : "") +
      formatAiredPart(written, timeOf) +
      (refreshed.length ? `｜抓新 ${refreshed.join("、")}` : "")
    );
  }

  /** freshForWrite 擋下後沒有可寫內容時，記進決策紀錄避免無聲卡住。 */
  function freshEmptyLine(ready, fresh, held, lastWrittenShow, slugOf) {
    const kept = new Set(fresh ?? []);
    const dropped = (ready ?? []).filter((i) => !kept.has(i));
    return (
      `[等待寫入] 寫入前再擋一次後沒有可寫的` +
      (dropped.length ? `：${dropped.length} 則這次 session 已寫過同一版本（${dropped.map(slugOf).join("、")}）` : "") +
      ((held ?? []).length ? `；${held.length} 則等 ${lastWrittenShow} 節收尾` : "")
    );
  }

  /** 自動刷新排程延遲超過 1 分鐘回報一行紀錄（區分休眠／計時器暫停 vs 卡住）。 */
  function roundLateNote(dueAt, now) {
    const late = now - dueAt;
    if (!(late > 60_000)) return "";
    const mins = Math.round(late / 60_000);
    return `[延遲] 自動刷新這一輪晚了 ${mins} 分鐘才開始（排定 ${new Date(dueAt).toTimeString().slice(0, 8)}）：` +
      "計時器被暫停（視窗縮小、螢幕關閉、休眠）或上一輪卡住；這段時間播出的稿會晚寫入";
  }

  function heldText(held, lastShow, sweepDelayMinutes) {
    const shows = [...new Set((held ?? []).map((i) => i.inews?.show))].join("、");
    return `${(held ?? []).length} 則 ${shows} 的稿等 ${lastShow} 節延遲補掃完成、寫完分隔線後再寫入（換節次後 ${sweepDelayMinutes} 分鐘）。`;
  }

  /** 同一種狀況只記一次；傳空字串表示解除，下次再發生才會再記。 */
  function noteChange(last, kind, line) {
    if ((last.get(kind) ?? "") === line) return "";
    last.set(kind, line);
    return line;
  }

  const COLLAB_NOT_READY = "[未就緒]";
  function isCollabNotReady(err) {
    return String(err).includes(COLLAB_NOT_READY);
  }

  /** 將 `[未就緒]` 錯誤訊息整理成 `[等待文件]` 決策紀錄；非 `[未就緒]` 回空字串。 */
  function notReadyLogLine(err) {
    if (!isCollabNotReady(err)) return "";
    const msg = String(err ?? "").replace(COLLAB_NOT_READY, "").trim();
    return msg ? `[等待文件] ${msg}` : "[等待文件] 協作文件尚未就緒";
  }

  /** 找出本台寫入已超過 `graceMs`、尚未確認同步且 `pushedAt < writtenAt` 的不重複 slug。 */
  function unpushedWriteSlugs(items, writeSync, guardSync, now, graceMs = 90_000, slugOf = cardSlug) {
    const writtenAt = writeSync?.writtenAt;
    if (!writtenAt || !writtenAt.size) return [];
    const pushedAt = Number(guardSync?.pushedAt) || 0;
    const out = [];
    for (const i of items ?? []) {
      const key = writtenKey(i);
      if (!key || !writtenAt.has(key)) continue;
      if (writeSync.synced?.has(key) || writeSync.deleted?.has(key)) continue;
      const slug = slugOf(i);
      if (!slug || writeSync.deletedSlugs?.has(slug)) continue;
      const at = Number(writtenAt.get(key)) || 0;
      if (!at || now - at < graceMs) continue;
      if (pushedAt >= at) continue;
      if (!out.includes(slug)) out.push(slug);
    }
    return out;
  }

  function unpushedWriteWarning(slugs, graceMs = 90_000) {
    if (!slugs?.length) return "";
    const secs = Math.max(1, Math.round(graceMs / 1000));
    return (
      `[同步警告] ${slugs.length} 則寫入已超過 ${secs} 秒仍未看到推送成功紀錄（他台可能看不到）：` +
      slugs.join("、")
    );
  }

  const COLLAB_COMPARE_TIMEOUT = "[比對逾時]";
  function isCollabCompareTimeout(err) {
    const msg = String(err ?? "");
    return msg.includes(COLLAB_COMPARE_TIMEOUT) || msg.includes("逾時（10 秒）");
  }

  /**
   * 協作文件比對結果的狀態轉移（逾時不中斷自動刷新、不重複洗版、恢復時記一行）：
   * - `ok: true`：先前有連續逾時時歸零並產生一筆恢復紀錄；否則不記。
   * - `ok: false` 且為 `isCollabCompareTimeout(error)`：
   *   累加連續逾時次數、一律不關閉自動刷新（`stopAuto: false`）；僅首次進入時記一行開始紀錄。
   * - `ok: false` 且為 `isCollabNotReady(error)`：維持原 `[未就緒]` 等待行為。
   * - 其他錯誤（如「還沒開啟協作工具視窗」）：僅比對模式重試，自動刷新模式停止（`stopAuto: true`）。
   */
  function resolveCompareOutcome(prevStreak, { ok = false, error = null, observe = false } = {}) {
    const prev = Math.max(0, Number(prevStreak) || 0);
    if (ok) {
      return {
        action: "ok",
        streak: 0,
        stopAuto: false,
        logLine: prev > 0 ? `[比對逾時] 協作視窗恢復回應（先前連續逾時 ${prev} 輪），恢復正常比對與寫入` : "",
        bannerText: "",
        bannerKind: "",
      };
    }
    if (isCollabCompareTimeout(error)) {
      const streak = prev + 1;
      const detail = String(error ?? "").replace(COLLAB_COMPARE_TIMEOUT, "").trim();
      return {
        action: "retry_timeout",
        streak,
        stopAuto: false,
        logLine:
          prev === 0
            ? `[比對逾時] 協作視窗比對 10 秒逾時，本輪略過寫入與校正，自動刷新維持開啟並於下一輪重試${detail ? `（${detail}）` : ""}`
            : "",
        bannerText:
          streak === 1
            ? "⚠ 協作視窗比對 10 秒逾時（頁面可能忙碌），本輪略過寫入與校正，下一輪自動重試。"
            : `⚠ 協作視窗連續 ${streak} 輪比對 10 秒逾時（頁面可能忙碌），自動刷新維持開啟、下一輪繼續重試；若長時間未恢復可按「診斷協作連線」。`,
        bannerKind: "warn",
      };
    }
    if (isCollabNotReady(error)) {
      return {
        action: "wait_not_ready",
        streak: prev,
        stopAuto: false,
        logLine: "",
        bannerText: "",
        bannerKind: "",
      };
    }
    if (observe) {
      return {
        action: "retry_observe",
        streak: 0,
        stopAuto: false,
        logLine: "",
        bannerText: "",
        bannerKind: "error",
      };
    }
    return {
      action: "stop",
      streak: 0,
      stopAuto: true,
      logLine: "",
      bannerText: "",
      bannerKind: "error",
    };
  }

  /**
   * 寫入協作文件 `append_to_collab_doc_checked` 拋錯時的處置：
   * - 寫入前重讀文件逾時（`isCollabCompareTimeout`）：尚未送出寫入，不當成「可能已寫入」，
   *   不停掉自動刷新（`stopAuto: false`），下一輪自動重試並於狀態列提示警告。
   * - `[未就緒]`（如大量變動暫停）：維持原等待行為，不停掉自動刷新。
   * - 其他錯誤（如「還沒開啟協作工具視窗」）：停止自動刷新（`stopAuto: true`）。
   */
  function resolveWriteError(prevStreak, err) {
    if (isCollabCompareTimeout(err)) {
      const r = resolveCompareOutcome(prevStreak, { ok: false, error: err, observe: false });
      const clean = String(err ?? "").replace(COLLAB_COMPARE_TIMEOUT, "").trim();
      return {
        ...r,
        maybeWritten: false,
        compareBanner: `⏳ ${clean || "寫入前重讀協作文件 10 秒逾時（尚未送出寫入），下一輪會自動重試。"}`,
      };
    }
    if (isCollabNotReady(err)) {
      const clean = String(err ?? "").replace(COLLAB_NOT_READY, "").trim();
      return {
        action: "wait_not_ready",
        streak: Math.max(0, Number(prevStreak) || 0),
        stopAuto: false,
        maybeWritten: false,
        logLine: "",
        bannerText: "",
        bannerKind: "",
        compareBanner: `⏳ ${clean}`,
      };
    }
    return {
      action: "stop",
      streak: 0,
      stopAuto: true,
      maybeWritten: false,
      logLine: "",
      bannerText: "",
      bannerKind: "error",
      compareBanner: "",
    };
  }

  function isPendingWrite(item, writtenKeys) {
    if (!canOutputBucket(item.bucket) || !item.included) return false;
    if (item.alreadyInDoc || item.matchStatus === "removed") return false;
    const key = writtenKey(item);
    return !(key && writtenKeys?.has(key));
  }

  /** 尚未經使用者決定的未知樣式稿：換節或複查時須保留到使用者審查或換播出日。 */
  function isUnreviewedUnknown(item) {
    return Boolean(
      item &&
        item.bucket === "unknown" &&
        item.inews &&
        typeof item.userIncluded !== "boolean" &&
        !item.alreadyInDoc &&
        item.matchStatus !== "removed"
    );
  }

  /**
   * 合併新輪 iNEWS 卡片：同版本保留編輯/勾選/比對結果，只更新未寫稿的時間與 hold/recheck；
   * 舊節次尚待寫入、尚未審核的未知樣式稿、以及 hold 剛解除待補比對的卡片保留，
   * 且僅在非複查整節清單出現該節次時淘汰舊節卡片（避免複查帶回別則稿擠掉待處理卡）。
   */
  function mergeInewsItems(previous, fresh, writtenKeys, opts = {}) {
    const carryPending = opts.carryPending !== false;
    const carryUnreviewed = opts.carryUnreviewed !== false;
    const prevById = new Map((previous ?? []).filter((p) => p.inews).map((p) => [p.id, p]));
    const freshIds = new Set(fresh.map((f) => f.id));
    const fullFreshShows = new Set(
      fresh.filter((f) => f.inews && !f.inews.recheck).map((f) => f.inews.show)
    );
    const merged = fresh.map((f) => {
      const p = prevById.get(f.id);
      if (!(p && f.inews && p.inews.version === f.inews.version)) {
        if (p?.inews && (p.inews.hold || p.inews.compareAfterHold) && f.inews && !f.inews.hold) {
          f.inews.compareAfterHold = true;
        }
        carryManualLoad(f, previous);
        return f;
      }
      const wasHeld = Boolean(p.inews.hold);
      p.inews.hold = f.inews.hold ?? null;
      p.inews.recheck = !!f.inews.recheck;
      if (wasHeld && !p.inews.hold) p.inews.compareAfterHold = true;
      else if (p.inews.hold) p.inews.compareAfterHold = false;
      if (p.time !== f.time && !writtenKeys?.has(writtenKey(p))) {
        p.time = f.time;
        p.dto = f.dto;
      }
      return p;
    });
    const carried = (previous ?? []).filter((p) => {
      if (!p.inews || p.inews.hold || freshIds.has(p.id) || fullFreshShows.has(p.inews.show)) return false;
      if (p.inews.compareAfterHold) return true;
      if (!carryPending) {
        return p.matchStatus == null && canOutputBucket(p.bucket);
      }
      return isPendingWrite(p, writtenKeys) || (carryUnreviewed && isUnreviewedUnknown(p));
    });
    return [...carried, ...merged];
  }

  function autoWriteCandidates(items, writtenKeys, noUploadLabel) {
    return (items ?? []).filter(
      (i) =>
        isPendingWrite(i, writtenKeys) &&
        !i.inews?.hold &&
        i.matchStatus != null &&
        i.keywordStatus !== "loading" &&
        ((i.keywords ?? "").trim() !== "" ||
          (i.body ?? "").trim() === "" ||
          isNoUpload(i, noUploadLabel) ||
          isTelStyle(i))
    );
  }

  /** 手動載入的卡片只活在載入當下的節次（依節次｜slug 去重）；換節自然清掉。 */
  function keepManualCards(merged, previous, currentShow) {
    const ids = new Set((merged ?? []).map((i) => i.id));
    const shown = new Set((merged ?? []).filter((i) => i.inews).map((i) => `${i.inews.show}|${cardSlug(i)}`));
    const kept = (previous ?? []).filter(
      (p) =>
        p.inews?.manual &&
        p.inews.manualFor === currentShow &&
        !ids.has(p.id) &&
        !(cardSlug(p) && shown.has(`${p.inews.show}|${cardSlug(p)}`))
    );
    return [...(merged ?? []), ...kept];
  }

  function tickManualLoad(item) {
    if (!canOutputBucket(item.bucket)) return;
    item.included = true;
    item.defaultIncluded = true;
    item.userIncluded = true;
  }

  function findLoadedCard(items, loaded) {
    const slug = cardSlug(loaded);
    return (items ?? []).find(
      (i) => i.id === loaded.id || (slug && i.inews && i.inews.show === loaded.inews?.show && cardSlug(i) === slug)
    );
  }

  /** 手動載入卡片被 iNEWS 新版本取代時，以「節次｜slug」接續 manual 標記與勾選（因 key 會換）。 */
  function carryManualLoad(fresh, previous) {
    if (!fresh?.inews) return;
    const slug = cardSlug(fresh);
    const p = (previous ?? []).find(
      (q) => slug && q.inews?.manual && q.id !== fresh.id && q.inews.show === fresh.inews.show && cardSlug(q) === slug
    ) ?? (previous ?? []).find((q) => q.inews?.manual && q.id === fresh.id);
    if (!p) return;
    fresh.inews.manual = true;
    fresh.inews.manualFor = p.inews.manualFor;
    if (typeof p.userIncluded === "boolean") {
      fresh.userIncluded = p.userIncluded;
      fresh.included = p.userIncluded;
      fresh.defaultIncluded = p.defaultIncluded;
    }
  }

  function parseSlotSpans(text) {
    const spans = {};
    for (const part of String(text ?? "").split(/[,，、;；\s]+/)) {
      const m = part.trim().match(/^(\d{4})\s*(?:=|＝|->|→)\s*(\d{4})$/);
      if (m) spans[m[1]] = m[2];
      else if (part.trim()) return null;
    }
    return spans;
  }

  function formatSlotSpans(spans) {
    return Object.entries(spans ?? {}).map(([a, b]) => `${a}=${b}`).join(", ");
  }

  /** 依單輪 meta 更新已收尾節次與節目分隔線（同節再播視為新播出，先清舊收尾紀錄；後端已不再補掃上一節時亦視為已收尾）。 */
  function noteInewsRound(closed, programs, meta) {
    if (meta?.show && meta.show !== meta.closed_show) {
      closed.delete(meta.show);
      programs.delete(meta.show);
    }
    if (meta?.closed_show) {
      closed.add(meta.closed_show);
      if (meta.program_divider) programs.set(meta.closed_show, meta.program_divider);
      else programs.delete(meta.closed_show);
    }
    if (meta?.previous_show && meta.previous_show !== meta.show && meta.previous_sweep_pending === false) {
      closed.add(meta.previous_show);
    }
  }

  /** 重開還沒寫過前，若補掃帶節目分隔線則視為寫到該節，避免節目分隔線無節次可收尾而漏寫。 */
  function resumeShowForProgram(lastShow, meta) {
    if (lastShow) return lastShow;
    return meta?.closed_show && meta.program_divider ? meta.closed_show : "";
  }

  function writeSessionSnapshot(day, lastShow, closed, programs, prints, deleted) {
    return {
      version: 1,
      day: String(day ?? ""),
      lastShow: String(lastShow ?? ""),
      closed: [...(closed ?? [])],
      programs: Object.fromEntries(programs ?? []),
      prints: [...(prints ?? [])],
      deleted: [...(deleted ?? [])],
    };
  }

  function fnv1a(text) {
    let h = 0x811c9dc5;
    for (let k = 0; k < text.length; k++) {
      h ^= text.charCodeAt(k);
      h = Math.imul(h, 0x01000193) >>> 0;
    }
    return h.toString(16).padStart(8, "0");
  }

  /** 內容指紋 `節次|slug|hash`：iNEWS 換 key 不影響辨識內容是否已寫過。 */
  function contentPrint(item) {
    if (!item?.inews) return "";
    const slug = cardSlug(item);
    const text = `${String(item.title ?? "").trim()}\n${String(item.body ?? "").trim()}`;
    return `${item.inews.show ?? ""}|${slug}|${fnv1a(text)}`;
  }

  /**
   * 還在等寫入但同節同 slug 內容與今天寫過相同的稿，在產生關鍵字前認回並取消勾選，不浪費額度。
   * `keep_refresh`（抓新）不認回，照製作人要求重寫。
   */
  function adoptWrittenPrints(items, writtenKeys, prints) {
    const adopted = [];
    if (!prints?.size) return adopted;
    for (const i of items ?? []) {
      if (!isPendingWrite(i, writtenKeys) || isRefreshItem(i)) continue;
      const p = contentPrint(i);
      const key = writtenKey(i);
      if (!p || !key || !prints.has(p)) continue;
      writtenKeys.add(key);
      i.included = false;
      i.defaultIncluded = false;
      i.alreadyInDoc = true;
      adopted.push(i);
    }
    return adopted;
  }

  function isShowActiveInMeta(show, meta) {
    return show === meta.show || show === meta.previous_show || show === meta.resumed_show;
  }

  /**
   * 檢查 `lastShow` 是否仍可能收尾（已收尾、目前節次、上一有效節次或剛接續的節次）；
   * 若中途斷線／暫停跨過多節導致該節不會再補掃，清成空字串避免永久擋住後續節次。
   */
  function reconcileLastShow(lastShow, closed, meta) {
    if (!lastShow) return "";
    if (!meta?.show) return lastShow;
    const isClosed = closed instanceof Set ? closed.has(lastShow) : Array.isArray(closed) && closed.includes(lastShow);
    return isClosed || isShowActiveInMeta(lastShow, meta) ? lastShow : "";
  }

  /**
   * 逾時補認寫入時決定是否採納 `pendingLastShow`：
   * 僅當它仍是目前節次、上一有效節次或剛接續的節次（或清空為 ""）時採納，
   * 避免斷線跨節後補認舊節次把 `lastWrittenShow` 倒退回已跨過的節次。
   */
  function adoptConfirmedLastShow(currentLastShow, pendingLastShow, meta) {
    if (typeof pendingLastShow !== "string") return currentLastShow;
    if (!pendingLastShow) return "";
    if (!meta?.show) return pendingLastShow;
    return isShowActiveInMeta(pendingLastShow, meta) ? pendingLastShow : currentLastShow;
  }

  /** 同播出日才接回 write-session；若 `lastShow` 已過太久不會再補掃則清成空字串；若剛好是上一節且後端已不再補掃，視為已收尾（不清空 `lastShow`，讓 `after` 仍補分隔線）。 */
  function restoreWriteSession(saved, meta) {
    if (!saved || saved.version !== 1 || !meta?.day || saved.day !== meta.day) return null;
    const closed = Array.isArray(saved.closed) ? saved.closed.filter((s) => typeof s === "string" && s) : [];
    const programs = Object.entries(saved.programs && typeof saved.programs === "object" ? saved.programs : {}).filter(
      ([show, text]) => closed.includes(show) && typeof text === "string" && text
    );
    const lastShow = reconcileLastShow(typeof saved.lastShow === "string" ? saved.lastShow : "", closed, meta);
    if (
      lastShow &&
      lastShow === meta.previous_show &&
      meta.previous_show !== meta.show &&
      meta.previous_sweep_pending === false &&
      !closed.includes(lastShow)
    ) {
      closed.push(lastShow);
    }
    const prints = Array.isArray(saved.prints) ? saved.prints.filter((s) => typeof s === "string" && s) : [];
    const deleted = Array.isArray(saved.deleted) ? saved.deleted.filter((s) => typeof s === "string" && s) : [];
    return { lastShow, closed, programs, prints, deleted };
  }

  function parsePrograms(text) {
    const programs = {};
    for (const part of String(text ?? "").split(/[,，、;；\n]+/)) {
      if (!part.trim()) continue;
      const m = part.match(/^\s*([^=＝]+?)\s*[=＝]\s*(.+?)\s*$/);
      if (!m) return null;
      programs[m[1]] = m[2];
    }
    return programs;
  }

  function formatDivider(format, show) {
    const s = String(show ?? "");
    return String(format ?? "").replaceAll("{hh}", s.slice(0, 2)).replaceAll("{show}", s);
  }

  /** 還有稿在等的節次（其分隔線必須等待）；複查補掃、手動載入與可疑稿不擋下一節。 */
  function pendingShows(items, ready, writtenKeys, writtenSlugs = null, slugOf = null) {
    const inReady = new Set(ready ?? []);
    return new Set(
      (items ?? [])
        .filter(
          (i) =>
            i.inews && !inReady.has(i) && isPendingWrite(i, writtenKeys) &&
            !(
              writtenSlugs &&
              slugOf &&
              !isRefreshItem(i) &&
              writtenSlugs.has(`${slugOf(i)}|${i.inews?.version ?? ""}`)
            ) &&
            i.inews.hold !== "suspect" && !i.inews.recheck && !i.inews.manual
        )
        .map((i) => i.inews.show)
    );
  }

  /** 依節次編排自動寫入文字與分段 pieces，確保上一節補掃未完成前不提前寫分隔線。 */
  function composeInewsWrite(items, { lastShow = "", closed = new Set(), pending = new Set(), programs = new Map() } = {}, { format, position }, toText) {
    const groups = [];
    for (const i of items) {
      const show = i.inews?.show ?? "";
      const g = groups.find((x) => x.show === show);
      if (g) g.items.push(i);
      else groups.push({ show, items: [i] });
    }
    groups.sort((a, b) => (b.show === lastShow) - (a.show === lastShow));

    const parts = [];
    const pieces = [];
    const written = [];
    const held = [];
    const dividers = [];
    const push = (text, stories) => {
      parts.push(text);
      pieces.push(stories ? { text, items: stories } : { text });
    };
    const divider = (show) => {
      const d = formatDivider(format, show);
      const program = position !== "before" ? programs.get(show) : undefined;
      push(program ? `${d}\n\n${program}` : d);
      dividers.push(d);
      if (program) dividers.push(program);
    };
    let current = lastShow ?? "";
    const done = (show) => closed.has(show) && !pending.has(show);
    const closeIfDone = () => {
      if (!current || !done(current)) return;
      if (position !== "before") {
        divider(current);
        current = "";
      } else if (programs.has(current)) {
        const program = programs.get(current);
        push(program);
        dividers.push(program);
        current = "";
      }
    };
    for (const g of groups) {
      const late =
        g.show && g.show !== current && (closed.has(g.show) || g.items.every((i) => i.inews?.recheck || i.inews?.manual));
      if (g.show && g.show !== current && !late) {
        if (current && !done(current)) {
          held.push(...g.items);
          continue;
        }
        if (position === "before") divider(g.show);
        else if (current) divider(current);
        current = g.show;
      }
      push(toText(g.items), g.items);
      written.push(...g.items);
    }
    closeIfDone();
    return {
      text: parts.filter((p) => p.trim() !== "").join("\n\n"),
      pieces: pieces.filter((p) => p.text.trim() !== ""),
      lastShow: current,
      written,
      held,
      dividers,
    };
  }

  function writeParts(pieces, slugOf, toText) {
    return writePartsWithMeta(pieces, slugOf, toText, () => ({ show: "", aired: "", refresh: false })).parts;
  }

  function writePartsWithMeta(pieces, slugOf, toText, metaOf) {
    const parts = [];
    const eventMetas = [];
    const items = [];
    for (const p of pieces ?? []) {
      if (!p.items) {
        if ((p.text ?? "").trim() !== "") {
          parts.push({ text: p.text });
          eventMetas.push({ show: "", aired: "", refresh: false });
          items.push(null);
        }
        continue;
      }
      for (const item of p.items) {
        const text = toText([item]);
        if ((text ?? "").trim() !== "") {
          parts.push({ slug: slugOf(item), text });
          eventMetas.push(metaOf(item));
          items.push(item);
        }
      }
    }
    return { parts, eventMetas, items };
  }

  const RERUN_STYLES = ["重播", "預錄"];

  function isRerunStyle(item) {
    const f = fieldsOf(item);
    return RERUN_STYLES.includes(String(f.style ?? item?.style ?? "").trim());
  }

  /** 未知樣式待審查佇列（重播／預錄樣式且今天文件已有同 slug 者依抓新或略過處理，不彈審查）。 */
  function unknownReviewTargets(items, seen) {
    const out = [];
    for (const i of items ?? []) {
      if (i.bucket !== "unknown" || !i.inews) continue;
      const key = `${i.inews.key}|${i.inews.version}`;
      if (seen?.has(key) || out.some((o) => o.key === key)) continue;
      if (isRerunStyle(i)) {
        if (i.matchStatus == null) continue;
        if (i.matchedLine && !i.crossDay && !i.prelisted) {
          out.push(isRefreshItem(i) ? { key, id: i.id, skip: true, write: true } : { key, id: i.id, skip: true });
          continue;
        }
      }
      out.push({ key, id: i.id });
    }
    return out;
  }

  function holdLabel(item) {
    return { confirm: "⏳ 等下一輪確認", cooldown: "⏸ rundown 時間異常，暫停寫入", suspect: "⚠ 可疑：時間異常，不寫入" }[
      item?.inews?.hold ?? ""
    ] ?? "";
  }

  /**
   * 疑似誤寫 (v0.3.11)：複查時原本寫過的 key 與同節 slug 皆不再為已播出時回報；
   * 必須同時比 aired_slugs，避免存檔/搬稿換 key 造成整批誤報。
   */
  function findMisfires(written, recheck) {
    if (!recheck) return [];
    const shows = new Set(recheck.shows ?? []);
    const aired = new Set(recheck.aired_keys ?? []);
    const airedSlugs = new Set(recheck.aired_slugs ?? []);
    return [...(written ?? new Map()).entries()]
      .filter(([key, w]) => shows.has(w.show) && !aired.has(key) && !airedSlugs.has(`${w.show}|${String(w.slug ?? "").trim()}`))
      .map(([key, w]) => ({ key, ...w }));
  }

  /** iNEWS 匯入／自動刷新單輪摘要文字。 */
  function describeInewsRound(meta) {
    const aired = (meta.stories ?? []).filter((s) => (s.show ?? meta.show) === meta.show).length;
    const end = meta.end_show ? `${meta.range_end}（${meta.end_show} 開始，${meta.end_source}）` : `${meta.range_end}`;
    if (meta.off_air) {
      const lines = [
        `iNEWS ${meta.show} 停播${meta.program ? `（${meta.program}）` : ""}（現在 ${meta.now}）：` +
          `${meta.range_start}（${meta.start_source}）～ ${end} 不匯入。`,
      ];
      for (const e of meta.events ?? []) lines.push(`・${e}`);
      for (const w of meta.warnings ?? []) lines.push(`⚠ ${w}`);
      return lines.join("\n");
    }
    const lines = [
      `iNEWS ${meta.show} 節（現在 ${meta.now}${meta.switched_early ? "，已提前換到這一節" : ""}）：` +
        `有效範圍 ${meta.range_start}（${meta.start_source}）～ ${end}。` +
        `已播出 ${aired} 則、範圍內尚未播出 ${meta.pending} 則；本輪讀取 ${meta.retrieved} / ${meta.list_count} 則。`,
    ];
    if (meta.cutoff_title) {
      lines.push(`標記式截止：「${meta.cutoff_title}」以下不處理${meta.cutoff_rule === "last_prefixed" ? "（找不到預告後的廣告列，改用最後一個廣告列）" : ""}。`);
    }
    for (const e of meta.events ?? []) lines.push(`・${e}`);
    for (const w of meta.warnings ?? []) lines.push(`⚠ ${w}`);
    return lines.join("\n");
  }

  function inewsRefreshMode({ autoToggle, observeOnly, cutWatchRunning } = {}) {
    if (autoToggle) return observeOnly ? "observe" : "full";
    if (cutWatchRunning) return "observe";
    return "off";
  }

  function shouldCompareInRound({
    mode,
    addedCount,
    changedCount,
    pending,
    closedShow,
    dividerOwed,
    collabDocReady,
    vanishCount,
    unconfirmedCount,
    hasComparableItems,
    compareTimeoutStreak,
    holdReleased,
  } = {}) {
    if (mode === "observe") return Boolean(hasComparableItems || !collabDocReady || compareTimeoutStreak > 0 || holdReleased);
    if (mode === "full") {
      return Boolean(
        addedCount ||
          changedCount ||
          pending ||
          closedShow ||
          dividerOwed ||
          !collabDocReady ||
          vanishCount ||
          unconfirmedCount ||
          compareTimeoutStreak > 0 ||
          holdReleased
      );
    }
    return false;
  }

  function cutRefreshNote({ cutWatchRunning, mode, show, credError, compareError, notReady } = {}) {
    if (!cutWatchRunning) return "";
    if (credError) return `⚠ ${credError}`;
    if (compareError) return "⚠ 協作比對失敗（將自動重試）";
    if (notReady) return "⏳ 協作視窗尚未就緒，暫停比對";
    if (mode === "full") return show ? `iNEWS 自動刷新中（${show}）` : "iNEWS 自動刷新中";
    if (mode === "observe") return show ? `iNEWS 僅比對中（${show}）` : "iNEWS 僅比對中";
    return "";
  }

  function statusBarView({ now, auto, observe, cutObserve, observeError, compareTimeoutStreak = 0, show, nextRoundAt, lastWrite }) {
    const pad = (n) => String(n).padStart(2, "0");
    const hms = (d) => `${pad(d.getHours())}:${pad(d.getMinutes())}:${pad(d.getSeconds())}`;
    const hasErr = Boolean(observe && observeError);
    const active = Boolean((auto || observe) && !hasErr);
    const timeoutStreak = active ? Math.max(0, Number(compareTimeoutStreak) || 0) : 0;
    const left = active && nextRoundAt ? Math.max(0, Math.ceil((nextRoundAt - now.getTime()) / 1000)) : null;
    let tally = "自動刷新關閉";
    if (hasErr) {
      tally = "僅比對停擺（缺 iNEWS 帳密）";
    } else if (timeoutStreak > 0) {
      const base = observe
        ? cutObserve
          ? "僅比對（供剪輯）"
          : "僅比對"
        : show
          ? `ON AIR ${show}`
          : "自動刷新";
      tally = `${base}・⚠ 協作逾時 (${timeoutStreak})`;
    } else if (observe) {
      const tag = cutObserve ? "僅比對（供剪輯）" : "僅比對";
      tally = show ? `${tag} ${show}` : `${tag}・連線 iNEWS 中`;
    } else if (auto) tally = show ? `ON AIR ${show}` : "連線 iNEWS 中";
    else if (show) tally = `${show}・自動刷新關閉`;
    return {
      clock: hms(now),
      tally,
      live: !!(active && show),
      next: left === null ? "—" : `${Math.floor(left / 60)}:${pad(left % 60)}`,
      lastWrite: lastWrite ? `${hms(new Date(lastWrite.at))} · ${lastWrite.count} 則` : "—",
      hideLastWrite: Boolean(observe),
    };
  }

  return {
    inewsItemsFromSummary,
    diffInewsVersions,
    writtenKey,
    normalizeAiredTime,
    reconcileUnconfirmedWrites,
    vanishedWrites,
    SYNC_CONFIRM_MARGIN_MS,
    noteWriteTimes,
    hasReadySyncWindow,
    confirmSynced,
    noteOtherSynced,
    holdDeleted,
    matchLabelOf,
    reopenForRewrite,
    releaseForRewrite,
    stuckReasons,
    stuckLine,
    heldReasonLine,
    hhmmToMinutes,
    broadcastMinute,
    writeStartMinute,
    isBeforeWriteStart,
    isBeforeWriteStartShow,
    dropBeforeWriteStartShows,
    isDividerOwed,
    needsPrelist,
    prelistDoneAfterWrite,
    applyPrelist,
    slugGuardReport,
    freshForWrite,
    recordAutoWrite,
    writeLogNote,
    freshEmptyLine,
    roundLateNote,
    heldText,
    noteChange,
    COLLAB_NOT_READY,
    isCollabNotReady,
    notReadyLogLine,
    unpushedWriteSlugs,
    unpushedWriteWarning,
    COLLAB_COMPARE_TIMEOUT,
    isCollabCompareTimeout,
    resolveCompareOutcome,
    resolveWriteError,
    isPendingWrite,
    isUnreviewedUnknown,
    mergeInewsItems,
    autoWriteCandidates,
    keepManualCards,
    tickManualLoad,
    findLoadedCard,
    carryManualLoad,
    parseSlotSpans,
    formatSlotSpans,
    noteInewsRound,
    resumeShowForProgram,
    writeSessionSnapshot,
    fnv1a,
    contentPrint,
    adoptWrittenPrints,
    reconcileLastShow,
    adoptConfirmedLastShow,
    restoreWriteSession,
    parsePrograms,
    formatDivider,
    pendingShows,
    composeInewsWrite,
    writeParts,
    writePartsWithMeta,
    RERUN_STYLES,
    isRerunStyle,
    unknownReviewTargets,
    holdLabel,
    findMisfires,
    describeInewsRound,
    inewsRefreshMode,
    shouldCompareInRound,
    cutRefreshNote,
    statusBarView,
  };
});
