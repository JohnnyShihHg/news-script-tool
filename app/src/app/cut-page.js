/**
 * 剪輯頁：自動剪輯背景監看／啟動檢查、搬移警示、左側新聞清單與統計、
 * 右側基本資訊與「對」人工確認。時間軸編輯器與預覽控制見 cut-timeline.js。
 */
(function (root) {
  const App = (root.App = root.App || {});
  const S = App.state;
  const { invoke, convertFileSrc, listen } = App.tauri;
  const L = window.AppLogic;
  const {
    el,
    setBanner,
    escapeHtml,
    logDecision,
  } = App;

  const CUT_RELOAD_MS = 20000;
  const CUT_RELOAD_PENDING_MS = 3000;
  const CUT_DELIVER_RENOTIFY_MS = 10 * 60 * 1000;

  let cutFilter = "all";
  let cutShownSig = "";
  let cutShownSlug = "";
  let lastCutListHtml = "";
  let cutTimer = null;
  let cutLoading = false;
  let cutReloadQueued = false;
  const cutDeliverAlertSeen = new Map();
  let cutMsgIsDeliverAlert = false;
  let cutResultsSeen = null;
  let cutRuntimeInstallPromise = null;
  let cutRuntimeAutoAttempted = false;
  let cutRuntimeProgressText = "";
  let cutWatchHandoffAttempted = false;
  let cutWatchHandoffPhase = "";
  let cutWatchHandoffDeadline = 0;
  const CUT_WATCH_HANDOFF_TIMEOUT_MS = 120_000;
  const cutRuntimeProgressListeners = new Set();

  const cutMsg = (text, kind = "") => setBanner("cutMsg", text, kind);

  function notifyCutRuntimeProgress(text) {
    cutRuntimeProgressText = text;
    for (const fn of cutRuntimeProgressListeners) {
      try {
        fn(text);
      } catch (err) {
        logDecision(`[剪輯] 更新剪輯元件進度失敗：${err}`);
      }
    }
    if (S.viewMode === "cut") renderCutWatch();
  }

  function isCutRuntimeInstalling() {
    return Boolean(cutRuntimeInstallPromise);
  }

  async function installCutRuntimeOnce({ onProgress, logPrefix = "[剪輯]" } = {}) {
    if (onProgress) {
      cutRuntimeProgressListeners.add(onProgress);
      if (cutRuntimeProgressText) onProgress(cutRuntimeProgressText);
    }
    if (!cutRuntimeInstallPromise) {
      notifyCutRuntimeProgress("準備下載剪輯元件…");
      cutRuntimeInstallPromise = (async () => {
        const stop = await listen("cut-runtime-progress", (e) => {
          notifyCutRuntimeProgress(L.cutRuntimeProgressText(e.payload));
        });
        try {
          logDecision(`${logPrefix} 下載剪輯元件`);
          await invoke("cut_runtime_install");
          logDecision(`${logPrefix} 剪輯元件下載完成`);
        } finally {
          stop();
          cutRuntimeInstallPromise = null;
          cutRuntimeProgressText = "";
          if (S.viewMode === "cut") renderCutWatch();
        }
      })();
    }
    try {
      return await cutRuntimeInstallPromise;
    } finally {
      if (onProgress) cutRuntimeProgressListeners.delete(onProgress);
    }
  }

  async function switchCustomPythonToRuntime() {
    const cfg = await invoke("get_config");
    cfg.cut = { ...(cfg.cut || {}), python: "" };
    await invoke("save_config", { config: cfg });
    logDecision("[剪輯] 已清空自訂 Python 設定，改用內建剪輯元件");
    return await invoke("cut_runtime_status");
  }

  async function ensureCutRuntimeAuto() {
    if (!S.cutEnabled || cutRuntimeAutoAttempted || cutRuntimeInstallPromise) return;
    cutRuntimeAutoAttempted = true;
    try {
      const rt = await invoke("cut_runtime_status");
      const step = L.cutRuntimeStep(rt);
      if (step === "download") {
        logDecision("[剪輯] 首次啟用剪輯，背景自動下載安裝剪輯元件");
        await installCutRuntimeOnce({ logPrefix: "[剪輯]" });
        if (S.viewMode === "cut" && !cutMsgIsDeliverAlert) {
          cutMsg("✅ 剪輯元件已自動安裝完成");
        }
      } else if (step === "custom_no_rapidocr") {
        logDecision("[剪輯] 偵測到自訂 Python 缺少 RapidOCR，將於啟動時提醒改用內建剪輯元件");
      }
    } catch (err) {
      logDecision(`[剪輯] 背景自動安裝剪輯元件失敗：${err}`);
      if (S.viewMode === "cut" && !cutMsgIsDeliverAlert) {
        cutMsg(`⚠ 背景下載剪輯元件失敗：${err}（可按啟動重試，或於設定頁離線安裝）`, "error");
      }
    }
  }

  function scheduleCutWatchBgPoll() {
    clearTimeout(S.cutWatchBgTimer);
    S.cutWatchBgTimer = null;
    if (!S.cutEnabled) return;
    const wait = cutWatchBusy() ? CUT_RELOAD_PENDING_MS : 30_000;
    S.cutWatchBgTimer = setTimeout(async () => {
      if (S.viewMode !== "cut") await loadCutWatch();
      scheduleCutWatchBgPoll();
    }, wait);
  }

  function applyCutConfig(config) {
    const on = Boolean(config.cut?.enabled);
    S.cutEnabled = on;
    el("modeCutBtn").classList.toggle("hidden", !on);
    if (!on) {
      S.cutWatch = null;
      if (S.viewMode === "cut") App.setMode("script");
      App.syncInewsRefreshLoop("已關閉剪輯分頁");
    } else {
      if (S.viewMode === "cut") loadCutDay();
      ensureCutRuntimeAuto();
    }
    scheduleCutWatchBgPoll();
  }

  function cutOnShow(visible) {
    if (cutTimer) clearTimeout(cutTimer);
    cutTimer = null;
    if (!visible) {
      App.cutStopShuttle?.({ confirmFrame: false });
      const v = el("cutVideo");
      if (v) v.pause();
      return;
    }
    if (!el("cutDate").value) el("cutDate").value = L.cutDefaultDay(new Date(), S.inewsCfg.broadcast_day_start);
    loadCutDay();
    ensureCutRuntimeAuto();
  }

  function cutWatchRunningForDeliver() {
    if (cutWatchHandoffPhase) return true;
    if (!S.cutWatch) return undefined;
    return Boolean(S.cutWatch.running || Date.now() < S.cutWatchStartingUntil);
  }

  function cutDeliverFor(slug, rec, nowMs = Date.now()) {
    const day = L.cutDayKey(el("cutDate").value);
    return L.cutDeliverState(slug, rec, S.cutDay.reviews[slug], {
      day,
      delivered: S.cutDay.delivered,
      delivering: S.cutDay.delivering,
      deliverEnabled: S.cutDay.deliverEnabled,
      watchRunning: cutWatchRunningForDeliver(),
      nowMs,
    });
  }

  function cutHasActiveDeliver() {
    if (S.cutDay.delivering && S.cutDay.delivering.slug) return true;
    const nowMs = Date.now();
    for (const [slug, rec] of Object.entries(S.cutDay.state || {})) {
      if (cutDeliverFor(slug, rec, nowMs).busy) return true;
    }
    return false;
  }

  function syncCutDeliverAlerts() {
    const nowMs = Date.now();
    const alerts = L.cutDeliverAlerts({
      delivered: S.cutDay.delivered,
      delivering: S.cutDay.delivering,
      watchAlerts: S.cutWatch?.deliver_alerts,
      state: S.cutDay.state,
      reviews: S.cutDay.reviews,
      day: L.cutDayKey(el("cutDate").value),
      nowMs,
    });
    const liveKeys = new Set(alerts.map((a) => a.key));
    for (const k of [...cutDeliverAlertSeen.keys()]) {
      if (!liveKeys.has(k)) cutDeliverAlertSeen.delete(k);
    }
    let fired = false;
    for (const a of alerts) {
      const prev = cutDeliverAlertSeen.get(a.key) || 0;
      if (!prev || nowMs - prev >= CUT_DELIVER_RENOTIFY_MS) {
        cutDeliverAlertSeen.set(a.key, nowMs);
        fired = true;
        logDecision(`[剪輯] 搬移警示：${a.body}`);
        invoke("cut_notify", { title: a.title, body: a.body }).catch((err) =>
          logDecision(`[剪輯] Windows 系統通知送出失敗：${err}`),
        );
      }
    }
    if (fired) {
      App.flashTaskbar();
      App.reviewBeep();
    }
    if (S.viewMode === "cut") {
      if (alerts.length) {
        const head = alerts[0].body;
        const more = alerts.length > 1 ? `（另有 ${alerts.length - 1} 則搬移異常）` : "";
        cutMsg(`⚠ ${head}${more} — 背景將自動重試搬移`, "error");
        cutMsgIsDeliverAlert = true;
      } else if (cutMsgIsDeliverAlert) {
        cutMsg("");
        cutMsgIsDeliverAlert = false;
      }
    }
  }

  function cutScheduleReload() {
    if (cutTimer) clearTimeout(cutTimer);
    if (S.viewMode !== "cut") return;
    const wait = S.cutDay.pending.length || cutWatchBusy() || cutHasActiveDeliver() ? CUT_RELOAD_PENDING_MS : CUT_RELOAD_MS;
    cutTimer = setTimeout(() => {
      if (document.hidden) cutScheduleReload();
      else loadCutDay();
    }, wait);
  }

  async function loadCutDay() {
    if (cutLoading) {
      cutReloadQueued = true;
      return;
    }
    cutLoading = true;
    cutReloadQueued = false;
    const day = L.cutDayKey(el("cutDate").value);
    const before = S.cutDay.results;
    let nextMsg = "";
    let nextMsgKind = "";
    try {
      const data = await invoke("cut_load_day", { day });
      S.cutDay = {
        state: data.state || {},
        reviews: data.reviews || {},
        root: data.root,
        pending: data.pending || [],
        results: data.results || {},
        delivered: data.delivered || {},
        delivering: data.delivering || null,
        deliverEnabled: Boolean(data.deliver_enabled),
      };
      cutLogNewResults(before, S.cutDay.results);
      nextMsg = data.state ? "" : `${el("cutDate").value} 還沒有自動剪輯的紀錄。`;
      el("cutUpdated").textContent = new Date().toTimeString().slice(0, 8);
    } catch (err) {
      S.cutDay = { state: {}, reviews: {}, root: "", pending: [], results: {}, delivered: {}, delivering: null, deliverEnabled: false };
      nextMsg = `⚠ 讀不到自動剪輯資料：${err}（設定 → 剪輯 可以改資料夾）`;
      nextMsgKind = "error";
    } finally {
      cutLoading = false;
    }
    if (cutReloadQueued) {
      loadCutDay();
      return;
    }
    await loadCutWatch();
    renderCut();
    syncCutDeliverAlerts();
    if (!cutMsgIsDeliverAlert) cutMsg(nextMsg, nextMsgKind);
    cutScheduleReload();
  }

  async function startCutWatchHandoff(trigger) {
    if (cutWatchHandoffPhase) return;
    cutWatchHandoffAttempted = true;
    cutWatchHandoffPhase = "stopping";
    cutWatchHandoffDeadline = Date.now() + CUT_WATCH_HANDOFF_TIMEOUT_MS;
    const oldVer = S.cutWatch?.status?.version ? `v${S.cutWatch.status.version}` : "舊版";
    const newVer = S.cutWatch?.expected_version ? `v${S.cutWatch.expected_version}` : "新版";
    try {
      await invoke("cut_watch_stop", { reason: "handoff" });
      logDecision(`[剪輯] 偵測到背景自動剪輯為 ${oldVer}（${trigger}），啟動平滑重啟交棒至 ${newVer}`);
      if (S.cutWatch) S.cutWatch.stopping = true;
      if (S.viewMode === "cut") renderCutWatch();
      scheduleCutWatchBgPoll();
      if (S.viewMode === "cut") cutScheduleReload();
    } catch (err) {
      cutWatchHandoffPhase = "";
      cutWatchHandoffDeadline = 0;
      logDecision(`[剪輯] 平滑重啟交棒送出停止失敗：${err}`);
      if (S.viewMode === "cut" && !cutMsgIsDeliverAlert) {
        cutMsg(`⚠ 平滑重啟停止舊版失敗：${err}`, "error");
      }
    }
  }

  async function maybeAdvanceCutWatchHandoff() {
    if (!S.cutEnabled || !S.cutWatch || S.cutWatch.error) return;
    if (cutWatchHandoffPhase === "stopping") {
      if (Date.now() >= cutWatchHandoffDeadline) {
        cutWatchHandoffPhase = "";
        cutWatchHandoffDeadline = 0;
        logDecision("[剪輯] 平滑重啟等待舊版收尾逾時，已中止自動交棒");
        if (S.viewMode === "cut" && !cutMsgIsDeliverAlert) {
          cutMsg("⚠ 等待舊版自動剪輯收尾逾時，請稍後手動按「重啟更新」", "error");
        }
        return;
      }
      if (!S.cutWatch.running && !S.cutWatch.stopping) {
        cutWatchHandoffPhase = "starting";
        try {
          await invoke("cut_watch_start", { handoff: true });
          S.cutWatchStartingUntil = Date.now() + 30_000;
          logDecision("[剪輯] 舊版自動剪輯已安全結束，已自動啟動新版（保留當日 since）");
        } catch (err) {
          logDecision(`[剪輯] 平滑重啟啟動新版失敗：${err}`);
          if (S.viewMode === "cut" && !cutMsgIsDeliverAlert) {
            cutMsg(`⚠ 平滑重啟啟動新版失敗：${err}`, "error");
          }
        } finally {
          cutWatchHandoffPhase = "";
          cutWatchHandoffDeadline = 0;
        }
        scheduleCutWatchBgPoll();
      }
      return;
    }
    if (
      !cutWatchHandoffPhase &&
      !cutWatchHandoffAttempted &&
      S.cutWatch.running &&
      S.cutWatch.same_host &&
      S.cutWatch.outdated
    ) {
      await startCutWatchHandoff("auto");
    }
  }

  async function loadCutWatch() {
    try {
      S.cutWatch = await invoke("cut_watch_status");
      if (S.cutWatch && S.cutWatch.delivering !== undefined) {
        S.cutDay.delivering = S.cutWatch.delivering || null;
      }
    } catch (err) {
      S.cutWatch = { error: String(err), running: Boolean(S.cutWatch?.running) };
    }
    await maybeAdvanceCutWatchHandoff();
    syncCutDeliverAlerts();
    await App.syncInewsRefreshLoop("偵測到自動剪輯運作中");
  }

  function cutWatchBusy() {
    return !!(
      S.cutWatch?.stopping ||
      cutWatchHandoffPhase ||
      (Date.now() < S.cutWatchStartingUntil && !S.cutWatch?.running)
    );
  }

  function renderCutWatch() {
    const v = L.cutWatchView(S.cutWatch, Date.now() < S.cutWatchStartingUntil, App.cutRefreshNote());
    el("cutWatch").className = `cut-watch cut-watch-${v.kind}`;
    el("cutWatchText").textContent =
      cutRuntimeInstallPromise && !S.cutWatch?.running
        ? cutRuntimeProgressText || "自動剪輯：背景安裝剪輯元件中…"
        : v.text;
    const btn = el("cutWatchBtn");
    btn.textContent = v.button;
    btn.disabled = !v.action;
    btn.dataset.action = v.action;
    btn.classList.toggle("primary", v.action === "start");
  }

  async function cutPrepareStart() {
    const btn = el("cutWatchBtn");
    btn.disabled = true;
    try {
      let rt = await invoke("cut_runtime_status");
      let step = L.cutRuntimeStep(rt);
      if (step === "custom_no_rapidocr") {
        if (window.confirm(L.cutRuntimeSwitchConfirmText(rt, "cut"))) {
          rt = await switchCustomPythonToRuntime();
          step = L.cutRuntimeStep(rt);
        } else {
          logDecision("[剪輯] 使用者維持自訂 Python（缺少 RapidOCR，將退回 Windows OCR）");
        }
      }
      if (step === "unavailable") {
        cutMsg(L.cutRuntimeUnavailableText(rt), "error");
        return false;
      }
      if (step === "download") {
        if (!isCutRuntimeInstalling() && !window.confirm(L.cutRuntimeConfirmText(rt, "cut"))) return false;
        await installCutRuntimeOnce({
          onProgress: (txt) => {
            el("cutWatchText").textContent = txt;
          },
          logPrefix: "[剪輯]",
        });
      }
      el("cutWatchText").textContent = "自動剪輯：檢查這台能不能跑…";
      const sum = L.cutCheckSummary(await invoke("cut_check"));
      if (!sum.ok) {
        const text = `不能啟動自動剪輯：\n${sum.blocking.join("\n")}`;
        cutMsg(`⚠ ${text.replace(/\n/g, "；")}`, "error");
        logDecision(`[剪輯] ${text.replace(/\n/g, "；")}`);
        window.alert(`${text}\n\n（設定 → 剪輯）`);
        return false;
      }
      if (sum.warnings.length) logDecision(`[剪輯] 啟動檢查提醒：${sum.warnings.join("；")}`);
      return true;
    } finally {
      btn.disabled = false;
    }
  }

  function cutLogNewResults(before, now) {
    const seen = cutResultsSeen;
    cutResultsSeen = new Set(Object.values(now).map((r) => r.file));
    if (!seen || before === now) return;
    for (const [slug, r] of Object.entries(now)) {
      if (seen.has(r.file)) continue;
      const st = L.cutRequestState(slug, [], { [slug]: r }, Date.now());
      if (st.kind === "none" || !st.text) continue;
      logDecision(`[剪輯] 重剪結果：${slug}　${st.text}`);
    }
  }

  function renderCut() {
    const s = L.cutStats(S.cutDay.state, S.cutDay.reviews);
    const rate = s.rate === null ? "—" : `${s.rate}%`;
    el("cutStatsLine").textContent = `已剪 ${s.done}｜待確認 ${s.pending}｜不出片 ${s.noclip}｜正確率 ${rate}`;
    el("cutStatsLine").title = `人工看過 ${s.seen} 則：對 ${s.right}、重剪 ${s.wrong}`;
    const rows = L.cutRows(S.cutDay.state, S.cutDay.reviews, { filter: cutFilter, showSkipped: el("cutShowSkipped").checked });
    const list = el("cutList");
    let nextHtml = "";
    if (!rows.length) {
      nextHtml = `<div class="empty-state">${cutFilter === "all" ? "沒有稿。" : "這個篩選沒有稿。"}</div>`;
    } else {
      const nowMs = Date.now();
      const watchOpts = { watchRunning: cutWatchRunningForDeliver() };
      nextHtml = rows
        .map((r) => {
          if (r.type === "divider") return `<div class="cut-divider">==== ${escapeHtml(r.hour || "？")} ====</div>`;
          const secs = L.cutSeconds(r.rec);
          const deliver = cutDeliverFor(r.slug, r.rec, nowMs);
          const req = L.cutRequestState(r.slug, S.cutDay.pending, S.cutDay.results, nowMs, watchOpts);
          const rowLabel = L.cutLabel(r.rec, S.cutDay.reviews[r.slug], deliver, req);
          const busy = req.kind === "waiting" || (r.rec.status === "等待中" && watchOpts.watchRunning !== false) || deliver.busy;
          const tip = deliver.text || (req.kind === "waiting" || req.waitingRecording ? req.text : "");
          const rowTitle = tip ? ` title="${escapeHtml(tip)}"` : "";
          return `<button class="cut-row${r.slug === S.cutSelected ? " selected" : ""}${busy ? " cut-row-busy" : ""}${deliver.alert ? " cut-row-alert" : ""}" data-slug="${escapeHtml(r.slug)}"${rowTitle}>
            <span class="mono" title="${escapeHtml(`寫入 ${r.written}`)}">${escapeHtml(L.cutClock(r.rec.start_clock || r.written))}</span>
            <span class="cut-slug">${escapeHtml(r.slug)}</span>
            <span class="mono muted">${secs === null ? "" : `${secs}s`}</span>
            <span class="cut-tag cut-${rowLabel.kind}">${escapeHtml(rowLabel.text)}</span>
          </button>`;
        })
        .join("");
    }
    if (nextHtml !== lastCutListHtml) {
      const prevTop = list.scrollTop;
      list.innerHTML = nextHtml;
      list.scrollTop = prevTop;
      lastCutListHtml = nextHtml;
    }
    renderCutDetail();
    renderCutDeliverUi();
    App.renderCutRequestNote();
  }

  function renderCutDeliverUi() {
    const rec = S.cutDay.state[S.cutSelected];
    if (!rec) return;
    const review = S.cutDay.reviews[S.cutSelected];
    const right = review?.verdict === "對";
    const deliver = cutDeliverFor(S.cutSelected, rec);
    const req = L.cutRequestState(S.cutSelected, S.cutDay.pending, S.cutDay.results, Date.now(), {
      watchRunning: cutWatchRunningForDeliver(),
    });
    const label = L.cutLabel(rec, review, deliver, req);
    const headTag = el("cutHeadTag");
    if (headTag) {
      headTag.className = `cut-tag cut-${label.kind}`;
      headTag.textContent = label.text;
      headTag.title = deliver.text || (req.kind === "waiting" || req.waitingRecording ? req.text : "");
    }
    const btn = el("cutRightBtn");
    if (btn) {
      btn.textContent = L.cutRightButtonText(right, deliver);
      btn.classList.toggle(
        "deliver-moving",
        right && (deliver.kind === "queued" || deliver.kind === "copying" || deliver.kind === "retrying" || deliver.kind === "stopping"),
      );
      btn.classList.toggle("deliver-paused", right && deliver.kind === "paused");
      btn.classList.toggle("deliver-err", right && deliver.alert);
      btn.title = deliver.text || (right ? "撤回「已確認」" : "這則剪得對（記進正確率）");
    }
    const dBtn = el("cutDeliverBtn");
    if (dBtn) {
      const ctrl = L.cutDeliverControl(deliver);
      dBtn.classList.toggle("hidden", !ctrl.show);
      dBtn.textContent = ctrl.text;
      dBtn.title = ctrl.title;
      dBtn.disabled = Boolean(ctrl.disabled);
      dBtn.dataset.action = ctrl.action;
      dBtn.classList.toggle("deliver-stop-btn", ctrl.kind === "stop" || ctrl.kind === "stopping");
      dBtn.classList.toggle("deliver-resume-btn", ctrl.kind === "resume");
    }
    const kv = el("cutDeliverKv");
    if (kv) {
      kv.classList.toggle("hidden", !deliver.text);
      const val = el("cutDeliverVal");
      if (val) val.textContent = deliver.text || "";
    }
  }

  function cutInfoHtml(rec, review) {
    const secs = L.cutSeconds(rec);
    const kv = (k, v) => (v ? `<div class="cut-kv"><small>${k}</small><span>${escapeHtml(String(v))}</span></div>` : "");
    return `
        ${kv("節次", rec.show)}
        ${kv("樣式", rec.style)}
        ${kv("寫入", rec.written)}
        ${kv("播出時間", rec.aired)}
        ${kv("起訖", rec.start_clock ? `${rec.start_clock} – ${rec.end_clock}` : "")}
        ${kv("長度", secs === null ? "" : `${secs} 秒`)}
        ${kv("2B 帶子", rec.tape_file)}
        ${kv("片尾檢查", rec.check)}
        ${kv("人工確認", review?.verdict ? `${review.verdict}（${review.by || "?"} ${String(review.at || "").slice(11, 16)}）` : "")}
        <div id="cutDeliverKv" class="cut-kv hidden"><small>上傳搬移</small><span id="cutDeliverVal"></span></div>
        ${kv("成品", rec.output)}`;
  }

  function cutNotesHtml(rec) {
    const notes = [rec.reason, ...(rec.notes || [])].filter(Boolean);
    return notes.map((n) => `<li>${escapeHtml(n)}</li>`).join("");
  }

  function patchCutDetail(rec, review, { editReloaded = false } = {}) {
    const title = L.cutDetailTitle(rec);
    const titleEl = el("cutHeadTitle");
    if (titleEl) {
      titleEl.textContent = title;
      titleEl.classList.toggle("hidden", !title);
    }
    const right = review?.verdict === "對";
    const rightBtn = el("cutRightBtn");
    if (rightBtn) {
      rightBtn.classList.toggle("primary", !right);
      rightBtn.disabled = rec.status !== "已剪輯";
    }
    const revealBtn = el("cutRevealBtn");
    if (revealBtn) revealBtn.disabled = !rec.output;
    const infoEl = el("cutInfo");
    if (infoEl) infoEl.innerHTML = cutInfoHtml(rec, review);
    const notesEl = el("cutNotes");
    if (notesEl) {
      const html = cutNotesHtml(rec);
      notesEl.innerHTML = html;
      notesEl.classList.toggle("hidden", !html);
    }
    const video = el("cutVideo");
    if (video && S.cutPlayer === "product" && rec.output) {
      const nextSrc = `${convertFileSrc(rec.output, "cutvideo")}?v=${encodeURIComponent(rec.finished || "")}`;
      if (editReloaded || video.dataset.productSrc !== nextSrc) {
        delete video.dataset.src;
        video.dataset.productSrc = nextSrc;
        video.src = nextSrc;
      }
    } else if (video && editReloaded && S.cutPlayer === "preview") {
      delete video.dataset.productSrc;
    }
    renderCutDeliverUi();
    App.renderCutRequestNote();
  }

  function renderCutDetail() {
    const box = el("cutDetail");
    const rec = S.cutDay.state[S.cutSelected];
    const review = S.cutDay.reviews[S.cutSelected];
    const sig = L.cutDetailSig(S.cutSelected, rec, review);
    if (sig === cutShownSig) return;
    const prevSlug = cutShownSlug;
    cutShownSig = sig;
    if (!rec) {
      cutShownSlug = "";
      S.cutDrag = null;
      App.cutStopShuttle?.({ confirmFrame: false });
      box.innerHTML = `<div class="empty-state">左邊點一則來看成品。</div>`;
      return;
    }
    const hadEditor = Boolean(box.querySelector?.(".cut-editor"));
    const nextEdit = L.cutEditForRecord(rec);
    const canPatch = L.cutCanPatchDetail({
      prevSlug,
      nextSlug: S.cutSelected,
      hasEditorDom: hadEditor,
      hasEdit: Boolean(nextEdit || S.cutEdit),
    });
    if (canPatch) {
      cutShownSlug = S.cutSelected;
      const editReloaded = Boolean(App.syncCutEditForRecord(rec));
      if (S.cutEdit) {
        patchCutDetail(rec, review, { editReloaded });
        return;
      }
    }

    S.cutDrag = null;
    App.cutStopShuttle?.({ confirmFrame: false });
    cutShownSlug = S.cutSelected;
    const req = L.cutRequestState(S.cutSelected, S.cutDay.pending, S.cutDay.results, Date.now(), {
      watchRunning: cutWatchRunningForDeliver(),
    });
    const label = L.cutLabel(rec, review, null, req);
    const title = L.cutDetailTitle(rec);
    const notesInner = cutNotesHtml(rec);
    const video = rec.output
      ? `<video id="cutVideo" class="cut-video" controls preload="metadata" src="${escapeHtml(convertFileSrc(rec.output, "cutvideo"))}"></video>`
      : `<div class="cut-novideo">${rec.hold ? "前一天寫過又抓新：只給草稿，用下方 ch04 預覽看，準的話按「對」就出片"
          : rec.status === "已剪輯" ? "找不到成品路徑" : "還沒有成品"}</div>`;
    const right = review?.verdict === "對";
    if (!canPatch) App.syncCutEditForRecord(rec);
    const editor = S.cutEdit
      ? `<div class="cut-editor">
          <div class="cut-monitor">
            <video id="cutVideo" class="cut-video" preload="auto"></video>
            <span class="cut-monitor-src" id="cutMonitorSrc"></span>
          </div>
          <div class="cut-transport">
            <div class="cut-seg">
              <button id="cutShowProductBtn"${rec.output ? "" : " disabled"}>成品</button>
              <button id="cutShowPreviewBtn">ch04</button>
            </div>
            <div class="cut-shuttle-btns">
              <button id="cutRevBtn" class="cut-play" title="倒轉／連按加速倒轉至 16x（J；按住 K＋J 逐格／慢動作）">◀◀</button>
              <button id="cutPlayBtn" class="cut-play" title="播放／暫停（空白鍵／K）">▶</button>
              <button id="cutFwdBtn" class="cut-play" title="前進／連按快轉至 16x（L；按住 K＋L 逐格／慢動作）">▶▶</button>
            </div>
            <span class="cut-speed hidden" id="cutSpeedBadge"></span>
            <span class="cut-tc" id="cutTc">--:--:--:--</span>
            <span class="cut-io" id="cutIo"></span>
            <span class="cut-frame-note" id="cutFrameNote"></span>
          </div>
          <div id="cutTl" class="cut-tl" tabindex="0">
            <div class="cut-tl-ruler" id="cutTlRuler"></div>
            <div class="cut-tl-track" id="cutTlTrack">
              <div class="cut-tl-strip" id="cutTlStrip"></div>
              <div class="cut-tl-wave" id="cutTlWave"></div>
              <div class="cut-tl-dim left" id="cutTlDimL"></div>
              <div class="cut-tl-dim right" id="cutTlDimR"></div>
              <div class="cut-tl-clip" id="cutTlClip">
                <div class="cut-tl-label"><span class="cut-tl-bar">BAR</span><span id="cutTlLabel"></span></div>
                <span class="cut-tl-h in"></span><span class="cut-tl-h out"></span>
              </div>
              <div class="cut-tl-shots" id="cutTlShots"></div>
            </div>
            <div class="cut-tl-head" id="cutTlHead"><span></span></div>
          </div>
          <div id="cutClampNotice" class="cut-clamp-notice hidden"></div>
          <div class="cut-hint">J／K／L 倒轉／暫停／快轉（連按至 16x，按住 K＋J／L 慢動作微調）　↑↓ 跳切點　← → 一格　Shift＋← → 一秒　I／O 設起訖　空白 播放　滾輪 平移／Ctrl 縮放</div>
        </div>`
      : "";
    box.innerHTML = `
      <div class="cut-head">
        <div class="cut-head-main">
          <h3 id="cutHeadSlug">${escapeHtml(S.cutSelected)}</h3>
          <span id="cutHeadTag" class="cut-tag cut-${label.kind}">${escapeHtml(label.text)}</span>
        </div>
        <div id="cutHeadTitle" class="cut-title${title ? "" : " hidden"}">${escapeHtml(title)}</div>
      </div>
      ${S.cutEdit ? editor : video}
      <div class="cut-actions">
        <button id="cutRightBtn" class="${right ? "" : "primary"}" ${rec.status === "已剪輯" ? "" : "disabled"}
          title="${right ? "撤回「已確認」" : "這則剪得對（記進正確率）"}">${escapeHtml(L.cutRightButtonText(right, cutDeliverFor(S.cutSelected, rec)))}</button>
        <button id="cutDeliverBtn" class="hidden"></button>
        <button id="cutCancelReqBtn" class="hidden" title="取消排隊中的重剪需求，並交還自動剪輯處理">取消排隊</button>
        ${S.cutEdit ? `<button id="cutRecutBtn" title="用時間軸上的起訖重新輸出影片（舊成品搬到 舊版\\）">▶ 重新輸出影片</button>
        <button id="cutUndoBtn" title="起訖回到目前成品的位置">↺ 還原起訖</button>
        <button id="cutWidenBtn" title="時間軸前後各多 30 秒（起點錯很多時用）">↔ 擴大範圍</button>
        <input id="cutGotoTime" class="cut-goto" size="8" placeholder="13:22:16" title="起點直接移到這個時間（文稿上的播出時間；跨夜 24 節輸入 00:05:10 會自動對齊 24:05:10）">
        <button id="cutGotoBtn" title="起點移到左邊輸入的時間，長度不變">移到</button>` : ""}
        <button id="cutRevealBtn" ${rec.output ? "" : "disabled"}>📂 開啟成品資料夾</button>
        <span id="cutActionNote" class="muted"></span>
      </div>
      <div id="cutStepper" class="cut-stepper-card hidden"></div>
      <div id="cutRequestNote" class="cut-request-note hidden"></div>
      <div id="cutInfo" class="cut-info">${cutInfoHtml(rec, review)}</div>
      <ul id="cutNotes" class="cut-notes${notesInner ? "" : " hidden"}">${notesInner}</ul>`;
    el("cutRightBtn").addEventListener("click", () => {
      const curRev = S.cutDay.reviews[S.cutSelected];
      cutSaveVerdict(S.cutSelected, curRev?.verdict === "對" ? "" : "對");
    });
    el("cutDeliverBtn").addEventListener("click", () => {
      const action = el("cutDeliverBtn").dataset.action;
      if (action) cutSetDeliver(S.cutSelected, action);
    });
    el("cutRevealBtn").addEventListener("click", () => {
      const curRec = S.cutDay.state[S.cutSelected];
      cutReveal(curRec?.output || "");
    });
    el("cutCancelReqBtn")?.addEventListener("click", () => App.cutCancelRecut?.());
    if (S.cutEdit) App.cutWireTimeline(rec);
    renderCutDeliverUi();
    App.renderCutRequestNote();
  }

  async function cutSetDeliver(slug, action) {
    const day = L.cutDayKey(el("cutDate").value);
    const verdict = S.cutDay.reviews[slug]?.verdict || "";
    const deliver = action === "stop" ? "stop" : "";
    try {
      await invoke("cut_save_review", { day, slug, verdict, deliver });
      logDecision(`[剪輯] ${deliver === "stop" ? "停止搬移" : "繼續搬移"}：${slug}（${day}）`);
    } catch (err) {
      el("cutActionNote").textContent = `⚠ 操作失敗：${err}`;
      logDecision(`[剪輯] ${deliver === "stop" ? "停止搬移" : "繼續搬移"}失敗：${slug}（${day}）${err}`);
      return;
    }
    await loadCutDay();
  }

  async function cutSaveVerdict(slug, verdict) {
    const day = L.cutDayKey(el("cutDate").value);
    const rec = S.cutDay.state[slug];
    const deliverKind = cutDeliverFor(slug, rec).kind;
    const stopHuman =
      verdict === "" &&
      rec?.check === "人工" &&
      ["queued", "copying", "retrying", "stalled", "error", "paused"].includes(deliverKind);
    const deliver = stopHuman ? "stop" : "";
    try {
      await invoke("cut_save_review", { day, slug, verdict, deliver });
      logDecision(
        `[剪輯] ${verdict ? `人工確認「${verdict}」` : stopHuman ? "撤回人工確認並停止搬移" : "撤回人工確認"}：${slug}（${day}）`,
      );
    } catch (err) {
      el("cutActionNote").textContent = `⚠ 存不進去：${err}`;
      logDecision(`[剪輯] 人工確認存檔失敗：${slug}（${day}）${err}`);
      return;
    }
    await loadCutDay();
  }

  async function cutReveal(path) {
    try {
      await invoke("cut_reveal", { path: path || S.cutDay.root || "" });
    } catch (err) {
      const note = el("cutActionNote");
      if (note) note.textContent = `⚠ ${err}`;
      else cutMsg(`⚠ ${err}`, "error");
    }
  }

  function initCutPage() {
    el("cutWatchBtn").addEventListener("click", async () => {
      const action = el("cutWatchBtn").dataset.action;
      if (!action) return;
      if (action === "stop" && !window.confirm("停止自動剪輯？正在做的這一輪會做完才停，之後不會再自動出片。")) return;
      try {
        if (action === "restart") {
          await startCutWatchHandoff("manual");
        } else if (action === "start") {
          if (!(await cutPrepareStart())) {
            await loadCutWatch();
            return;
          }
          await invoke("cut_watch_start");
          S.cutWatchStartingUntil = Date.now() + 30000;
          logDecision("[剪輯] 從剪輯頁啟動自動剪輯");
        } else {
          await invoke("cut_watch_stop");
          logDecision("[剪輯] 從剪輯頁停止自動剪輯（這一輪做完才停）");
        }
      } catch (err) {
        cutMsg(`⚠ ${action === "start" ? "啟動" : action === "restart" ? "重啟" : "停止"}自動剪輯失敗：${err}`, "error");
        logDecision(`[剪輯] ${action === "start" ? "啟動" : action === "restart" ? "重啟" : "停止"}自動剪輯失敗：${err}`);
      }
      await loadCutWatch();
      if (S.viewMode === "cut") renderCut();
      cutScheduleReload();
    });

    el("cutList").addEventListener("click", (e) => {
      const row = e.target.closest(".cut-row");
      if (!row || row.dataset.slug === S.cutSelected || !App.cutLeaveOk()) return;
      S.cutSelected = row.dataset.slug;
      lastCutListHtml = "";
      for (const r of el("cutList").querySelectorAll(".cut-row")) r.classList.toggle("selected", r === row);
      renderCutDetail();
    });
    el("cutFilters").addEventListener("click", (e) => {
      const btn = e.target.closest("[data-cut-filter]");
      if (!btn) return;
      cutFilter = btn.dataset.cutFilter;
      for (const b of el("cutFilters").querySelectorAll("[data-cut-filter]")) b.classList.toggle("active", b === btn);
      renderCut();
    });
    el("cutShowSkipped").addEventListener("change", renderCut);
    el("cutDate").addEventListener("change", () => {
      S.cutSelected = "";
      cutShownSlug = "";
      cutShownSig = "";
      cutResultsSeen = null;
      App.resetCutTimeline();
      loadCutDay();
    });
    el("cutReloadBtn").addEventListener("click", loadCutDay);
    el("cutOpenRootBtn").addEventListener("click", () => cutReveal(""));
  }

  Object.assign(App, {
    applyCutConfig,
    cutOnShow,
    loadCutDay,
    loadCutWatch,
    cutWatchRunning: cutWatchRunningForDeliver,
    renderCutWatch,
    renderCutDetail,
    installCutRuntimeOnce,
    isCutRuntimeInstalling,
    switchCustomPythonToRuntime,
    initCutPage,
  });
})(window);
