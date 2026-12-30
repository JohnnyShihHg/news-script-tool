/**
 * Pure decision logic for 協作視窗健康檢查、他台寫入紀錄、房間名同步與彈窗關閉判定。
 */
(function (root, factory) {
  const deps =
    typeof module === "object" && module.exports
      ? Object.assign({}, require("./script.js"), require("./inews.js"))
      : (root.AppLogic || {});
  const api = factory(deps);
  if (typeof module === "object" && module.exports) module.exports = api;
  else root.AppLogic = Object.assign(root.AppLogic || {}, api);
})(typeof self !== "undefined" ? self : globalThis, function ({ isOutputBucket, isRefreshItem, formatAiredPart, contentPrint }) {
  /** 協作視窗健康檢查（collab_health）→ {ok, kind, text}。 */
  function collabHealthView(h) {
    if (!h) return { ok: false, kind: "error", text: "協作工具檢查失敗" };
    const secs = h.openedSecs != null ? `開了 ${h.openedSecs} 秒` : "";
    const loads = `開始載入 ${h.started ?? 0} 次、載完 ${h.finished ?? 0} 次`;
    const env = `（${[secs, loads, `WebView2 ${h.webview || "?"}`].filter(Boolean).join("｜")}）`;
    const p = h.probe;
    if (!p) {
      const why = !h.finished
        ? "網頁一直沒有載完"
        : (h.started ?? 0) > 3
          ? "網頁一直重新載入"
          : "頁面忙碌（網頁載完了，但頁面卡住沒有回應；常見原因是這台的協作工具本機快取）";
      return { ok: false, kind: "noreply", text: `協作工具網頁沒有正常開啟：${why}${env}` };
    }
    if (p.error) return { ok: false, kind: "error", text: `協作工具檢查時出錯：${p.error}${env}` };
    if (p.editor) return { ok: true, kind: "ok", text: `協作工具網頁正常${env}` };
    if (!p.text) return { ok: false, kind: "blank", text: `協作工具網頁是空白的（狀態 ${p.ready || "?"}）${env}` };
    return { ok: false, kind: "noeditor", text: `協作工具網頁開了，但找不到編輯區（可能要先登入）${env}` };
  }

  /**
   * 比對後「已在文件但非本台寫入」的項目（供記 `[別台寫入]`，避免另一台先寫入後本機剪輯漏剪）：
   * 須為輸出分類、非跨日/預列/hold、且屬本節次寫入（無前綴 `alreadyInDoc` 且 `docInShow !== false`，
   * 或本機暫停錯過無前綴階段、同事已加領稿代號如 `U`/`UP`/`kk` 使 `matchStatus === "removed"` 且 `docInShow === true`），
   * 並排除本台寫過或指紋相符者。
   */
  function otherWrittenEntries(items, written, logged, slugOf, prints = new Set()) {
    const out = [];
    const seen = new Set();
    for (const i of items ?? []) {
      const slug = slugOf(i);
      const inDocThisShow = i.alreadyInDoc
        ? i.docInShow !== false
        : i.matchStatus === "removed" && i.docInShow === true;
      if (!slug || !inDocThisShow || i.crossDay || i.prelisted || !isOutputBucket(i.bucket)) continue;
      if (i.inews?.hold) continue;
      const showKey = i.inews?.show ? `${i.inews.show}|${slug}` : slug;
      if (written.has(slug) || written.has(showKey) || logged.has(slug) || logged.has(showKey) || seen.has(showKey)) continue;
      const print = contentPrint(i);
      if (print && prints.has(print)) continue;
      seen.add(showKey);
      out.push({ item: i, slug, showKey });
    }
    return out;
  }

  function otherWrittenSlugs(items, written, logged, slugOf, prints = new Set()) {
    const out = [];
    for (const e of otherWrittenEntries(items, written, logged, slugOf, prints)) {
      if (!out.includes(e.slug)) out.push(e.slug);
    }
    return out;
  }

  /** 組成 `[別台寫入]` 決策紀錄（格式須與 cutter `WRITE_RE` 一致）。 */
  function otherWrittenLogLine(entries, slugOf, timeOf) {
    if (!entries?.length) return "";
    const list = entries.map((e) => (e && "item" in e && "slug" in e ? e : { item: e, slug: slugOf(e) }));
    const slugs = list.map((e) => e.slug);
    const aired = formatAiredPart(list.map((e) => e.item), timeOf);
    const refreshed = list.filter((e) => e.refresh).map((e) => e.slug).filter(Boolean);
    return (
      `[別台寫入] 已在文件、不是這台寫的：${slugs.length} 則（${slugs.join("、")}）` +
      aired +
      (refreshed.length ? `｜抓新 ${refreshed.join("、")}` : "")
    );
  }

  /**
   * 整理本輪應記進 `[別台寫入]` 的項目與紀錄行：
   * - 保留 `keep_refresh` 清除舊紀錄並以 `refreshArmed` 解鎖二次寫入。
   * - 若文件命中行之前已有 `(抓新)` 行（`docRefreshCount > 0`）且本輪未記過該次 `refTag`，
   *   代表別台可能已搶先寫完抓新並離開短暫的 `keep_refresh` 視窗，照樣解鎖補記 `[別台寫入] ... ｜抓新`。
   */
  function collectOtherWritten(
    targets,
    { writtenStories, writtenSlugs, writtenPrints, writtenRefreshCounts, loggedSlugs, refreshArmed, slugOf, timeOf } = {},
  ) {
    const ownWritten = new Set();
    for (const s of writtenStories?.values?.() ?? []) {
      if (s?.slug) ownWritten.add(s.show ? `${s.show}|${s.slug}` : s.slug);
    }
    let effectivePrints = refreshArmed?.size ? new Set(writtenPrints ?? []) : writtenPrints;
    const effectiveLogged = new Set(loggedSlugs ?? []);
    const docRefreshedTags = new Map();
    const clearedSlugs = [];
    for (const t of targets ?? []) {
      const s = slugOf(t);
      if (!t?.inews && s && writtenSlugs?.has(s)) ownWritten.add(s);
      if (!s) continue;
      const showKey = t.inews?.show ? `${t.inews.show}|${s}` : s;
      if (isRefreshItem(t)) {
        loggedSlugs?.delete(showKey);
        effectiveLogged.delete(showKey);
        clearedSlugs.push(showKey);
        if (!t.alreadyInDoc) refreshArmed?.add(showKey);
      }
      if (refreshArmed?.has(showKey) && !(isRefreshItem(t) && !t.alreadyInDoc)) {
        ownWritten.delete(showKey);
        if (!t?.inews) ownWritten.delete(s);
        loggedSlugs?.delete(showKey);
        effectiveLogged.delete(showKey);
        const print = contentPrint(t);
        if (print) effectivePrints?.delete(print);
      }
      const inDocThisShow = t.alreadyInDoc
        ? t.docInShow !== false
        : t.matchStatus === "removed" && t.docInShow === true;
      const refCount = Number(t.docRefreshCount) || 0;
      if (inDocThisShow && !t.crossDay && !t.prelisted && !t.inews?.hold && refCount > 0) {
        const refTag = `${showKey}#refresh#${refCount}`;
        if (!loggedSlugs?.has(refTag)) {
          if (!ownWritten.has(showKey)) {
            effectiveLogged.delete(showKey);
            docRefreshedTags.set(showKey, refTag);
          } else if ((writtenRefreshCounts?.get(showKey) ?? 0) < refCount) {
            ownWritten.delete(showKey);
            if (!t?.inews) ownWritten.delete(s);
            effectiveLogged.delete(showKey);
            const print = contentPrint(t);
            if (print && effectivePrints) {
              if (effectivePrints === writtenPrints) effectivePrints = new Set(writtenPrints);
              effectivePrints.delete(print);
            }
            docRefreshedTags.set(showKey, refTag);
          }
        }
      }
    }
    const entries = otherWrittenEntries(targets, ownWritten, effectiveLogged, slugOf, effectivePrints);
    for (const e of entries) {
      loggedSlugs?.add(e.showKey);
      const refTag = docRefreshedTags.get(e.showKey);
      if (refTag) loggedSlugs?.add(refTag);
      e.refresh = Boolean(refreshArmed?.has(e.showKey) || refTag);
      refreshArmed?.delete(e.showKey);
    }
    return {
      entries,
      clearedSlugs,
      logLine: otherWrittenLogLine(entries, slugOf, timeOf),
    };
  }

  /** 網頁載完卻卡住（Yjs 舊快取阻塞）超過 50 秒且本輪未清過才自動清快取重開。 */
  function collabShouldResetCache(h, alreadyReset) {
    if (alreadyReset || !h || h.probe) return false;
    if (!h.finished || (h.started ?? 0) > 3) return false;
    return (h.openedSecs ?? 0) >= 50;
  }

  /** 按下與放開都在背景上才關閉視窗（避免在內文選字/拉捲軸拖出外面時誤關）。 */
  function backdropClickCloses(downOnBackdrop, upOnBackdrop) {
    return Boolean(downOnBackdrop && upOnBackdrop);
  }

  /** 畫面上是否有開著的對話框（只看 display !== "none"，隱藏的對話框不攔截快捷鍵）。 */
  function anyBackdropShown(displays) {
    return (displays ?? []).some((d) => d && d !== "none");
  }

  const DEFAULT_COLLAB_ROOM = "helper4-blank-room-20260724";

  /** 跟小幫手前端與 Rust 後端一致的房間名正規化。 */
  function normalizeCollabRoom(raw) {
    return String(raw ?? "")
      .trim()
      .replace(/\s+/g, "-")
      .replace(/[^\w\u4e00-\u9fa5-]/g, "")
      .replace(/-+$/, "");
  }

  function collabRoomLabel(room) {
    const norm = normalizeCollabRoom(room);
    if (!norm || norm === DEFAULT_COLLAB_ROOM) return "預設";
    return norm;
  }

  function suggestCollabRoom(currentRoom, now = new Date()) {
    const ymd =
      `${now.getFullYear()}${String(now.getMonth() + 1).padStart(2, "0")}${String(now.getDate()).padStart(2, "0")}`;
    const base = `helper4-${ymd}`;
    const cur = normalizeCollabRoom(currentRoom);
    if (cur === base) return `${base}-2`;
    const m = cur.match(new RegExp(`^${base}-(\\d+)$`));
    if (m) return `${base}-${Number(m[1]) + 1}`;
    return base;
  }

  function normalizeCollabUrl(raw) {
    return String(raw ?? "").trim();
  }

  /** 比對匯入設定範本前後的 iNEWS 主機、連接埠與協作網址，回傳有變動的項目清單。 */
  function templateEndpointChanges(cur, next) {
    const changes = [];
    const curServer = String(cur?.server ?? "").trim();
    const nextServer = String(next?.server ?? "").trim();
    if (curServer !== nextServer) {
      changes.push({ field: "server", label: "iNEWS 主機", before: curServer, after: nextServer });
    }
    const curPort = Number(cur?.port);
    const nextPort = Number(next?.port);
    if (curPort !== nextPort) {
      changes.push({
        field: "port",
        label: "iNEWS 連接埠",
        before: Number.isFinite(curPort) ? String(curPort) : "",
        after: Number.isFinite(nextPort) ? String(nextPort) : "",
      });
    }
    const curUrl = normalizeCollabUrl(cur?.collab_url);
    const nextUrl = normalizeCollabUrl(next?.collab_url);
    if (curUrl !== nextUrl) {
      changes.push({ field: "collab_url", label: "協作網址", before: curUrl, after: nextUrl });
    }
    return changes;
  }

  function formatTemplateEndpointConfirm(changes) {
    if (!changes?.length) return "";
    const fmt = (v) => (v === "" || v == null ? "（預設）" : String(v));
    const lines = changes.map((c) => `・${c.label}：${fmt(c.before)} → ${fmt(c.after)}`);
    return `這份設定範本會變更以下連線設定：\n\n${lines.join("\n")}\n\n確定要套用並儲存這些設定嗎？`;
  }

  function effectiveCollabRoom(raw) {
    return normalizeCollabRoom(raw) || DEFAULT_COLLAB_ROOM;
  }

  function beginCollabRoomSwitch(prevState, fromRoom, toRoom, { openFailed = false, lastError = "" } = {}) {
    const fromEff = effectiveCollabRoom(fromRoom);
    const toEff = effectiveCollabRoom(toRoom);
    const ignored = new Set(prevState?.ignored ?? []);
    if (fromEff !== toEff) ignored.add(fromEff);
    ignored.delete(toEff);
    return {
      awaiting: toEff,
      ignored: [...ignored],
      openFailed: Boolean(openFailed),
      lastError: openFailed ? String(lastError ?? "").trim() : "",
    };
  }

  function markCollabRoomSwitchResult(switchState, openedOk, error = "") {
    if (!switchState) return null;
    return {
      ...switchState,
      openFailed: !openedOk,
      lastError: openedOk ? "" : String(error ?? "").trim(),
    };
  }

  function isCollabRoomSwitchBlocked(switchState) {
    return Boolean(switchState && switchState.openFailed);
  }

  function collabRoomSwitchBlockedMessage(switchState) {
    if (!isCollabRoomSwitchBlocked(switchState)) return "";
    const reason = switchState.lastError ? `（${switchState.lastError}）` : "";
    return `協作視窗尚未切換到新房間「${switchState.awaiting}」${reason}，已暫停比對、寫入與時間校正（避免寫進舊房間）；自動刷新每輪會自動重試換房，也可按「開啟協作工具」手動重試。`;
  }

  function syncObservedCollabRoom(configuredRoom, observedRoom) {
    const obs = normalizeCollabRoom(observedRoom);
    if (!obs) return null;
    const cfgEffective = effectiveCollabRoom(configuredRoom);
    if (obs === cfgEffective) return null;
    return obs === DEFAULT_COLLAB_ROOM ? "" : obs;
  }

  /**
   * 決定協作視窗回報的房間名是否應寫回設定：
   * - App 主動切房（匯入範本／還原預設／改設定／快速切換）後，在視窗真正抵達新房間前，
   *   一律忽略舊房間回報（不依賴固定秒數窗）；若切房當下視窗正忙而失敗（openFailed），
   *   在視窗到達目標房或切房成功前忽略任何非目標房回報，避免舊視窗把設定改回去。
   * - 一旦視窗回報抵達目標房即解除等待，之後新房間自行跟隨搬家仍照常同步。
   */
  function resolveObservedCollabRoom(configuredRoom, observedRoom, switchState) {
    const obs = normalizeCollabRoom(observedRoom);
    if (!obs) return { syncTo: null, nextState: switchState ?? null };
    if (switchState) {
      if (obs === switchState.awaiting) {
        return { syncTo: null, nextState: null };
      }
      if (switchState.openFailed) {
        return { syncTo: null, nextState: switchState };
      }
      if ((switchState.ignored ?? []).includes(obs)) {
        return { syncTo: null, nextState: switchState };
      }
      return {
        syncTo: syncObservedCollabRoom(configuredRoom, obs),
        nextState: null,
      };
    }
    return {
      syncTo: syncObservedCollabRoom(configuredRoom, obs),
      nextState: null,
    };
  }

  return {
    collabHealthView,
    otherWrittenEntries,
    otherWrittenSlugs,
    otherWrittenLogLine,
    collectOtherWritten,
    collabShouldResetCache,
    backdropClickCloses,
    anyBackdropShown,
    DEFAULT_COLLAB_ROOM,
    normalizeCollabRoom,
    normalizeCollabUrl,
    templateEndpointChanges,
    formatTemplateEndpointConfirm,
    effectiveCollabRoom,
    collabRoomLabel,
    suggestCollabRoom,
    beginCollabRoomSwitch,
    markCollabRoomSwitchResult,
    isCollabRoomSwitchBlocked,
    collabRoomSwitchBlockedMessage,
    syncObservedCollabRoom,
    resolveObservedCollabRoom,
  };
});
