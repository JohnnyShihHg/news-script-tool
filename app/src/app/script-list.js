/**
 * 文稿頁：資料夾匯入／清空、清單與右側編輯欄渲染、選取光影、排序與篩選、
 * 標點校正、關鍵字批次與冷卻、以及手動複製／存檔／寫回協作文件。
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
    escapeHtml,
    hideProgress,
    logDecision,
    runKeywordBatch,
    dateHeaderWritten,
    outputFieldsOf,
    buildOutput,
  } = App;

  let selectedId = null;
  let lastSelectedId = null;
  let lastListRowsHtml = "";
  let lastEditorHtml = "";
  let selectedByUser = false;
  let visibleOrder = [];
  let glideFor = null;
  const reduceMotion = window.matchMedia("(prefers-reduced-motion: reduce)");
  let listSort = { key: "time", dir: "desc" };
  const COOLDOWN_MS = 60_000;

  function renderDiff(before, after) {
    if (before === after) return null;
    return `<div class="diff-box"><span class="diff-old">${escapeHtml(before)}</span>\n<span class="diff-new">${escapeHtml(after)}</span></div>`;
  }

  async function importConfiguredFolder() {
    if (!S.currentFolder) {
      await App.openSettings();
      el("settingsStatus").textContent = "請先設定「預設匯入資料夾」並儲存，之後按「匯入資料夾」就會直接匯入。";
      el("defaultFolderInput")?.focus();
      return;
    }
    await importFolder(S.currentFolder);
  }

  async function importFolder(folder) {
    setCurrentFolder(folder);
    try {
      const summary = await invoke("import_folder", { folder });
      loadSummary(summary);
      await runAutoPipeline();
    } catch (err) {
      el("folderLabel").textContent = `${folder}（匯入失敗：${err}）`;
    }
  }

  function setCurrentFolder(folder) {
    S.currentFolder = folder;
    el("folderLabel").textContent = folder;
    el("clearFolderBtn").disabled = !folder;
    el("importBtn").title = folder ? `匯入：${folder}` : "請先到設定綁定預設匯入資料夾";
  }

  function clearCards() {
    clearCooldown();
    S.items = [];
    selectedId = null;
    selectedByUser = false;
    S.inewsVersions = new Map();
    App.hideInewsConfirm();
    S.hasCompared = false;
    lastListRowsHtml = "";
    lastEditorHtml = "";
    lastSelectedId = null;
    el("listRows").innerHTML = "";
    el("editor").innerHTML = `<div class="editor-empty">還沒有稿件。</div>`;
    placeGlide();
    updateStatsFromItems();
    updateOutputButtons();
    setBanner("compareStatus", "");
    el("funnel").classList.add("hidden");
    updateKeywordButton();
    hideProgress();
  }

  async function clearFolder() {
    if (!S.currentFolder) return;
    const ok = window.confirm(`確定要永久刪除「${S.currentFolder}」內所有 .txt 檔案嗎？此動作無法復原。`);
    if (!ok) return;
    const btn = el("clearFolderBtn");
    btn.disabled = true;
    try {
      const deleted = await invoke("clear_folder", { folder: S.currentFolder });
      window.alert(`已刪除 ${deleted} 個 .txt 檔案。`);
      clearCards();
    } catch (err) {
      window.alert(`清空資料夾失敗：${err}`);
    } finally {
      btn.disabled = !S.currentFolder;
    }
  }

  async function runAutoPipeline() {
    if (S.items.length === 0) return;
    let compared = false;
    try {
      await App.compareWithCollabDoc({ silent: true });
      compared = S.hasCompared;
    } catch (err) {
      console.warn("匯入後自動比對略過（協作工具未就緒）", err);
      compared = false;
    }
    if (!compared) {
      setBanner(
        "compareStatus",
        "已匯入。尚未比對（協作工具視窗還沒開），請先點「開啟協作工具」再按「比對」，以免重複寫入。",
      );
    }
    updateKeywordButton();
  }

  function keywordTargets() {
    return L.selectKeywordTargets(S.items, S.noUploadLabel).filter((i) => !beforeWriteStartShow(i));
  }

  function beforeWriteStart(now = new Date()) {
    return L.isBeforeWriteStart(now.getHours() * 60 + now.getMinutes(), S.inewsCfg);
  }

  function beforeWriteStartShow(item) {
    return L.isBeforeWriteStartShow(item, S.inewsCfg);
  }

  function updateStatsFromItems() {
    const count = (b) => S.items.filter((i) => i.bucket === b).length;
    el("statPassed").textContent = count("passed");
    el("statUnknown").textContent = count("unknown");
    el("statManual").textContent = count("manual");
    el("statFiltered").textContent = count("filtered");
    el("statFailed").textContent = count("failed");
    el("summary").classList.toggle("hidden", S.items.length === 0);
    el("listHead").classList.toggle("hidden", S.items.length === 0);
    el("emptyState").classList.toggle("hidden", S.items.length > 0);
    el("clearCardsBtn").disabled = S.items.length === 0;
    el("compareBtn").disabled = S.items.length === 0;
  }

  function loadSummary(summary) {
    S.hasCompared = false;
    clearCooldown();
    S.items = summary.inews ? L.inewsItemsFromSummary(summary) : summary.entries.map(L.itemFromDto);
    App.rememberInewsVersions(summary);
    S.items = L.sortByTime(S.items);
    updateStatsFromItems();
    renderFunnel();
    render();
  }

  function outgoingItems() {
    return L.outgoingItems(S.items);
  }

  function updateOutputButtons() {
    const none = outgoingItems().length === 0;
    el("copyBtn").disabled = none;
    el("saveBtn").disabled = none;
    el("writeBackBtn").disabled = none;
  }

  function renderFunnel() {
    updateOutputButtons();
    const node = el("funnel");
    const { pending, skipped, outgoing } = L.computeFunnel(S.items);
    if (pending === 0) {
      node.classList.add("hidden");
      return;
    }
    node.classList.remove("hidden");
    node.innerHTML =
      `<span class="funnel-step"><span class="funnel-num">${pending}</span> 則待處理</span>` +
      (skipped > 0
        ? `<span class="funnel-arrow">→</span><span class="funnel-step skip"><span class="funnel-num">${skipped}</span> 則略過</span>`
        : "") +
      `<span class="funnel-arrow">→</span>` +
      `<span class="funnel-step out"><span class="funnel-num">${outgoing}</span> 則寫入</span>` +
      (S.hasCompared ? "" : `<span class="muted">（尚未比對，數字未扣除文件中已有的）</span>`);
  }

  function cardHtml(item) {
    const { dto, kind, bucket, id } = item;
    const fields = dto[kind] ?? dto;
    const badgeLabel = {
      Passed: "通過",
      UnknownStyle: "未知樣式",
      NeedsManualContent: "待補稿",
      FilteredByStyle: "已濾除",
      ParseFailed: "解析失敗",
    }[kind];
    const titleDiff = renderDiff(fields.raw_title, fields.raw_title !== undefined ? item.title : "");
    const bodyDiff = renderDiff(fields.raw_body, fields.raw_body !== undefined ? item.body : "");
    const hasDiff = !!(fields.raw_title || fields.raw_body);
    const matchLabel = L.matchLabelOf(item);
    const matchClass = item.alreadyInDoc ? "removed" : item.matchStatus;
    const marker = (item.slug_marker ?? "").trim();
    const noUpload = L.isNoUpload(item, S.noUploadLabel);
    const hold = L.holdLabel(item);

    const safeId = escapeHtml(id);
    const safeBucket = escapeHtml(bucket);
    const safeMatchClass = escapeHtml(matchClass ?? "");
    const safeBadgeLabel = escapeHtml(badgeLabel ?? "");

    const badges = `
      <span class="badge ${safeBucket}">${safeBadgeLabel}</span>
      ${marker ? `<span class="badge marker">${escapeHtml(marker)}</span>` : ""}
      ${matchLabel ? `<span class="badge ${safeMatchClass}" title="${escapeHtml(item.matchedLine ?? "")}">${escapeHtml(matchLabel)}</span>` : ""}
      ${item.crossDay ? `<span class="badge marker" title="${escapeHtml(item.matchedLine ?? "")}">前一天已上傳的重播</span>` : ""}
      ${hold ? `<span class="badge ${item.inews.hold === "suspect" ? "failed" : "marker"}">${escapeHtml(hold)}</span>` : ""}
      ${item.inews?.recheck ? `<span class="badge marker">複查補寫</span>` : ""}
      ${item.inews?.manual ? `<span class="badge manual-badge" title="從「搜尋 rundown」手動載入，換節次後清掉">手動載入</span>` : ""}`;
    const selected = id === selectedId;
    const tone = L.rowTone(item);
    const safeTone = escapeHtml(tone);

    const row = `
      <div class="card ${safeBucket} ${selected ? "selected" : ""} tone-${safeTone} ${item.inews?.manual ? "manual-loaded" : ""}" data-bucket="${safeBucket}" data-id="${safeId}">
        <div class="card-head">
          <span class="sel-mark" aria-hidden="true">${selected ? "▶" : ""}</span>
          <label class="include-toggle" title="輸出：勾了就會寫進協作文件">
            <input type="checkbox" class="include-cb" data-id="${safeId}" ${item.included ? "checked" : ""} />
            ${tone === "out" ? `<span class="send-arrow" role="img" aria-label="準備寫入" title="準備寫入"></span>` : ""}
          </label>
          <span class="c-time mono">${escapeHtml(fields.time)}</span>
          <span class="slug mono" title="${escapeHtml(item.matchedLine ?? "")}">${escapeHtml(fields.slug)}</span>
          <span class="c-style">${escapeHtml(fields.style)}</span>
          <span class="c-group">${escapeHtml(fields.group)}</span>
          <span class="head-rest">
          ${badges}
          <span class="peek">${escapeHtml(item.title)}</span>
          </span>
        </div>
      </div>`;

    const editor = `
      <div class="editor-head">
        <div class="editor-slug mono" title="${escapeHtml(item.matchedLine ?? "")}">${escapeHtml(fields.slug)}</div>
        <div class="editor-meta"><span class="mono">${escapeHtml(fields.time)}</span><span>${escapeHtml(fields.style)}</span><span>${escapeHtml(fields.group)}</span>${badges}</div>
        ${item.matchedLine ? `<div class="editor-line mono" title="協作文件裡找到的那一行">${escapeHtml(item.matchedLine)}</div>` : ""}
        ${hasDiff ? `<div class="editor-file"><button class="diff-toggle" data-id="${safeId}">顯示轉換前後</button></div>` : ""}
      </div>
      <div class="editor-body">
        <div class="field">
          <label>標題</label>
          <input type="text" class="edit-title" data-id="${safeId}" value="${escapeHtml(item.title)}" />
        </div>
        <div id="diff-title-${safeId}" class="diff-box hidden">${titleDiff ?? "（標點未變動）"}</div>
        <div class="field">
          <div class="field-label-row">
            <label>內文</label>
            <button class="normalize-btn" data-id="${safeId}" ${item.normalizing ? "disabled" : ""}
              title="匯入時的標點正規化只跑一次；這裡手動打的或貼上的字要自己按這個才會套用同一套規則（標題＋內文）。">
              ${item.normalizing ? "校正中…" : "校正標點"}
            </button>
          </div>
          <textarea class="edit-body" data-id="${safeId}">${escapeHtml(item.body)}</textarea>
          ${item.normalizeWarnings && item.normalizeWarnings.length ? `
            <div class="warnings">
              ${item.normalizeWarnings.map((w) => `<div class="w">⚠ ${escapeHtml(w)}</div>`).join("")}
            </div>` : ""}
        </div>
        <div id="diff-body-${safeId}" class="diff-box hidden">${bodyDiff ?? "（標點未變動）"}</div>
        <div class="field">
          <label>關鍵字（空格分隔）</label>
          <div class="keywords-row">
            <input type="text" class="edit-keywords" data-id="${safeId}" value="${escapeHtml(item.keywords)}" placeholder="#關鍵字1 #關鍵字2 #關鍵字3 #關鍵字4" />
            <button class="gen-keywords-btn" data-id="${safeId}" ${!S.hasApiKey || item.keywordStatus === "loading" ? "disabled" : ""}>
              ${item.keywordStatus === "loading" ? "產生中…" : "產生關鍵字"}
            </button>
          </div>
          ${item.keywordStatus === "error" ? `<div class="w">⚠ 產生失敗：${escapeHtml(item.keywordError)}</div>` : ""}
          ${noUpload ? `<div class="muted">${escapeHtml(marker)}，批次產生會略過（不上網的稿子用不到關鍵字，也不占每分鐘額度）。要的話按上面那顆按鈕單獨產生。</div>` : ""}
        </div>
        ${fields.warnings && fields.warnings.length ? `
          <div class="warnings">
            ${fields.warnings.map((w) => `<div class="w">⚠ ${escapeHtml(w)}</div>`).join("")}
          </div>` : ""}
      </div>`;

    return { row, editor };
  }

  function placeGlide() {
    const glide = el("selGlide");
    const row = el("listRows").querySelector(".card.selected");
    if (!row) {
      glide.classList.remove("show");
      glideFor = null;
      return;
    }
    const first = !glide.classList.contains("show");
    if (first) glide.classList.add("instant");
    glide.style.transform = `translateY(${row.offsetTop}px)`;
    glide.style.height = `${row.offsetHeight}px`;
    glide.classList.add("show");
    if (first) {
      void glide.offsetWidth;
      glide.classList.remove("instant");
    }
    if (glideFor !== null && glideFor !== row.dataset.id && !reduceMotion.matches) {
      glide.querySelector(".glide-inner").animate(
        [
          { transform: "scale(0.97, 0.8)", opacity: 0.6 },
          { transform: "scale(1.012, 1.06)", opacity: 1, offset: 0.65 },
          { transform: "scale(1, 1)", opacity: 1 },
        ],
        { duration: 460, easing: "cubic-bezier(.2, .8, .2, 1)" },
      );
    }
    glideFor = row.dataset.id;
  }

  function markSortHeads(rootEl, sort) {
    rootEl.querySelectorAll(".sort-th").forEach((b) => {
      const on = b.dataset.sort === sort.key;
      b.classList.toggle("on", on);
      b.dataset.dir = on ? sort.dir : "";
      b.setAttribute("aria-sort", on ? (sort.dir === "desc" ? "descending" : "ascending") : "none");
    });
  }

  function nextSort(sort, key) {
    if (sort.key === key) return { key, dir: sort.dir === "desc" ? "asc" : "desc" };
    return { key, dir: key === "time" ? "desc" : "asc" };
  }

  function isTypingInList() {
    const a = document.activeElement;
    const inCards = a && (el("list").contains(a) || el("editor").contains(a));
    return !!(inCards && (a.tagName === "TEXTAREA" || (a.tagName === "INPUT" && a.type === "text")));
  }

  function selectCard(id, { scroll = false } = {}) {
    if (!id) return;
    selectedByUser = true;
    if (id === selectedId) return;
    selectedId = id;
    render();
    if (scroll) {
      document.querySelector(`#list .card[data-id="${L.cssEscape(id)}"]`)?.scrollIntoView({ block: "nearest" });
    }
  }

  function selectCardDirect(id) {
    selectedId = id;
    selectedByUser = true;
  }

  function render() {
    if (S.inewsRoundActive && isTypingInList()) {
      S.renderDeferred = true;
      return;
    }
    S.renderDeferred = false;
    const shown = S.activeFilter === "all" ? S.items : S.items.filter((i) => i.bucket === S.activeFilter);
    const rows = L.rundownRows(shown, listSort);
    markSortHeads(el("listHead"), listSort);
    visibleOrder = rows.filter((r) => r.item).map((r) => r.item.id);
    if (!visibleOrder.includes(selectedId)) selectedByUser = false;
    if (!selectedByUser) selectedId = L.defaultSelection(rows.filter((r) => r.item).map((r) => r.item));
    const nextRowsHtml = rows
      .map((r) => (r.divider
        ? `<div class="rundown-divider"><span class="mono">==== ${escapeHtml(r.divider.slice(0, 2))} ====</span><span>${escapeHtml(r.divider)} 節</span></div>`
        : cardHtml(r.item).row))
      .join("");
    const listRowsEl = el("listRows");
    const listEl = el("list");
    const rowsChanged = nextRowsHtml !== lastListRowsHtml;
    if (rowsChanged) {
      const prevListTop = listEl.scrollTop;
      listRowsEl.innerHTML = nextRowsHtml;
      listEl.scrollTop = prevListTop;
      lastListRowsHtml = nextRowsHtml;
      listRowsEl.style.setProperty("--phase", `${-(Date.now() % 1400) / 1000}s`);
    }
    if (rowsChanged || selectedId !== lastSelectedId) {
      lastSelectedId = selectedId;
      placeGlide();
    }
    const sel = S.items.find((i) => i.id === selectedId);
    const nextEditorHtml = sel
      ? cardHtml(sel).editor
      : `<div class="editor-empty">${S.items.length ? "點左邊任一則稿，標題、內文、關鍵字會在這裡編輯。也可以用 ↑↓ 換。" : "還沒有稿件。"}</div>`;
    if (nextEditorHtml !== lastEditorHtml) {
      const editorEl = el("editor");
      const prevEditorTop = editorEl.scrollTop;
      editorEl.innerHTML = nextEditorHtml;
      editorEl.scrollTop = prevEditorTop;
      lastEditorHtml = nextEditorHtml;
    }

    updateKeywordButton();
    updateOutputButtons();
  }

  async function normalizeOne(id) {
    const item = S.items.find((i) => i.id === id);
    if (!item) return;
    item.normalizing = true;
    render();
    try {
      const [titleResult, bodyResult] = await Promise.all([
        invoke("normalize_text", { text: item.title, isTitle: true }),
        invoke("normalize_text", { text: item.body }),
      ]);
      item.title = titleResult.text;
      item.body = bodyResult.text;
      item.normalizeWarnings = [...titleResult.warnings, ...bodyResult.warnings];
    } catch (err) {
      item.normalizeWarnings = [`校正失敗：${err}`];
    }
    item.normalizing = false;
    render();
  }

  async function generateKeywordsForOne(id) {
    const item = S.items.find((i) => i.id === id);
    if (!item) return;
    item.keywordStatus = "loading";
    render();
    try {
      const words = await invoke("generate_keywords", { title: item.title, body: item.body, count: S.keywordCount });
      item.keywords = words.join(S.keywordSeparator);
      item.keywordStatus = "idle";
      item.keywordError = "";
    } catch (err) {
      item.keywordStatus = "error";
      item.keywordError = String(err);
    }
    render();
  }

  function updateKeywordButton() {
    const btn = el("genAllKeywordsBtn");
    if (!S.hasApiKey) {
      btn.disabled = true;
      btn.textContent = "產生關鍵字";
      btn.title = "尚未設定 Gemini API key，請到設定頁輸入";
      return;
    }
    const targets = keywordTargets();
    const { batch, remaining } = L.splitKeywordRun(targets, S.keywordMaxPerRun);
    btn.disabled = targets.length === 0;
    btn.textContent = targets.length === 0 ? "產生關鍵字" : `產生關鍵字（${batch.length}）`;
    btn.title =
      targets.length === 0
        ? "沒有需要產生關鍵字的稿件（已有關鍵字、未勾選，或已在文件中）"
        : remaining > 0
          ? `待產生 ${targets.length} 則，本次先送 ${batch.length} 則，剩下 ${remaining} 則等約一分鐘後再按一次`
          : `待產生 ${targets.length} 則`;
  }

  function clearCooldown() {
    if (S.cooldownTimer) clearInterval(S.cooldownTimer);
    S.cooldownTimer = null;
    el("cooldown")?.remove();
  }

  function startCooldown() {
    clearCooldown();
    const node = document.createElement("div");
    node.id = "cooldown";
    node.className = "cooldown";
    el("compareStatus").appendChild(node);
    const end = Date.now() + COOLDOWN_MS;
    const tick = () => {
      if (!node.isConnected) return clearCooldown();
      const left = Math.ceil((end - Date.now()) / 1000);
      if (left <= 0) {
        node.textContent = "✅ 可以再次送出";
        node.classList.add("done");
        clearInterval(S.cooldownTimer);
        S.cooldownTimer = null;
        return;
      }
      node.textContent = `⏳ 倒數 ${left} 秒後可再次送出`;
    };
    tick();
    S.cooldownTimer = setInterval(tick, 1000);
  }

  async function generateKeywordsForAllIncluded() {
    clearCooldown();
    const targets = keywordTargets();
    const { batch, remaining } = L.splitKeywordRun(targets, S.keywordMaxPerRun);
    const rateLimited = await generateKeywordsFor(batch);
    if (remaining > 0) {
      setBanner(
        "compareStatus",
        `本次已送出 ${batch.length} 則（避開 Gemini 每分鐘上限）。還有 ${remaining} 則未產生，` +
          `請等約一分鐘後再按一次「產生關鍵字」——已完成的不會重複消耗額度。`,
      );
    }
    if (remaining > 0 || rateLimited) startCooldown();
    updateKeywordButton();
  }

  async function generateKeywordsFor(targets) {
    return runKeywordBatch({
      batch: targets,
      list: S.items,
      render,
      onResults: (results) => reportRateLimit(results.filter((r) => !r.keywords).map((r) => r.error ?? ""), targets.length),
      onBatchError: (err) => reportRateLimit([String(err)], targets.length),
    });
  }

  function reportRateLimit(errors, attempted) {
    const hits = errors.filter(L.isRateLimitError);
    if (hits.length === 0) return false;
    setBanner(
      "compareStatus",
      `⚠ 已達 Gemini 每分鐘請求上限（429）：${attempted} 則中有 ${hits.length} 則沒產生成功。` +
        `請等約一分鐘後，再按「全部產生關鍵字」補跑（已成功的不會重複消耗額度）。`,
      "error",
    );
    return true;
  }

  async function prelistForWrite(outgoing) {
    S.prelistAttemptFor = "";
    if (!L.needsPrelist(S.prelistWanted, S.compareDay, S.prelistDoneFor)) return [];
    try {
      const list = await invoke("fetch_prelist");
      S.prelistAttemptFor = S.compareDay;
      return L.applyPrelist(list, outgoing, slugOf);
    } catch (err) {
      logDecision(`[預列] 讀不到預列清單，這次先不補：${err}`);
      return [];
    }
  }

  async function copyAll() {
    const text = buildOutput();
    await navigator.clipboard.writeText(text);
    const btn = el("copyBtn");
    const original = btn.textContent;
    btn.textContent = "已複製！";
    setTimeout(() => { btn.textContent = original; }, 1200);
  }

  async function saveAll() {
    const text = buildOutput();
    await invoke("save_text_file", { defaultName: "新聞文稿.txt", content: text });
  }

  async function writeBackToCollab() {
    if (L.isCollabRoomSwitchBlocked(S.collabRoomSwitch)) {
      const msg = L.collabRoomSwitchBlockedMessage(S.collabRoomSwitch);
      App.renderCollabRoomSwitchAlert?.();
      App.noteOnce("collab-room-switch-blocked", `[協作] ${msg}`);
      return;
    }
    const outgoing = outgoingItems();
    if (outgoing.length === 0) {
      window.alert("目前沒有勾選任何要輸出的稿件。");
      return;
    }
    const already = outgoing.filter((i) => (S.writtenSlugs.has(slugOf(i)) && !i.deletedFromDoc) || i.alreadyInDoc);
    if (already.length > 0) {
      const ok = window.confirm(
        `⚠ 這 ${already.length} 則稿件已經在協作文件裡了：\n\n` +
          already.map((i) => `・${slugOf(i)}`).join("\n") +
          `\n\n再寫一次會在文件裡出現兩份。確定仍要寫入嗎？`,
      );
      if (!ok) return;
    }
    if (!S.hasCompared) {
      const ok = window.confirm(
        "⚠ 還沒有跟協作工具文件比對過，無法得知這些稿件是不是已經在文件裡了。\n\n" +
          "建議先按「比對」再寫入，以免重複。仍要直接寫入嗎？",
      );
      if (!ok) return;
    }
    const text = buildOutput();
    if (!text.trim()) {
      window.alert("目前沒有勾選任何要輸出的稿件。");
      return;
    }
    const ok = window.confirm(
      `即將把 ${outgoing.length} 則稿件（共 ${text.split("\n").length} 行）附加到協作工具文件的「最下方」。\n\n` +
        (S.dateHeaderOwed ? `文件裡還沒有今天的日期分隔線，會先補上「${S.dateHeaderOwed}」。\n\n` : "") +
        `這會即時同步給所有正在編輯的同事，且不會刪除或覆蓋任何既有內容。\n\n確定要寫入嗎？`,
    );
    if (!ok) return;

    const btn = el("writeBackBtn");
    setBanner("compareStatus", "寫入中…");
    btn.disabled = true;
    try {
      const prelist = await prelistForWrite(outgoing);
      const writeAt = Date.now();
      const { parts, eventMetas, items: sentItems } = L.writePartsWithMeta(
        [{ items: outgoing }],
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
        logNote: `手動寫入 ${App.writeLogNote(outgoing, [])}`,
        eventMetas,
        manual: true,
      });
      const droppedSlugs = res.dropped_slugs ?? [];
      if (res.timed_out) {
        const droppedSet = new Set(droppedSlugs);
        for (const i of sentItems) {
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
              manual: true,
              refresh: L.isRefreshItem(i),
              key: L.writtenKey(i),
              hasMarker: Boolean(outputFieldsOf(i).slug_marker || i.prelisted),
              pendingLastShow: null,
              writeAt,
            });
          }
        }
        if (droppedSlugs.length) {
          App.inewsStatus(`寫入前重新比對，已略過文件裡已有的 ${droppedSlugs.length} 則：${droppedSlugs.join("、")}`, "warn");
        }
        setBanner(
          "compareStatus",
          "⏳ 寫入腳本已送出，但 10 秒內沒收到協作視窗的回覆，稿子可能已經寫進文件。下一輪會重新讀文件確認，不會重複寫。",
          "warn",
        );
        renderFunnel();
        render();
        return;
      }
      const wrote = Boolean(res.message);
      const msg = res.message ?? "整批都已經在文件裡了，這次沒有寫入。";
      if (droppedSlugs.length) {
        App.inewsStatus(`寫入前重新比對，已略過文件裡已有的 ${droppedSlugs.length} 則：${droppedSlugs.join("、")}`, "warn");
      }
      if (wrote) dateHeaderWritten();
      S.prelistDoneFor = L.prelistDoneAfterWrite(S.prelistDoneFor, S.prelistAttemptFor, wrote);
      const actualOutgoing = L.recordAutoWrite(outgoing, {
        writtenKeys: S.writtenKeys,
        writtenSlugs: S.writtenSlugs,
        writtenStories: S.writtenStories,
        writtenPrints: S.writtenPrints,
        writtenRefreshCounts: S.writtenRefreshCounts,
      }, slugOf, droppedSlugs);
      for (const i of actualOutgoing) {
        const s = slugOf(i);
        S.refreshArmed.delete(i.inews?.show ? `${i.inews.show}|${s}` : s);
      }
      L.noteWriteTimes(actualOutgoing, writeAt, S.writeSync, slugOf);
      App.saveWriteSession();
      if (wrote && actualOutgoing.length > 0) App.schedulePostWriteSyncCheck?.();
      if (wrote) App.noteWriteForStatusBar(actualOutgoing.length);
      setBanner(
        "compareStatus",
        !wrote
          ? `⏭ 文件裡已有這 ${outgoing.length} 則，未重複寫入：${msg}`
          : actualOutgoing.length > 0
            ? `✅ 已手動寫入 ${actualOutgoing.length} 則：${msg}`
            : `✅ ${msg}`,
      );
      renderFunnel();
      render();
    } catch (err) {
      setBanner("compareStatus", `⚠ 寫入失敗：${err}`, "error");
    } finally {
      updateOutputButtons();
    }
  }

  function initScriptList() {
    el("listHead").addEventListener("click", (e) => {
      const th = e.target.closest(".sort-th");
      if (!th) return;
      listSort = nextSort(listSort, th.dataset.sort);
      render();
    });

    el("editor").addEventListener("focusin", () => { selectedByUser = true; });
    for (const id of ["list", "editor"]) {
      el(id).addEventListener("focusout", () => {
        setTimeout(() => { if (S.renderDeferred && !isTypingInList()) render(); }, 0);
      });
    }

    el("list").addEventListener("click", (e) => {
      const row = e.target.closest(".card");
      if (!row || e.target.closest("input, label, button")) return;
      selectCard(row.dataset.id);
    });

    document.addEventListener("keydown", (e) => {
      if (e.key !== "ArrowUp" && e.key !== "ArrowDown") return;
      if (S.viewMode !== "script" || App.modalShown()) return;
      const a = document.activeElement;
      if (a && (a.isContentEditable || ["INPUT", "TEXTAREA", "SELECT"].includes(a.tagName) || a.closest("details.more"))) return;
      const at = visibleOrder.indexOf(selectedId);
      const next = visibleOrder[at + (e.key === "ArrowDown" ? 1 : -1)];
      if (!next) return;
      e.preventDefault();
      selectCard(next, { scroll: true });
    });

    el("listRows").addEventListener("change", (e) => {
      const cb = e.target.closest(".include-cb");
      if (!cb) return;
      const item = S.items.find((i) => i.id === cb.dataset.id);
      if (item) {
        item.included = cb.checked;
        item.defaultIncluded = cb.checked;
        item.userIncluded = cb.checked;
      }
      renderFunnel();
      updateKeywordButton();
      render();
    });

    el("editor").addEventListener("input", (e) => {
      const t = e.target;
      const item = S.items.find((i) => i.id === t.dataset.id);
      if (!item) return;
      if (t.classList.contains("edit-title")) item.title = t.value;
      else if (t.classList.contains("edit-body")) item.body = t.value;
      else if (t.classList.contains("edit-keywords")) {
        item.keywords = t.value;
        updateKeywordButton();
      }
    });

    el("editor").addEventListener("click", (e) => {
      const btn = e.target.closest(".diff-toggle, .gen-keywords-btn, .normalize-btn");
      if (!btn) return;
      const id = btn.dataset.id;
      if (btn.classList.contains("diff-toggle")) {
        el(`diff-title-${id}`).classList.toggle("hidden");
        el(`diff-body-${id}`).classList.toggle("hidden");
      } else if (btn.classList.contains("gen-keywords-btn")) {
        generateKeywordsForOne(id);
      } else if (btn.classList.contains("normalize-btn")) {
        normalizeOne(id);
      }
    });

    // 只綁文稿頁的篩選（.stat[data-filter]），絕不混綁剪輯頁的 .stat[data-cut-filter]。
    document.querySelectorAll(".stat[data-filter]").forEach((btn) => {
      btn.addEventListener("click", () => {
        S.activeFilter = btn.dataset.filter;
        document.querySelectorAll(".stat[data-filter]").forEach((b) => b.classList.toggle("active", b === btn));
        render();
      });
    });

    el("importBtn").addEventListener("click", importConfiguredFolder);
    el("clearFolderBtn").addEventListener("click", clearFolder);
    el("clearCardsBtn").addEventListener("click", clearCards);
    el("copyBtn").addEventListener("click", copyAll);
    el("saveBtn").addEventListener("click", saveAll);
    el("genAllKeywordsBtn").addEventListener("click", generateKeywordsForAllIncluded);
    el("writeBackBtn").addEventListener("click", writeBackToCollab);
  }

  Object.assign(App, {
    COOLDOWN_MS,
    importConfiguredFolder,
    importFolder,
    setCurrentFolder,
    clearCards,
    runAutoPipeline,
    keywordTargets,
    beforeWriteStart,
    beforeWriteStartShow,
    updateStatsFromItems,
    loadSummary,
    outgoingItems,
    updateOutputButtons,
    renderFunnel,
    placeGlide,
    markSortHeads,
    nextSort,
    isTypingInList,
    selectCard,
    selectCardDirect,
    render,
    updateKeywordButton,
    clearCooldown,
    generateKeywordsFor,
    prelistForWrite,
    writeBackToCollab,
    initScriptList,
  });
})(window);
