/**
 * 晚報模式：模式切換、晚報設定／狀態存取、從紀錄或資料夾匯入、比對當天、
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
    runKeywordBatch,
  } = App;

  let evItems = [];
  let evGroupTags = {};
  const evEditingTagKeys = new Set();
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
    not_found: "當天區塊沒有",
    note_no_upload: "備註勿上網",
    style_excluded: "樣式不上晚報",
    special_excluded: "排除不上晚報",
  };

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
      evEditingTagKeys.clear();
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
          : `⚠ 比對失敗：${msg}${silent ? "（請先「開啟協作工具」再按「比對當天」）" : ""}`,
        true,
      );
    }
  }

  async function generateEveningKeywords(targets) {
    if (targets.length === 0) return;
    const { batch, remaining } = L.splitKeywordRun(targets, S.keywordMaxPerRun);
    await runKeywordBatch({
      batch,
      list: evItems,
      render: renderEvening,
      onResults: (results) => {
        const failed = results.filter((r) => !r.keywords);
        if (failed.some((r) => L.isRateLimitError(r.error))) {
          evStatus(`⚠ 已達 Gemini 每分鐘請求上限：${failed.length} 則沒產生成功，請等約一分鐘後再按一次。`, true);
        } else if (remaining > 0) {
          evStatus(`本次已送出 ${batch.length} 則，還有 ${remaining} 則，請等約一分鐘後再按一次「產生關鍵字」。`);
        }
      },
      onBatchError: (err) => evStatus(`⚠ 產生關鍵字失敗：${err}`, true),
    });
    saveEveningSoon();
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
      header: L.buildEveningGroupHead(group, opts).split("\n")[0],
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
          evGroupTags[key] = { auto: r.keywords, manual: evGroupTags[key]?.manual ?? null };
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
      if (failed.length === 0) evEditingTagKeys.clear();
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
      const rt = await invoke("cut_runtime_status");
      const step = L.cutRuntimeStep(rt);
      if (step === "unavailable") {
        evStatus(L.cutRuntimeUnavailableText(rt), true);
        return;
      }
      if (step === "download") {
        if (!window.confirm(L.cutRuntimeConfirmText(rt, "evening"))) return;
        const stopDl = await listen("cut-runtime-progress", (e) => {
          evStatus(L.cutRuntimeProgressText(e.payload));
        });
        try {
          logDecision("[晚報剪輯] 下載剪輯元件");
          await invoke("cut_runtime_install");
          logDecision("[晚報剪輯] 剪輯元件下載完成");
        } finally {
          stopDl();
        }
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
          <span class="c-group"></span>
          <span class="head-rest">
          <span class="badge ${statusClass}" title="${escapeHtml(item.matchedLine ?? "")}">${escapeHtml(statusLabel)}</span>
          ${marker ? `<span class="badge marker">${escapeHtml(marker)}</span>` : ""}
          ${item.collapsed === false ? "" : `<span class="peek">${escapeHtml(item.title)}</span>`}
          <span class="file-name">${escapeHtml(item.fileName)}</span>
          </span>
        </div>
        <div class="card-body">
          <div class="field">
            <label>標題</label>
            <input type="text" class="ev-title" data-id="${safeId}" value="${escapeHtml(item.title)}" />
          </div>
          <div class="field">
            <label>關鍵字（輔助用，不會進清單；清單的 hashtag 行由「產生關鍵字」逐組產生）</label>
            <div class="keywords-row">
              <input type="text" class="ev-keywords" data-id="${safeId}" value="${escapeHtml(item.keywords)}" placeholder="#關鍵字1 #關鍵字2 #關鍵字3 #關鍵字4" />
              <button class="ev-gen-one" data-id="${safeId}" ${!S.hasApiKey || item.keywordStatus === "loading" ? "disabled" : ""}>
                ${item.keywordStatus === "loading" ? "產生中…" : "產生關鍵字"}
              </button>
            </div>
            ${item.keywordStatus === "error" ? `<div class="w">⚠ 產生失敗：${escapeHtml(item.keywordError)}</div>` : ""}
          </div>
          ${item.matchedLine ? `<div class="muted">協作文件：${escapeHtml(item.matchedLine)}</div>` : ""}
        </div>
      </div>`;
  }

  function groupTagInputHtml(group) {
    const key = L.groupKey(group);
    const entry = evGroupTags[key];
    const value = entry?.manual ?? L.groupTagLine(entry);
    return `<input type="text" class="ev-tagline" data-key="${escapeHtml(key)}" value="${escapeHtml(value)}"
      placeholder="輸入這組的 hashtag（例：#烏龜翻#牛肉麵），按 Enter 完成" />`;
  }

  function renderEveningOutput() {
    const opts = evOutputOpts();
    const text = L.buildEveningText(evItems, opts);
    const groups = L.eveningGroups(evItems);
    el("evPreview").innerHTML = groups
      .map((group, g) => {
        const key = L.groupKey(group);
        const editing = evEditingTagKeys.has(key);
        const fullText = L.buildEveningGroupText(group, opts);
        return `
          <div class="ev-group" data-key="${escapeHtml(key)}">
            <div class="ev-group-head">
              <span>${groups.length > 1 ? `第 ${g + 1} 組・` : ""}${group.length} 則</span>
              <span class="ev-group-actions">
                <button type="button" class="ev-group-btn ev-group-edit" data-key="${escapeHtml(key)}">${editing ? "完成" : "編輯關鍵字"}</button>
                <button type="button" class="ev-group-btn ev-group-copy" data-key="${escapeHtml(key)}">複製這組</button>
              </span>
            </div>
            <pre class="ev-pre">${escapeHtml(fullText)}</pre>
            ${editing ? groupTagInputHtml(group) : ""}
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
    el("evCopyBtn").disabled = !text;
    el("evSaveBtn").disabled = !text;
  }

  function renderEvening() {
    const ordered = L.sortByTime(evItems);
    const visible = [...ordered.filter((i) => i.included), ...ordered.filter((i) => !i.included)];
    el("evList").innerHTML = visible.map(eveningCardHtml).join("");
    el("evEmptyState").classList.toggle("hidden", evItems.length > 0);
    el("evClearBtn").disabled = evItems.length === 0;
    el("evCompareBtn").disabled = evItems.length === 0;
    renderEveningOutput();
  }

  function initEvening() {
    el("evPreview").addEventListener("input", (e) => {
      const input = e.target.closest(".ev-tagline");
      if (!input) return;
      const key = input.dataset.key;
      const entry = evGroupTags[key] ?? { auto: [], manual: null };
      entry.manual = input.value.trim() === "" ? null : input.value;
      evGroupTags[key] = entry;
      const opts = evOutputOpts();
      const group = L.findEveningGroupByKey(evItems, key);
      const pre = input.closest(".ev-group")?.querySelector(".ev-pre");
      if (group && pre) {
        pre.textContent = L.buildEveningGroupText(group, opts);
      }
      const copyable = L.buildEveningText(evItems, opts);
      el("evCopyBtn").disabled = !copyable;
      el("evSaveBtn").disabled = !copyable;
      saveEveningSoon();
    });

    el("evPreview").addEventListener("keydown", (e) => {
      const input = e.target.closest(".ev-tagline");
      if (!input) return;
      if ((e.key === "Enter" || e.key === "Escape") && !e.isComposing) {
        e.preventDefault();
        evEditingTagKeys.delete(input.dataset.key);
        renderEveningOutput();
      }
    });

    el("evPreview").addEventListener("click", async (e) => {
      const copyBtn = e.target.closest(".ev-group-copy");
      if (copyBtn) {
        const group = L.findEveningGroupByKey(evItems, copyBtn.dataset.key);
        if (!group) return;
        await navigator.clipboard.writeText(L.buildEveningGroupText(group, evOutputOpts()));
        copyBtn.textContent = "已複製！";
        setTimeout(() => { if (copyBtn.isConnected) copyBtn.textContent = "複製這組"; }, 1200);
        return;
      }
      const editBtn = e.target.closest(".ev-group-edit");
      if (editBtn) {
        const key = editBtn.dataset.key;
        const willEdit = !evEditingTagKeys.has(key);
        if (willEdit) evEditingTagKeys.add(key);
        else evEditingTagKeys.delete(key);
        renderEveningOutput();
        if (willEdit) {
          const input = [...el("evPreview").querySelectorAll(".ev-tagline")].find((n) => n.dataset.key === key);
          if (input) {
            input.focus();
            const len = input.value.length;
            input.setSelectionRange(len, len);
          }
        }
      }
    });

    el("evList").addEventListener("input", (e) => {
      const t = e.target;
      if (!t.classList.contains("ev-title") && !t.classList.contains("ev-keywords")) return;
      const item = evItems.find((i) => i.id === t.dataset.id);
      if (!item) return;
      if (t.classList.contains("ev-title")) item.title = t.value;
      else item.keywords = t.value;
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
      const btn = e.target.closest(".ev-collapse, .ev-gen-one");
      if (!btn) return;
      const item = evItems.find((i) => i.id === btn.dataset.id);
      if (!item) return;
      if (btn.classList.contains("ev-collapse")) {
        item.collapsed = item.collapsed === false;
        renderEvening();
      } else {
        generateEveningKeywords([item]);
      }
    });

    el("modeScriptBtn").addEventListener("click", () => setMode("script"));
    el("modeEveningBtn").addEventListener("click", () => setMode("evening"));
    el("modeCutBtn").addEventListener("click", () => setMode("cut"));
    el("evImportBtn").addEventListener("click", importEvening);
    el("evRecordsBtn").addEventListener("click", importEveningFromRecords);
    el("evOpenCollabBtn").addEventListener("click", () => App.openCollab(el("evStatus")));
    el("evCompareBtn").addEventListener("click", () => compareEvening());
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
      evEditingTagKeys.clear();
      el("evStatus").classList.add("hidden");
      renderEvening();
      saveEveningSoon();
    });
    el("evAnchor").addEventListener("change", () => { renderEveningOutput(); saveEveningSoon(); });
    el("evDate").addEventListener("change", () => {
      if (evItems.length > 0 && el("evDate").value !== evItemsDate) {
        evItems.forEach((i) => { i.status = null; i.matchedLine = null; i.included = false; });
        evStatus(`日期已改為 ${el("evDate").value}，請按「比對當天」重新比對。`);
        renderEvening();
      } else {
        renderEveningOutput();
      }
      saveEveningSoon();
    });
    el("evCopyBtn").addEventListener("click", async () => {
      await navigator.clipboard.writeText(L.buildEveningText(evItems, evOutputOpts()));
      const btn = el("evCopyBtn");
      btn.textContent = "已複製！";
      setTimeout(() => { btn.textContent = "複製清單"; }, 1200);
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
