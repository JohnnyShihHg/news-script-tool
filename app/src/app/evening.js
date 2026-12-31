/**
 * 晚報模式：模式切換、晚報設定／狀態存取、從紀錄或資料夾匯入、
 * 群組關鍵字、晚報剪輯與卡片／輸出區事件委派。
 */
(function (root) {
  const App = (root.App = root.App || {});
  const S = App.state;
  const { invoke, listen } = App.tauri;
  const L = window.AppLogic;
  const {
    el,
    setBanner,
    escapeHtml,
    hideProgress,
    logDecision,
  } = App;

  let evItems = [];
  let evGroupTags = {};
  let evItemsDate = "";
  let eveningOpts = {};
  let eveningBlockedStyles = [];
  let eveningExcluded = [];
  let evSaveTimer = null;
  let evStateLoaded = false;
  let evGroupRun = false;
  let evCutRun = false;
  let evCutStopping = false;
  let evCutOutDir = "";

  const EV_STATUS_LABEL = {
    hit: "命中",
    no_online: "標記不上網",
    unclaimed: "前面空白",
    not_found: "當天區塊沒有",
    note_no_upload: "備註勿上網",
    style_excluded: "樣式不上晚報",
    special_excluded: "排除不上晚報",
  };

  const COPY_ICON_SVG =
    '<svg class="ev-copy-ico" viewBox="0 0 24 24" width="16" height="16" fill="none" stroke="currentColor" stroke-width="2" stroke-linecap="round" stroke-linejoin="round" aria-hidden="true">' +
    '<rect x="9" y="9" width="13" height="13" rx="2" ry="2"></rect>' +
    '<path d="M5 15H4a2 2 0 0 1-2-2V4a2 2 0 0 1 2-2h9a2 2 0 0 1 2 2v1"></path>' +
    "</svg>";
  const CHECK_ICON_SVG =
    '<svg class="ev-copy-ico" viewBox="0 0 24 24" width="16" height="16" fill="none" stroke="currentColor" stroke-width="2.2" stroke-linecap="round" stroke-linejoin="round" aria-hidden="true">' +
    '<polyline points="20 6 9 17 4 12"></polyline>' +
    "</svg>";

  function todayIso() {
    const d = new Date();
    const pad = (n) => String(n).padStart(2, "0");
    return `${d.getFullYear()}-${pad(d.getMonth() + 1)}-${pad(d.getDate())}`;
  }

  function setMode(mode) {
    S.viewMode = mode;
    const script = mode === "script";
    const evening = mode === "evening";
    const cut = mode === "cut";
    el("scriptToolbar").classList.toggle("hidden", !script);
    el("eveningToolbar").classList.toggle("hidden", !evening);
    el("cutToolbar").classList.toggle("hidden", !cut);
    el("scriptStatus").classList.toggle("hidden", !script);
    el("eveningStatus").classList.toggle("hidden", !evening);
    el("cutStatus").classList.toggle("hidden", !cut);
    document.body.classList.toggle("script-mode", script);
    document.body.classList.toggle("cut-mode", cut);
    if (script) App.placeGlide();
    el("scriptView").classList.toggle("hidden", !script);
    el("eveningView").classList.toggle("hidden", !evening);
    el("cutView").classList.toggle("hidden", !cut);
    el("modeScriptBtn").classList.toggle("active", script);
    el("modeEveningBtn").classList.toggle("active", evening);
    el("modeCutBtn").classList.toggle("active", cut);
    App.cutOnShow?.(cut);
  }

  const evStatus = (text, isError = false) => setBanner("evStatus", text, isError ? "error" : "");

  function applyEveningConfig(config) {
    eveningOpts = {
      exclusivePrefix: config.annotations.exclusive_prefix,
      latestPrefix: config.annotations.latest_prefix,
    };
    eveningBlockedStyles = config.evening.blocked_styles;
    eveningExcluded = config.evening.excluded_terms;
    const select = el("evAnchor");
    const current = select.value;
    const anchors = config.evening.anchors;
    select.innerHTML = anchors.map((a) => `<option value="${escapeHtml(a)}">${escapeHtml(a)}</option>`).join("");
    if (anchors.includes(current)) select.value = current;
    renderEveningOutput();
  }

  function evOutputOpts() {
    return { date: el("evDate").value, anchor: el("evAnchor").value, groupTags: evGroupTags, ...eveningOpts };
  }

  function saveEveningSoon() {
    if (!evStateLoaded) return;
    clearTimeout(evSaveTimer);
    evSaveTimer = setTimeout(saveEveningNow, 400);
  }

  async function saveEveningNow() {
    clearTimeout(evSaveTimer);
    const state = {
      version: 1,
      date: el("evDate").value,
      anchor: el("evAnchor").value,
      itemsDate: evItemsDate,
      items: evItems.map(({ keywordStatus, keywordError, ...rest }) => rest),
      groupTags: evGroupTags,
    };
    try {
      await invoke("save_evening_state", { json: JSON.stringify(state) });
    } catch (err) {
      evStatus(`⚠ 晚報內容儲存失敗：${err}`, true);
    }
  }

  async function loadEvening() {
    el("evDate").value = todayIso();
    try {
      const raw = await invoke("load_evening_state");
      if (raw) {
        const state = JSON.parse(raw);
        if (state.anchor && [...el("evAnchor").options].some((o) => o.value === state.anchor)) {
          el("evAnchor").value = state.anchor;
        }
        if (state.date === todayIso() && Array.isArray(state.items)) {
          evItems = state.items.map((i) => ({ ...i, keywordStatus: "idle", keywordError: "" }));
          evItemsDate = state.itemsDate ?? state.date;
          evGroupTags = state.groupTags && typeof state.groupTags === "object" ? state.groupTags : {};
        }
      }
    } catch (err) {
      console.error("讀取晚報內容失敗", err);
    }
    evStateLoaded = true;
    renderEvening();
  }

  async function importEvening() {
    if (!S.currentFolder) {
      await App.importConfiguredFolder();
      return;
    }
    const date = el("evDate").value;
    evStatus("匯入中…");
    let summary;
    try {
      summary = await invoke("import_folder", { folder: S.currentFolder });
    } catch (err) {
      evStatus(`⚠ 匯入失敗：${err}`, true);
      return;
    }
    await applyEveningSummary(summary, date, "");
  }

  async function importEveningFromRecords() {
    const date = el("evDate").value;
    if (!date) {
      evStatus("⚠ 請先選擇日期。", true);
      return;
    }
    evStatus("抓晚報稿中：今天優先直讀 iNEWS 晚報節次，離線或過去日期改讀本地紀錄…");
    let res;
    try {
      res = await invoke("load_evening_from_records", { date });
    } catch (err) {
      evStatus(`⚠ ${err}`, true);
      return;
    }
    const note =
      (res.fallback_reason ? `${res.fallback_reason}，改從 ${res.source} 抓。` : "") +
      `從${res.source}抓 ${res.from}～${res.to}：${res.picked} 列` +
      (res.missing.length ? `（${res.missing.length} 則本地沒有原文：${res.missing.join("、")}）` : "") +
      "。";
    await applyEveningSummary(res.summary, date, note);
  }

  async function applyEveningSummary(summary, date, note) {
    const fresh = L.dedupeEveningItems(L.sortByTime(summary.entries.map(L.eveningItemFromDto).filter(Boolean)));
    const sameDay = evItemsDate === date;
    evItems = sameDay ? L.mergeEveningEdits(fresh, evItems) : fresh;
    if (!sameDay) {
      evGroupTags = {};
    }
    evItemsDate = date;
    renderEvening();
    saveEveningSoon();
    evStatus(`${note}已匯入 ${evItems.length} 則。比對中…`);
    await compareEvening({ silent: true });
  }

  async function compareEvening({ silent = false } = {}) {
    const date = el("evDate").value;
    const mmdd = L.mmddOf(date);
    if (!mmdd) {
      evStatus("⚠ 請先選擇日期。", true);
      return;
    }
    if (evItems.length === 0) return;
    evStatus(`比對協作文件 ${mmdd} 的區塊中…`);
    try {
      const results = await invoke("compare_evening", { slugs: evItems.map((i) => i.slug), mmdd });
      const bySlug = new Map(results.map((r) => [r.slug, r]));
      for (const item of evItems) {
        const r = bySlug.get(item.slug);
        if (!r) continue;
        const { status, included } = L.decideEveningMatch(r.status, item, {
          noUploadLabel: S.noUploadLabel,
          blockedStyles: eveningBlockedStyles,
          excludedTerms: eveningExcluded,
        });
        item.status = status;
        item.matchedLine = r.matched_line;
        item.included = included;
        if (r.doc_title && !String(item.title ?? "").trim()) {
          item.title = L.resolveEveningTitle(item.title, r.doc_title);
        }
      }
      evItemsDate = date;
      const hits = evItems.filter((i) => i.included).length;
      evStatus(
        `比對完成（${mmdd}）：命中 ${hits} 則，未命中 ${evItems.length - hits} 則。` +
          (hits > 0 && S.hasApiKey
            ? "按「產生關鍵字」替清單每一組產生 hashtag（一組送一次）。"
            : ""),
      );
      renderEvening();
      saveEveningSoon();
    } catch (err) {
      const msg = String(err);
      evStatus(
        msg.includes("找不到") && msg.includes("日期分隔線")
          ? `⚠ ${msg}`
          : `⚠ 比對失敗：${msg}${silent ? "（請先開啟協作工具再按一次抓晚報稿）" : ""}`,
        true,
      );
    }
  }

  async function generateEveningGroupKeywords() {
    const opts = evOutputOpts();
    const groups = L.eveningGroups(evItems);
    if (groups.length === 0 || evGroupRun) return;
    evGroupRun = true;
    renderEveningOutput();
    App.showProgress(0, groups.length, `產生關鍵字 第 1 / ${groups.length} 組`);
    const requests = groups.map((group, g) => ({
      id: `g${g}`,
      header: L.buildEveningGroupTitle(group, opts),
      titles: group.map((i) => i.title),
    }));
    try {
      const results = await invoke("generate_group_keywords", { groups: requests, count: S.keywordCount });
      const failed = [];
      results.forEach((r, g) => {
        const group = groups[g];
        if (!group) return;
        if (r.keywords) {
          const key = L.groupKey(group);
          evGroupTags[key] = { auto: r.keywords, manual: null };
        } else {
          failed.push(`第 ${g + 1} 組：${r.error ?? "未知錯誤"}`);
        }
      });
      evStatus(
        failed.length
          ? `⚠ ${groups.length} 組中有 ${failed.length} 組沒產生成功，請再按一次「產生關鍵字」。\n${failed.join("\n")}`
          : `✅ 已替 ${groups.length} 組產生關鍵字（共送出 ${groups.length} 次請求）。`,
        failed.length > 0,
      );
    } catch (err) {
      hideProgress();
      evStatus(`⚠ 產生關鍵字失敗：${err}`, true);
    }
    evGroupRun = false;
    renderEveningOutput();
    saveEveningSoon();
  }

  async function runEveningCut() {
    const groups = L.eveningGroups(evItems);
    if (groups.length === 0 || evCutRun) return;
    const date = el("evDate").value;
    if (!date) {
      evStatus("⚠ 請先選擇晚報日期。", true);
      return;
    }
    evCutRun = true;
    renderEveningOutput();
    let stopProgress = null;
    try {
      await saveEveningNow();
      let rt = await invoke("cut_runtime_status");
      let step = L.cutRuntimeStep(rt);
      if (step === "custom_no_rapidocr") {
        if (window.confirm(L.cutRuntimeSwitchConfirmText(rt, "evening"))) {
          rt = await App.switchCustomPythonToRuntime();
          step = L.cutRuntimeStep(rt);
        } else {
          logDecision("[晚報剪輯] 使用者維持自訂 Python（缺少 RapidOCR，將退回 Windows OCR）");
        }
      }
      if (step === "unavailable") {
        evStatus(L.cutRuntimeUnavailableText(rt), true);
        return;
      }
      if (step === "download") {
        if (!App.isCutRuntimeInstalling?.() && !window.confirm(L.cutRuntimeConfirmText(rt, "evening"))) return;
        await App.installCutRuntimeOnce({
          onProgress: (txt) => evStatus(txt),
          logPrefix: "[晚報剪輯]",
        });
      }
      if (evCutStopping) {
        evStatus(L.formatEveningCutSummary({ cancelled: true }), false);
        logDecision("[晚報剪輯] 已於啟動前緊急停止");
        return;
      }
      evStatus(`晚報剪輯中（${date}，共 ${groups.length} 支）：正在定位主播與 SOT…`);
      logDecision(`[晚報剪輯] 開始 ${date}（${groups.length} 支）`);
      stopProgress = await listen("evening-cut-progress", (e) => {
        if (e.payload) evStatus(`晚報剪輯中：${e.payload}`);
      });
      const res = await invoke("cut_evening", { date });
      if (res?.cancelled) {
        evCutOutDir = res.output_dir || evCutOutDir;
        const msg = L.formatEveningCutSummary(res);
        evStatus(msg, false);
        logDecision("[晚報剪輯] 已緊急停止");
        return;
      }
      evCutOutDir = res.output_dir || "";
      const msg = L.formatEveningCutSummary(res);
      const hasWarn = Boolean(res.warning || (Array.isArray(res.still_recording) && res.still_recording.length > 0));
      evStatus(msg, hasWarn);
      logDecision(`[晚報剪輯] ${msg}`);
    } catch (err) {
      const msg = `⚠ 晚報剪輯失敗：${err}`;
      evStatus(msg, true);
      logDecision(`[晚報剪輯] 失敗：${err}`);
    } finally {
      if (stopProgress) stopProgress();
      evCutRun = false;
      evCutStopping = false;
      renderEveningOutput();
    }
  }

  async function cancelEveningCut() {
    if (!evCutRun || evCutStopping) return;
    evCutStopping = true;
    renderEveningOutput();
    evStatus("⏹ 正在緊急停止晚報剪輯與轉檔…");
    logDecision("[晚報剪輯] 使用者按下緊急停止");
    try {
      await invoke("cut_evening_cancel");
    } catch (err) {
      evCutStopping = false;
      renderEveningOutput();
      const msg = `⚠ 緊急停止晚報剪輯失敗：${err}`;
      evStatus(msg, true);
      logDecision(`[晚報剪輯] 緊急停止失敗：${err}`);
    }
  }

  function eveningCardHtml(item) {
    const safeId = escapeHtml(item.id);
    const statusLabel = EV_STATUS_LABEL[item.status] ?? "尚未比對";
    const statusClass = escapeHtml(L.eveningStatusClass(item.status));
    const marker = (item.marker ?? "").trim();
    return `
      <div class="card ${item.included ? "ev-hit" : "ev-miss"} ${item.collapsed === false ? "" : "collapsed"}" data-id="${safeId}">
        <div class="card-head">
          <button class="collapse-toggle ev-collapse" data-id="${safeId}" title="展開／收合">${item.collapsed === false ? "▼" : "▶"}</button>
          <label class="include-toggle">
            <input type="checkbox" class="ev-include" data-id="${safeId}" ${item.included ? "checked" : ""} />
            列入
          </label>
          <span class="c-time mono">${escapeHtml(item.time)}</span>
          <span class="slug mono" title="${escapeHtml(item.matchedLine ?? "")}">${escapeHtml(item.slug)}</span>
          <span class="c-style">${escapeHtml(item.style)}</span>
          <span class="head-rest">
          <span class="badge ${statusClass}" title="${escapeHtml(item.matchedLine ?? "")}">${escapeHtml(statusLabel)}</span>
          ${marker ? `<span class="badge marker">${escapeHtml(marker)}</span>` : ""}
          ${item.collapsed === false ? "" : `<span class="peek">${escapeHtml(item.title)}</span>`}
          </span>
        </div>
        <div class="card-body">
          <div class="field">
            <label>標題</label>
            <input type="text" class="ev-title" data-id="${safeId}" value="${escapeHtml(item.title)}" />
          </div>
          ${item.matchedLine ? `<div class="muted">協作文件：${escapeHtml(item.matchedLine)}</div>` : ""}
        </div>
      </div>`;
  }

  function renderEveningOutput() {
    const opts = evOutputOpts();
    const text = L.buildEveningText(evItems, opts);
    const groups = L.eveningGroups(evItems);
    el("evPreview").innerHTML = groups
      .map((group, g) => {
        const key = L.groupKey(group);
        const titleText = L.buildEveningGroupTitle(group, opts);
        const bodyText = L.buildEveningGroupBody(group, opts);
        const titleCopyLabel = groups.length > 1 ? `複製第 ${g + 1} 組標題` : "複製標題";
        const bodyCopyLabel = groups.length > 1 ? `複製第 ${g + 1} 組內文` : "複製內文";
        return `
          <div class="ev-group" data-key="${escapeHtml(key)}">
            <div class="ev-group-head">
              <span>${groups.length > 1 ? `第 ${g + 1} 組・` : ""}${group.length} 則</span>
            </div>
            <div class="ev-part ev-part-title">
              <div class="ev-part-head">
                <span class="ev-part-label">標題</span>
                <button type="button" class="ev-icon-copy ev-part-copy" data-key="${escapeHtml(key)}" data-part="title" data-label="${escapeHtml(titleCopyLabel)}" title="${escapeHtml(titleCopyLabel)}" aria-label="${escapeHtml(titleCopyLabel)}">${COPY_ICON_SVG}</button>
              </div>
              <pre class="ev-pre ev-pre-title">${escapeHtml(titleText)}</pre>
            </div>
            <div class="ev-part ev-part-body">
              <div class="ev-part-head">
                <span class="ev-part-label">內文</span>
                <button type="button" class="ev-icon-copy ev-part-copy" data-key="${escapeHtml(key)}" data-part="body" data-label="${escapeHtml(bodyCopyLabel)}" title="${escapeHtml(bodyCopyLabel)}" aria-label="${escapeHtml(bodyCopyLabel)}">${COPY_ICON_SVG}</button>
              </div>
              <pre class="ev-pre ev-pre-body">${escapeHtml(bodyText)}</pre>
            </div>
          </div>`;
      })
      .join("");
    const btn = el("evGenKeywordsBtn");
    btn.disabled = !S.hasApiKey || evGroupRun || groups.length === 0;
    btn.textContent = evGroupRun ? "產生中…" : groups.length > 1 ? `產生關鍵字（${groups.length} 組）` : "產生關鍵字";
    btn.title = S.hasApiKey
      ? "替清單每一組產生關鍵字：一組送一次請求，整組的標題一起送"
      : "尚未設定 Gemini API key，請到設定頁輸入";
    const cutBtn = el("evCutBtn");
    cutBtn.disabled = evCutRun || groups.length === 0;
    cutBtn.textContent = evCutRun ? "剪輯中…" : groups.length > 1 ? `剪輯晚報（${groups.length} 支）` : "剪輯晚報";
    const stopBtn = el("evCutStopBtn");
    if (stopBtn) {
      stopBtn.classList.toggle("hidden", !evCutRun);
      stopBtn.disabled = !evCutRun || evCutStopping;
      stopBtn.textContent = evCutStopping ? "停止中…" : "⏹ 緊急停止";
    }
    el("evOpenCutDirBtn").classList.toggle("hidden", !evCutOutDir);
    el("evSlugs").textContent = L.buildEveningSlugList(evItems);
    el("evOutput").classList.toggle("hidden", !text);
    el("evSaveBtn").disabled = !text;
  }

  function renderEvening() {
    const ordered = L.sortByTime(evItems);
    const visible = [...ordered.filter((i) => i.included), ...ordered.filter((i) => !i.included)];
    el("evList").innerHTML = visible.map(eveningCardHtml).join("");
    el("evEmptyState").classList.toggle("hidden", evItems.length > 0);
    el("evClearBtn").disabled = evItems.length === 0;
    renderEveningOutput();
  }

  function initEvening() {
    el("evPreview").addEventListener("click", async (e) => {
      const copyBtn = e.target.closest(".ev-part-copy");
      if (!copyBtn) return;
      const group = L.findEveningGroupByKey(evItems, copyBtn.dataset.key);
      if (!group) return;
      const copyText = L.buildEveningCopyText(group, copyBtn.dataset.part, evOutputOpts());
      try {
        await navigator.clipboard.writeText(copyText);
      } catch (err) {
        evStatus(`⚠ 複製失敗：${err}`, true);
        return;
      }
      clearTimeout(copyBtn._copyTimer);
      copyBtn.classList.add("copied");
      copyBtn.innerHTML = CHECK_ICON_SVG;
      copyBtn.title = "已複製";
      copyBtn.setAttribute("aria-label", "已複製");
      const restoreLabel = copyBtn.dataset.label || (copyBtn.dataset.part === "title" ? "複製標題" : "複製內文");
      copyBtn._copyTimer = setTimeout(() => {
        if (!copyBtn.isConnected) return;
        copyBtn.classList.remove("copied");
        copyBtn.innerHTML = COPY_ICON_SVG;
        copyBtn.title = restoreLabel;
        copyBtn.setAttribute("aria-label", restoreLabel);
      }, 1200);
    });

    el("evList").addEventListener("input", (e) => {
      const t = e.target;
      if (!t.classList.contains("ev-title")) return;
      const item = evItems.find((i) => i.id === t.dataset.id);
      if (!item) return;
      item.title = t.value;
      renderEveningOutput();
      saveEveningSoon();
    });

    el("evList").addEventListener("change", (e) => {
      const cb = e.target.closest(".ev-include");
      if (!cb) return;
      const item = evItems.find((i) => i.id === cb.dataset.id);
      if (item) item.included = cb.checked;
      renderEvening();
      saveEveningSoon();
    });

    el("evList").addEventListener("click", (e) => {
      const btn = e.target.closest(".ev-collapse");
      if (!btn) return;
      const item = evItems.find((i) => i.id === btn.dataset.id);
      if (!item) return;
      item.collapsed = item.collapsed === false;
      renderEvening();
    });

    el("modeScriptBtn").addEventListener("click", () => setMode("script"));
    el("modeEveningBtn").addEventListener("click", () => setMode("evening"));
    el("modeCutBtn").addEventListener("click", () => setMode("cut"));
    el("evImportBtn").addEventListener("click", importEvening);
    el("evRecordsBtn").addEventListener("click", importEveningFromRecords);
    el("evOpenCollabBtn").addEventListener("click", () => App.openCollab(el("evStatus")));
    el("evGenKeywordsBtn").addEventListener("click", generateEveningGroupKeywords);
    el("evCutBtn").addEventListener("click", runEveningCut);
    el("evCutStopBtn").addEventListener("click", cancelEveningCut);
    el("evOpenCutDirBtn").addEventListener("click", async () => {
      if (!evCutOutDir) return;
      try {
        await invoke("cut_reveal", { path: evCutOutDir });
      } catch (err) {
        evStatus(`⚠ 開啟晚報資料夾失敗：${err}`, true);
      }
    });
    el("evClearBtn").addEventListener("click", () => {
      evItems = [];
      evGroupTags = {};
      el("evStatus").classList.add("hidden");
      renderEvening();
      saveEveningSoon();
    });
    el("evAnchor").addEventListener("change", () => { renderEveningOutput(); saveEveningSoon(); });
    el("evDate").addEventListener("change", () => {
      if (evItems.length > 0 && el("evDate").value !== evItemsDate) {
        evItems.forEach((i) => { i.status = null; i.matchedLine = null; i.included = false; });
        evStatus(`日期已改為 ${el("evDate").value}，請按「抓晚報稿」重新抓取並比對。`);
        renderEvening();
      } else {
        renderEveningOutput();
      }
      saveEveningSoon();
    });
    el("evSaveBtn").addEventListener("click", async () => {
      const opts = evOutputOpts();
      await invoke("save_text_file", {
        defaultName: `${opts.anchor}晚報_${L.mmddOf(opts.date)}.txt`,
        content: L.buildEveningExport(evItems, opts),
      });
    });
    window.addEventListener("beforeunload", () => { if (evSaveTimer) saveEveningNow(); });
  }

  Object.assign(App, {
    setMode,
    applyEveningConfig,
    loadEvening,
    renderEvening,
    initEvening,
  });
})(window);
