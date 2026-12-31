/**
 * iNEWS 自動刷新與自動寫入管線：單輪匯入合併、操作暫停偵測、時間校正、
 * 寫入進度存檔／接續、節次收尾／分隔線、自動寫入與狀態列計時。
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
    noteOnce,
    dateHeaderWritten,
    outputFieldsOf,
  } = App;

  const VANISH_ROUNDS = 3;
  const PAUSE_IDLE_MS = 30_000;
  const PAUSE_MAX_MS = 180_000;
  let lastMainActivityAt = 0;
  let pausedSince = 0;
  let lastHeldLog = "";

  const inewsStatus = (text, kind = "") => setBanner("inewsStatus", text, kind);

  const POST_WRITE_SYNC_DELAYS_MS = [5_000, 7_000];
  let postWriteSyncTimer = null;
  let postWriteSyncGen = 0;

  function clearPostWriteSyncTimer() {
    postWriteSyncGen += 1;
    clearTimeout(postWriteSyncTimer);
    postWriteSyncTimer = null;
  }

  function schedulePostWriteSyncCheck(step = 0, gen = null) {
    if (gen === null) {
      clearPostWriteSyncTimer();
      gen = postWriteSyncGen;
    } else if (gen !== postWriteSyncGen) {
      return;
    } else {
      clearTimeout(postWriteSyncTimer);
      postWriteSyncTimer = null;
    }
    const delay = POST_WRITE_SYNC_DELAYS_MS[step];
    if (delay == null) return;
    postWriteSyncTimer = setTimeout(() => {
      postWriteSyncTimer = null;
      probePostWriteSync(step, gen);
    }, delay);
  }

  async function probePostWriteSync(step, gen) {
    if (gen !== postWriteSyncGen || S.inewsBusy || isObserveMode() || !S.collabDocReady || L.isCollabRoomSwitchBlocked(S.collabRoomSwitch)) {
      return;
    }
    try {
      const r = await invoke("collab_idle_seconds");
      if (gen !== postWriteSyncGen) return;
      if (r?.syncedAt || r?.pushedAt) {
        S.guardSync = { syncedAt: r.syncedAt ?? 0, pushedAt: r.pushedAt ?? 0 };
      }
      const readyItems = L.hasReadySyncWindow(S.items, S.writeSync, S.guardSync);
      if (!readyItems.length) {
        schedulePostWriteSyncCheck(step + 1, gen);
        return;
      }
      const entries = readyItems.map((i) => {
        const f = i.dto[i.kind] ?? i.dto;
        const show = i.inews?.manualFor || i.inews?.show || S.inewsShow || "";
        return { slug: f.slug, time: f.time ?? "", title: i.title ?? "", show };
      });
      const { results } = await invoke("compare_with_collab_doc", { entries, quiet: true });
      if (gen !== postWriteSyncGen) return;
      const probeItems = readyItems.map((item, idx) => {
        const match = results?.[idx];
        return {
          inews: item.inews,
          matchStatus: match?.status ?? null,
          matchedLine: match?.matched_line ?? null,
        };
      });
      L.confirmSynced(probeItems, S.writeSync, S.guardSync);
      if (L.hasReadySyncWindow(S.items, S.writeSync, S.guardSync).length > 0) {
        schedulePostWriteSyncCheck(step + 1, gen);
      }
    } catch (err) {
      console.warn("寫入後同步確認失敗（下一輪正常比對再確認）", err);
    }
  }

  function currentRefreshMode() {
    return L.inewsRefreshMode({
      autoToggle: el("inewsAutoToggle").checked,
      observeOnly: Boolean(S.inewsCfg.observe_only),
      cutWatchRunning: Boolean(S.cutWatch?.running),
    });
  }

  function isObserveMode() {
    return currentRefreshMode() === "observe";
  }

  function isCutDrivenObserve() {
    return !el("inewsAutoToggle").checked && currentRefreshMode() === "observe";
  }

  function cutRefreshNote() {
    return L.cutRefreshNote({
      cutWatchRunning: Boolean(S.cutWatch?.running),
      mode: currentRefreshMode(),
      show: S.inewsShow,
      credError: S.cutObserveCredError,
      compareError: S.observeCompareError || (S.compareTimeoutStreak > 0 ? "協作視窗比對逾時" : ""),
      notReady: S.collabNotReadyMsg,
    });
  }

  async function syncInewsRefreshLoop(reason = "") {
    const mode = currentRefreshMode();
    const cutDriven = isCutDrivenObserve();
    if (mode === "off") {
      if (S.cutObserveActive || S.cutObserveCredError || S.observeCompareError || S.compareTimeoutStreak) {
        const wasActive = S.cutObserveActive;
        S.cutObserveActive = false;
        S.cutObserveCollabOpened = false;
        S.observeCompareError = "";
        S.cutObserveCredError = "";
        S.collabNotReadyMsg = "";
        S.compareTimeoutStreak = 0;
        clearTimeout(S.inewsTimer);
        S.inewsTimer = null;
        S.nextRoundAt = null;
        noteOnce("cut-observe-cred", "");
        noteOnce("observe-compare-err", "");
        noteOnce("collab-not-ready", "");
        if (wasActive) logDecision("[剪輯] 自動剪輯已停止，停止供剪輯用的 iNEWS 僅比對刷新");
      }
      renderStatusBar();
      App.renderCutWatch?.();
      return;
    }
    if (mode === "observe") {
      hideInewsConfirm();
      pausedSince = 0;
      if (cutDriven && !S.cutObserveActive) {
        if (S.syncLoopCredPending) {
          renderStatusBar();
          App.renderCutWatch?.();
          return;
        }
        S.syncLoopCredPending = true;
        let hasCreds = false;
        let credErr = "";
        try {
          const cred = await invoke("get_inews_credential_status");
          hasCreds = Boolean(cred.has_credentials);
          if (!hasCreds) credErr = "尚未設定 iNEWS 帳號密碼，剪輯無法收到新稿";
        } catch (err) {
          credErr = `讀取 iNEWS 帳號狀態失敗：${err}`;
        } finally {
          S.syncLoopCredPending = false;
        }
        if (!hasCreds) {
          S.cutObserveCredError = credErr;
          S.cutObserveActive = false;
          clearTimeout(S.inewsTimer);
          S.inewsTimer = null;
          S.nextRoundAt = null;
          noteOnce("cut-observe-cred", `[剪輯] 自動剪輯運作中，但${credErr}`);
          renderStatusBar();
          App.renderCutWatch?.();
          return;
        }
        if (!isCutDrivenObserve() || S.cutObserveActive) {
          renderStatusBar();
          App.renderCutWatch?.();
          return;
        }
        S.cutObserveCredError = "";
        noteOnce("cut-observe-cred", "");
        S.cutObserveActive = true;
        S.inewsSessionStart = true;
        S.writeSessionRestorePending = true;
        S.collabDocReady = false;
        S.collabWaitLogged = false;
        S.collabNotReadyMsg = "";
        S.compareTimeoutStreak = 0;
        noteOnce("collab-not-ready", "");
        if (!S.cutObserveCollabOpened) {
          S.cutObserveCollabOpened = true;
          App.openCollab(el("inewsStatus"));
        }
        logDecision(`[剪輯] ${reason || "自動剪輯運作中"}，自動維持 iNEWS 刷新與比對（僅比對、不寫入）`);
        inewsStatus(`自動剪輯運作中：每 ${S.inewsCfg.poll_seconds} 秒自動讀 iNEWS 並比對協作文件（僅比對、不寫入）。`);
        if (!S.inewsTimer && !S.inewsBusy) scheduleInewsRound(0);
      } else if (!cutDriven) {
        S.cutObserveActive = false;
        S.cutObserveCredError = "";
        noteOnce("cut-observe-cred", "");
        if (!S.inewsTimer && !S.inewsBusy) scheduleInewsRound(0);
      }
    } else {
      S.cutObserveActive = false;
      S.cutObserveCollabOpened = false;
      S.observeCompareError = "";
      S.cutObserveCredError = "";
      noteOnce("cut-observe-cred", "");
      noteOnce("observe-compare-err", "");
    }
    renderStatusBar();
    App.renderCutWatch?.();
  }

  async function restoreWriteSessionOnce(meta) {
    if (!S.writeSessionRestorePending) return;
    S.writeSessionRestorePending = false;
    if (S.lastWrittenShow || S.closedShows.size) return;
    let saved = null;
    try {
      const raw = await invoke("load_write_session");
      saved = raw ? JSON.parse(raw) : null;
    } catch (err) {
      console.warn("寫入進度讀取失敗", err);
      logDecision(`[錯誤] 寫入進度讀取失敗：${err}`);
      return;
    }
    const r = L.restoreWriteSession(saved, meta);
    if (!r) return;
    S.lastWrittenShow = r.lastShow;
    for (const s of r.closed) S.closedShows.add(s);
    for (const [show, text] of r.programs) S.programDividers.set(show, text);
    for (const p of r.prints) S.writtenPrints.add(p);
    for (const s of r.deleted) S.writeSync.deletedSlugs.add(s);
    logDecision(
      `[接續寫入] 上一則寫到 ${r.lastShow || "（無）"}｜已收尾 ${r.closed.join("、") || "（無）"}` +
        (r.programs.length ? `｜節目分隔線 ${r.programs.map(([s, t]) => `${s}→${t}`).join("、")}` : "") +
        `｜寫過 ${r.prints.length} 則` +
        (r.deleted.length ? `｜被刪除不重寫 ${r.deleted.join("、")}` : ""),
    );
  }

  function saveWriteSession() {
    if (!S.writeSessionDay) return;
    const json = JSON.stringify(
      L.writeSessionSnapshot(
        S.writeSessionDay,
        S.lastWrittenShow,
        S.closedShows,
        S.programDividers,
        S.writtenPrints,
        S.writeSync.deletedSlugs,
      ),
    );
    if (json === S.lastSavedWriteSession) return;
    S.lastSavedWriteSession = json;
    invoke("save_write_session", { json })
      .then(() => noteOnce("save-session", ""))
      .catch((err) => {
        console.warn("寫入進度存檔失敗", err);
        S.lastSavedWriteSession = "";
        noteOnce("save-session", `[錯誤] 寫入進度存檔失敗，重開 App 後可能接不回去：${err}`);
      });
  }

  function renderStatusBar() {
    const mode = currentRefreshMode();
    const cutDriven = isCutDrivenObserve();
    const v = L.statusBarView({
      now: new Date(),
      auto: el("inewsAutoToggle").checked,
      observe: mode === "observe",
      cutObserve: cutDriven,
      observeError: cutDriven ? S.cutObserveCredError : "",
      compareTimeoutStreak: S.compareTimeoutStreak,
      show: S.inewsShow,
      nextRoundAt: S.nextRoundAt,
      lastWrite: S.lastWriteShown,
    });
    const isTimeoutWarn = S.compareTimeoutStreak > 0 && mode !== "off";
    el("sbTally").textContent = v.tally;
    el("sbTally").classList.toggle("live", v.live && !isTimeoutWarn);
    el("sbTally").classList.toggle("warn", isTimeoutWarn);
    el("sbClock").textContent = v.clock;
    el("sbNext").textContent = v.next;
    el("sbLastWrite").textContent = v.lastWrite;
    el("sbLastWriteWrap")?.classList.toggle("hidden", v.hideLastWrite);
  }

  function noteWriteForStatusBar(count) {
    if (count > 0) S.lastWriteShown = { at: Date.now(), count };
    renderStatusBar();
  }

  function rememberInewsVersions(summary) {
    for (const s of summary.inews?.stories ?? []) S.inewsVersions.set(s.key, s.version);
    S.inewsShow = summary.inews?.show ?? "";
  }

  async function importInewsOnce() {
    if (S.inewsBusy) return;
    S.inewsBusy = true;
    el("importInewsBtn").disabled = true;
    inewsStatus("讀取 iNEWS 中…");
    try {
      const summary = await invoke("import_inews");
      App.loadSummary(summary);
      inewsStatus(L.describeInewsRound(summary.inews), summary.inews.warnings?.length ? "warn" : "");
      await App.runAutoPipeline();
    } catch (err) {
      inewsStatus(`⚠ 從 iNEWS 匯入失敗：${err}`, "error");
    } finally {
      S.inewsBusy = false;
      el("importInewsBtn").disabled = false;
    }
  }

  async function inewsRound() {
    if (S.inewsBusy) return;
    S.inewsBusy = true;
    S.inewsRoundActive = true;
    try {
      let summary;
      try {
        summary = await invoke("import_inews", { auto: true, sessionStart: S.inewsSessionStart });
        S.inewsSessionStart = false;
      } catch (err) {
        inewsStatus(`⚠ 讀取 iNEWS 失敗（下一輪會自動重試）：${err}`, "error");
        return;
      }
      const meta = summary.inews;
      S.inewsLastMeta = meta;
      await restoreWriteSessionOnce(meta);
      // 換了播出日：清掉昨天記憶體裡的寫入／收尾／同步／比對狀態，以免隔天誤判或卡住。
      if (meta.day && S.writeSessionDay && meta.day !== S.writeSessionDay) {
        S.writtenPrints.clear();
        S.writtenKeys.clear();
        S.writtenSlugs.clear();
        S.writtenStories.clear();
        S.writtenRefreshCounts.clear();
        S.vanishStreaks.clear();
        App.clearUnknownSeen?.();
        S.writeSync.writtenAt.clear();
        S.writeSync.synced.clear();
        S.writeSync.deleted.clear();
        S.writeSync.deletedSlugs.clear();
        S.writeSync.otherKeys.clear();
        clearPostWriteSyncTimer();
        S.lastWrittenShow = "";
        S.closedShows.clear();
        S.programDividers.clear();
        S.collabDocReady = false;
        S.collabNotReadyMsg = "";
        S.compareTimeoutStreak = 0;
        pausedSince = 0;
        noteOnce("collab-not-ready", "");
        noteOnce("sync-unpushed", "");
        App.resetOtherWrittenLog();
        S.unconfirmedWrites = [];
        S.refreshArmed.clear();
        S.items = [];
        S.inewsVersions.clear();
      }
      const wasPrevClosed = S.lastWrittenShow ? S.closedShows.has(S.lastWrittenShow) : false;
      L.noteInewsRound(S.closedShows, S.programDividers, meta);
      if (
        S.lastWrittenShow &&
        !wasPrevClosed &&
        S.closedShows.has(S.lastWrittenShow) &&
        meta.closed_show !== S.lastWrittenShow &&
        meta.previous_sweep_pending === false
      ) {
        logDecision(
          `[寫入進度] 後端已不再補掃上一節 ${S.lastWrittenShow}（目前 ${meta.show}），視為已收尾以繼續寫入`,
        );
      }
      const nextLastShow = L.reconcileLastShow(S.lastWrittenShow, S.closedShows, meta);
      if (S.lastWrittenShow && !nextLastShow) {
        const expiredShow = S.lastWrittenShow;
        logDecision(
          `[寫入進度] 上一則寫到的 ${expiredShow} 節已跨過（目前 ${meta.show}，上一節 ${meta.previous_show || "（無）"}），不再等待它補掃收尾`,
        );
        S.closedShows.add(expiredShow);
        S.programDividers.delete(expiredShow);
        S.lastWrittenShow = "";
      }
      S.lastWrittenShow = L.resumeShowForProgram(S.lastWrittenShow, meta);
      // before 位置時分隔線需跟第一則一起寫，不能因接續節次而跳過。
      if (meta.resumed_show && !S.lastWrittenShow && S.inewsCfg.divider_position !== "before") {
        S.lastWrittenShow = meta.resumed_show;
      }
      S.writeSessionDay = meta.day ?? S.writeSessionDay;
      saveWriteSession();
      const { added, changed } = L.diffInewsVersions(S.inewsVersions, meta.stories);
      const hadCards = S.items.some((i) => i.inews);
      const before = S.items;
      const observe = isObserveMode();
      S.items = L.sortByTime(
        L.dropBeforeWriteStartShows(
          L.keepManualCards(
            L.mergeInewsItems(hadCards ? S.items : [], L.inewsItemsFromSummary(summary), S.writtenKeys, {
              carryPending: !observe,
              carryUnreviewed: S.inewsCfg.unknown_review !== false,
            }),
            before,
            meta.show,
          ),
          S.inewsCfg,
          meta.show,
        ),
      );
      rememberInewsVersions(summary);
      if (added.length || changed.length || !hadCards) S.hasCompared = false;
      App.updateStatsFromItems();
      App.renderFunnel();
      App.render();
      if (!observe) App.queueUnknownReviews();
      inewsStatus(
        L.describeInewsRound(meta) +
          (added.length || changed.length ? `\n本輪新增 ${added.length} 則、內容變動 ${changed.length} 則。` : "") +
          (observe ? "\n👁 僅刷新比對模式（不寫入、不校正時間、不產生關鍵字）。" : ""),
        meta.warnings?.length ? "warn" : "",
      );

      if (observe) {
        pausedSince = 0;
      } else if (await operatingPause()) {
        el("inewsStatus").textContent += `\n⏸ 操作中，暫停自動比對與寫入（停止操作 ${PAUSE_IDLE_MS / 1000} 秒後恢復，最長暫停 ${PAUSE_MAX_MS / 60000} 分鐘）。`;
        return;
      }

      if (L.isCollabRoomSwitchBlocked(S.collabRoomSwitch)) {
        const switched = await App.retryPendingCollabRoomSwitch();
        if (!switched) {
          hideInewsConfirm();
        }
        App.renderCutWatch?.();
        return;
      }

      if (!isObserveMode() && S.inewsCfg.correct_time !== false && S.collabDocReady && S.compareTimeoutStreak === 0) {
        await correctCollabTimes(meta.time_rows ?? []);
      }

      if (meta.recheck) S.misfires = L.findMisfires(S.writtenStories, meta.recheck);
      if (S.misfires.length) {
        el("inewsStatus").textContent +=
          `\n⚠ 疑似誤寫 ${S.misfires.length} 則（寫進文件後，rundown 已經不是已播出；工具不會刪，請人工確認）：` +
          S.misfires.map((m) => `${m.slug}（${m.show}）`).join("、");
      }

      const pending = S.items.some((i) => L.isPendingWrite(i, S.writtenKeys) && !i.inews?.hold);
      const holdReleased = S.items.some((i) => Boolean(i.inews?.compareAfterHold));
      const hasComparableItems = S.items.some((i) => L.canOutputBucket(i.bucket));
      if (
        L.shouldCompareInRound({
          mode: currentRefreshMode(),
          addedCount: added.length,
          changedCount: changed.length,
          pending,
          closedShow: Boolean(meta.closed_show),
          dividerOwed: dividerOwed(),
          collabDocReady: S.collabDocReady,
          vanishCount: S.vanishStreaks.size,
          unconfirmedCount: S.unconfirmedWrites.length,
          hasComparableItems,
          compareTimeoutStreak: S.compareTimeoutStreak,
          holdReleased,
        })
      ) {
        await runInewsPipeline();
      }
      App.renderCutWatch?.();
    } finally {
      S.inewsRoundActive = false;
      S.inewsBusy = false;
      if (S.renderDeferred && !App.isTypingInList()) App.render();
    }
  }

  async function operatingPause() {
    const now = Date.now();
    let busy = S.reviewing !== null || now - lastMainActivityAt < PAUSE_IDLE_MS;
    try {
      const roomGen = S.collabRoomGen;
      const r = await invoke("collab_idle_seconds");
      if (r?.syncedAt || r?.pushedAt) S.guardSync = { syncedAt: r.syncedAt ?? 0, pushedAt: r.pushedAt ?? 0 };
      if (S.collabRoomGen === roomGen) {
        const wasBlocked = L.isCollabRoomSwitchBlocked(S.collabRoomSwitch);
        const resolved = L.resolveObservedCollabRoom(S.inewsCfg.collab_room, r?.room, S.collabRoomSwitch);
        S.collabRoomSwitch = resolved.nextState;
        if (wasBlocked && !L.isCollabRoomSwitchBlocked(S.collabRoomSwitch)) {
          S.collabDocReady = false;
          S.hasCompared = false;
          App.renderCollabRoomSwitchAlert?.();
          noteOnce("collab-room-switch-blocked", "");
          logDecision(`[協作] 偵測到協作視窗已在目標房間「${r.room}」，恢復比對、寫入與時間校正`);
        }
        if (resolved.syncTo !== null) {
          try {
            await App.persistCollabRoom(
              resolved.syncTo,
              `[協作] 偵測到協作視窗已跟隨搬家至「${r.room}」，已同步更新房間設定`,
              { expectedGen: roomGen },
            );
          } catch (syncErr) {
            logDecision(`[協作] 同步更新房間設定失敗：${syncErr}`);
          }
        }
      }
      if (!busy) busy = r?.idle != null && r.idle * 1000 < PAUSE_IDLE_MS;
    } catch (err) {
      console.warn("問不到協作視窗的操作狀態", err);
    }
    if (!busy) {
      if (pausedSince) logDecision("[恢復] 使用者停止操作，恢復自動比對與寫入");
      pausedSince = 0;
      return false;
    }
    if (!pausedSince) {
      pausedSince = now;
      logDecision("[暫停] 使用者操作中，暫停自動比對與寫入");
      return true;
    }
    if (now - pausedSince >= PAUSE_MAX_MS) {
      logDecision(`[恢復] 已暫停 ${PAUSE_MAX_MS / 60000} 分鐘，強制跑一輪`);
      pausedSince = 0;
      return false;
    }
    return true;
  }

  async function correctCollabTimes(rows) {
    if (L.isCollabRoomSwitchBlocked(S.collabRoomSwitch)) {
      App.renderCollabRoomSwitchAlert?.();
      noteOnce("collab-room-switch-blocked", `[協作] ${L.collabRoomSwitchBlockedMessage(S.collabRoomSwitch)}`);
      return;
    }
    const node = el("inewsStatus");
    try {
      const r = await invoke("correct_collab_times", { rows });
      const lines = [];
      if (r.corrected.length) lines.push(`✏ 時間校正 ${r.corrected.length} 則：${r.corrected.join("、")}`);
      if (r.failed.length) lines.push(`⚠ 時間校正 ${r.failed.length} 則內容不符，下一輪重新判斷：${r.failed.join("、")}`);
      if (r.waiting) lines.push(`⏳ ${r.waiting} 則時間有變，等下一輪確認後再改`);
      if (r.held_seconds) lines.push(`⏸ 協作文件剛有大量變動，時間校正等 ${r.held_seconds} 秒後再做`);
      if (lines.length) node.textContent += `\n${lines.join("\n")}`;
    } catch (err) {
      node.textContent += `\n⚠ 時間校正失敗（下一輪會再試）：${err}`;
    }
  }

  function checkUnpushedWrites() {
    const unpushed = L.unpushedWriteSlugs(S.items, S.writeSync, S.guardSync, Date.now(), 90_000, slugOf);
    const warn = L.unpushedWriteWarning(unpushed, 90_000);
    noteOnce("sync-unpushed", warn);
    return warn;
  }

  function stopInewsAuto(message) {
    el("inewsAutoToggle").checked = false;
    S.cutObserveActive = false;
    S.collabNotReadyMsg = "";
    S.compareTimeoutStreak = 0;
    pausedSince = 0;
    noteOnce("collab-not-ready", "");
    noteOnce("sync-unpushed", "");
    clearTimeout(S.inewsTimer);
    S.inewsTimer = null;
    S.nextRoundAt = null;
    clearPostWriteSyncTimer();
    if (message) {
      inewsStatus(message, "error");
      logDecision(`[停止] 自動刷新已停止：${String(message).replace(/^⚠\s*/, "").replace(/\n+/g, " ")}`);
    }
    renderStatusBar();
    App.renderCutWatch?.();
  }

  async function runInewsPipeline() {
    const observe = isObserveMode();
    try {
      await App.compareWithCollabDoc({ silent: false, skipUnknownReview: observe, keepBanner: true });
      const res = L.resolveCompareOutcome(S.compareTimeoutStreak, { ok: true, observe });
      S.compareTimeoutStreak = res.streak;
      if (res.logLine) logDecision(res.logLine);
      if (S.collabNotReadyMsg) {
        S.collabNotReadyMsg = "";
        noteOnce("collab-not-ready", "");
        logDecision("[等待文件] 協作視窗已就緒，恢復比對");
        App.renderCutWatch?.();
      }
      if (S.observeCompareError) {
        S.observeCompareError = "";
        noteOnce("observe-compare-err", "");
        App.renderCutWatch?.();
      }
      renderStatusBar();
    } catch (err) {
      const res = L.resolveCompareOutcome(S.compareTimeoutStreak, { ok: false, error: err, observe });
      S.compareTimeoutStreak = res.streak;
      if (res.logLine) logDecision(res.logLine);
      if (res.action === "retry_timeout") {
        S.collabNotReadyMsg = "";
        noteOnce("collab-not-ready", "");
        inewsStatus(res.bannerText, res.bannerKind);
        renderStatusBar();
        App.renderCutWatch?.();
        return;
      }
      if (res.action === "wait_not_ready") {
        const msg = String(err).replace(L.COLLAB_NOT_READY, "").trim();
        const longWait = msg.includes("請在協作視窗按 F5");
        S.collabNotReadyMsg = msg;
        inewsStatus(`${longWait ? "⚠" : "⏳"} ${msg}`, longWait ? "error" : "warn");
        noteOnce("collab-not-ready", L.notReadyLogLine(err));
        App.renderCutWatch?.();
        return;
      }
      if (res.action === "retry_observe") {
        S.collabNotReadyMsg = "";
        noteOnce("collab-not-ready", "");
        S.observeCompareError = String(err);
        inewsStatus(
          `⚠ 僅比對模式無法比對協作文件（下一輪會自動重試，請確認協作工具視窗已開啟並登入）：${err}`,
          "error",
        );
        noteOnce("observe-compare-err", `[僅比對] 無法比對協作文件（下一輪重試）：${err}`);
        renderStatusBar();
        App.renderCutWatch?.();
        return;
      }
      S.collabNotReadyMsg = "";
      noteOnce("collab-not-ready", "");
      stopInewsAuto(`⚠ 無法比對協作文件，自動刷新已停止：${err}\n請先「開啟協作工具」並登入，再重新打開「自動刷新」。`);
      return;
    }

    if (observe || isObserveMode()) {
      hideInewsConfirm();
      return;
    }

    if (S.collabDocReady && S.bulkHoldSeconds === 0) {
      L.confirmSynced(S.items, S.writeSync, S.guardSync);
      const syncWarn = checkUnpushedWrites();
      if (syncWarn) {
        el("inewsStatus").textContent += `\n⚠ ${syncWarn.replace(/^\[同步警告\]\s*/, "")}`;
      }
      const v = L.vanishedWrites(S.items, S.writtenKeys, S.vanishStreaks, VANISH_ROUNDS, { ...S.writeSync, slugOf });
      S.vanishStreaks = v.streaks;
      for (const key of v.deleted) {
        const item = S.items.find((i) => L.writtenKey(i) === key);
        S.writeSync.deleted.add(key);
        if (item) {
          S.writeSync.deletedSlugs.add(slugOf(item));
          item.deletedFromDoc = true;
          item.included = false;
        }
        logDecision(
          `[被刪除] ${item ? slugOf(item) : key}：` +
            (S.writeSync.otherKeys.has(key) ? "別台已寫入協作文件" : "工具寫過、也已經同步到協作工具") +
            `，之後從文件消失 ${VANISH_ROUNDS} 次比對，` +
            `當作有人刪除，不重寫（要補寫請勾選後手動寫入，或在文件那一行加「抓新」）`,
        );
      }
      if (v.deleted.length) saveWriteSession();
      for (const key of v.release) {
        const item = S.items.find((i) => L.writtenKey(i) === key);
        L.releaseForRewrite(key, item, {
          writtenKeys: S.writtenKeys,
          writtenSlugs: S.writtenSlugs,
          writtenPrints: S.writtenPrints,
        }, slugOf);
        logDecision(`[重寫] ${item ? slugOf(item) : key}：工具寫過，但文件今天的段落連續 ${VANISH_ROUNDS} 次比對都找不到，重新寫入`);
      }
    }

    const adopted = L.adoptWrittenPrints(S.items, S.writtenKeys, S.writtenPrints);
    if (adopted.length) {
      logDecision(`[略過] ${adopted.length} 則內容跟今天寫過的一樣（iNEWS 換了 key），不再寫：${adopted.map(slugOf).join("、")}`);
    }

    const targets = App.keywordTargets();
    if (targets.length > 0) {
      if (!S.hasApiKey) {
        inewsStatus("⚠ 尚未設定 Gemini API key，自動流程無法產生關鍵字，稿件不會自動寫入。", "error");
      } else if (Date.now() >= S.keywordCooldownUntil) {
        const { batch, remaining } = L.splitKeywordRun(targets, S.keywordMaxPerRun);
        const rateLimited = await App.generateKeywordsFor(batch);
        if (remaining > 0 || rateLimited) S.keywordCooldownUntil = Date.now() + App.COOLDOWN_MS;
      }
    }

    if (isObserveMode()) {
      hideInewsConfirm();
      return;
    }
    if (!S.collabDocReady) {
      hideInewsConfirm();
      inewsStatus(
        `⏳ 協作文件還沒讀到今天（${S.compareDay}）的日期分隔線，先不寫入：協作工具可能還在載入或同步。` +
          "如果文件裡真的還沒有今天的日期分隔線，請手動加上。",
        "warn",
      );
      if (!S.collabWaitLogged) {
        S.collabWaitLogged = true;
        logDecision(`[等待文件] 協作文件還沒讀到今天 ${S.compareDay} 的日期分隔線，暫停寫入與時間校正`);
      }
      return;
    }
    if (S.bulkHoldSeconds > 0) {
      hideInewsConfirm();
      inewsStatus(`⏸ 協作文件剛有大量變動（有人整段貼上或刪除），等 ${S.bulkHoldSeconds} 秒文件穩定再寫入。`, "warn");
      return;
    }
    if (App.beforeWriteStart()) {
      hideInewsConfirm();
      inewsStatus(`⏳ 每天 ${S.inewsCfg.write_start} 才開始寫入協作文件；在那之前照常讀 iNEWS、比對、產生關鍵字。`, "warn");
      noteOnce("before-start", `[等待寫入] 還沒到每天開始寫入的時間 ${S.inewsCfg.write_start}，先不寫`);
      return;
    }
    noteOnce("before-start", "");
    const ready = L.autoWriteCandidates(S.items, S.writtenKeys, S.noUploadLabel).filter((i) => !App.beforeWriteStartShow(i));
    const plan = inewsWriteText(ready);
    logHeld(plan.held, ready, plan.written.length === 0 && !plan.text.trim());
    if (plan.written.length === 0 && !plan.text.trim()) {
      hideInewsConfirm();
      if (plan.held.length) showHeldNotice(plan.held);
      return;
    }
    if (S.inewsCfg.auto_write && !S.compareHoldsAutoWrite) {
      noteOnce("confirm", "");
      await writeInewsItems(ready);
    } else {
      noteOnce(
        "confirm",
        `[等待確認] ${plan.written.length} 則等人按確認才寫：` +
          (!S.inewsCfg.auto_write ? "設定裡的「自動寫入」沒開" : "協作文件找不到前一天的段落，跨天比對做不了，改成等人確認"),
      );
      showInewsConfirm(plan);
    }
  }

  function pendingShowsOutside(ready) {
    return L.pendingShows(S.items, ready, S.writtenKeys, S.writtenSlugs, slugOf);
  }

  function inewsWriteText(ready) {
    return L.composeInewsWrite(
      ready,
      { lastShow: S.lastWrittenShow, closed: S.closedShows, pending: pendingShowsOutside(ready), programs: S.programDividers },
      { format: S.inewsCfg.divider_format, position: S.inewsCfg.divider_position },
      (group) => L.buildOutputText(group.map(outputFieldsOf), S.entryBlankLines),
    );
  }

  function dividerOwed() {
    return L.isDividerOwed(
      S.items,
      S.writtenKeys,
      { lastShow: S.lastWrittenShow, closed: S.closedShows, programs: S.programDividers },
      { format: S.inewsCfg.divider_format, position: S.inewsCfg.divider_position },
      (group) => L.buildOutputText(group.map(outputFieldsOf), S.entryBlankLines),
    );
  }

  function heldText(held) {
    return L.heldText(held, S.lastWrittenShow, S.inewsCfg.sweep_delay_minutes);
  }

  function writeLogNote(written, dividers) {
    return L.writeLogNote(written, dividers, S.dateHeaderOwed, slugOf, (i) => outputFieldsOf(i).time);
  }

  function keywordCooldownSeconds() {
    return Math.max(0, Math.ceil((S.keywordCooldownUntil - Date.now()) / 1000));
  }

  function heldReason(held, ready) {
    return L.heldReasonLine(held, ready, S.items, S.writtenKeys, {
      lastShow: S.lastWrittenShow,
      closed: S.closedShows,
      hasApiKey: S.hasApiKey,
      cooldownSeconds: keywordCooldownSeconds(),
    });
  }

  function stuckLine(ready) {
    return L.stuckLine(S.items, ready, S.writtenKeys, {
      hasApiKey: S.hasApiKey,
      cooldownSeconds: keywordCooldownSeconds(),
      skip: App.beforeWriteStartShow,
    });
  }

  function logHeld(held, ready, nothingWritten = false) {
    const line = held.length ? heldReason(held, ready) : nothingWritten ? stuckLine(ready) : "";
    if (!line) {
      lastHeldLog = "";
      return;
    }
    if (line !== lastHeldLog) {
      lastHeldLog = line;
      logDecision(line);
    }
  }

  function showHeldNotice(held) {
    setBanner("compareStatus", `⏸ ${heldText(held)}`);
  }

  function showInewsConfirm(plan) {
    const slugs = plan.written.map(slugOf);
    el("inewsConfirmText").textContent =
      (slugs.length
        ? `${slugs.length} 則已產生關鍵字，等待寫入協作文件：` + slugs.slice(0, 8).join("、") + (slugs.length > 8 ? ` 等 ${slugs.length} 則` : "")
        : `等待寫入節次分隔線 ${plan.dividers.join("、")}`) +
      (plan.dividers.length && slugs.length ? `（含分隔線 ${plan.dividers.join("、")}）` : "") +
      (plan.held.length ? `\n${heldText(plan.held)}` : "");
    el("inewsConfirm").classList.remove("hidden");
  }

  function hideInewsConfirm() {
    el("inewsConfirm").classList.add("hidden");
  }

  async function writeInewsItems(ready) {
    if (L.isCollabRoomSwitchBlocked(S.collabRoomSwitch)) {
      App.renderCollabRoomSwitchAlert?.();
      noteOnce("collab-room-switch-blocked", `[協作] ${L.collabRoomSwitchBlockedMessage(S.collabRoomSwitch)}`);
      hideInewsConfirm();
      return;
    }
    const fresh = L.freshForWrite(ready, S.writtenKeys, S.writtenSlugs, slugOf);
    noteOnce("slug-guard", L.slugGuardReport(ready, fresh, S.writtenPrints, slugOf));
    const { text, pieces, lastShow, written, held, dividers } = inewsWriteText(fresh);
    if (!text.trim()) {
      noteOnce("fresh-empty", L.freshEmptyLine(ready, fresh, held, S.lastWrittenShow, slugOf));
      if (held.length) showHeldNotice(held);
      return;
    }
    noteOnce("fresh-empty", "");
    setBanner("compareStatus", written.length ? `寫入 ${written.length} 則到協作文件中…` : "寫入節次分隔線中…");
    try {
      // 寫入前重讀文件再逐則濾掉別台剛寫入的稿，將競態窗口縮到最小。
      const prelist = await App.prelistForWrite(written);
      const writeAt = Date.now();
      const { parts, eventMetas, items: partItems } = L.writePartsWithMeta(
        pieces,
        slugOf,
        (list) => L.buildOutputText(list.map(outputFieldsOf), S.entryBlankLines),
        (i) => ({
          show: i.inews?.show ?? "",
          aired: L.normalizeAiredTime(outputFieldsOf(i).time),
          refresh: L.isRefreshItem(i),
        }),
      );
      const res = await invoke("append_to_collab_doc_checked", {
        parts,
        header: S.dateHeaderOwed || null,
        prelist,
        logNote: writeLogNote(written, dividers),
        eventMetas,
        manual: false,
      });
      const droppedSlugs = res.dropped_slugs ?? [];
      if (res.timed_out) {
        const droppedSet = new Set(droppedSlugs);
        for (const i of partItems) {
          if (!i) continue;
          if (droppedSet.has(slugOf(i))) {
            i.included = false;
            i.defaultIncluded = false;
            delete i.userIncluded;
            i.alreadyInDoc = true;
          } else {
            S.unconfirmedWrites.push({
              slug: slugOf(i),
              show: i.inews?.show ?? "",
              aired: L.normalizeAiredTime(outputFieldsOf(i).time),
              manual: false,
              refresh: L.isRefreshItem(i),
              key: L.writtenKey(i),
              hasMarker: Boolean(outputFieldsOf(i).slug_marker || i.prelisted),
              pendingLastShow: lastShow,
              writeAt,
            });
          }
        }
        if (droppedSlugs.length) {
          inewsStatus(`寫入前重新比對，已略過文件裡已有的 ${droppedSlugs.length} 則：${droppedSlugs.join("、")}`, "warn");
        }
        hideInewsConfirm();
        setBanner(
          "compareStatus",
          "⏳ 寫入腳本已送出，但 10 秒內沒收到協作視窗的回覆，稿子可能已經寫進文件。下一輪會重新讀文件確認，不會重複寫。",
          "warn",
        );
        App.renderFunnel();
        App.render();
        return;
      }
      const wrote = Boolean(res.message);
      const msg = res.message ?? "整批都已經在文件裡了，這次沒有寫入。";
      if (droppedSlugs.length) {
        inewsStatus(`寫入前重新比對，已略過文件裡已有的 ${droppedSlugs.length} 則：${droppedSlugs.join("、")}`, "warn");
      }
      if (wrote) dateHeaderWritten();
      S.prelistDoneFor = L.prelistDoneAfterWrite(S.prelistDoneFor, S.prelistAttemptFor, wrote);
      const actualWritten = L.recordAutoWrite(written, {
        writtenKeys: S.writtenKeys,
        writtenSlugs: S.writtenSlugs,
        writtenStories: S.writtenStories,
        writtenPrints: S.writtenPrints,
        writtenRefreshCounts: S.writtenRefreshCounts,
      }, slugOf, droppedSlugs);
      for (const i of actualWritten) {
        const s = slugOf(i);
        S.refreshArmed.delete(i.inews?.show ? `${i.inews.show}|${s}` : s);
      }
      L.noteWriteTimes(actualWritten, writeAt, S.writeSync, slugOf);
      S.lastWrittenShow = lastShow;
      saveWriteSession();
      if (wrote && actualWritten.length > 0) schedulePostWriteSyncCheck(0);
      if (wrote) noteWriteForStatusBar(actualWritten.length);
      hideInewsConfirm();
      let statusText;
      if (!wrote) {
        statusText = written.length
          ? `⏭ 文件裡已有這 ${written.length} 則，未重複寫入：${msg}`
          : `⏭ 節次分隔線已在文件裡，未重複寫入：${msg}`;
      } else if (actualWritten.length > 0) {
        statusText = `✅ 自動寫入 ${actualWritten.length} 則：${msg}`;
      } else {
        statusText = `✅ 已寫入節次分隔線：${msg}`;
      }
      setBanner(
        "compareStatus",
        statusText + (held.length ? `\n⏸ ${heldText(held)}` : ""),
      );
      App.renderFunnel();
      App.render();
    } catch (err) {
      const res = L.resolveWriteError(S.compareTimeoutStreak, err);
      S.compareTimeoutStreak = res.streak;
      if (res.logLine) logDecision(res.logLine);
      if (res.action === "retry_timeout") {
        setBanner("compareStatus", res.compareBanner, "warn");
        inewsStatus(res.bannerText, res.bannerKind);
        renderStatusBar();
        App.renderCutWatch?.();
        return;
      }
      if (res.action === "wait_not_ready") {
        S.collabNotReadyMsg = String(err).replace(L.COLLAB_NOT_READY, "").trim() || "協作文件尚未就緒";
        noteOnce("collab-not-ready", L.notReadyLogLine(err));
        setBanner("compareStatus", res.compareBanner);
        App.renderCutWatch?.();
        return;
      }
      stopInewsAuto(`⚠ 寫入協作文件失敗，自動刷新已停止：${err}\n請確認協作工具視窗已開啟並登入。`);
    }
  }

  async function confirmInewsWrite() {
    const btn = el("inewsConfirmBtn");
    btn.disabled = true;
    try {
      const ready = L.autoWriteCandidates(S.items, S.writtenKeys, S.noUploadLabel).filter((i) => !App.beforeWriteStartShow(i));
      if (ready.length === 0 && !dividerOwed()) {
        hideInewsConfirm();
        return;
      }
      await writeInewsItems(ready);
    } finally {
      btn.disabled = false;
    }
  }

  function scheduleInewsRound(delayMs) {
    clearTimeout(S.inewsTimer);
    S.nextRoundAt = null;
    const mode = currentRefreshMode();
    if (mode === "off" || (isCutDrivenObserve() && !S.cutObserveActive)) {
      renderStatusBar();
      return;
    }
    S.nextRoundAt = Date.now() + delayMs;
    const dueAt = S.nextRoundAt;
    renderStatusBar();
    S.inewsTimer = setTimeout(async () => {
      S.nextRoundAt = null;
      const late = L.roundLateNote(dueAt, Date.now());
      if (late) logDecision(late);
      try {
        await inewsRound();
        noteOnce("round-error", "");
      } catch (err) {
        console.error(err);
        inewsStatus(`⚠ 自動刷新這一輪出錯（下一輪會再試）：${err}`, "error");
        noteOnce("round-error", `[錯誤] 自動刷新這一輪出錯（下一輪會再試）：${String(err?.stack ?? err).split("\n").slice(0, 3).join(" ← ")}`);
      }
      const secs = Math.max(3, Number(S.inewsCfg.poll_seconds) || 10);
      scheduleInewsRound(secs * 1000);
    }, delayMs);
  }

  async function toggleInewsAuto() {
    if (!el("inewsAutoToggle").checked) {
      if (S.cutWatch?.running) {
        await syncInewsRefreshLoop("自動刷新已關閉，但自動剪輯仍在運作");
        if (S.cutObserveActive) {
          inewsStatus("自動刷新已關閉；因自動剪輯運作中，已切換為「僅刷新比對（不寫入）」繼續供剪輯使用。");
        } else if (S.cutObserveCredError) {
          inewsStatus(`⚠ ${S.cutObserveCredError}`, "error");
        }
        return;
      }
      stopInewsAuto();
      inewsStatus("自動刷新已關閉。");
      return;
    }
    try {
      const cred = await invoke("get_inews_credential_status");
      if (!cred.has_credentials) {
        stopInewsAuto("⚠ 尚未設定 iNEWS 帳號密碼，請到「⚙ 設定 → iNEWS」輸入並按「測試連線」。");
        return;
      }
    } catch (err) {
      stopInewsAuto(`⚠ ${err}`);
      return;
    }
    S.cutObserveActive = false;
    S.cutObserveCollabOpened = false;
    S.cutObserveCredError = "";
    S.observeCompareError = "";
    pausedSince = 0;
    noteOnce("cut-observe-cred", "");
    noteOnce("observe-compare-err", "");
    noteOnce("collab-not-ready", "");
    noteOnce("sync-unpushed", "");
    hideInewsConfirm();
    S.inewsSessionStart = true;
    S.writeSessionRestorePending = true;
    S.collabDocReady = false;
    S.collabWaitLogged = false;
    S.collabNotReadyMsg = "";
    S.compareTimeoutStreak = 0;
    inewsStatus(
      `自動刷新已開啟，每 ${S.inewsCfg.poll_seconds} 秒讀一次 iNEWS。` +
        (S.inewsCfg.observe_only
          ? "（僅刷新比對、不寫入）"
          : S.inewsCfg.auto_write
            ? "（全自動寫入）"
            : "（產生關鍵字後等你按「確認寫入」）"),
    );
    scheduleInewsRound(0);
    App.renderCutWatch?.();
  }

  function initInewsAuto() {
    setInterval(renderStatusBar, 1000);
    for (const type of ["mousedown", "keydown", "wheel", "input", "touchstart"]) {
      document.addEventListener(type, () => {
        if (L.activityPausesAuto(S.viewMode)) lastMainActivityAt = Date.now();
      }, true);
    }
    el("importInewsBtn").addEventListener("click", importInewsOnce);
    el("inewsAutoToggle").addEventListener("change", toggleInewsAuto);
    el("inewsConfirmBtn").addEventListener("click", confirmInewsWrite);
  }

  Object.assign(App, {
    inewsStatus,
    currentRefreshMode,
    isObserveMode,
    cutRefreshNote,
    syncInewsRefreshLoop,
    saveWriteSession,
    renderStatusBar,
    noteWriteForStatusBar,
    rememberInewsVersions,
    stopInewsAuto,
    writeLogNote,
    hideInewsConfirm,
    toggleInewsAuto,
    schedulePostWriteSyncCheck,
    initInewsAuto,
  });
})(window);
