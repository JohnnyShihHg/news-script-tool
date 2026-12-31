/**
 * 協作工具視窗：房間快速切換、健康檢查與快取重置、文件比對與 `[別台寫入]` 紀錄、診斷與匯出。
 */
(function (root) {
  const App = (root.App = root.App || {});
  const S = App.state;
  const { invoke } = App.tauri;
  const L = window.AppLogic;
  const {
    el,
    slugOf,
    setBanner,
    logDecision,
    applyInewsConfig,
    outputFieldsOf,
  } = App;

  const COLLAB_HEALTH_DELAYS = [20, 60, 180];
  let collabHealthTimer = 0;
  let collabCacheAutoReset = false;
  const otherWrittenLogged = { day: "", slugs: new Set() };

  function renderCollabRoomUi() {
    const lbl = el("collabRoomLabel");
    if (lbl) lbl.textContent = L.collabRoomLabel(S.inewsCfg.collab_room);
    const sum = el("collabRoomSummary");
    if (sum) {
      const shown = L.normalizeCollabRoom(S.inewsCfg.collab_room) || L.DEFAULT_COLLAB_ROOM;
      sum.title = `目前協作工具房間：${shown}（點此切換）`;
    }
  }

  function renderCollabRoomSwitchAlert() {
    if (L.isCollabRoomSwitchBlocked(S.collabRoomSwitch)) {
      setBanner("collabRoomSwitchAlert", `⚠ ${L.collabRoomSwitchBlockedMessage(S.collabRoomSwitch)}`, "error");
    } else {
      setBanner("collabRoomSwitchAlert", "");
    }
  }

  async function persistCollabRoom(nextVal, logLine, { expectedGen } = {}) {
    if (S.collabRoomSaving) return false;
    S.collabRoomSaving = true;
    try {
      const cfg = await invoke("get_config");
      if (expectedGen !== undefined && S.collabRoomGen !== expectedGen) return false;
      cfg.inews.collab_room = nextVal;
      await invoke("save_config", { config: cfg });
      applyInewsConfig(cfg);
      logDecision(logLine);
      return true;
    } finally {
      S.collabRoomSaving = false;
    }
  }

  async function syncCollabWindowIfChanged(prevUrl, prevRoom, sourceLabel) {
    const nextUrl = L.normalizeCollabUrl(S.inewsCfg.collab_url);
    const nextRoom = L.effectiveCollabRoom(S.inewsCfg.collab_room);
    const urlChanged = nextUrl !== L.normalizeCollabUrl(prevUrl);
    const roomChanged = nextRoom !== L.effectiveCollabRoom(prevRoom);
    if (!urlChanged && !roomChanged) return false;

    const gen = ++S.collabRoomGen;
    S.collabRoomChangedAt = Date.now();
    if (roomChanged) {
      S.collabRoomSwitch = L.beginCollabRoomSwitch(S.collabRoomSwitch, prevRoom, nextRoom, { openFailed: true });
      S.collabDocReady = false;
      S.hasCompared = false;
    }
    if (urlChanged) {
      logDecision(`[協作] ${sourceLabel}變更協作網址 → ${nextUrl || "預設網址"}`);
    }
    if (roomChanged) {
      logDecision(`[協作] ${sourceLabel}變更協作房間 → ${nextRoom}`);
    }
    const res = await openCollabDetailed(el("compareStatus"), { manageSwitchState: false });
    if (S.collabRoomGen === gen && S.collabRoomSwitch) {
      S.collabRoomSwitch = L.markCollabRoomSwitchResult(S.collabRoomSwitch, res.ok, res.error);
    }
    renderCollabRoomSwitchAlert();
    if (!res.ok && L.isCollabRoomSwitchBlocked(S.collabRoomSwitch)) {
      App.noteOnce("collab-room-switch-blocked", `[協作] ${L.collabRoomSwitchBlockedMessage(S.collabRoomSwitch)}`);
    } else {
      App.noteOnce("collab-room-switch-blocked", "");
    }
    return true;
  }

  async function retryPendingCollabRoomSwitch() {
    if (!L.isCollabRoomSwitchBlocked(S.collabRoomSwitch)) return true;
    const gen = S.collabRoomGen;
    const target = S.collabRoomSwitch.awaiting;
    const res = await openCollabDetailed(null, { manageSwitchState: false });
    if (S.collabRoomGen !== gen) return !L.isCollabRoomSwitchBlocked(S.collabRoomSwitch);
    if (S.collabRoomSwitch) {
      S.collabRoomSwitch = L.markCollabRoomSwitchResult(S.collabRoomSwitch, res.ok, res.error);
    }
    renderCollabRoomSwitchAlert();
    if (res.ok) {
      S.collabDocReady = false;
      S.hasCompared = false;
      App.noteOnce("collab-room-switch-blocked", "");
      logDecision(`[協作] 重試切換協作視窗至「${target}」成功，下一輪開始比對、寫入與時間校正`);
      return true;
    }
    if (L.isCollabRoomSwitchBlocked(S.collabRoomSwitch)) {
      App.noteOnce("collab-room-switch-blocked", `[協作] ${L.collabRoomSwitchBlockedMessage(S.collabRoomSwitch)}`);
    }
    return false;
  }

  async function applyCollabRoomChange(rawRoom, openAfter) {
    const prevRoom = L.effectiveCollabRoom(S.inewsCfg.collab_room);
    const prevSwitch = S.collabRoomSwitch;
    const norm = L.normalizeCollabRoom(rawRoom);
    const nextVal = norm === L.DEFAULT_COLLAB_ROOM ? "" : norm;
    const nextRoom = L.effectiveCollabRoom(nextVal);
    const display = nextVal || L.DEFAULT_COLLAB_ROOM;
    const gen = ++S.collabRoomGen;
    const rollback = () => {
      if (S.collabRoomGen === gen) {
        S.collabRoomSwitch = prevSwitch;
        renderCollabRoomSwitchAlert();
      }
    };
    try {
      if (nextRoom !== prevRoom) {
        S.collabRoomSwitch = L.beginCollabRoomSwitch(S.collabRoomSwitch, prevRoom, nextRoom, { openFailed: true });
      }
      if (!(await persistCollabRoom(nextVal, `[協作] 設定協作工具房間 → ${display}`))) {
        rollback();
        return;
      }
      S.collabRoomChangedAt = Date.now();
      if (nextRoom !== prevRoom) {
        S.collabDocReady = false;
        S.hasCompared = false;
      }
      el("collabRoomMenu").open = false;
      App.inewsStatus(`已切換協作工具房間為「${L.collabRoomLabel(nextVal)}」（${display}）。`);
      if (openAfter) {
        const res = await openCollabDetailed(el("compareStatus"), { manageSwitchState: false });
        if (S.collabRoomGen === gen && S.collabRoomSwitch) {
          S.collabRoomSwitch = L.markCollabRoomSwitchResult(S.collabRoomSwitch, res.ok, res.error);
        }
        renderCollabRoomSwitchAlert();
        if (!res.ok && L.isCollabRoomSwitchBlocked(S.collabRoomSwitch)) {
          App.noteOnce("collab-room-switch-blocked", `[協作] ${L.collabRoomSwitchBlockedMessage(S.collabRoomSwitch)}`);
        } else {
          App.noteOnce("collab-room-switch-blocked", "");
        }
      } else {
        renderCollabRoomSwitchAlert();
      }
    } catch (err) {
      rollback();
      App.inewsStatus(`⚠ 切換協作房間失敗：${err}`, "error");
    }
  }

  function collabToolStatusEl() {
    const inModal = el("collabToolStatus");
    if (inModal) return { node: inModal, inModal: true };
    setBanner("compareStatus", "");
    return { node: el("compareStatus"), inModal: false };
  }

  function setCollabToolStatus(target, text, isError) {
    if (target.inModal) {
      target.node.textContent = text;
      target.node.style.color = isError ? "var(--danger)" : "var(--muted)";
    } else {
      setBanner(target.node.id, text, isError ? "error" : "");
    }
  }

  async function exportCollabText() {
    const target = collabToolStatusEl();
    setCollabToolStatus(target, "抓取協作工具內容中…", false);
    try {
      const text = await invoke("export_collab_text");
      const lines = text.split("\n").length;
      await invoke("save_text_file", { defaultName: "協作工具內容.txt", content: text });
      setCollabToolStatus(target, `已抓到 ${lines} 行內容，請選擇存檔位置後開啟確認。`, false);
    } catch (err) {
      setCollabToolStatus(target, `⚠ 抓取失敗：${err}`, true);
    }
  }

  async function diagnoseCollab() {
    const target = collabToolStatusEl();
    setCollabToolStatus(target, "診斷中…", false);
    try {
      const probe = await invoke("diagnose_collab_bridge");
      setCollabToolStatus(target, `診斷結果：${probe}`, false);
    } catch (err) {
      setCollabToolStatus(target, `⚠ 診斷失敗：${err}`, true);
    }
  }

  async function openCollabDetailed(status = el("compareStatus"), { manageSwitchState = true } = {}) {
    const wasBlocked = L.isCollabRoomSwitchBlocked(S.collabRoomSwitch);
    const target = S.collabRoomSwitch?.awaiting ?? "";
    try {
      const created = await invoke("open_collab_window");
      if (created) scheduleCollabHealth(0);
      if (manageSwitchState && wasBlocked && S.collabRoomSwitch) {
        S.collabRoomSwitch = L.markCollabRoomSwitchResult(S.collabRoomSwitch, true);
        S.collabDocReady = false;
        S.hasCompared = false;
        renderCollabRoomSwitchAlert();
        App.noteOnce("collab-room-switch-blocked", "");
        logDecision(`[協作] 協作視窗已切換至「${target}」，恢復比對、寫入與時間校正`);
      }
      return { ok: true, error: "" };
    } catch (err) {
      const error = String(err);
      if (status) {
        status.textContent = `⚠ 開啟協作工具視窗失敗：${error}`;
        status.className = "compare-status error";
      }
      if (manageSwitchState && wasBlocked && S.collabRoomSwitch) {
        S.collabRoomSwitch = L.markCollabRoomSwitchResult(S.collabRoomSwitch, false, error);
        renderCollabRoomSwitchAlert();
        App.noteOnce("collab-room-switch-blocked", `[協作] ${L.collabRoomSwitchBlockedMessage(S.collabRoomSwitch)}`);
      }
      return { ok: false, error };
    }
  }

  async function openCollab(status = el("compareStatus")) {
    const res = await openCollabDetailed(status, { manageSwitchState: true });
    return res.ok;
  }

  function scheduleCollabHealth(step) {
    clearTimeout(collabHealthTimer);
    if (step >= COLLAB_HEALTH_DELAYS.length) return;
    const wait = COLLAB_HEALTH_DELAYS[step] - (step ? COLLAB_HEALTH_DELAYS[step - 1] : 0);
    collabHealthTimer = setTimeout(() => checkCollabHealth(step), wait * 1000);
  }

  async function resetCollabCache(reason) {
    try {
      logDecision(`[協作] 清除協作工具本機快取並重開：${reason}`);
      await invoke("collab_reset_cache", { reason });
      setBanner("compareStatus", "協作工具頁面卡住，已清掉這台的本機快取、重新開啟（從伺服器重新下載，約半分鐘）…");
      await openCollab(el("compareStatus"));
    } catch (err) {
      logDecision(`[協作] 清除協作工具本機快取失敗：${err}`);
      setBanner("compareStatus", `⚠ 清除協作工具本機快取失敗：${err}`, "error");
    }
  }

  async function checkCollabHealth(step) {
    let h;
    try {
      h = await invoke("collab_health");
    } catch (err) {
      logDecision(`[協作] 協作工具檢查沒做成：${err}`);
      scheduleCollabHealth(step + 1);
      return;
    }
    const v = L.collabHealthView(h);
    if (v.ok) {
      if (step > 0) logDecision(`[協作] ${v.text}`);
      return;
    }
    logDecision(`[協作] ${v.text}`);
    if (L.collabShouldResetCache(h, collabCacheAutoReset)) {
      collabCacheAutoReset = true;
      await resetCollabCache(`健康檢查：${v.text}`);
      return;
    }
    setBanner(
      "compareStatus",
      `⚠ ${v.text}。可以到 設定 → 協作工具與紀錄 按「清除協作快取並重開」；一直這樣請把決策紀錄給負責人看。`,
      "error",
    );
    scheduleCollabHealth(step + 1);
  }

  function resetOtherWrittenLog() {
    otherWrittenLogged.day = "";
    otherWrittenLogged.slugs.clear();
  }

  function reconcileConfirmedWrites(targets) {
    if (!S.unconfirmedWrites.length) return;
    const { confirmed } = L.reconcileUnconfirmedWrites(S.unconfirmedWrites, targets, slugOf);
    S.unconfirmedWrites = [];
    if (!confirmed.length) return;

    const confirmedItems = confirmed.map((c) => c.item);
    L.recordAutoWrite(
      confirmedItems,
      {
        writtenKeys: S.writtenKeys,
        writtenSlugs: S.writtenSlugs,
        writtenStories: S.writtenStories,
        writtenPrints: S.writtenPrints,
        writtenRefreshCounts: S.writtenRefreshCounts,
      },
      slugOf,
    );
    for (const c of confirmed) {
      const s = slugOf(c.item);
      S.refreshArmed.delete(c.item.inews?.show ? `${c.item.inews.show}|${s}` : s);
      L.noteWriteTimes([c.item], c.entry.writeAt ?? Date.now(), S.writeSync, slugOf);
      if (typeof c.entry.pendingLastShow === "string" && !c.entry.manual) {
        S.lastWrittenShow = L.adoptConfirmedLastShow(S.lastWrittenShow, c.entry.pendingLastShow, S.inewsLastMeta);
      }
    }
    App.saveWriteSession();
    App.noteWriteForStatusBar(confirmedItems.length);
    for (const isManual of [false, true]) {
      const group = confirmed.filter((c) => Boolean(c.entry.manual) === isManual);
      if (!group.length) continue;
      const baseNote = L.writeLogNote(group.map((c) => c.item), [], "", slugOf, (i) => outputFieldsOf(i).time);
      const refreshed = group.filter((c) => c.entry.refresh).map((c) => c.entry.slug).filter(Boolean);
      const suffix = refreshed.length && !baseNote.includes("｜抓新 ") ? `｜抓新 ${refreshed.join("、")}` : "";
      if (baseNote) logDecision(`[寫入] 補認：${isManual ? "手動寫入 " : ""}${baseNote}${suffix}`);
    }
    const events = confirmed.map((c) => ({
      slug: c.entry.slug,
      show: c.entry.show ?? "",
      aired: L.normalizeAiredTime(c.entry.aired || outputFieldsOf(c.item).time),
      source: "local",
      manual: Boolean(c.entry.manual),
      refresh: Boolean(c.entry.refresh),
    }));
    invoke("record_aired_events", { events }).catch((err) => {
      console.warn("補認事件寫入 aired-events 失敗", err);
      App.noteOnce("aired-events", `[事件檔] 警告：補認事件寫入 aired-events 失敗：${err}`);
    });
  }

  function noteOtherWritten(targets) {
    if (otherWrittenLogged.day !== S.compareDay) {
      otherWrittenLogged.day = S.compareDay;
      otherWrittenLogged.slugs.clear();
    }
    const { entries, logLine } = L.collectOtherWritten(targets, {
      writtenStories: S.writtenStories,
      writtenSlugs: S.writtenSlugs,
      writtenPrints: S.writtenPrints,
      writtenRefreshCounts: S.writtenRefreshCounts,
      loggedSlugs: otherWrittenLogged.slugs,
      refreshArmed: S.refreshArmed,
      slugOf,
      timeOf: (i) => outputFieldsOf(i).time,
    });
    if (entries.length && logLine) logDecision(logLine);
    if (entries.length) {
      const events = entries.map((e) => ({
        slug: e.slug,
        show: e.item.inews?.show ?? "",
        aired: L.normalizeAiredTime(outputFieldsOf(e.item).time),
        source: "other",
        manual: false,
        refresh: Boolean(e.refresh),
      }));
      invoke("record_aired_events", { events }).catch((err) => {
        console.warn("別台寫入事件記進 aired-events 失敗", err);
        App.noteOnce("aired-events", `[事件檔] 警告：別台寫入事件記進 aired-events 失敗：${err}`);
      });
    }
  }

  async function compareWithCollabDoc({ silent = false, skipUnknownReview = false, keepBanner = false } = {}) {
    if (L.isCollabRoomSwitchBlocked(S.collabRoomSwitch)) {
      const msg = L.collabRoomSwitchBlockedMessage(S.collabRoomSwitch);
      renderCollabRoomSwitchAlert();
      App.noteOnce("collab-room-switch-blocked", `[協作] ${msg}`);
      return;
    }
    if (!keepBanner || !el("compareStatus")?.textContent?.trim()) {
      setBanner("compareStatus", "比對中…");
    }
    S.hasCompared = false;

    const targets = S.items.filter((i) => L.canOutputBucket(i.bucket));
    const entries = targets.map((i) => {
      const f = i.dto[i.kind] ?? i.dto;
      const show = i.inews?.manualFor || i.inews?.show || S.inewsShow || "";
      return { slug: f.slug, time: f.time ?? "", title: i.title ?? "", show };
    });

    try {
      const { results, day } = await invoke("compare_with_collab_doc", { entries });
      S.compareDay = day.today;
      if ((day.today_found || day.header_to_add) && !S.collabDocReady) {
        S.collabDocReady = true;
        if (S.collabWaitLogged) {
          logDecision(
            day.today_found
              ? `[等待文件] 已讀到今天 ${day.today} 的日期分隔線，開始寫入`
              : `[等待文件] 協作文件可讀且將自動補上 ${day.today} 日期分隔線，開始寫入`,
          );
        }
      }
      S.compareHoldsAutoWrite = !!day.hold_auto_write;
      S.dateHeaderOwed = day.header_to_add && S.dateHeaderWrittenFor !== day.today ? day.header_to_add : "";
      S.prelistWanted = !!day.prelist_wanted;
      S.bulkHoldSeconds = day.bulk_hold_seconds ?? 0;
      const matched = [];
      for (const [n, item] of targets.entries()) {
        const r = results[n];
        if (!r) continue;
        item.matchStatus = r.status;
        item.matchedLine = r.matched_line;
        item.crossDay = !!r.cross_day;
        item.prelisted = !!r.prelisted;
        item.alreadyInDoc = L.isAlreadyInDoc(r);
        item.docInShow = typeof r.same_show_in_doc === "boolean" ? r.same_show_in_doc : item.alreadyInDoc;
        item.docRefreshCount = Number(r.prior_refresh_count) || 0;
        item.included = L.decideInclusion(r, item.defaultIncluded, item.userIncluded);
        if (L.isOutputBucket(item.bucket) || item.included) matched.push(r);
      }
      reconcileConfirmedWrites(targets);
      L.holdDeleted(targets, S.writeSync.deletedSlugs, slugOf);
      noteOtherWritten(targets);
      L.noteOtherSynced(targets, S.writtenKeys, S.writeSync, otherWrittenLogged.slugs, slugOf);
      for (const item of targets) {
        if (item.inews?.compareAfterHold) item.inews.compareAfterHold = false;
      }
      const { toCut, keepRefresh, removed, alreadyIn } = L.summarizeMatches(matched);
      S.hasCompared = true;
      const autoUnticked = removed + alreadyIn;
      const crossDay = targets.filter((i) => i.crossDay).length;
      setBanner(
        "compareStatus",
        `比對完成（今天 ${day.today} 的段落）：待處理 ${toCut}・要重貼 ${keepRefresh}・已剔除 ${removed}・已在文件中 ${alreadyIn}` +
          (crossDay > 0 ? `（其中 ${crossDay} 則是前一天已上傳的重播）` : "") +
          (autoUnticked > 0 ? `（已剔除／已在文件中的 ${autoUnticked} 則已自動取消勾選，可手動改回）` : "") +
          (S.dateHeaderOwed ? `\n今天的日期分隔線還不存在，第一次寫入時會先補上「${S.dateHeaderOwed}」。` : "") +
          (day.warning ? `\n⚠ ${day.warning}` : ""),
        day.warning ? "warn" : "",
      );
      App.renderFunnel();
      App.render();
      if (!skipUnknownReview && !App.isObserveMode()) App.queueUnknownReviews();
    } catch (err) {
      if (L.isCollabCompareTimeout(err)) {
        const msg = String(err).replace(L.COLLAB_COMPARE_TIMEOUT, "").trim();
        setBanner("compareStatus", `⏳ ${msg}`, "warn");
      } else {
        setBanner("compareStatus", `⚠ 比對失敗：${err}`, "error");
      }
      if (!silent) throw err;
    }
  }

  function initCollab() {
    el("openCollabBtn").addEventListener("click", () => openCollab());
    el("collabRoomMenu").addEventListener("toggle", () => {
      if (!el("collabRoomMenu").open) return;
      el("collabRoomInput").value = S.inewsCfg.collab_room;
    });
    el("collabRoomTodayBtn").addEventListener("click", () => {
      el("collabRoomInput").value = L.suggestCollabRoom(S.inewsCfg.collab_room);
    });
    el("collabRoomDefaultBtn").addEventListener("click", async () => {
      el("collabRoomInput").value = "";
      await applyCollabRoomChange("", true);
    });
    el("collabRoomApplyBtn").addEventListener("click", async () => {
      await applyCollabRoomChange(el("collabRoomInput").value, true);
    });
    el("collabRoomInput").addEventListener("keydown", async (e) => {
      if (e.key === "Enter") {
        e.preventDefault();
        await applyCollabRoomChange(el("collabRoomInput").value, true);
      }
    });
    el("compareBtn").addEventListener("click", compareWithCollabDoc);
  }

  Object.assign(App, {
    renderCollabRoomUi,
    renderCollabRoomSwitchAlert,
    persistCollabRoom,
    syncCollabWindowIfChanged,
    retryPendingCollabRoomSwitch,
    exportCollabText,
    diagnoseCollab,
    openCollab,
    resetCollabCache,
    resetOtherWrittenLog,
    compareWithCollabDoc,
    initCollab,
  });
})(window);
