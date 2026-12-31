/**
 * Shared App namespace, Tauri bindings, centralized mutable state, banners, themes,
 * progress bar, modal helpers, decision log deduplication, and config application.
 */
(function (root) {
  const App = (root.App = root.App || {});
  const { invoke, convertFileSrc } = window.__TAURI__.core;
  const { listen } = window.__TAURI__.event;
  const L = window.AppLogic;

  App.tauri = { invoke, convertFileSrc, listen };

  const S = (App.state = {
    items: [],
    activeFilter: "all",
    currentFolder: "",
    hasApiKey: false,
    hasCompared: false,
    writtenSlugs: new Set(),
    dateHeaderOwed: "",
    compareDay: "",
    compareHoldsAutoWrite: false,
    dateHeaderWrittenFor: "",
    keywordCount: undefined,
    keywordSeparator: " ",
    entryBlankLines: undefined,
    keywordMaxPerRun: undefined,
    noUploadLabel: "",
    keywordCsvLine: true,
    viewMode: "script",
    inewsCfg: {},
    inewsVersions: new Map(),
    inewsShow: "",
    inewsLastMeta: null,
    lastWrittenShow: "",
    closedShows: new Set(),
    programDividers: new Map(),
    inewsSessionStart: false,
    writeSessionRestorePending: true,
    writeSessionDay: "",
    lastSavedWriteSession: "",
    writtenPrints: new Set(),
    writtenKeys: new Set(),
    writtenStories: new Map(),
    writtenRefreshCounts: new Map(),
    misfires: [],
    inewsTimer: null,
    nextRoundAt: null,
    lastWriteShown: null,
    inewsBusy: false,
    inewsRoundActive: false,
    renderDeferred: false,
    keywordCooldownUntil: 0,
    cooldownTimer: null,
    prelistWanted: false,
    bulkHoldSeconds: 0,
    collabDocReady: false,
    collabWaitLogged: false,
    collabNotReadyMsg: "",
    compareTimeoutStreak: 0,
    vanishStreaks: new Map(),
    writeSync: { writtenAt: new Map(), synced: new Set(), deleted: new Set(), deletedSlugs: new Set(), otherKeys: new Set() },
    guardSync: { syncedAt: 0, pushedAt: 0 },
    unconfirmedWrites: [],
    refreshArmed: new Set(),
    prelistDoneFor: "",
    prelistAttemptFor: "",
    collabRoomSaving: false,
    collabRoomChangedAt: 0,
    collabRoomGen: 0,
    collabRoomSwitch: null,
    cutObserveActive: false,
    cutObserveCollabOpened: false,
    observeCompareError: "",
    cutObserveCredError: "",
    syncLoopCredPending: false,
    reviewing: null,
    cutEnabled: false,
    cutWatch: null,
    cutWatchStartingUntil: 0,
    cutWatchBgTimer: null,
    cutDay: { state: {}, reviews: {}, root: "", pending: [], results: {}, delivered: {}, delivering: null, deliverEnabled: false },
    cutSelected: "",
    cutEdit: null,
    cutEditKey: "",
    cutSubmitted: null,
    cutPlayer: "product",
    cutPv: null,
    cutThumbs: null,
    cutMediaSeq: 0,
    cutShownFrame: null,
    cutDrag: null,
    cutStopAtOut: false,
    cutWidenMediaTimer: null,
    cutShuttle: { rate: 0, mode: "idle" },
    cutShuttleBuffering: false,
  });

  const el = (id) => document.getElementById(id);
  const slugOf = L.cardSlug;

  function setBanner(id, text, kind = "") {
    const node = el(id);
    if (!node) return;
    node.className = kind ? `compare-status ${kind}` : "compare-status";
    node.classList.toggle("hidden", !text);
    node.textContent = text;
  }

  function escapeHtml(s) {
    return L.escapeHtml(s);
  }

  const THEMES = [
    { id: "light", name: "預設（墨藍＋紙色）" },
    { id: "dark", name: "深色" },
    { id: "control", name: "主控室（深色）" },
    { id: "warm", name: "暖色護眼" },
    { id: "warm-studio", name: "溫潤引導（剪輯視覺化）" },
    { id: "slate", name: "石墨藍" },
    { id: "contrast", name: "高對比" },
  ];

  function applyTheme(theme) {
    document.documentElement.dataset.theme = theme && theme !== "light" ? theme : "";
  }

  function showProgress(done, total, label) {
    el("progressWrap").classList.remove("hidden");
    const pct = total > 0 ? Math.round((done / total) * 100) : 0;
    el("progressFill").style.width = `${pct}%`;
    el("progressLabel").textContent = label ?? `${done} / ${total}`;
  }

  function hideProgress() {
    el("progressWrap").classList.add("hidden");
    el("progressFill").style.width = "0";
    el("progressLabel").textContent = "";
  }

  /** 畫面上有開著的對話框（只看可見者），決定快捷鍵是否讓給它。 */
  function modalShown() {
    return L.anyBackdropShown([...document.querySelectorAll(".modal-backdrop")].map((b) => getComputedStyle(b).display));
  }

  function closeOnBackdrop(backdrop, close) {
    let downOnBackdrop = false;
    backdrop.addEventListener("mousedown", (e) => { downOnBackdrop = e.target === backdrop; });
    backdrop.addEventListener("click", (e) => {
      const closes = L.backdropClickCloses(downOnBackdrop, e.target === backdrop);
      downOnBackdrop = false;
      if (closes) close();
    });
  }

  let logFailShown = false;
  function logDecision(line) {
    invoke("append_decision_log", { line }).catch((err) => {
      console.warn("決策紀錄寫入失敗", err);
      if (logFailShown) return;
      logFailShown = true;
      setBanner("inewsStatus", `⚠ 決策紀錄寫不進去，之後的判斷可能沒有留下紀錄：${err}`, "warn");
    });
  }

  const lastNotes = new Map();
  function noteOnce(kind, line) {
    const changed = L.noteChange(lastNotes, kind, line);
    if (changed) logDecision(changed);
  }

  async function runKeywordBatch({ batch, list, render: renderFn, onResults, onBatchError }) {
    if (!batch || batch.length === 0) return false;
    showProgress(0, batch.length, `產生關鍵字 0 / ${batch.length}`);
    batch.forEach((i) => { i.keywordStatus = "loading"; });
    renderFn();
    let rateLimited = false;
    try {
      const results = await invoke("generate_keywords_batch", {
        items: batch.map((i) => ({ id: i.id, title: i.title, body: i.body })),
        count: S.keywordCount,
      });
      for (const r of results) {
        const item = list.find((i) => i.id === r.id);
        if (!item) continue;
        if (r.keywords) {
          item.keywords = r.keywords.join(S.keywordSeparator);
          item.keywordStatus = "idle";
          item.keywordError = "";
        } else {
          item.keywordStatus = "error";
          item.keywordError = r.error ?? "未知錯誤";
        }
      }
      rateLimited = Boolean(onResults?.(results));
    } catch (err) {
      batch.forEach((i) => { i.keywordStatus = "error"; i.keywordError = String(err); });
      hideProgress();
      rateLimited = Boolean(onBatchError?.(err));
    }
    renderFn();
    return rateLimited;
  }

  function dateHeaderWritten() {
    if (S.dateHeaderOwed) S.dateHeaderWrittenFor = S.compareDay;
    S.dateHeaderOwed = "";
  }

  function outputFieldsOf(i) {
    const fields = i.dto[i.kind] ?? i.dto;
    return {
      bucket: i.bucket,
      included: i.included,
      slug: fields.slug,
      slug_marker: L.slugLineMarker(fields, i.prelisted),
      style: fields.style,
      time: fields.time,
      group: fields.group,
      title: i.title,
      body: i.body,
      keywords: i.keywords,
      keywords_csv: S.keywordCsvLine,
    };
  }

  function buildOutput() {
    return L.buildOutputText(S.items.map(outputFieldsOf), S.entryBlankLines);
  }

  function applyInewsConfig(config) {
    S.inewsCfg = { ...S.inewsCfg, ...(config.inews ?? {}) };
    App.renderCollabRoomUi?.();
    S.keywordCsvLine = config.output?.keyword_csv_line !== false;
    if (Number.isFinite(config.output?.keyword_count) && config.output.keyword_count >= 1) {
      S.keywordCount = Math.floor(config.output.keyword_count);
    }
    if (typeof config.output?.keyword_separator === "string") {
      S.keywordSeparator = config.output.keyword_separator;
    }
    if (Number.isFinite(config.output?.entry_blank_lines) && config.output.entry_blank_lines >= 0) {
      S.entryBlankLines = Math.floor(config.output.entry_blank_lines);
    }
  }

  function applyAppConfig(config) {
    applyTheme(config.ui?.theme);
    if (Number.isFinite(config.gemini?.max_per_run)) S.keywordMaxPerRun = config.gemini.max_per_run;
    if (config.annotations?.no_upload_label !== undefined) S.noUploadLabel = config.annotations.no_upload_label;
    App.applyEveningConfig?.(config);
    App.applyCutConfig?.(config);
    applyInewsConfig(config);
  }

  async function refreshApiKeyStatus() {
    const status = await invoke("get_api_key_status");
    S.hasApiKey = status.has_key;
    App.updateKeywordButton?.();
    App.renderEvening?.();
    return status;
  }

  function initShared() {
    listen("keyword-progress", (event) => {
      const { done, total, current } = event.payload;
      if (done >= total) {
        showProgress(total, total, `關鍵字完成 ${total} / ${total}`);
        setTimeout(hideProgress, 1200);
      } else {
        showProgress(done, total, `產生關鍵字 ${done + 1} / ${total}：${current ?? ""}`);
      }
    });

    let lastTopH = 0;
    new ResizeObserver(([entry]) => {
      const h = Math.round(entry.target.getBoundingClientRect().height);
      if (h > 0 && h !== lastTopH) {
        lastTopH = h;
        document.documentElement.style.setProperty("--top-h", `${h}px`);
      }
    }).observe(document.querySelector(".topbar"));

    document.querySelectorAll("details.more").forEach((menu) => {
      menu.querySelector(".menu").addEventListener("click", (e) => {
        if (e.target.closest("button")) menu.open = false;
      });
    });
    document.addEventListener("click", (e) => {
      document.querySelectorAll("details.more[open]").forEach((menu) => {
        if (!menu.contains(e.target)) menu.open = false;
      });
    });
  }

  Object.assign(App, {
    el,
    slugOf,
    setBanner,
    escapeHtml,
    THEMES,
    applyTheme,
    showProgress,
    hideProgress,
    modalShown,
    closeOnBackdrop,
    logDecision,
    noteOnce,
    runKeywordBatch,
    dateHeaderWritten,
    outputFieldsOf,
    buildOutput,
    applyInewsConfig,
    applyAppConfig,
    refreshApiKeyStatus,
    initShared,
  });
})(window);
