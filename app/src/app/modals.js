/**
 * 對話框模組：未知樣式審查視窗與提示音、當天 rundown 搜尋對話框、以及設定 Modal。
 */
(function (root) {
  const App = (root.App = root.App || {});
  const S = App.state;
  const { invoke, listen } = App.tauri;
  const L = window.AppLogic;
  const {
    el,
    slugOf,
    escapeHtml,
    THEMES,
    applyTheme,
    closeOnBackdrop,
    logDecision,
    applyAppConfig,
    refreshApiKeyStatus,
  } = App;

  // --- 未知樣式審查 & 提示音 ---
  const unknownSeen = new Set();
  const unknownQueue = [];
  let reviewBeepTimer = null;
  let audioCtx = null;

  const REVIEW_SOUNDS = {
    double: { name: "雙響", wave: "sine", notes: [[880, 0, 0.2], [880, 0.28, 0.2]] },
    dingdong: { name: "叮咚", wave: "sine", notes: [[784, 0, 0.45], [523, 0.38, 0.7]] },
    rising: { name: "三連音", wave: "triangle", notes: [[523, 0, 0.16], [659, 0.17, 0.16], [784, 0.34, 0.3]] },
    alarm: { name: "警示", wave: "square", notes: [[880, 0, 0.12], [660, 0.15, 0.12], [880, 0.3, 0.12], [660, 0.45, 0.12]] },
    marimba: { name: "木琴", wave: "triangle", notes: [[1047, 0, 0.12], [1319, 0.13, 0.12], [1568, 0.26, 0.25]] },
  };

  function clearUnknownSeen() {
    unknownSeen.clear();
    unknownQueue.length = 0;
    closeUnknownReview();
  }

  function queueUnknownReviews() {
    if (S.inewsCfg.unknown_review === false) return;
    for (const t of L.unknownReviewTargets(S.items, unknownSeen)) {
      unknownSeen.add(t.key);
      const item = S.items.find((x) => x.id === t.id);
      const f = item ? item.dto[item.kind] ?? item.dto : null;
      if (t.skip) {
        if (item && t.write) {
          item.included = item.defaultIncluded = item.userIncluded = true;
          logDecision(`[重播抓新] ${f.slug}：文件是抓新行「${item.matchedLine ?? ""}」，照抓新寫入`);
          App.renderFunnel();
          App.render();
        } else if (f) {
          logDecision(`[重播略過] ${f.slug}：今天文件已有「${item.matchedLine ?? ""}」，不審查、不寫入`);
        }
        continue;
      }
      unknownQueue.push(t);
      if (f) logDecision(`[未知樣式] ${f.slug} 樣式「${f.style || "空白"}」`);
    }
    showNextUnknownReview();
  }

  function playReviewSound(kind, volume) {
    const sound = REVIEW_SOUNDS[kind] ?? REVIEW_SOUNDS.double;
    const peak = Math.min(1, Math.max(0, Number(volume) / 100)) * 0.5;
    if (peak <= 0) return;
    try {
      audioCtx = audioCtx || new (window.AudioContext || window.webkitAudioContext)();
      audioCtx.resume?.();
      const t = audioCtx.currentTime;
      const level = sound.wave === "square" ? peak * 0.35 : peak;
      for (const [freq, start, len] of sound.notes) {
        const osc = audioCtx.createOscillator();
        const gain = audioCtx.createGain();
        osc.type = sound.wave;
        osc.frequency.value = freq;
        osc.connect(gain);
        gain.connect(audioCtx.destination);
        gain.gain.setValueAtTime(0.0001, t + start);
        gain.gain.exponentialRampToValueAtTime(level, t + start + 0.02);
        gain.gain.exponentialRampToValueAtTime(0.0001, t + start + len);
        osc.start(t + start);
        osc.stop(t + start + len + 0.02);
      }
    } catch {
      /* 沒有音效就只靠畫面 */
    }
  }

  function reviewBeep() {
    if (S.inewsCfg.unknown_review_sound === false) return;
    playReviewSound(S.inewsCfg.unknown_review_sound_kind, S.inewsCfg.unknown_review_volume);
  }

  function flashTaskbar() {
    try {
      const w = window.__TAURI__?.window;
      w?.getCurrentWindow?.().requestUserAttention(w.UserAttentionType?.Critical ?? 1);
    } catch {
      /* 閃不了也不影響審查 */
    }
  }

  function showNextUnknownReview() {
    if (S.reviewing) {
      renderUnknownReview();
      return;
    }
    while (unknownQueue.length && !S.reviewing) {
      const t = unknownQueue.shift();
      if (S.items.some((x) => x.id === t.id && x.bucket === "unknown")) S.reviewing = t;
    }
    if (!S.reviewing) return;
    renderUnknownReview();
    reviewBeep();
    flashTaskbar();
    clearInterval(reviewBeepTimer);
    reviewBeepTimer = setInterval(reviewBeep, 30_000);
  }

  function renderUnknownReview() {
    const item = S.items.find((x) => x.id === S.reviewing?.id);
    if (!item) {
      closeUnknownReview();
      showNextUnknownReview();
      return;
    }
    let box = el("unknownReview");
    if (!box) {
      box = document.createElement("div");
      box.id = "unknownReview";
      box.className = "modal-backdrop review-backdrop";
      document.body.appendChild(box);
    }
    const f = item.dto[item.kind] ?? item.dto;
    const reasons = (f.warnings ?? []).join("；");
    const body = (item.body ?? "").trim();
    box.innerHTML = `
      <div class="modal review-modal" role="alertdialog" aria-modal="true" aria-labelledby="reviewTitle">
        <div class="modal-head"><h2 id="reviewTitle">⚠ 未知樣式，需要人工審查</h2></div>
        <div class="modal-body">
          <p class="review-slug">${escapeHtml(f.slug)}</p>
          <p>樣式：${escapeHtml(f.style || "（空白）")}　累積時間：${escapeHtml(f.time || "—")}</p>
          ${reasons ? `<p class="review-reason">${escapeHtml(reasons)}</p>` : ""}
          ${item.title ? `<p><b>${escapeHtml(item.title)}</b></p>` : ""}
          <p class="review-body">${escapeHtml(body.length > 160 ? `${body.slice(0, 160)}…` : body || "（沒有內文）")}</p>
        </div>
        <div class="modal-foot">
          <button id="reviewWrite" class="primary">寫入</button>
          <button id="reviewSkip">略過</button>
          ${unknownQueue.length ? `<span class="review-more">還有 ${unknownQueue.length} 則待審查</span>` : ""}
        </div>
      </div>`;
    box.querySelector("#reviewWrite").addEventListener("click", () => resolveUnknownReview(true));
    box.querySelector("#reviewSkip").addEventListener("click", () => resolveUnknownReview(false));
    box.style.display = "flex";
  }

  function resolveUnknownReview(write) {
    const item = S.items.find((x) => x.id === S.reviewing?.id);
    if (item) {
      item.included = write;
      item.defaultIncluded = write;
      item.userIncluded = write;
      logDecision(`[審查] ${slugOf(item)} → ${write ? "寫入" : "略過"}`);
    }
    closeUnknownReview();
    App.renderFunnel();
    App.render();
    showNextUnknownReview();
  }

  function closeUnknownReview() {
    S.reviewing = null;
    clearInterval(reviewBeepTimer);
    reviewBeepTimer = null;
    const box = el("unknownReview");
    if (!box) return;
    box.style.display = "none";
    if (box.contains(document.activeElement)) document.activeElement.blur();
  }

  // --- 當天 rundown 的 slug 搜尋 ---
  let searchTimer = null;
  let searchSeq = 0;
  const SEARCH_MAX_ROWS = 300;
  let searchHits = [];
  let searchAllHits = [];
  let searchSort = { key: "time", dir: "desc" };

  function openRundownSearch() {
    let box = el("rundownSearch");
    if (!box) {
      box = document.createElement("div");
      box.id = "rundownSearch";
      box.className = "modal-backdrop";
      box.innerHTML = `
        <div class="modal search-modal" role="dialog" aria-modal="true" aria-labelledby="searchTitle">
          <div class="modal-head">
            <h2 id="searchTitle">搜尋今天的 rundown</h2>
            <button class="modal-close" id="searchClose" title="關閉">✕</button>
          </div>
          <div class="modal-body">
            <input id="searchInput" class="search-input" type="search" autocomplete="off"
              placeholder="輸入 slug 關鍵字；空白分開＝每個都要符合" />
            <p id="searchMeta" class="search-meta"></p>
            <div id="searchResults"></div>
          </div>
        </div>`;
      document.body.appendChild(box);
      const close = () => {
        box.style.display = "none";
        if (box.contains(document.activeElement)) document.activeElement.blur();
      };
      el("searchClose").addEventListener("click", close);
      closeOnBackdrop(box, close);
      box.addEventListener("keydown", (e) => { if (e.key === "Escape") close(); });
      el("searchInput").addEventListener("input", () => {
        clearTimeout(searchTimer);
        searchTimer = setTimeout(runRundownSearch, 200);
      });
      el("searchResults").addEventListener("click", (e) => {
        const loadBtn = e.target.closest(".search-load");
        if (loadBtn) {
          loadSearchHit(searchHits[Number(loadBtn.dataset.hit)], loadBtn);
          return;
        }
        const sortBtn = e.target.closest(".sort-th");
        if (sortBtn) {
          searchSort = App.nextSort(searchSort, sortBtn.dataset.sort);
          renderSearchHits();
        }
      });
    }
    box.style.display = "flex";
    el("searchInput").focus();
    runRundownSearch();
  }

  async function runRundownSearch() {
    const query = el("searchInput").value;
    const meta = el("searchMeta");
    const out = el("searchResults");
    const seq = ++searchSeq;
    try {
      const r = await invoke("search_rundown_slugs", { query });
      if (seq !== searchSeq) return;
      meta.textContent = r.shows
        ? `播出日 ${r.date}：App 今天讀過 ${r.shows} 節、${r.stories} 則稿（App 沒開的時段不會有）。`
        : `播出日 ${r.date}：今天還沒有存下任何 rundown（App 開著自動刷新才會存）。`;
      if (!query.trim()) {
        out.innerHTML = "";
        return;
      }
      if (!r.hits.length) {
        out.innerHTML = `<p class="search-empty">找不到符合的 slug。</p>`;
        return;
      }
      searchAllHits = r.hits;
      renderSearchHits();
    } catch (err) {
      if (seq !== searchSeq) return;
      meta.textContent = `⚠ 搜尋失敗：${err}`;
      out.innerHTML = "";
    }
  }

  function renderSearchHits() {
    const out = el("searchResults");
    const sorted = L.sortSearchHits(searchAllHits, searchSort, S.inewsCfg.broadcast_day_start, cardStateOf);
    searchHits = sorted.slice(0, SEARCH_MAX_ROWS);
    const rows = searchHits.map((h, n) => `
      <tr>
        <td class="mono">${escapeHtml(h.show)}</td>
        <td class="mono">${escapeHtml(h.air_time || "—")}</td>
        <td class="mono">${escapeHtml(h.slug)}</td>
        <td>${escapeHtml(h.style || "—")}</td>
        <td class="mono">${escapeHtml((h.updated || "").slice(11) || "—")}</td>
        <td>${escapeHtml(cardStateOf(h.slug))}</td>
        <td><button class="search-load" data-hit="${n}">載入</button></td>
      </tr>`).join("");
    const th = (key, label) => `<th><button class="sort-th" data-sort="${key}">${label}</button></th>`;
    out.innerHTML =
      `<p class="search-meta">找到 ${searchAllHits.length} 則${searchAllHits.length > SEARCH_MAX_ROWS ? `，只顯示前 ${SEARCH_MAX_ROWS} 則` : ""}。點欄位標題可以排序。</p>` +
      `<table class="search-table"><thead><tr>${th("show", "節次")}${th("time", "播出時間")}${th("slug", "slug")}${th("style", "樣式")}${th("updated", "iNEWS 修改")}${th("card", "畫面上的卡片")}<th></th></tr></thead><tbody>${rows}</tbody></table>`;
    App.markSortHeads(out, searchSort);
  }

  async function loadSearchHit(hit, btn) {
    if (!hit) return;
    const meta = el("searchMeta");
    btn.disabled = true;
    btn.textContent = "載入中…";
    try {
      const res = await invoke("load_rundown_story", {
        show: hit.show,
        slug: hit.slug,
        id: hit.id,
        version: hit.version,
        airTime: hit.air_time,
      });
      const id = `inews-${res.key}`;
      const entry = res.summary.entries?.[0];
      if (!entry) throw new Error("讀到的稿件沒有內容");
      const item = L.itemFromDto(entry, S.items.length);
      item.id = id;
      item.inews = { key: res.key, version: res.version, show: res.show, hold: null, recheck: false, manual: true, manualFor: S.inewsShow };
      const existing = L.findLoadedCard(S.items, item);
      if (existing) {
        L.tickManualLoad(existing);
        App.selectCardDirect(existing.id);
        App.updateStatsFromItems();
        App.renderFunnel();
        App.render();
        meta.textContent = existing.included
          ? `「${hit.slug}」已經在卡片裡了，已幫你勾選，下一輪會比對、寫入。`
          : `「${hit.slug}」已經在卡片裡了（這個分類不能輸出，沒有勾選）。`;
        btn.textContent = existing.included ? "已勾選" : "已在卡片";
        return;
      }
      L.tickManualLoad(item);
      S.items = L.sortByTime([...S.items, item]);
      S.hasCompared = false;
      App.selectCardDirect(item.id);
      App.updateStatsFromItems();
      App.renderFunnel();
      App.render();
      meta.textContent = `已載入「${hit.slug}」（${hit.show} ${hit.air_time || ""}，從${res.source}），下一輪會比對、寫入。`;
      btn.textContent = "已載入";
    } catch (err) {
      meta.textContent = `⚠ 載入失敗：${err}`;
      btn.disabled = false;
      btn.textContent = "載入";
    }
  }

  function cardStateOf(slug) {
    const card = S.items.find((i) => slugOf(i) === slug);
    if (!card) return "—";
    return L.matchLabelOf(card) ?? "有卡片（還沒比對）";
  }

  // --- Settings modal ---
  const PUNCT_LABELS = { ",": "， (逗號)", ":": "： (冒號)", ";": "； (分號)", "?": "？ (問號)", "!": "！ (驚嘆號)", "(": "（ (左括號)", ")": "） (右括號)" };

  function settingsModalHtml(config, apiStatus, inewsCred, autostart = false, cutRuntime = null) {
    const s = config.inews ?? {};
    const rtView = L.cutRuntimeStatusView(cutRuntime);
    const styleField = (label, key, value) =>
      `<div class="field"><label>${label}（逗號分隔）</label><input type="text" data-cfg="${key}" value="${escapeHtml(value.join(", "))}" /></div>`;
    const punctRows = Object.entries(config.punctuation.map)
      .map(([half, full]) => `<div class="settings-punct-row"><span class="settings-punct-half">${escapeHtml(half)}</span><span>→</span><input type="text" data-punct-key="${escapeHtml(half)}" value="${escapeHtml(full)}" size="3" /><span class="muted">${PUNCT_LABELS[half] ?? ""}</span></div>`)
      .join("");
    const sec = (id, title, body) => `
      <section class="settings-section collapsible" data-sec="${id}">
        <h3 class="settings-toggle" role="button" tabindex="0" aria-expanded="false"><span class="settings-caret">▸</span>${title}</h3>
        <div class="settings-body">${body}</div>
      </section>`;
    const check = (path, on, text) => `<label class="checkbox-row"><input type="checkbox" data-cfg-bool="${path}" ${on ? "checked" : ""} /> ${text}</label>`;
    const num = (label, path, value, min = 0) => `<div class="field"><label>${label}</label><input type="number" min="${min}" data-cfg-num="${path}" value="${value}" /></div>`;
    const text = (label, path, value) => `<div class="field"><label>${label}</label><input type="text" data-cfg="${path}" value="${escapeHtml(value ?? "")}" /></div>`;
    const soundKind = s.unknown_review_sound_kind;
    const volume = s.unknown_review_volume;

    return `
      <div class="modal-backdrop" id="settingsBackdrop">
        <div class="modal">
          <div class="modal-head"><h2>設定</h2><button class="modal-close" id="settingsCloseBtn">✕</button></div>
          <div class="modal-body">
            <section class="settings-section">
              <h3>版本與更新</h3>
              <div class="field">
                <div class="keywords-row"><button id="checkUpdateBtn" type="button">檢查更新</button><span id="versionLabel" class="muted"></span></div>
                <div id="updateStatus" class="muted"></div>
              </div>
            </section>
${sec("flow", "每天的流程", `
              <h4 class="settings-sub">開機與啟動</h4>
              <label class="checkbox-row"><input type="checkbox" id="autostartToggle" ${autostart ? "checked" : ""} /> 開機後自動啟動 App（勾選後立即生效）</label>
              ${check("ui.open_collab_on_start", config.ui.open_collab_on_start, "啟動時自動開啟協作工具")}
              ${check("ui.auto_refresh_on_start", config.ui.auto_refresh_on_start, "啟動時自動打開「自動刷新」（會一併開啟協作工具）")}
              <div class="muted">三個都勾：開機就開著，搭配「每天開始寫入」時間，到點自動開始寫。</div>
              <div id="autostartStatus" class="muted"></div>
              <h4 class="settings-sub">節次與時間</h4>
              ${num("沒有可信硬時間時，整點前幾分鐘換節", "inews.lead_minutes", s.lead_minutes)}
              <div class="muted">節次從第一個硬時間開始（整點前 30 分～後 15 分內才採用）。</div>
              <div class="field"><label>跨節合併（例：1200=1400, 1800=2000）</label><input type="text" data-cfg-spans="inews.slot_spans" value="${escapeHtml(L.formatSlotSpans(s.slot_spans))}" /></div>
              ${check("inews.off_air_on_empty", s.off_air_on_empty, "空節次當停播（2200 關鍵時刻、0100 收播）")}
              <div class="field"><label>停播節目（slug 開頭=名稱，例：關鍵KS=關鍵時刻）</label><input type="text" data-cfg-programs="inews.programs" value="${escapeHtml(Object.entries(s.programs).map(([a, b]) => `${a}=${b}`).join(", "))}" /></div>
              ${text("節目分隔線（{hh} 小時、{name} 名稱）", "inews.program_divider_format", s.program_divider_format)}
              ${num("換節後幾分鐘補掃上一節", "inews.sweep_delay_minutes", s.sweep_delay_minutes)}
              ${check("inews.hold_after_open_live", s.hold_after_open_live, "0:00 的直進／LIVE 播出後，後面的稿等新的硬時間")}
              ${num("直進暫緩上限（分鐘）", "inews.open_live_max_minutes", s.open_live_max_minutes, 1)}
              ${text("播出日分界（HH:MM）", "inews.broadcast_day_start", s.broadcast_day_start)}
              ${text("每天開始寫入（HH:MM，空白＝不限制）", "inews.write_start", s.write_start)}
              <div class="muted">播出日分界到這個時間之前只讀不寫；時間到了從當時的節次開始寫，跟那時才打開工具一樣。</div>
              ${text("節次分隔線（{hh} 小時、{show} 節次）", "inews.divider_format", s.divider_format)}
              <div class="field"><label>分隔線位置</label><select data-cfg="inews.divider_position"><option value="after" ${s.divider_position === "after" ? "selected" : ""}>節次結束後</option><option value="before" ${s.divider_position === "before" ? "selected" : ""}>節次開始前</option></select></div>`)}
${sec("sources", "帳號與來源", `
              <h4 class="settings-sub">Gemini</h4>
              <div class="field">
                <label>狀態：${apiStatus.has_key ? `<span class="badge passed">已設定（${apiStatus.source === "keyring" ? "系統憑證管理員" : "環境變數"}）</span>` : `<span class="badge failed">尚未設定</span>`}</label>
                <div class="keywords-row"><input type="password" id="apiKeyInput" placeholder="貼上 Gemini API key" /><button id="saveApiKeyBtn">儲存</button><button id="clearApiKeyBtn">清除</button></div>
                <div class="muted">存在系統憑證管理員，不寫進設定檔。</div><div id="apiKeyError" class="w"></div>
              </div>
              ${text("模型", "gemini.model", config.gemini.model)}
              ${num("單次產生上限（則，0 = 不限）", "gemini.max_per_run", config.gemini.max_per_run)}
              <div class="muted">免費方案每分鐘有上限，超過的等一分鐘再按一次接續。</div>
              <h4 class="settings-sub">iNEWS</h4>
              <div class="field">
                <label>帳號密碼：${inewsCred.has_credentials ? `<span class="badge passed">已設定（${escapeHtml(inewsCred.username)}）</span>` : `<span class="badge failed">尚未設定</span>`}</label>
                <div class="keywords-row"><input type="text" id="inewsUserInput" placeholder="iNEWS 帳號" autocomplete="off" value="${escapeHtml(inewsCred.username)}" /><input type="password" id="inewsPassInput" placeholder="iNEWS 密碼" autocomplete="off" /><button id="saveInewsCredBtn" type="button">儲存</button><button id="clearInewsCredBtn" type="button">清除</button><button id="testInewsBtn" type="button">測試連線</button></div>
                <div class="muted">存在系統憑證管理員。改了伺服器先按「儲存設定」再測試。</div><div id="inewsCredStatus" class="muted"></div>
              </div>
              ${text("伺服器", "inews.server", s.server)}
              ${num("連接埠", "inews.port", s.port, 1)}
              ${text("節次所在路徑（點號串接）", "inews.root", s.root)}
              ${text("Queue", "inews.queue", s.queue)}
              ${num("自動刷新間隔（秒）", "inews.poll_seconds", s.poll_seconds, 3)}
              ${text("預列清單 queue（空白＝不補）", "inews.prelist_queue", s.prelist_queue)}
              <div class="muted">今天段落還空著時，第一次寫入前把它最上面那段寫成 <code>(X)slug</code>。</div>
              <h4 class="settings-sub">匯入資料夾</h4>
              <div class="field"><label>預設匯入資料夾</label><div class="keywords-row"><input type="text" id="defaultFolderInput" data-cfg="import.default_folder" value="${escapeHtml(config.import.default_folder)}" placeholder="（未設定）" /><button id="browseDefaultFolderBtn" type="button">瀏覽</button></div><div class="muted">「匯入資料夾」和開啟時的自動匯入都用這裡。</div></div>`)}
${sec("write", "寫入與比對", `
              ${check("inews.auto_write", s.auto_write, "全自動寫入協作文件（不勾＝等你按「確認寫入」）")}
              ${check("inews.observe_only", s.observe_only, "僅刷新比對、不寫入（別台寫入、本機剪輯用：只抓 iNEWS 並比對記 [別台寫入]，不寫入、不校正時間、不產生關鍵字）")}
              ${text("協作工具網址（留空＝內建預設網址）", "inews.collab_url", s.collab_url)}
              <div class="muted">公司搬家或小幫手更換網域時直接貼新網址（例：<code>https://…/helper4</code>），不需重新編譯 App。</div>
              ${text("協作工具房間名稱（留空＝預設房間）", "inews.collab_room", s.collab_room)}
              <div class="muted">也可以直接從文稿上方「房間 ▾」快速切換；小幫手發起全員搬家後 App 會自動跟隨並更新這裡。</div>
              ${check("inews.auto_date_header", s.auto_date_header, "沒有今天的日期分隔線時自動補上")}
              ${check("inews.cross_day_title_match", s.cross_day_title_match, "前一天 slug＋標題相同、有處理標記才算重播")}
              ${check("inews.include_floated", s.include_floated, "也匯入 float 列")}
              ${check("inews.fill_computed_time", s.fill_computed_time, "累積時間空白時填入算出的時間")}
              ${num("新稿連續幾輪判定已播出才寫入（1 = 不等）", "inews.write_stable_rounds", s.write_stable_rounds, 1)}
              ${num("rundown 異常門檻（秒）", "inews.anomaly_threshold_seconds", s.anomaly_threshold_seconds, 1)}
              ${num("異常後連續幾輪穩定才恢復", "inews.anomaly_quiet_rounds", s.anomaly_quiet_rounds, 1)}
              ${num("異常冷卻上限（分鐘）", "inews.anomaly_max_cooldown_minutes", s.anomaly_max_cooldown_minutes, 1)}
              ${num("定時複查已結束節次（分鐘，0 = 關閉）", "inews.recheck_interval_minutes", s.recheck_interval_minutes)}
              ${check("inews.correct_time", s.correct_time, "時間校正：已寫入的稿時間跟著 rundown 改")}
              ${num("文件大量變動：兩次讀取之間增減幾行以上算大量", "inews.bulk_change_lines", s.bulk_change_lines, 1)}
              ${num("文件大量變動後暫停寫入與校正幾秒（0 = 不偵測）", "inews.bulk_change_wait_seconds", s.bulk_change_wait_seconds)}
              ${num("時間校正：連續幾輪一樣才改", "inews.correct_time_stable_rounds", s.correct_time_stable_rounds, 1)}
              ${num("時間校正：差超過幾分鐘不改（疑似挪稿）", "inews.correct_time_max_delta_minutes", s.correct_time_max_delta_minutes, 1)}
              <h4 class="settings-sub">抓新標記</h4>
              ${styleField("代表「要重抓」的關鍵字", "markers.refresh_keywords", config.markers.refresh_keywords)}
              <div class="muted">帶時間的（抓18、(19)）要等播出時間到了才抓。</div>`)}
${sec("rules", "收稿規則", `
              <h4 class="settings-sub">樣式篩選</h4>
              ${styleField("保留白名單", "filter.allowed_styles", config.filter.allowed_styles)}
              ${styleField("排除黑名單", "filter.blocked_styles", config.filter.blocked_styles)}
              ${styleField("排除的 slug 結尾", "filter.excluded_slug_suffixes", config.filter.excluded_slug_suffixes)}
              ${styleField("可寫入但要標記", "filter.flag_styles", config.filter.flag_styles)}
              ${text("標題標記（regex）", "filter.title_tag_pattern", config.filter.title_tag_pattern)}
              ${text("標題標記備援（regex，上面找不到才用）", "filter.title_tag_fallback_pattern", config.filter.title_tag_fallback_pattern)}
              ${styleField("樣式空白時看 slug（可寫「詞=樣式」）", "filter.slug_style_terms", config.filter.slug_style_terms)}
              ${styleField("樣式空白時看影像編號尾碼（尾碼=樣式）", "filter.video_id_styles", config.filter.video_id_styles)}
              ${styleField("slug 以這些字開頭一律通過（例：專）", "filter.force_pass_slug_prefixes", config.filter.force_pass_slug_prefixes)}
              ${check("filter.blank_style_timecode_pass", config.filter.blank_style_timecode_pass, "樣式空白、slug 以時間標結尾的當新聞通過")}
              ${styleField("樣式空白、slug 含這些詞且有內文就通過", "filter.blank_style_body_pass_terms", config.filter.blank_style_body_pass_terms)}
              ${styleField("slug 含這些詞沒有內文也寫入", "filter.no_body_pass_terms", config.filter.no_body_pass_terms)}
              ${styleField("編輯備註含這些詞就濾除", "filter.blocked_note_terms", config.filter.blocked_note_terms)}
              <h4 class="settings-sub">備註標記</h4>
              ${styleField("勿上網 同義詞", "annotations.no_upload_terms", config.annotations.no_upload_terms)}
              ${text("顯示標籤", "annotations.no_upload_label", config.annotations.no_upload_label)}
              ${styleField("版權問題 同義詞", "annotations.copyright_terms", config.annotations.copyright_terms)}
              ${text("顯示標籤", "annotations.copyright_label", config.annotations.copyright_label)}
              ${styleField("可上網 同義詞", "annotations.allowed_upload_terms", config.annotations.allowed_upload_terms)}
              ${text("顯示標籤", "annotations.allowed_upload_label", config.annotations.allowed_upload_label)}
              <div class="muted">只比對完整詞，不看單一個字。</div>
              <h4 class="settings-sub">標題前綴</h4>
              ${styleField("依 slug 加前綴（詞=前綴，例：淑麗=【淑麗氣象】）", "annotations.slug_title_prefixes", config.annotations.slug_title_prefixes)}
              ${styleField("判定獨家的備註關鍵字", "annotations.exclusive_terms", config.annotations.exclusive_terms)}
              ${text("獨家前綴", "annotations.exclusive_prefix", config.annotations.exclusive_prefix)}
              ${styleField("判定最新的樣式", "annotations.latest_styles", config.annotations.latest_styles)}
              ${text("最新前綴", "annotations.latest_prefix", config.annotations.latest_prefix)}
              <div class="muted">優先序：slug 前綴 → 獨家 → 最新（只加一個；標題開頭已有前綴時不重複加）。</div>`)}
${sec("text", "文字處理", `
              <h4 class="settings-sub">內文雜訊清除</h4>
              ${check("clean.strip_marker_symbols", config.clean.strip_marker_symbols, "移除行首雜訊符號（<code>..早安</code> → <code>早安</code>）")}
              ${check("clean.drop_non_cjk_lines", config.clean.drop_non_cjk_lines, "刪除整行沒有中文的備註行")}
              ${check("clean.strip_trailing_symbols", config.clean.strip_trailing_symbols, "移除內文結尾符號（<code>。##</code> → <code>。</code>）")}
              <h4 class="settings-sub">標點轉換</h4>
              ${check("punctuation.quotes_to_corner", config.punctuation.quotes_to_corner, "直引號轉「」")}
              ${check("punctuation.title_dot_to_enumeration", config.punctuation.title_dot_to_enumeration, "標題 . 轉頓號")}
              ${check("punctuation.dot_to_enumeration", config.punctuation.dot_to_enumeration, "內文 . 轉頓號（數字間除外）")}
              ${check("punctuation.protect_urls", config.punctuation.protect_urls, "網址不轉換")}
              <div class="field"><label>半形 → 全形</label>${punctRows}</div>
              <h4 class="settings-sub">輸出格式</h4>
              ${num("關鍵字數量", "output.keyword_count", config.output.keyword_count, 1)}
              ${text("關鍵字分隔符號", "output.keyword_separator", config.output.keyword_separator)}
              ${num("則與則之間空白行數", "output.entry_blank_lines", config.output.entry_blank_lines)}
              ${check("output.keyword_csv_line", config.output.keyword_csv_line, "關鍵字下面多一行逗號分隔（中和,忠孝街…，給公司另一套上傳系統）")}`)}
${sec("evening", "晚報", `
              ${styleField("主播名單", "evening.anchors", config.evening.anchors)}
              ${styleField("代表「不上網」的標記", "evening.no_online_markers", config.evening.no_online_markers)}
              ${styleField("不上晚報的樣式", "evening.blocked_styles", config.evening.blocked_styles)}
              ${styleField("不上晚報的標記（專題／氣象）", "evening.excluded_terms", config.evening.excluded_terms)}
              <div class="muted">只收今天段落裡有上網的稿；只影響晚報。</div>
              ${text("晚報時段：開始（HH:MM）", "evening.window_start", config.evening.window_start)}
              ${text("晚報時段：結束（HH:MM，兩端都算）", "evening.window_end", config.evening.window_end)}
              ${text("本地沒紀錄時讀 iNEWS 的哪一節", "evening.inews_show", config.evening.inews_show)}
              <div class="muted">按「抓晚報稿」時，先從這台電腦的本地紀錄挑這段時間播出的稿（保留 14 天）；沒有的話直接讀 iNEWS 這一節，挑這段時間已經播出的稿（只限今天）。兩個都沒有才要用「更多 → 匯入資料夾」。</div>`)}
${sec("cut", "剪輯", `
              ${check("cut.enabled", config.cut.enabled, "顯示「剪輯」分頁（自動剪輯的成品檢查）")}
              ${text("自動剪輯資料夾", "cut.root", config.cut.root)}
              <div class="muted">自動剪輯程式的輸出資料夾（裡面有 state、review 和每天的成品）。這裡只讀它的紀錄、播成品；按「對」會在 review 資料夾留一個小檔給它算正確率。</div>
              <h4 class="settings-sub">位址（空白＝用自動剪輯資料夾 config.json 裡的值）</h4>
              ${text("ch04 錄影資料夾", "cut.recording_root", config.cut.recording_root)}
              ${text("2B 帶長掃描資料夾", "cut.tape_dir", config.cut.tape_dir)}
              ${text("rundown XML 網址（{d}＝YYYYMMDD）", "cut.rundown_url", config.cut.rundown_url)}
              ${text("BAR 圖（png）", "cut.bar_png", config.cut.bar_png)}
              ${text("成品上傳搬移資料夾（空白＝不自動搬移）", "cut.deliver_root", config.cut.deliver_root)}
              <div class="muted">新電腦要先填這些位址；這台的 config.json 已經有，可以留空。填了成品上傳搬移資料夾後，按「確認沒問題」或人工重剪會自動複製到 MMDD早播／MMDD晚播。</div>
              <h4 class="settings-sub">程式（空白＝用 App 內建的剪輯程式和下載的剪輯元件）</h4>
              ${text("剪輯程式資料夾", "cut.program_dir", config.cut.program_dir)}
              ${text("Python", "cut.python", config.cut.python)}
              ${text("ffmpeg.exe", "cut.ffmpeg", config.cut.ffmpeg)}
              ${text("預覽暫存資料夾（空白＝系統暫存的 news-cut-preview）", "cut.preview_dir", config.cut.preview_dir)}
              <div class="muted">剪輯程式跟著 App 安裝；Python、ffmpeg、OCR 與語音模型等剪輯元件可在此下載／離線安裝，或於剪輯頁按「啟動」自動下載到 App 自己的資料夾（不動系統）。這幾個欄位填了就改用你指定的。</div>
              <div class="field">
                <label>剪輯元件狀態：<span id="cutRuntimeStatusBadge" class="badge ${escapeHtml(rtView.badgeClass)}">${escapeHtml(rtView.label)}</span></label>
                <div id="cutRuntimeStatusDetail" class="muted">${escapeHtml(rtView.detail)}</div>
                <div class="keywords-row">
                  <button id="cutUseRuntimeBtn" type="button" class="${rtView.suggestSwitch ? "" : "hidden"}">改用內建剪輯元件</button>
                  <button id="cutDownloadRuntimeBtn" type="button" ${rtView.canDownload ? "" : "disabled"}>${escapeHtml(rtView.downloadLabel)}</button>
                  <button id="cutInstallZipBtn" type="button">從本機 .zip 離線安裝剪輯元件</button>
                </div>
                <div id="cutRuntimeOfflineHint" class="muted">${escapeHtml(rtView.offlineHint)}</div>
                <div id="cutRuntimeActionStatus" class="muted"></div>
              </div>`)}
${sec("handover", "設定範本與交接", `
              <div class="field">
                <div class="keywords-row"><button id="exportConfigTemplateBtn" type="button">匯出設定範本（.toml）</button><button id="importConfigTemplateBtn" type="button">匯入設定範本（.toml）</button></div>
                <div class="muted">匯出的範本包含收稿規則、節次、晚報、標點、協作網址／房間與剪輯共用位址；<strong>不含任何帳號密碼或 API Key</strong>，且會自動清除本機角色開關與單機路徑。</div>
                <div class="muted">到新電腦匯入後，保留該機原有的角色開關與本機路徑，只需再補填 iNEWS 帳密與 Gemini API Key 即可。</div>
                <div id="configTemplateStatus" class="muted"></div>
              </div>`)}
${sec("misc", "提醒、外觀與維護", `
              <h4 class="settings-sub">審查與提示音</h4>
              ${check("inews.unknown_review", s.unknown_review, "未知樣式跳出審查視窗（寫入或略過）")}
              ${check("inews.unknown_review_sound", s.unknown_review_sound, "審查視窗開著時每 30 秒響一次")}
              <div class="field"><label>提示音</label><div class="keywords-row"><select id="soundKindSelect" data-cfg="inews.unknown_review_sound_kind">${Object.entries(REVIEW_SOUNDS).map(([id, snd]) => `<option value="${id}" ${soundKind === id ? "selected" : ""}>${snd.name}</option>`).join("")}</select><button id="previewSoundBtn" type="button">試聽</button></div></div>
              <div class="field"><label>音量 <span id="volumeLabel">${volume}</span></label><input type="range" id="soundVolumeInput" min="0" max="100" step="5" data-cfg-num="inews.unknown_review_volume" value="${volume}" /></div>
              <h4 class="settings-sub">外觀主題</h4>
              <div class="field"><select id="themeSelect" data-cfg="ui.theme">${THEMES.map((t) => `<option value="${t.id}" ${config.ui.theme === t.id ? "selected" : ""}>${t.name}</option>`).join("")}</select><div class="muted">立即預覽，按「儲存設定」才固定。</div></div>
              <h4 class="settings-sub">視窗大小</h4>
              <div class="field"><div class="keywords-row" id="windowSizeBtns"><button type="button" data-size="auto">自動（螢幕小一級）</button><button type="button" data-size="1280x720">1280×720</button><button type="button" data-size="1920x1080">1920×1080</button><button type="button" data-size="2560x1440">2560×1440</button><button type="button" data-size="3840x2160">3840×2160</button></div><div class="muted" id="windowSizeNote">按了馬上套用。用滑鼠拉視窗邊框也可以；關掉 App 時會記住目前的大小，下次照這個大小開。</div></div>
              <h4 class="settings-sub">協作工具與紀錄</h4>
              <div class="field"><div class="keywords-row"><button id="diagnoseCollabBtn" type="button">診斷協作連線</button><button id="exportCollabBtn" type="button">匯出協作內容</button><button id="resetCollabCacheBtn" type="button">清除協作快取並重開</button></div><div class="muted">比對或寫入出問題時用；匯出可在寫入前留一份 txt 備份。協作工具視窗一片白、診斷說頁面沒回應時，按「清除協作快取並重開」：清掉這台存的舊內容，從伺服器重新載入（約半分鐘）。</div><div id="collabToolStatus" class="muted"></div></div>
              <div class="field"><label>決策紀錄（保留 14 天）</label><div class="keywords-row"><button id="openInewsLogBtn" type="button">開啟紀錄資料夾</button><span id="inewsLogStatus" class="muted"></span></div></div>`)}
          </div>
          <div class="modal-foot"><button id="resetConfigBtn">還原預設值</button><span class="spacer"></span><span id="settingsStatus" class="muted"></span><button id="saveConfigBtn">儲存設定</button></div>
        </div>
      </div>`;
  }

  const LIST_FIELDS = new Set([
    "filter.allowed_styles",
    "filter.blocked_styles",
    "filter.excluded_slug_suffixes",
    "filter.flag_styles",
    "filter.slug_style_terms",
    "filter.force_pass_slug_prefixes",
    "filter.video_id_styles",
    "filter.blank_style_body_pass_terms",
    "filter.no_body_pass_terms",
    "filter.blocked_note_terms",
    "markers.refresh_keywords",
    "annotations.no_upload_terms",
    "annotations.copyright_terms",
    "annotations.allowed_upload_terms",
    "annotations.exclusive_terms",
    "annotations.latest_styles",
    "annotations.slug_title_prefixes",
    "evening.anchors",
    "evening.no_online_markers",
    "evening.blocked_styles",
    "evening.excluded_terms",
  ]);

  function readConfigFromForm(base) {
    const cfg = JSON.parse(JSON.stringify(base));
    const setPath = (obj, path, value) => {
      const parts = path.split(".");
      let target = obj;
      for (let i = 0; i < parts.length - 1; i++) target = target[parts[i]];
      target[parts[parts.length - 1]] = value;
    };
    document.querySelectorAll("[data-cfg]").forEach((elm) => {
      const path = elm.dataset.cfg;
      const value = LIST_FIELDS.has(path)
        ? elm.value.split(/[,，、;；\s]+/).map((s) => s.trim()).filter((s) => s !== "")
        : elm.value;
      setPath(cfg, path, value);
    });
    document.querySelectorAll("[data-cfg-spans]").forEach((elm) => {
      const spans = L.parseSlotSpans(elm.value);
      if (spans === null) throw new Error(`跨節合併格式錯誤：「${elm.value}」，請寫成 1200=1400, 1800=2000`);
      setPath(cfg, elm.dataset.cfgSpans, spans);
    });
    document.querySelectorAll("[data-cfg-programs]").forEach((elm) => {
      const programs = L.parsePrograms(elm.value);
      if (programs === null) throw new Error(`停播節目格式錯誤：「${elm.value}」，請寫成 關鍵KS=關鍵時刻`);
      setPath(cfg, elm.dataset.cfgPrograms, programs);
    });
    document.querySelectorAll("[data-cfg-bool]").forEach((elm) => setPath(cfg, elm.dataset.cfgBool, elm.checked));
    document.querySelectorAll("[data-cfg-num]").forEach((elm) => setPath(cfg, elm.dataset.cfgNum, Number(elm.value)));
    document.querySelectorAll("[data-punct-key]").forEach((elm) => {
      cfg.punctuation.map[elm.dataset.punctKey] = elm.value;
    });
    return cfg;
  }

  const SETTINGS_OPEN_KEY = "settingsOpenSection";
  function wireSettingsAccordion() {
    const sections = [...document.querySelectorAll("#settingsBackdrop .settings-section.collapsible")];
    const setOpen = (target) => {
      for (const sec of sections) {
        const open = sec === target;
        sec.classList.toggle("open", open);
        sec.querySelector(".settings-toggle").setAttribute("aria-expanded", String(open));
      }
      try {
        localStorage.setItem(SETTINGS_OPEN_KEY, target?.dataset.sec ?? "");
      } catch {
        /* 存不進去只是下次不會記得 */
      }
    };
    for (const sec of sections) {
      const head = sec.querySelector(".settings-toggle");
      const toggle = () => setOpen(sec.classList.contains("open") ? null : sec);
      head.addEventListener("click", toggle);
      head.addEventListener("keydown", (e) => {
        if (e.key === "Enter" || e.key === " ") {
          e.preventDefault();
          toggle();
        }
      });
    }
    let remembered = "";
    try {
      remembered = localStorage.getItem(SETTINGS_OPEN_KEY) ?? "";
    } catch {
      /* 讀不到就全部收合 */
    }
    const first = sections.find((sec) => sec.dataset.sec === remembered);
    if (first) setOpen(first);
  }

  async function fetchCutRuntimeStatus() {
    try {
      return await invoke("cut_runtime_status");
    } catch (err) {
      console.warn("讀取剪輯元件狀態失敗", err);
      return null;
    }
  }

  async function openSettings() {
    const [config, apiStatus, inewsCred, autostart, cutRuntime] = await Promise.all([
      invoke("get_config"),
      invoke("get_api_key_status"),
      invoke("get_inews_credential_status").catch(() => ({ has_credentials: false, username: "" })),
      invoke("get_autostart").catch(() => false),
      fetchCutRuntimeStatus(),
    ]);
    document.body.insertAdjacentHTML("beforeend", settingsModalHtml(config, apiStatus, inewsCred, autostart, cutRuntime));
    el("autostartToggle")?.addEventListener("change", async (e) => {
      const on = e.target.checked;
      try {
        await invoke("set_autostart", { enabled: on });
        el("autostartStatus").textContent = on ? "✅ 已設定開機自動啟動" : "已取消開機自動啟動";
      } catch (err) {
        e.target.checked = !on;
        el("autostartStatus").textContent = `⚠ 設定失敗：${err}`;
      }
    });

    const close = () => {
      applyTheme(config.ui.theme);
      el("settingsBackdrop")?.remove();
    };
    const reopenSettings = async () => {
      close();
      await openSettings();
    };
    el("settingsCloseBtn").addEventListener("click", close);
    wireSettingsAccordion();
    el("previewSoundBtn")?.addEventListener("click", () =>
      playReviewSound(el("soundKindSelect").value, Number(el("soundVolumeInput").value)));
    el("soundVolumeInput")?.addEventListener("input", (e) => { el("volumeLabel").textContent = e.target.value; });
    closeOnBackdrop(el("settingsBackdrop"), close);

    el("saveApiKeyBtn").addEventListener("click", async () => {
      const key = el("apiKeyInput").value;
      if (!key.trim()) return;
      try {
        await invoke("set_api_key", { key });
        await refreshApiKeyStatus();
        await reopenSettings();
      } catch (err) {
        el("apiKeyError").textContent = `⚠ 儲存失敗：${err}`;
      }
    });
    el("clearApiKeyBtn").addEventListener("click", async () => {
      await invoke("clear_api_key");
      await refreshApiKeyStatus();
      await reopenSettings();
    });

    const inewsCredStatus = (text, isError) => {
      el("inewsCredStatus").textContent = text;
      el("inewsCredStatus").style.color = isError ? "var(--danger)" : "var(--muted)";
    };
    el("saveInewsCredBtn").addEventListener("click", async () => {
      try {
        await invoke("set_inews_credentials", {
          username: el("inewsUserInput").value,
          password: el("inewsPassInput").value,
        });
        await App.syncInewsRefreshLoop("已設定 iNEWS 帳號密碼");
        await reopenSettings();
        el("inewsCredStatus").textContent = "已儲存。可以按「測試連線」確認。";
      } catch (err) {
        inewsCredStatus(`⚠ 儲存失敗：${err}`, true);
      }
    });
    el("clearInewsCredBtn").addEventListener("click", async () => {
      try {
        await invoke("clear_inews_credentials");
        App.stopInewsAuto();
        await App.syncInewsRefreshLoop("已清除 iNEWS 帳號密碼");
        await reopenSettings();
      } catch (err) {
        inewsCredStatus(`⚠ 清除失敗：${err}`, true);
      }
    });
    el("openInewsLogBtn").addEventListener("click", async () => {
      try {
        el("inewsLogStatus").textContent = await invoke("open_inews_log_folder");
      } catch (err) {
        el("inewsLogStatus").textContent = `⚠ ${err}`;
      }
    });
    el("testInewsBtn").addEventListener("click", async () => {
      inewsCredStatus("連線中…", false);
      try {
        inewsCredStatus(`✅ ${await invoke("test_inews_connection")}`, false);
      } catch (err) {
        inewsCredStatus(`⚠ ${err}`, true);
      }
    });

    el("diagnoseCollabBtn").addEventListener("click", App.diagnoseCollab);
    el("resetCollabCacheBtn").addEventListener("click", () => {
      if (!window.confirm("清除這台協作工具的本機快取並重開協作視窗？文件內容在伺服器上，不會不見；重開要重新下載，約半分鐘。")) return;
      App.resetCollabCache("設定頁手動按");
    });
    el("windowSizeBtns").addEventListener("click", async (e) => {
      const btn = e.target.closest("button[data-size]");
      if (!btn) return;
      try {
        el("windowSizeNote").textContent = `✅ ${await invoke("set_window_size", { preset: btn.dataset.size })}`;
      } catch (err) {
        el("windowSizeNote").textContent = `⚠ 調整視窗大小失敗：${err}`;
      }
    });
    el("exportCollabBtn").addEventListener("click", App.exportCollabText);
    el("checkUpdateBtn").addEventListener("click", () => App.checkForUpdate({ silent: false }));
    App.showCurrentVersion();

    el("themeSelect").addEventListener("change", (e) => applyTheme(e.target.value));
    el("browseDefaultFolderBtn").addEventListener("click", async () => {
      const folder = await invoke("pick_folder", { startDir: el("defaultFolderInput").value || null });
      if (folder) el("defaultFolderInput").value = folder;
    });
    let cutRuntimeBusy = false;
    const applyCutRuntimeView = (rt) => {
      const view = L.cutRuntimeStatusView(rt);
      const badge = el("cutRuntimeStatusBadge");
      if (badge) {
        badge.className = `badge ${view.badgeClass}`;
        badge.textContent = view.label;
      }
      const detail = el("cutRuntimeStatusDetail");
      if (detail) detail.textContent = view.detail;
      const useBtn = el("cutUseRuntimeBtn");
      if (useBtn) {
        useBtn.classList.toggle("hidden", !view.suggestSwitch);
        useBtn.disabled = cutRuntimeBusy;
      }
      const dlBtn = el("cutDownloadRuntimeBtn");
      if (dlBtn) {
        dlBtn.textContent = view.downloadLabel;
        dlBtn.disabled = !view.canDownload || cutRuntimeBusy;
      }
      const hint = el("cutRuntimeOfflineHint");
      if (hint) hint.textContent = view.offlineHint;
    };
    const setCutRuntimeBtnsDisabled = (disabled) => {
      const useBtn = el("cutUseRuntimeBtn");
      const dlBtn = el("cutDownloadRuntimeBtn");
      const zipBtn = el("cutInstallZipBtn");
      if (useBtn) useBtn.disabled = disabled;
      if (dlBtn) dlBtn.disabled = disabled;
      if (zipBtn) zipBtn.disabled = disabled;
    };
    el("cutUseRuntimeBtn").addEventListener("click", async () => {
      if (cutRuntimeBusy) return;
      const rt = await fetchCutRuntimeStatus();
      applyCutRuntimeView(rt);
      if (!window.confirm(L.cutRuntimeSwitchConfirmText(rt, "settings"))) return;
      const out = el("cutRuntimeActionStatus");
      cutRuntimeBusy = true;
      setCutRuntimeBtnsDisabled(true);
      out.textContent = "正在切換為內建剪輯元件…";
      out.style.color = "var(--muted)";
      try {
        const nextRt = await App.switchCustomPythonToRuntime();
        config.cut.python = "";
        const pyInput = document.querySelector('[data-cfg="cut.python"]');
        if (pyInput) pyInput.value = "";
        if (L.cutRuntimeStep(nextRt) === "unavailable") {
          const statusEl = el("cutRuntimeActionStatus");
          if (statusEl) {
            statusEl.textContent = L.cutRuntimeUnavailableText(nextRt);
            statusEl.style.color = "var(--danger)";
          }
          return;
        }
        if (L.cutRuntimeStep(nextRt) === "download") {
          await App.installCutRuntimeOnce({
            onProgress: (txt) => {
              const statusEl = el("cutRuntimeActionStatus");
              if (statusEl) statusEl.textContent = txt;
            },
            logPrefix: "[設定]",
          });
        }
        const statusEl = el("cutRuntimeActionStatus");
        if (statusEl) {
          statusEl.textContent = "✅ 已改用內建剪輯元件";
          statusEl.style.color = "var(--ok)";
        }
      } catch (err) {
        const statusEl = el("cutRuntimeActionStatus");
        if (statusEl) {
          statusEl.textContent = `⚠ 切換失敗：${err}`;
          statusEl.style.color = "var(--danger)";
        }
        logDecision(`[設定] 切換內建剪輯元件失敗：${err}`);
      } finally {
        cutRuntimeBusy = false;
        const zipBtnAfter = el("cutInstallZipBtn");
        if (zipBtnAfter) zipBtnAfter.disabled = false;
        applyCutRuntimeView(await fetchCutRuntimeStatus());
      }
    });
    el("cutDownloadRuntimeBtn").addEventListener("click", async () => {
      if (cutRuntimeBusy) return;
      const rt = await fetchCutRuntimeStatus();
      applyCutRuntimeView(rt);
      const view = L.cutRuntimeStatusView(rt);
      if (!view.canDownload) return;
      if (!App.isCutRuntimeInstalling?.() && !window.confirm(L.cutRuntimeConfirmText(rt, "settings"))) return;
      const out = el("cutRuntimeActionStatus");
      cutRuntimeBusy = true;
      setCutRuntimeBtnsDisabled(true);
      out.textContent = "準備下載剪輯元件…";
      out.style.color = "var(--muted)";
      try {
        await App.installCutRuntimeOnce({
          onProgress: (txt) => {
            const statusEl = el("cutRuntimeActionStatus");
            if (statusEl) statusEl.textContent = txt;
          },
          logPrefix: "[設定]",
        });
        const statusEl = el("cutRuntimeActionStatus");
        if (statusEl) {
          statusEl.textContent = "✅ 剪輯元件安裝完成";
          statusEl.style.color = "var(--ok)";
        }
      } catch (err) {
        const statusEl = el("cutRuntimeActionStatus");
        if (statusEl) {
          statusEl.textContent = `⚠ 下載／更新剪輯元件失敗：${err}`;
          statusEl.style.color = "var(--danger)";
        }
        logDecision(`[設定] 下載／更新剪輯元件失敗：${err}`);
      } finally {
        cutRuntimeBusy = false;
        const zipBtnAfter = el("cutInstallZipBtn");
        if (zipBtnAfter) zipBtnAfter.disabled = false;
        applyCutRuntimeView(await fetchCutRuntimeStatus());
      }
    });
    el("cutInstallZipBtn").addEventListener("click", async () => {
      if (cutRuntimeBusy) return;
      const out = el("cutRuntimeActionStatus");
      cutRuntimeBusy = true;
      setCutRuntimeBtnsDisabled(true);
      out.textContent = "解壓安裝中…";
      out.style.color = "var(--muted)";
      try {
        const res = await invoke("cut_runtime_install_from_file");
        const statusEl = el("cutRuntimeActionStatus");
        if (statusEl) {
          statusEl.textContent = res ? `✅ ${res}` : "";
          if (res) statusEl.style.color = "var(--ok)";
        }
      } catch (err) {
        const statusEl = el("cutRuntimeActionStatus");
        if (statusEl) {
          statusEl.textContent = `⚠ 離線安裝失敗：${err}`;
          statusEl.style.color = "var(--danger)";
        }
      } finally {
        cutRuntimeBusy = false;
        const zipBtnAfter = el("cutInstallZipBtn");
        if (zipBtnAfter) zipBtnAfter.disabled = false;
        applyCutRuntimeView(await fetchCutRuntimeStatus());
      }
    });
    el("exportConfigTemplateBtn").addEventListener("click", async () => {
      const out = el("configTemplateStatus");
      try {
        const savedPath = await invoke("export_config_template");
        if (!savedPath) return;
        out.textContent = `✅ 已匯出至 ${savedPath}`;
        out.style.color = "var(--ok)";
      } catch (err) {
        out.textContent = `⚠ 匯出失敗：${err}`;
        out.style.color = "var(--danger)";
      }
    });
    el("importConfigTemplateBtn").addEventListener("click", async () => {
      const out = el("configTemplateStatus");
      try {
        const prevCollabUrl = L.normalizeCollabUrl(S.inewsCfg.collab_url);
        const prevCollabRoom = L.effectiveCollabRoom(S.inewsCfg.collab_room);
        const merged = await invoke("import_config_template");
        if (!merged) return;
        const changes = L.templateEndpointChanges(S.inewsCfg, merged.inews);
        if (changes.length > 0) {
          if (!window.confirm(L.formatTemplateEndpointConfirm(changes))) {
            out.textContent = "已取消匯入設定範本，未套用任何變更。";
            out.style.color = "var(--muted)";
            return;
          }
        }
        await invoke("save_config", { config: merged });
        logDecision("[設定] 已匯入設定範本");
        config.ui.theme = merged.ui.theme;
        applyAppConfig(merged);
        App.updateKeywordButton();
        await App.syncCollabWindowIfChanged(prevCollabUrl, prevCollabRoom, "匯入設定範本");
        await App.syncInewsRefreshLoop("已匯入設定範本");
        await reopenSettings();
        const after = el("configTemplateStatus");
        if (after) {
          after.textContent = "✅ 已匯入設定範本（本機角色開關、單機路徑與憑證皆已保留）";
          after.style.color = "var(--ok)";
        }
      } catch (err) {
        out.textContent = `⚠ 匯入失敗：${err}`;
        out.style.color = "var(--danger)";
      }
    });

    el("resetConfigBtn").addEventListener("click", async () => {
      const status = el("settingsStatus");
      try {
        const prevCollabUrl = L.normalizeCollabUrl(S.inewsCfg.collab_url);
        const prevCollabRoom = L.effectiveCollabRoom(S.inewsCfg.collab_room);
        const reset = await invoke("reset_config");
        config.ui.theme = reset.ui.theme;
        applyAppConfig(reset);
        await App.syncCollabWindowIfChanged(prevCollabUrl, prevCollabRoom, "還原預設設定");
        await App.syncInewsRefreshLoop("設定已還原預設");
        App.updateKeywordButton();
        await reopenSettings();
      } catch (err) {
        status.textContent = `還原失敗：${err}`;
        status.style.color = "var(--danger)";
      }
    });

    el("saveConfigBtn").addEventListener("click", async () => {
      const status = el("settingsStatus");
      try {
        const prevCollabUrl = L.normalizeCollabUrl(S.inewsCfg.collab_url);
        const prevCollabRoom = L.effectiveCollabRoom(S.inewsCfg.collab_room);
        const updated = readConfigFromForm(config);
        await invoke("save_config", { config: updated });
        config.ui.theme = updated.ui.theme;
        const newFolder = updated.import?.default_folder ?? "";
        applyAppConfig(updated);
        App.updateKeywordButton();
        await App.syncCollabWindowIfChanged(prevCollabUrl, prevCollabRoom, "設定");
        await App.syncInewsRefreshLoop("設定已更新");
        if (!S.currentFolder && newFolder) await App.importFolder(newFolder);
        else if (newFolder !== S.currentFolder) App.setCurrentFolder(newFolder);
        applyCutRuntimeView(await fetchCutRuntimeStatus());
        status.textContent = "已儲存";
        status.style.color = "var(--ok)";
      } catch (err) {
        status.textContent = `儲存失敗：${err}`;
        status.style.color = "var(--danger)";
      }
    });
  }

  function initModals() {
    el("settingsBtn").addEventListener("click", openSettings);
    el("rundownSearchBtn")?.addEventListener("click", openRundownSearch);
  }

  Object.assign(App, {
    clearUnknownSeen,
    queueUnknownReviews,
    reviewBeep,
    flashTaskbar,
    openSettings,
    initModals,
  });
})(window);
