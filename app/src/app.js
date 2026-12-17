const { invoke, convertFileSrc } = window.__TAURI__.core;
const { listen } = window.__TAURI__.event;
// Pure decision rules live in logic.js so they can be unit-tested without a DOM;
// this file keeps only wiring, rendering and IPC. See app/tests/logic.test.js.
const {
  statusBarView,
  DEFAULT_COLLAB_ROOM,
  normalizeCollabRoom,
  collabRoomLabel,
  suggestCollabRoom,
  syncObservedCollabRoom,
  itemFromDto,
  sortByTime,
  rundownRows,
  defaultSelection,
  sortSearchHits,
  isAlreadyInDoc,
  isNoUpload,
  canOutputBucket,
  isOutputBucket,
  decideInclusion,
  summarizeMatches,
  selectKeywordTargets,
  splitKeywordRun,
  isRateLimitError,
  computeFunnel,
  rowTone,
  outgoingItems: outgoingOf,
  buildOutputText,
  eveningItemFromDto,
  decideEveningMatch,
  sortByTime: sortEvening,
  groupKey,
  groupTagLine,
  buildEveningGroupHead,
  mmddOf,
  buildEveningText,
  eveningGroups,
  buildEveningGroupText,
  buildEveningSlugList,
  buildEveningExport,
  formatEveningCutSummary,
  mergeEveningEdits,
  inewsItemsFromSummary,
  holdLabel,
  findMisfires,
  writeParts,
  unknownReviewTargets,
  vanishedWrites,
  noteWriteTimes,
  confirmSynced,
  holdDeleted,
  matchLabelOf,
  reopenForRewrite,
  stuckReasons,
  heldReasonLine,
  keepManualCards,
  tickManualLoad,
  findLoadedCard,
  diffInewsVersions,
  writtenKey,
  isPendingWrite,
  mergeInewsItems,
  autoWriteCandidates,
  pendingShows,
  composeInewsWrite,
  parseSlotSpans,
  formatSlotSpans,
  parsePrograms,
  noteInewsRound,
  resumeShowForProgram,
  writeSessionSnapshot,
  restoreWriteSession,
  contentPrint,
  adoptWrittenPrints,
  isBeforeWriteStart,
  isBeforeWriteStartShow,
  dropBeforeWriteStartShows,
  isDividerOwed,
  needsPrelist,
  applyPrelist,
  freshForWrite,
  recordAutoWrite,
  prelistDoneAfterWrite,
  releaseForRewrite,
  slugGuardReport,
  writeLogNote: writeLogNoteFor,
  roundLateNote,
  heldText: heldTextFor,
  noteChange,
  COLLAB_NOT_READY,
  isCollabNotReady,
  slugLineMarker,
  activityPausesAuto,
  cutDayKey,
  cutDefaultDay,
  cutDeliverState,
  cutDeliverAlerts,
  cutRightButtonText,
  cutLabel,
  cutRows,
  cutStats,
  CUT_FRAME,
  cutClockText,
  cutEditFor,
  cutEditForRecord,
  cutEditMoveTo,
  cutParseClock,
  cutCanWiden,
  cutWiden,
  cutWheelZoom,
  cutProgressState,
  cutSetEdge,
  cutSetHead,
  cutKey,
  cutFrameAt,
  cutPos,
  cutTicks,
  cutTimeOf,
  cutZoom,
  cutPan,
  cutTimecode,
  cutEdited,
  cutRequestOf,
  cutPreviewMap,
  cutSeekTime,
  cutFrameOfMedia,
  cutRequestState,
  cutWatchView,
  collabHealthView,
  collabShouldResetCache,
  inewsRefreshMode,
  shouldCompareInRound,
  cutRefreshNote: cutRefreshNoteOf,
  otherWrittenEntries,
  otherWrittenLogLine,
  backdropClickCloses,
  anyBackdropShown,
  cutRuntimeStep,
  cutCheckSummary,
  cutRuntimeProgressText,
} = window.AppLogic;

/** @type {Array<{dto: any, id: string, included: boolean, title: string, body: string, keywords: string, keywordStatus: string, keywordError: string}>} */
let items = [];
let activeFilter = "all";
let currentFolder = "";
let hasApiKey = false;
/** True once a compare has run against the current card set; reset on every import. */
let hasCompared = false;
/** Slugs this session has already pushed into the shared doc, so a stale outline
 *  (it re-renders on a debounce) can never let the same entry be written twice. */
const writtenSlugs = new Set();
/** Today's date divider, owed before the next write because the last compare found
 *  no section for today yet (v0.3.2). Cleared once a write carries it. */
let dateHeaderOwed = "";
/** Day (MMDD) of the last compare, and the day whose divider this session already
 *  wrote: the scraped doc can lag behind a write, and a stale compare must not ask
 *  for the same divider twice. */
let compareDay = "";
/** The last compare could not find yesterday's section: auto-write waits for a click. */
let compareHoldsAutoWrite = false;
let dateHeaderWrittenFor = "";

function dateHeaderWritten() {
  if (dateHeaderOwed) dateHeaderWrittenFor = compareDay;
  dateHeaderOwed = "";
}
/** Output formatting settings; overwritten from config.output on startup/save/reset. */
let keywordCount = 4;
let keywordSeparator = " ";
let entryBlankLines = 1;
/** Max entries one keyword run may send; overwritten from config on startup.
 *  Matches the free tier's per-minute request cap. 0 = no cap. */
let keywordMaxPerRun = 15;
/** The configured 勿上網 label, overwritten from config on startup. Entries carrying
 *  it are kept out of batch keyword runs -- see selectKeywordTargets in logic.js. */
let noUploadLabel = "(勿上網)";

const el = (id) => document.getElementById(id);

const slugOf = (item) => (item.dto[item.kind] ?? item.dto).slug;

function escapeHtml(s) {
  return (s ?? "").replace(/[&<>"']/g, (c) => ({
    "&": "&amp;", "<": "&lt;", ">": "&gt;", '"': "&quot;", "'": "&#39;",
  }[c]));
}

// Minimal word-ish diff: highlight the whole old/new strings when they differ.
// Punctuation normalization changes individual characters throughout the string,
// so a char-level diff is noisier to read than just showing before/after in full.
function renderDiff(before, after) {
  if (before === after) return null;
  return `<div class="diff-box"><span class="diff-old">${escapeHtml(before)}</span>\n<span class="diff-new">${escapeHtml(after)}</span></div>`;
}

/// 匯入資料夾 always reads the folder bound in settings (預設匯入資料夾) -- there is
/// deliberately no second "pick a folder" path, so which folder gets imported is
/// decided in exactly one place. With nothing bound yet it opens settings to bind one.
async function importConfiguredFolder() {
  if (!currentFolder) {
    await openSettings();
    el("settingsStatus").textContent = "請先設定「預設匯入資料夾」並儲存，之後按「匯入資料夾」就會直接匯入。";
    el("defaultFolderInput")?.focus();
    return;
  }
  await importFolder(currentFolder);
}

/// The one import path shared by startup and 匯入資料夾. A folder that has since been
/// deleted/renamed only surfaces on the label, so it can be re-bound in settings.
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
  currentFolder = folder;
  el("folderLabel").textContent = folder;
  el("clearFolderBtn").disabled = !folder;
  el("importBtn").title = folder ? `匯入：${folder}` : "請先到設定綁定預設匯入資料夾";
}

/// Clears the on-screen cards only. Deliberately separate from 清空資料夾, which
/// deletes files on disk -- this one touches nothing outside the UI.
function clearCards() {
  clearCooldown();
  items = [];
  selectedId = null;
  selectedByUser = false;
  // The next iNEWS poll then sees every story as new again; writtenKeys stays, so
  // nothing already written goes in twice.
  inewsVersions = new Map();
  hideInewsConfirm();
  hasCompared = false;
  el("summary").classList.add("hidden");
  el("listHead").classList.add("hidden");
  el("emptyState").classList.remove("hidden");
  el("listRows").innerHTML = "";
  el("editor").innerHTML = `<div class="editor-empty">還沒有稿件。</div>`;
  placeGlide();
  el("compareBtn").disabled = true;
  el("copyBtn").disabled = true;
  el("saveBtn").disabled = true;
  el("writeBackBtn").disabled = true;
  el("clearCardsBtn").disabled = true;
  el("compareStatus").classList.add("hidden");
  el("funnel").classList.add("hidden");
  updateKeywordButton();
  hideProgress();
}

async function clearFolder() {
  if (!currentFolder) return;
  const ok = window.confirm(`確定要永久刪除「${currentFolder}」內所有 .txt 檔案嗎？此動作無法復原。`);
  if (!ok) return;
  const btn = el("clearFolderBtn");
  btn.disabled = true;
  try {
    const deleted = await invoke("clear_folder", { folder: currentFolder });
    window.alert(`已刪除 ${deleted} 個 .txt 檔案。`);
    // Reuse the single reset path so no piece of state (funnel, compare flag,
    // progress bar) can be forgotten here but remembered there.
    clearCards();
  } catch (err) {
    window.alert(`清空資料夾失敗：${err}`);
  } finally {
    btn.disabled = !currentFolder;
  }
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

/// The theme id lives in config.toml, not browser storage, so it stays put across
/// restarts and only changes when someone saves a different one in settings.
function applyTheme(theme) {
  document.documentElement.dataset.theme = theme && theme !== "light" ? theme : "";
}

/// Applies the saved theme, then loads the configured default folder and imports it
/// straight away so the usual flow (open app -> cards are already there) needs no
/// clicking. A folder that has since been deleted/renamed must not block startup;
/// importFolder only surfaces the failure on the label.
async function initFromConfig() {
  let config;
  try {
    config = await invoke("get_config");
  } catch (err) {
    console.error("讀取設定失敗", err);
    return;
  }
  applyTheme(config.ui?.theme);
  if (Number.isFinite(config.gemini?.max_per_run)) keywordMaxPerRun = config.gemini.max_per_run;
  noUploadLabel = config.annotations?.no_upload_label ?? noUploadLabel;
  applyInewsConfig(config);
  await startupActions(config.ui);
  if (config.cut?.enabled) await loadCutWatch();
  const folder = config.import.default_folder;
  if (!folder) return;

  await importFolder(folder);
}

// --- Progress bar (driven by the backend's per-item "keyword-progress" event; it
// counts loop iterations locally and costs no extra API calls) ---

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

listen("keyword-progress", (event) => {
  const { done, total, current } = event.payload;
  if (done >= total) {
    showProgress(total, total, `關鍵字完成 ${total} / ${total}`);
    setTimeout(hideProgress, 1200);
  } else {
    showProgress(done, total, `產生關鍵字 ${done + 1} / ${total}：${current ?? ""}`);
  }
});

/// After an import, compare against the shared doc — and stop there.
///
/// Keyword generation is deliberately NOT run automatically. Producers tidy up roughly
/// every half hour, so one import routinely holds dozens of scripts; firing them all at
/// Gemini on import walks straight into the free tier's per-minute cap and hands back a
/// screen of failed cards, having spent quota on entries the user may not even keep.
/// Compare still runs on its own because it costs nothing and it is what prunes the
/// keyword list, so by the time the user presses 產生關鍵字 the targets are already
/// narrowed to entries that actually need to go in.
async function runAutoPipeline() {
  if (items.length === 0) return;
  const status = el("compareStatus");

  let compared = false;
  try {
    await compareWithCollabDoc({ silent: true });
    compared = hasCompared;
  } catch {
    compared = false;
  }

  if (!compared) {
    status.classList.remove("hidden");
    status.className = "compare-status";
    status.textContent =
      "已匯入。尚未比對（協作工具視窗還沒開），請先點「開啟協作工具」再按「比對」，以免重複寫入。";
  }
  updateKeywordButton();
}

function keywordTargets() {
  // 每天開始寫入以前的節次（例：0600）永遠不會自動寫，也就不花額度產生關鍵字。
  return selectKeywordTargets(items, noUploadLabel).filter((i) => !beforeWriteStartShow(i));
}

// --- 每天開始寫入的時間（v0.3.26）---
// 設定 inews.write_start（預設 07:00）：播出日開始（02:00）到這個時間之前，自動流程照常讀 iNEWS、
// 比對、產生關鍵字，但不寫入協作文件；時間到了才開始寫，而且只寫這個時間之後的節次 ——
// 跟 07:00 才打開工具一樣。早上 06:00 到班就可以先開著。空白＝不限制。
// 判斷在 logic.js（isBeforeWriteStart／isBeforeWriteStartShow），這裡只帶入設定和現在時間。

/** 現在還沒到每天開始寫入的時間。 */
function beforeWriteStart(now = new Date()) {
  return isBeforeWriteStart(now.getHours() * 60 + now.getMinutes(), inewsCfg);
}

/** 這張 iNEWS 卡片屬於開始寫入時間以前的節次（例：開始時間 07:00，0600 節的稿）。 */
function beforeWriteStartShow(item) {
  return isBeforeWriteStartShow(item, inewsCfg);
}

function loadSummary(summary) {
  // A fresh card set has not been compared against the doc yet, whatever the previous
  // set's state was -- otherwise the write-back guard would trust a stale comparison.
  hasCompared = false;
  clearCooldown();
  items = summary.inews ? inewsItemsFromSummary(summary) : summary.entries.map(itemFromDto);
  rememberInewsVersions(summary);
  // Running order: earliest 累積時間 first, because that is the order tapes get cut
  // in. Sorting here means the card list and the written-back output share it.
  items = sortByTime(items);
  el("compareBtn").disabled = items.length === 0;

  el("statPassed").textContent = summary.passed;
  el("statUnknown").textContent = summary.unknown;
  el("statManual").textContent = summary.needs_manual;
  el("statFiltered").textContent = summary.filtered;
  el("statFailed").textContent = summary.failed;
  el("summary").classList.remove("hidden");
  el("listHead").classList.toggle("hidden", items.length === 0);
  el("emptyState").classList.toggle("hidden", items.length > 0);

  el("clearCardsBtn").disabled = items.length === 0;

  renderFunnel();
  render();
}

/// The single answer to "what would 複製／存檔／寫入 send right now?" -- every one of
/// those three has to agree, so none of them may re-derive the rule. The rule itself
/// lives in logic.js, where a test can reach it.
function outgoingItems() {
  return outgoingOf(items);
}

/// Output buttons follow the ticks, not the import-time parse tally. Deriving them
/// from the tally alone left a rescued 已濾除 (or 未知樣式) entry with everything on
/// screen ready to go and 寫入 still greyed out.
function updateOutputButtons() {
  const none = outgoingItems().length === 0;
  el("copyBtn").disabled = none;
  el("saveBtn").disabled = none;
  el("writeBackBtn").disabled = none;
}

/// One line answering "if I press 寫入 now, what goes in?" -- the stat pills above are
/// filters for the parse outcome, which is a different question and doesn't tell the
/// user what the write button will actually do.
function renderFunnel() {
  updateOutputButtons();
  const node = el("funnel");
  const { pending, skipped, outgoing } = computeFunnel(items);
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
    (hasCompared ? "" : `<span class="muted">（尚未比對，數字未扣除文件中已有的）</span>`);
}

function cardHtml(item) {
  const { dto, kind, bucket, id } = item;
  const fields = dto[kind] ?? dto;

  const badgeLabel = {
    Passed: "通過",
    UnknownStyle: "未知樣式",
    NeedsManualContent: "待補稿",
    // Renders as a full, editable card like any other: it starts unticked, but the
    // slug and body are there so a BS story that unexpectedly needs to go out can be
    // ticked on the spot rather than requiring a blocklist edit and a re-import.
    FilteredByStyle: "已濾除",
    // Also a full card, unticked: the reason is the first warning, and whatever could
    // be parsed is already in the fields so a wrongly judged row is one tick away.
    ParseFailed: "解析失敗",
  }[kind];
  const titleDiff = renderDiff(fields.raw_title, fields.raw_title !== undefined ? item.title : "");
  const bodyDiff = renderDiff(fields.raw_body, fields.raw_body !== undefined ? item.body : "");
  const hasDiff = !!(fields.raw_title || fields.raw_body);
  const matchLabel = matchLabelOf(item);
  const matchClass = item.alreadyInDoc ? "removed" : item.matchStatus;
  // The 編輯備註 marker only ever showed up in the output text, so a 勿上網 story was
  // indistinguishable from any other card on screen. Show it where the call is made.
  const marker = (item.slug_marker ?? "").trim();
  const noUpload = isNoUpload(item, noUploadLabel);

  const badges = `
        <span class="badge ${bucket}">${badgeLabel}</span>
        ${marker ? `<span class="badge marker">${escapeHtml(marker)}</span>` : ""}
        ${matchLabel ? `<span class="badge ${matchClass}" title="${escapeHtml(item.matchedLine ?? "")}">${matchLabel}</span>` : ""}
        ${item.crossDay ? `<span class="badge marker" title="${escapeHtml(item.matchedLine ?? "")}">前一天已上傳的重播</span>` : ""}
        ${holdLabel(item) ? `<span class="badge ${item.inews.hold === "suspect" ? "failed" : "marker"}">${holdLabel(item)}</span>` : ""}
        ${item.inews?.recheck ? `<span class="badge marker">複查補寫</span>` : ""}
        ${item.inews?.manual ? `<span class="badge manual-badge" title="從「搜尋 rundown」手動載入，換節次後清掉">手動載入</span>` : ""}`;
  const selected = id === selectedId;
  const tone = rowTone(item);

  // 表格的一列（v0.3.49）：編輯欄不再展開在列下面，點一列就換右邊編輯欄的內容。
  // v0.3.54：「輸出」兩個字由欄位標題代表；準備寫入的列在勾選框旁邊放一個向上的箭頭動畫。
  const row = `
    <div class="card ${bucket} ${selected ? "selected" : ""} tone-${tone} ${item.inews?.manual ? "manual-loaded" : ""}" data-bucket="${bucket}" data-id="${id}">
      <div class="card-head">
        <span class="sel-mark" aria-hidden="true">${selected ? "▶" : ""}</span>
        <label class="include-toggle" title="輸出：勾了就會寫進協作文件">
          <input type="checkbox" class="include-cb" data-id="${id}" ${item.included ? "checked" : ""} />
          ${tone === "out" ? `<span class="send-arrow" role="img" aria-label="準備寫入" title="準備寫入"></span>` : ""}
        </label>
        <span class="c-time mono">${escapeHtml(fields.time)}</span>
        <span class="slug mono" title="${escapeHtml(item.matchedLine ?? "")}">${escapeHtml(fields.slug)}</span>
        <span class="c-style">${escapeHtml(fields.style)}</span>
        <span class="c-group">${escapeHtml(fields.group)}</span>
        <span class="head-rest">
        ${badges}
        <span class="peek">${escapeHtml(item.title)}</span>
        <span class="file-name">${escapeHtml(fields.file_name)}</span>
        </span>
      </div>
    </div>`;

  const editor = `
      <div class="editor-head">
        <div class="editor-slug mono" title="${escapeHtml(item.matchedLine ?? "")}">${escapeHtml(fields.slug)}</div>
        <div class="editor-meta"><span class="mono">${escapeHtml(fields.time)}</span><span>${escapeHtml(fields.style)}</span><span>${escapeHtml(fields.group)}</span>${badges}</div>
        ${item.matchedLine ? `<div class="editor-line mono" title="協作文件裡找到的那一行">${escapeHtml(item.matchedLine)}</div>` : ""}
        <div class="editor-file"><span class="file-name">${escapeHtml(fields.file_name)}</span>
        ${hasDiff ? `<button class="diff-toggle" data-id="${id}">顯示轉換前後</button>` : ""}</div>
      </div>`;

  return { row, editor: editor + cardBodyHtml() };

  function cardBodyHtml() {
  return `
      <div class="editor-body">
      <div class="field">
        <label>標題</label>
        <input type="text" class="edit-title" data-id="${id}" value="${escapeHtml(item.title)}" />
      </div>
      <div id="diff-title-${id}" class="diff-box hidden">${titleDiff ?? "（標點未變動）"}</div>

      <div class="field">
        <div class="field-label-row">
          <label>內文</label>
          <!-- v0.3.52：說明文字收進滑鼠提示，按鈕移到標籤旁，720 高的視窗也放得下整個編輯欄。 -->
          <button class="normalize-btn" data-id="${id}" ${item.normalizing ? "disabled" : ""}
            title="匯入時的標點正規化只跑一次；這裡手動打的或貼上的字要自己按這個才會套用同一套規則（標題＋內文）。">
            ${item.normalizing ? "校正中…" : "校正標點"}
          </button>
        </div>
        <textarea class="edit-body" data-id="${id}">${escapeHtml(item.body)}</textarea>
        ${item.normalizeWarnings && item.normalizeWarnings.length ? `
          <div class="warnings">
            ${item.normalizeWarnings.map((w) => `<div class="w">⚠ ${escapeHtml(w)}</div>`).join("")}
          </div>` : ""}
      </div>
      <div id="diff-body-${id}" class="diff-box hidden">${bodyDiff ?? "（標點未變動）"}</div>

      <div class="field">
        <label>關鍵字（空格分隔）</label>
        <div class="keywords-row">
          <input type="text" class="edit-keywords" data-id="${id}" value="${escapeHtml(item.keywords)}" placeholder="#關鍵字1 #關鍵字2 #關鍵字3 #關鍵字4" />
          <button class="gen-keywords-btn" data-id="${id}" ${!hasApiKey || item.keywordStatus === "loading" ? "disabled" : ""}>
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
      </div>
    `;
  }
}

/// True while an automatic iNEWS round is running. Re-rendering rebuilds every input,
/// so a round must not do it under someone typing into a card -- see render().
let inewsRoundActive = false;
let renderDeferred = false;

/// 右邊編輯欄現在顯示哪一則（v0.3.49）。只有畫面用；重開或換一批稿就重新挑。
let selectedId = null;
/// 使用者自己點過（或在編輯欄打過字）就不再自動換；沒點過時跟著 defaultSelection 走，
/// 這樣比對完、寫入後，右邊會自動換到下一則還要寫的稿。
let selectedByUser = false;
/// 這一次畫出來的表格順序（給 ↑↓ 換選取用）。
let visibleOrder = [];
/// 選取光影（v0.3.52）：一塊半透明的「玻璃」墊在選到的那一列下面。換選取時滑到新的那一列，
/// 落地時輕輕彈一下。它不在 #listRows 裡，所以每輪重畫表格都不會被砍掉，位置不變就不動。
let glideFor = null;
const reduceMotion = window.matchMedia("(prefers-reduced-motion: reduce)");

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
    void glide.offsetWidth; // 先落在位置上，之後的移動才有動畫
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

/// 表格排序（v0.3.51）：點欄位標題切換，同一欄再點一次反過來。預設照時間、後播的在上。
let listSort = { key: "time", dir: "desc" };

/// 欄位標題上的 ▲▼，跟目前的排序一致。主表格和搜尋 rundown 共用。
function markSortHeads(root, sort) {
  root.querySelectorAll(".sort-th").forEach((b) => {
    const on = b.dataset.sort === sort.key;
    b.classList.toggle("on", on);
    b.dataset.dir = on ? sort.dir : "";
    b.setAttribute("aria-sort", on ? (sort.dir === "desc" ? "descending" : "ascending") : "none");
  });
}

/// 點同一欄＝反過來；換欄＝時間預設新的在上，其他欄預設由小到大。
function nextSort(sort, key) {
  if (sort.key === key) return { key, dir: sort.dir === "desc" ? "asc" : "desc" };
  return { key, dir: key === "time" ? "desc" : "asc" };
}

el("listHead").addEventListener("click", (e) => {
  const th = e.target.closest(".sort-th");
  if (!th) return;
  listSort = nextSort(listSort, th.dataset.sort);
  render();
});

function isTypingInList() {
  const a = document.activeElement;
  // 編輯欄搬到右邊後不在 #list 裡面，也要算「正在打字」，不然自動刷新一輪會把正在打的字蓋掉。
  const inCards = a && (el("list").contains(a) || el("editor").contains(a));
  return !!(inCards && (a.tagName === "TEXTAREA" || (a.tagName === "INPUT" && a.type === "text")));
}

el("editor").addEventListener("focusin", () => { selectedByUser = true; });

for (const id of ["list", "editor"]) {
  el(id).addEventListener("focusout", () => {
    // Wait for focus to land: tabbing between two fields of one card is still typing.
    setTimeout(() => { if (renderDeferred && !isTypingInList()) render(); }, 0);
  });
}

function selectCard(id, { scroll = false } = {}) {
  if (!id) return;
  selectedByUser = true;
  if (id === selectedId) return;
  selectedId = id;
  render();
  if (scroll) document.querySelector(`#list .card[data-id="${id}"]`)?.scrollIntoView({ block: "nearest" });
}

// 點表格的一列就換右邊編輯欄；點勾選框、按鈕不算（那些有自己的動作）。
el("list").addEventListener("click", (e) => {
  const row = e.target.closest(".card");
  if (!row || e.target.closest("input, label, button")) return;
  selectCard(row.dataset.id);
});

// ↑↓ 換上一則／下一則（游標在輸入框、選單或彈出視窗裡時不搶按鍵）。
document.addEventListener("keydown", (e) => {
  if (e.key !== "ArrowUp" && e.key !== "ArrowDown") return;
  if (viewMode !== "script" || modalShown()) return;
  const a = document.activeElement;
  if (a && (a.isContentEditable || ["INPUT", "TEXTAREA", "SELECT"].includes(a.tagName) || a.closest("details.more"))) return;
  const at = visibleOrder.indexOf(selectedId);
  const next = visibleOrder[at + (e.key === "ArrowDown" ? 1 : -1)];
  if (!next) return;
  e.preventDefault();
  selectCard(next, { scroll: true });
});

function render() {
  if (inewsRoundActive && isTypingInList()) {
    renderDeferred = true;
    return;
  }
  renderDeferred = false;
  const shown = activeFilter === "all" ? items : items.filter((i) => i.bucket === activeFilter);
  // 照播出時間排、節次之間插分隔列（v0.3.49）；只影響畫面，`items` 本身的順序不動。
  const rows = rundownRows(shown, listSort);
  markSortHeads(el("listHead"), listSort);
  visibleOrder = rows.filter((r) => r.item).map((r) => r.item.id);
  if (!visibleOrder.includes(selectedId)) selectedByUser = false;
  if (!selectedByUser) selectedId = defaultSelection(rows.filter((r) => r.item).map((r) => r.item));
  el("listRows").innerHTML = rows
    .map((r) => (r.divider
      ? `<div class="rundown-divider"><span class="mono">==== ${escapeHtml(r.divider.slice(0, 2))} ====</span><span>${escapeHtml(r.divider)} 節</span></div>`
      : cardHtml(r.item).row))
    .join("");
  // 準備寫入的箭頭接著目前的節奏播（CSP 不准 HTML 裡的 style 屬性，所以從這裡設）。
  el("listRows").style.setProperty("--phase", `${-(Date.now() % 1400) / 1000}s`);
  placeGlide();
  const sel = items.find((i) => i.id === selectedId);
  el("editor").innerHTML = sel
    ? cardHtml(sel).editor
    : `<div class="editor-empty">${items.length ? "點左邊任一則稿，標題、內文、關鍵字會在這裡編輯。也可以用 ↑↓ 換。" : "還沒有稿件。"}</div>`;

  document.querySelectorAll(".edit-title").forEach((elm) => {
    elm.addEventListener("input", (e) => {
      const item = items.find((i) => i.id === e.target.dataset.id);
      if (item) item.title = e.target.value;
    });
  });
  document.querySelectorAll(".edit-body").forEach((elm) => {
    elm.addEventListener("input", (e) => {
      const item = items.find((i) => i.id === e.target.dataset.id);
      if (item) item.body = e.target.value;
    });
  });
  document.querySelectorAll(".edit-keywords").forEach((elm) => {
    elm.addEventListener("input", (e) => {
      const item = items.find((i) => i.id === e.target.dataset.id);
      if (item) item.keywords = e.target.value;
      // Typing keywords by hand takes that entry out of the run.
      updateKeywordButton();
    });
  });
  document.querySelectorAll(".include-cb").forEach((elm) => {
    elm.addEventListener("change", (e) => {
      const item = items.find((i) => i.id === e.target.dataset.id);
      if (item) {
        item.included = e.target.checked;
        // An explicit tick becomes the new baseline, or the next 比對 would silently
        // undo it: decideInclusion rebuilds `included` from `defaultIncluded`, which
        // is false for the buckets a user rescues from (已濾除, 未知樣式). Unticking
        // by hand sticks for the same reason.
        item.defaultIncluded = e.target.checked;
        // 已剔除／已在文件的卡片，比對每輪都會強制取消勾選（defaultIncluded 也蓋不過）。
        // 手動勾過就記下來，比對不再覆蓋（v0.3.15）。自動寫入本來就不寫這兩種，所以只
        // 影響手動寫入。
        item.userIncluded = e.target.checked;
      }
      renderFunnel();
      updateKeywordButton();
      // 重畫一次：漏斗、色條、按鈕數字跟著勾選變。
      render();
    });
  });
  document.querySelectorAll(".diff-toggle").forEach((elm) => {
    elm.addEventListener("click", (e) => {
      const id = e.target.dataset.id;
      el(`diff-title-${id}`).classList.toggle("hidden");
      el(`diff-body-${id}`).classList.toggle("hidden");
    });
  });
  document.querySelectorAll(".gen-keywords-btn").forEach((elm) => {
    elm.addEventListener("click", (e) => generateKeywordsForOne(e.target.dataset.id));
  });
  document.querySelectorAll(".normalize-btn").forEach((elm) => {
    elm.addEventListener("click", (e) => normalizeOne(e.target.dataset.id));
  });
  // The button carries a live count of what a run would send, so it has to be
  // recomputed by the one path every state change already goes through -- and so do
  // the output buttons, for the same reason.
  updateKeywordButton();
  updateOutputButtons();
}

/// Applies the same punctuation pass import already runs, to a title/body the user
/// typed or pasted by hand. Import-time normalization only ever touches text that
/// existed at import time, so anything filled in afterwards (待補稿, a rescued 已濾除
/// entry) would otherwise stay unnormalized forever unless this is run explicitly.
async function normalizeOne(id) {
  const item = items.find((i) => i.id === id);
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
  const item = items.find((i) => i.id === id);
  if (!item) return;
  item.keywordStatus = "loading";
  render();
  try {
    const words = await invoke("generate_keywords", { title: item.title, body: item.body, count: keywordCount });
    item.keywords = words.join(keywordSeparator);
    item.keywordStatus = "idle";
    item.keywordError = "";
  } catch (err) {
    item.keywordStatus = "error";
    item.keywordError = String(err);
  }
  render();
}

/// Keeps the button honest about what pressing it will do: how many entries are
/// waiting, and whether this run will only cover part of them. Called after anything
/// that can change the target set (import, compare, tick, manual keyword edit).
function updateKeywordButton() {
  const btn = el("genAllKeywordsBtn");
  if (!hasApiKey) {
    btn.disabled = true;
    btn.textContent = "產生關鍵字";
    btn.title = "尚未設定 Gemini API key，請到設定頁輸入";
    return;
  }
  const targets = keywordTargets();
  const { batch, remaining } = splitKeywordRun(targets, keywordMaxPerRun);
  btn.disabled = targets.length === 0;
  btn.textContent = targets.length === 0 ? "產生關鍵字" : `產生關鍵字（${batch.length}）`;
  btn.title =
    targets.length === 0
      ? "沒有需要產生關鍵字的稿件（已有關鍵字、未勾選，或已在文件中）"
      : remaining > 0
        ? `待產生 ${targets.length} 則，本次先送 ${batch.length} 則，剩下 ${remaining} 則等約一分鐘後再按一次`
        : `待產生 ${targets.length} 則`;
}

/// One-minute countdown under the status line, shown only when the user will have to
/// send again: a run left entries over, or the per-minute cap was hit. Counted from a
/// fixed end time so a throttled timer can't drift.
let cooldownTimer = null;
const COOLDOWN_MS = 60_000;

function clearCooldown() {
  if (cooldownTimer) clearInterval(cooldownTimer);
  cooldownTimer = null;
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
    // Another action rewrote the status line; the countdown went with it.
    if (!node.isConnected) return clearCooldown();
    const left = Math.ceil((end - Date.now()) / 1000);
    if (left <= 0) {
      node.textContent = "✅ 可以再次送出";
      node.classList.add("done");
      clearInterval(cooldownTimer);
      cooldownTimer = null;
      return;
    }
    node.textContent = `⏳ 倒數 ${left} 秒後可再次送出`;
  };
  tick();
  cooldownTimer = setInterval(tick, 1000);
}

async function generateKeywordsForAllIncluded() {
  clearCooldown();
  const targets = keywordTargets();
  const { batch, remaining } = splitKeywordRun(targets, keywordMaxPerRun);
  const rateLimited = await generateKeywordsFor(batch);
  if (remaining > 0) {
    const status = el("compareStatus");
    status.classList.remove("hidden");
    status.className = "compare-status";
    status.textContent =
      `本次已送出 ${batch.length} 則（避開 Gemini 每分鐘上限）。還有 ${remaining} 則未產生，` +
      `請等約一分鐘後再按一次「產生關鍵字」——已完成的不會重複消耗額度。`;
  }
  if (remaining > 0 || rateLimited) startCooldown();
  updateKeywordButton();
}

/// Returns whether the run hit the per-minute cap.
async function generateKeywordsFor(targets) {
  if (!targets || targets.length === 0) return false;

  showProgress(0, targets.length, `產生關鍵字 0 / ${targets.length}`);
  targets.forEach((i) => { i.keywordStatus = "loading"; });
  render();

  const requests = targets.map((i) => ({ id: i.id, title: i.title, body: i.body }));
  let rateLimited = false;
  try {
    const results = await invoke("generate_keywords_batch", { items: requests, count: keywordCount });
    for (const r of results) {
      const item = items.find((i) => i.id === r.id);
      if (!item) continue;
      if (r.keywords) {
        item.keywords = r.keywords.join(keywordSeparator);
        item.keywordStatus = "idle";
        item.keywordError = "";
      } else {
        item.keywordStatus = "error";
        item.keywordError = r.error ?? "未知錯誤";
      }
    }
    rateLimited = reportRateLimit(results.filter((r) => !r.keywords).map((r) => r.error ?? ""), targets.length);
  } catch (err) {
    targets.forEach((i) => { i.keywordStatus = "error"; i.keywordError = String(err); });
    hideProgress();
    rateLimited = reportRateLimit([String(err)], targets.length);
  }
  render();
  return rateLimited;
}

/// The free Gemini tier caps requests per minute, and a big batch walks straight into
/// it. Individual cards already show their own error, but a quota failure needs a
/// banner: the fix is "wait a minute and re-run", which is not obvious from a red
/// line buried on card 14 of 20.
function reportRateLimit(errors, attempted) {
  const hits = errors.filter(isRateLimitError);
  if (hits.length === 0) return false;
  const status = el("compareStatus");
  status.classList.remove("hidden");
  status.className = "compare-status error";
  status.textContent =
    `⚠ 已達 Gemini 每分鐘請求上限（429）：${attempted} 則中有 ${hits.length} 則沒產生成功。` +
    `請等約一分鐘後，再按「全部產生關鍵字」補跑（已成功的不會重複消耗額度）。`;
  return true;
}

/// Flattens each card's enum payload into the shape buildOutputText expects, so the
/// formatting rule itself stays a pure, tested function.
function outputFieldsOf(i) {
  const fields = i.dto[i.kind] ?? i.dto;
  return {
    bucket: i.bucket,
    included: i.included,
    slug: fields.slug,
    // 預列區的 (X) 稿（v0.3.23）：寫入時 slug 前面加 (X)，跟早班手打的一樣。電連類最前面加 (TEL)。
    slug_marker: slugLineMarker(fields, i.prelisted),
    style: fields.style,
    time: fields.time,
    group: fields.group,
    title: i.title,
    body: i.body,
    keywords: i.keywords,
    keywords_csv: keywordCsvLine,
  };
}

// --- 預列清單（v0.3.23）---
// 今天的段落還沒有或是空的時候，第一次寫入前讀 iNEWS 的預列 queue（預設 STORIES.LOCAL.APPR）
// 最上面那一段，寫成 `(X)slug<Tab>樣式`，放在日期分隔線下面。同一批裡剛好是預列稿的，
// 寫入時也加 (X)。後端寫入當下會再確認一次段落是不是還空著，不是就不放。
let prelistWanted = false;
/// 協作文件剛大量變動、還要等幾秒才寫入（v0.3.29，比對時後端告訴我們）。
let bulkHoldSeconds = 0;
/**
 * 這一次自動刷新已經讀到今天的日期分隔線（v0.3.32）。11/17 開機後協作視窗先顯示前一晚的
 * 快取（2240 行、沒有夜班補的 2100～2400），45 分鐘後才同步；這段時間工具把已經在文件裡
 * 的 24 點稿當新稿寫了進去。讀到今天的日期分隔線之前不寫入、不校正時間。
 */
let collabDocReady = false;
let collabWaitLogged = false;
/** 守門員補讀等太久已經記進決策紀錄（v0.3.33，每次自動刷新一次）。 */
let guardWaitLogged = false;
/** 工具寫過、文件裡連續找不到的次數（v0.3.32）：key → 次數。 */
let vanishStreaks = new Map();
const VANISH_ROUNDS = 3;
/**
 * 被人刪掉不重寫（v0.3.55，logic.js confirmSynced／vanishedWrites）：寫入時間、已確認推上伺服器的、
 * 判成被刪除的 key，和被刪除的 slug。只在記憶體：重開 App 後 writtenKeys 也是空的，之前寫的稿
 * 消失既不重寫也不判刪除（跟以前一樣），被刪除的 slug 要靠文件比對 —— 不在文件裡就當待處理。
 */
const writeSync = { writtenAt: new Map(), synced: new Set(), deleted: new Set(), deletedSlugs: new Set() };
/** 守門員 1.6.0 最近一次回報的同步時間（毫秒）：{ syncedAt, pushedAt }。 */
let guardSync = { syncedAt: 0, pushedAt: 0 };
let prelistDoneFor = "";
/** 這次寫入有讀預列清單的播出日；寫入成功才記成「補過」（prelistDoneAfterWrite）。 */
let prelistAttemptFor = "";

async function prelistForWrite(outgoing) {
  prelistAttemptFor = "";
  if (!needsPrelist(prelistWanted, compareDay, prelistDoneFor)) return [];
  try {
    const list = await invoke("fetch_prelist");
    prelistAttemptFor = compareDay;
    return applyPrelist(list, outgoing, slugOf);
  } catch (err) {
    logDecision(`[預列] 讀不到預列清單，這次先不補：${err}`);
    return [];
  }
}

function buildOutput() {
  return buildOutputText(items.map(outputFieldsOf), entryBlankLines);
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

el("importBtn").addEventListener("click", importConfiguredFolder);
el("clearFolderBtn").addEventListener("click", clearFolder);
el("clearCardsBtn").addEventListener("click", clearCards);
el("copyBtn").addEventListener("click", copyAll);
el("saveBtn").addEventListener("click", saveAll);
el("genAllKeywordsBtn").addEventListener("click", generateKeywordsForAllIncluded);
el("settingsBtn").addEventListener("click", openSettings);

// 「更多」選單：點了裡面的按鈕、或點選單以外的地方就收起來。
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
el("openCollabBtn").addEventListener("click", () => openCollab());
el("collabRoomMenu").addEventListener("toggle", () => {
  if (!el("collabRoomMenu").open) return;
  el("collabRoomInput").value = inewsCfg.collab_room;
});
el("collabRoomTodayBtn").addEventListener("click", () => {
  el("collabRoomInput").value = suggestCollabRoom(inewsCfg.collab_room);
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
el("writeBackBtn").addEventListener("click", writeBackToCollab);

// Writing lands in a document colleagues are editing live, so this always confirms
// first and shows exactly how much is going in -- never a silent one-click send.
async function writeBackToCollab() {
  const outgoing = outgoingItems();
  if (outgoing.length === 0) {
    window.alert("目前沒有勾選任何要輸出的稿件。");
    return;
  }

  // Two independent duplicate guards, because each covers a hole the other leaves:
  // the doc comparison can be stale or skipped, while the session record cannot see
  // entries a colleague added from another machine.
  // 被刪除的稿（v0.3.55）文件裡已經沒有了，手動補寫不用再問「已經在文件裡」。
  const already = outgoing.filter((i) => (writtenSlugs.has(slugOf(i)) && !i.deletedFromDoc) || i.alreadyInDoc);
  if (already.length > 0) {
    const ok = window.confirm(
      `⚠ 這 ${already.length} 則稿件已經在協作文件裡了：\n\n` +
        already.map((i) => `・${slugOf(i)}`).join("\n") +
        `\n\n再寫一次會在文件裡出現兩份。確定仍要寫入嗎？`
    );
    if (!ok) return;
  }

  if (!hasCompared) {
    const ok = window.confirm(
      "⚠ 還沒有跟協作工具文件比對過，無法得知這些稿件是不是已經在文件裡了。\n\n" +
        "建議先按「比對」再寫入，以免重複。仍要直接寫入嗎？"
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
      (dateHeaderOwed ? `文件裡還沒有今天的日期分隔線，會先補上「${dateHeaderOwed}」。\n\n` : "") +
      `這會即時同步給所有正在編輯的同事，且不會刪除或覆蓋任何既有內容。\n\n確定要寫入嗎？`
  );
  if (!ok) return;

  const status = el("compareStatus");
  const btn = el("writeBackBtn");
  status.classList.remove("hidden");
  status.className = "compare-status";
  status.textContent = "寫入中…";
  btn.disabled = true;
  try {
    const prelist = await prelistForWrite(outgoing);
    const writeAt = Date.now();
    const res = await invoke("append_to_collab_doc_checked", {
      parts: outgoing
        .map((i) => ({ slug: slugOf(i), text: buildOutputText([outputFieldsOf(i)], entryBlankLines) }))
        .filter((p) => p.text.trim() !== ""),
      header: dateHeaderOwed || null,
      prelist,
      // 手動寫入也留紀錄：以前只有自動流程會寫「成功」，手動的在紀錄裡看不出來。
      logNote: `手動寫入 ${writeLogNote(outgoing, [])}`,
    });
    const msg = res.message ?? "整批都已經在文件裡了，這次沒有寫入。";
    dateHeaderWritten();
    prelistDoneFor = prelistDoneAfterWrite(prelistDoneFor, prelistAttemptFor, true);
    // 寫過了：跟自動寫入記一樣的東西（v0.3.44），卡片改成「已在文件、不勾選」。
    // 「上一則寫到哪一節」不動：手動可以任意勾不同節次的稿，拿來推進會讓中間節次的分隔線被跳過。
    recordAutoWrite(outgoing, { writtenKeys, writtenSlugs, writtenStories, writtenPrints }, slugOf);
    // 手動補寫被刪除的稿：「被刪除」作廢，重新確認同步（v0.3.55）；時間在送寫入前取，避免 nudgePush 早完成。
    noteWriteTimes(outgoing, writeAt, writeSync, slugOf);
    saveWriteSession();
    if (res.message) noteWriteForStatusBar(outgoing.length);
    status.textContent = `✅ ${msg}`;
    renderFunnel();
    render();
  } catch (err) {
    status.className = "compare-status error";
    status.textContent = `⚠ 寫入失敗：${err}`;
  } finally {
    updateOutputButtons();
  }
}
// --- 從 iNEWS 匯入 / 自動刷新 ---
//
// 匯入本身跟資料夾匯入走同一條路（後端 import_inews → import_files）。自動刷新
// 只是定時重跑，然後把現有的流程串起來：比對 → 產生關鍵字 → 寫入（或等確認）。
// 判斷規則全在 logic.js（mergeInewsItems / autoWriteCandidates / composeInewsWrite）。

let inewsCfg = {
  poll_seconds: 10,
  correct_time: true,
  auto_write: false,
  observe_only: false,
  divider_format: "==== {hh} ====",
  divider_position: "after",
  collab_room: "",
};
/** 自動剪輯運作中、但「自動刷新」開關關閉時，由剪輯自動帶起的僅比對模式是否啟動中。 */
let cutObserveActive = false;
/** 本次進入供剪輯用僅比對模式後是否已自動開啟過協作視窗（避免每 20 秒輪詢搶焦點）。 */
let cutObserveCollabOpened = false;
/** 僅比對模式下最近一次協作比對錯誤（成功即清空，供剪輯頁狀態列提示）。 */
let observeCompareError = "";
/** 供剪輯用僅比對模式缺少 iNEWS 帳密時的提示。 */
let cutObserveCredError = "";
let cutEnabled = false;
let cutWatchBgTimer = null;
let syncLoopCredPending = false;

function currentRefreshMode() {
  return inewsRefreshMode({
    autoToggle: el("inewsAutoToggle").checked,
    observeOnly: Boolean(inewsCfg.observe_only),
    cutWatchRunning: Boolean(cutWatch?.running),
  });
}

function isObserveMode() {
  return currentRefreshMode() === "observe";
}

function isCutDrivenObserve() {
  return !el("inewsAutoToggle").checked && currentRefreshMode() === "observe";
}

function cutRefreshNote() {
  return cutRefreshNoteOf({
    cutWatchRunning: Boolean(cutWatch?.running),
    mode: currentRefreshMode(),
    show: inewsShow,
    credError: cutObserveCredError,
    compareError: observeCompareError,
  });
}

async function syncInewsRefreshLoop(reason = "") {
  const mode = currentRefreshMode();
  const cutDriven = isCutDrivenObserve();
  if (mode === "off") {
    if (cutObserveActive || cutObserveCredError || observeCompareError) {
      const wasActive = cutObserveActive;
      cutObserveActive = false;
      cutObserveCollabOpened = false;
      observeCompareError = "";
      cutObserveCredError = "";
      clearTimeout(inewsTimer);
      inewsTimer = null;
      nextRoundAt = null;
      noteOnce("cut-observe-cred", "");
      noteOnce("observe-compare-err", "");
      if (wasActive) logDecision("[剪輯] 自動剪輯已停止，停止供剪輯用的 iNEWS 僅比對刷新");
    }
    renderStatusBar();
    renderCutWatch();
    return;
  }
  if (mode === "observe") {
    hideInewsConfirm();
    pausedSince = 0;
    if (cutDriven && !cutObserveActive) {
      if (syncLoopCredPending) {
        renderStatusBar();
        renderCutWatch();
        return;
      }
      syncLoopCredPending = true;
      let hasCreds = false;
      let credErr = "";
      try {
        const cred = await invoke("get_inews_credential_status");
        hasCreds = Boolean(cred.has_credentials);
        if (!hasCreds) credErr = "尚未設定 iNEWS 帳號密碼，剪輯無法收到新稿";
      } catch (err) {
        credErr = `讀取 iNEWS 帳號狀態失敗：${err}`;
      } finally {
        syncLoopCredPending = false;
      }
      if (!hasCreds) {
        cutObserveCredError = credErr;
        cutObserveActive = false;
        clearTimeout(inewsTimer);
        inewsTimer = null;
        nextRoundAt = null;
        noteOnce("cut-observe-cred", `[剪輯] 自動剪輯運作中，但${credErr}`);
        renderStatusBar();
        renderCutWatch();
        return;
      }
      if (!isCutDrivenObserve() || cutObserveActive) {
        renderStatusBar();
        renderCutWatch();
        return;
      }
      cutObserveCredError = "";
      noteOnce("cut-observe-cred", "");
      cutObserveActive = true;
      inewsSessionStart = true;
      writeSessionRestorePending = true;
      collabDocReady = false;
      collabWaitLogged = false;
      guardWaitLogged = false;
      if (!cutObserveCollabOpened) {
        cutObserveCollabOpened = true;
        openCollab(el("inewsStatus"));
      }
      logDecision(`[剪輯] ${reason || "自動剪輯運作中"}，自動維持 iNEWS 刷新與比對（僅比對、不寫入）`);
      inewsStatus(`自動剪輯運作中：每 ${inewsCfg.poll_seconds} 秒自動讀 iNEWS 並比對協作文件（僅比對、不寫入）。`);
      if (!inewsTimer && !inewsBusy) scheduleInewsRound(0);
    } else if (!cutDriven) {
      cutObserveActive = false;
      cutObserveCredError = "";
      noteOnce("cut-observe-cred", "");
      if (!inewsTimer && !inewsBusy) scheduleInewsRound(0);
    }
  } else {
    cutObserveActive = false;
    cutObserveCollabOpened = false;
    observeCompareError = "";
    cutObserveCredError = "";
    noteOnce("cut-observe-cred", "");
    noteOnce("observe-compare-err", "");
  }
  renderStatusBar();
  renderCutWatch();
}
/** story key -> iNEWS version of the cards on screen, for change detection. */
let inewsVersions = new Map();
/** Show of the cards on screen. */
let inewsShow = "";
/** Show of the last automatic write this session, so the divider goes in once. */
let lastWrittenShow = "";
/** Shows whose delayed sweep has completed: their divider may now be written. */
const closedShows = new Set();
/** Show -> 節目分隔線 written right after that show's divider (關鍵時刻). */
const programDividers = new Map();
/** The next auto round is the first since 自動刷新 was switched on. */
let inewsSessionStart = false;
/** 寫入進度存檔（v0.3.38）：開了自動刷新後第一輪接回來一次；上次存的內容，沒變就不重存。 */
let writeSessionRestorePending = true;
let writeSessionDay = "";
let lastSavedWriteSession = "";

async function restoreWriteSessionOnce(meta) {
  if (!writeSessionRestorePending) return;
  writeSessionRestorePending = false;
  // 同一次執行裡關掉又打開自動刷新：記憶體裡的就是最新的，不蓋掉。
  if (lastWrittenShow || closedShows.size) return;
  let saved = null;
  try {
    const raw = await invoke("load_write_session");
    saved = raw ? JSON.parse(raw) : null;
  } catch (err) {
    console.warn("寫入進度讀取失敗", err);
    return;
  }
  const r = restoreWriteSession(saved, meta);
  if (!r) return;
  lastWrittenShow = r.lastShow;
  for (const s of r.closed) closedShows.add(s);
  for (const [show, text] of r.programs) programDividers.set(show, text);
  for (const p of r.prints) writtenPrints.add(p);
  for (const s of r.deleted) writeSync.deletedSlugs.add(s);
  logDecision(
    `[接續寫入] 上一則寫到 ${r.lastShow || "（無）"}｜已收尾 ${r.closed.join("、") || "（無）"}` +
      (r.programs.length ? `｜節目分隔線 ${r.programs.map(([s, t]) => `${s}→${t}`).join("、")}` : "") +
      `｜寫過 ${r.prints.length} 則` +
      (r.deleted.length ? `｜被刪除不重寫 ${r.deleted.join("、")}` : "")
  );
}

function saveWriteSession() {
  if (!writeSessionDay) return;
  const json = JSON.stringify(
    writeSessionSnapshot(writeSessionDay, lastWrittenShow, closedShows, programDividers, writtenPrints, writeSync.deletedSlugs)
  );
  if (json === lastSavedWriteSession) return;
  lastSavedWriteSession = json;
  invoke("save_write_session", { json })
    .then(() => noteOnce("save-session", ""))
    .catch((err) => {
      // 存檔失敗也要留紀錄（v0.3.41）：存不進去的話，重開後又會失憶。
      console.warn("寫入進度存檔失敗", err);
      lastSavedWriteSession = "";
      noteOnce("save-session", `[錯誤] 寫入進度存檔失敗，重開 App 後可能接不回去：${err}`);
    });
}
/**
 * 今天寫過的稿的內容指紋（v0.3.41，logic.js contentPrint）：iNEWS 換了 key 也認得出來。
 * 跟寫入進度一起存檔，換播出日就清掉。
 */
const writtenPrints = new Set();
/** `${key}|${version}` written this session: one version is never written twice. */
const writtenKeys = new Set();
/** story key -> { slug, show } written this session, for the 疑似誤寫 check (v0.3.11). */
const writtenStories = new Map();
/** The last 疑似誤寫 report, shown under the round status until the next 定時複查. */
let misfires = [];
let inewsTimer = null;
// 狀態列（改版）用的兩個顯示值：下一輪什麼時候跑、上次寫入幾點幾則。只給畫面看，不參與判斷。
let nextRoundAt = null;
let lastWriteShown = null;

function renderStatusBar() {
  const mode = currentRefreshMode();
  const cutDriven = isCutDrivenObserve();
  const v = statusBarView({
    now: new Date(),
    auto: el("inewsAutoToggle").checked,
    observe: mode === "observe",
    cutObserve: cutDriven,
    observeError: cutDriven ? cutObserveCredError : "",
    show: inewsShow,
    nextRoundAt,
    lastWrite: lastWriteShown,
  });
  el("sbClock").textContent = v.clock;
  el("sbTally").textContent = v.tally;
  el("sbTally").classList.toggle("live", v.live);
  el("sbNext").textContent = v.next;
  el("sbLastWrite").textContent = v.lastWrite;
}
setInterval(renderStatusBar, 1000);

// 右邊編輯欄黏在狀態列＋工具列下面：量它們的高度給 CSS 用（視窗變窄、工具列換行時會變）。
new ResizeObserver(([entry]) => {
  document.documentElement.style.setProperty("--top-h", `${Math.ceil(entry.target.getBoundingClientRect().height)}px`);
}).observe(document.querySelector(".topbar"));

function noteWriteForStatusBar(count) {
  if (count > 0) lastWriteShown = { at: Date.now(), count };
  renderStatusBar();
}
let inewsBusy = false;
/** Keyword runs that hit the per-minute cap (or left entries over) wait this long. */
let keywordCooldownUntil = 0;

function renderCollabRoomUi() {
  const lbl = el("collabRoomLabel");
  if (lbl) lbl.textContent = collabRoomLabel(inewsCfg.collab_room);
  const sum = el("collabRoomSummary");
  if (sum) {
    const shown = normalizeCollabRoom(inewsCfg.collab_room) || DEFAULT_COLLAB_ROOM;
    sum.title = `目前協作工具房間：${shown}（點此切換）`;
  }
}

let collabRoomSaving = false;
/** 手動從 App 切換房間後 15 秒內不接受舊頁面回報的房名覆蓋，避免導頁中競態彈回舊房。 */
let collabRoomChangedAt = 0;
async function applyCollabRoomChange(rawRoom, openAfter) {
  if (collabRoomSaving) return;
  collabRoomSaving = true;
  try {
    const norm = normalizeCollabRoom(rawRoom);
    const nextVal = norm === DEFAULT_COLLAB_ROOM ? "" : norm;
    const cfg = await invoke("get_config");
    cfg.inews.collab_room = nextVal;
    await invoke("save_config", { config: cfg });
    collabRoomChangedAt = Date.now();
    applyInewsConfig(cfg);
    el("collabRoomMenu").open = false;
    const display = nextVal || DEFAULT_COLLAB_ROOM;
    logDecision(`[協作] 設定協作工具房間 → ${display}`);
    inewsStatus(`已切換協作工具房間為「${collabRoomLabel(nextVal)}」（${display}）。`);
    if (openAfter) await openCollab();
  } catch (err) {
    inewsStatus(`⚠ 切換協作房間失敗：${err}`, "error");
  } finally {
    collabRoomSaving = false;
  }
}

function applyInewsConfig(config) {
  inewsCfg = { ...inewsCfg, ...(config.inews ?? {}) };
  renderCollabRoomUi();
  keywordCsvLine = config.output?.keyword_csv_line !== false;
  if (Number.isFinite(config.output?.keyword_count) && config.output.keyword_count >= 1) {
    keywordCount = Math.floor(config.output.keyword_count);
  }
  if (typeof config.output?.keyword_separator === "string") {
    keywordSeparator = config.output.keyword_separator;
  }
  if (Number.isFinite(config.output?.entry_blank_lines) && config.output.entry_blank_lines >= 0) {
    entryBlankLines = Math.floor(config.output.entry_blank_lines);
  }
}
/** 寫入時關鍵字下面多一行逗號分隔的版本（v0.3.34，output.keyword_csv_line）。 */
let keywordCsvLine = true;

function rememberInewsVersions(summary) {
  // Merged, not replaced: a sweep round also reports the previous show's stories, and
  // the round after it must not see them as new again.
  for (const s of summary.inews?.stories ?? []) inewsVersions.set(s.key, s.version);
  inewsShow = summary.inews?.show ?? "";
}

function inewsStatus(text, kind = "") {
  const node = el("inewsStatus");
  node.className = `compare-status ${kind}`;
  node.textContent = text;
}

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

function updateStatsFromItems() {
  const count = (b) => items.filter((i) => i.bucket === b).length;
  el("statPassed").textContent = count("passed");
  el("statUnknown").textContent = count("unknown");
  el("statManual").textContent = count("manual");
  el("statFiltered").textContent = count("filtered");
  el("statFailed").textContent = count("failed");
  el("summary").classList.toggle("hidden", items.length === 0);
  el("listHead").classList.toggle("hidden", items.length === 0);
  el("emptyState").classList.toggle("hidden", items.length > 0);
  el("clearCardsBtn").disabled = items.length === 0;
  el("compareBtn").disabled = items.length === 0;
}

/// 「從 iNEWS 匯入」按鈕：跟「匯入資料夾」一樣整批換掉卡片，然後只比對。
async function importInewsOnce() {
  if (inewsBusy) return;
  inewsBusy = true;
  el("importInewsBtn").disabled = true;
  inewsStatus("讀取 iNEWS 中…");
  try {
    const summary = await invoke("import_inews");
    loadSummary(summary);
    inewsStatus(describeInewsRound(summary.inews), summary.inews.warnings?.length ? "warn" : "");
    await runAutoPipeline();
  } catch (err) {
    inewsStatus(`⚠ 從 iNEWS 匯入失敗：${err}`, "error");
  } finally {
    inewsBusy = false;
    el("importInewsBtn").disabled = false;
  }
}

/// 自動刷新的一輪：合併卡片，有新的已播出稿或內容變動（或上一輪留下沒做完的）
/// 才往下跑比對 → 關鍵字 → 寫入。
async function inewsRound() {
  if (inewsBusy) return;
  inewsBusy = true;
  inewsRoundActive = true;
  try {
    let summary;
    try {
      summary = await invoke("import_inews", { auto: true, sessionStart: inewsSessionStart });
      inewsSessionStart = false;
    } catch (err) {
      // 網路閃斷或伺服器重啟：下一輪後端會自動重連，所以不停下來。
      inewsStatus(`⚠ 讀取 iNEWS 失敗（下一輪會自動重試）：${err}`, "error");
      return;
    }
    const meta = summary.inews;
    await restoreWriteSessionOnce(meta);
    // 換了播出日：昨天記憶體裡的所有寫入／收尾／同步／比對狀態一律清乾淨，
    // 避免隔天複查把昨天的稿全標成「疑似誤寫」、或因昨天最後一節未收尾而永遠卡住隔天寫入。
    if (meta.day && writeSessionDay && meta.day !== writeSessionDay) {
      writtenPrints.clear();
      writtenKeys.clear();
      writtenSlugs.clear();
      writtenStories.clear();
      vanishStreaks.clear();
      unknownSeen.clear();
      writeSync.writtenAt.clear();
      writeSync.synced.clear();
      writeSync.deleted.clear();
      writeSync.deletedSlugs.clear();
      lastWrittenShow = "";
      closedShows.clear();
      programDividers.clear();
      collabDocReady = false;
      otherWrittenLogged.day = "";
      otherWrittenLogged.slugs.clear();
      items = [];
      inewsVersions.clear();
    }
    noteInewsRound(closedShows, programDividers, meta);
    lastWrittenShow = resumeShowForProgram(lastWrittenShow, meta);
    // Restarted mid-show: the backend picked up the show it was following, so the
    // divider for it is not written a second time (v0.3.5).
    //
    // 分隔線放在節次開始前（before）時不能這樣假設（v0.3.24）：11/13 07:48 換到 0800、
    // 還沒寫第一則（分隔線跟第一則一起寫）就更新重啟，接續時當成 0800 的分隔線已經寫過，
    // 結果 0800 的稿直接接在 0700 後面、沒有 ==== 08 ====。before 的分隔線照常跟第一則
    // 一起送，已經在文件裡的話寫入前比對會濾掉（v0.3.12 起），不會重複。
    if (meta.resumed_show && !lastWrittenShow && inewsCfg.divider_position !== "before") {
      lastWrittenShow = meta.resumed_show;
    }
    writeSessionDay = meta.day ?? writeSessionDay;
    saveWriteSession();
    const { added, changed } = diffInewsVersions(inewsVersions, meta.stories);
    const hadCards = items.some((i) => i.inews);
    const before = items;
    // 手動載入的卡片（v0.3.15）只活在目前這一節：換節就不接回來。
    // 開始寫入時間以前的節次（例：0600）換節後不再帶著（v0.3.57），判斷在 logic.js。
    const observe = isObserveMode();
    items = sortByTime(
      dropBeforeWriteStartShows(
        keepManualCards(
          mergeInewsItems(hadCards ? items : [], inewsItemsFromSummary(summary), writtenKeys, { carryPending: !observe }),
          before,
          meta.show
        ),
        inewsCfg,
        meta.show
      )
    );
    rememberInewsVersions(summary);
    if (added.length || changed.length || !hadCards) hasCompared = false;
    updateStatsFromItems();
    renderFunnel();
    render();
    if (!observe) queueUnknownReviews();
    inewsStatus(
      describeInewsRound(meta) +
        (added.length || changed.length ? `\n本輪新增 ${added.length} 則、內容變動 ${changed.length} 則。` : "") +
        (observe ? "\n👁 僅刷新比對模式（不寫入、不校正時間、不產生關鍵字）。" : ""),
      meta.warnings?.length ? "warn" : ""
    );

    // 僅比對模式不寫入、不改協作文件、不彈審查視窗，不需要因操作暫停比對。
    if (observe) {
      pausedSince = 0;
    } else if (await operatingPause()) {
      // 使用者正在操作（主視窗或協作視窗最近 30 秒有動作、或審查視窗開著）：這一輪不比對、
      // 不寫入、不校正，免得卡片在使用者面前變動（v0.3.15）。讀 rundown 照常。
      el("inewsStatus").textContent += `\n⏸ 操作中，暫停自動比對與寫入（停止操作 ${PAUSE_IDLE_MS / 1000} 秒後恢復，最長暫停 ${PAUSE_MAX_MS / 60000} 分鐘）。`;
      return;
    }

    // 時間校正不等關鍵字、節次暫存或分隔線：已經在文件裡的稿每一輪都對一次（await 後重檢模式，僅比對絕不改文件）。
    if (!isObserveMode() && inewsCfg.correct_time !== false && collabDocReady) await correctCollabTimes(meta.time_rows ?? []);

    if (meta.recheck) misfires = findMisfires(writtenStories, meta.recheck);
    if (misfires.length) {
      el("inewsStatus").textContent +=
        `\n⚠ 疑似誤寫 ${misfires.length} 則（寫進文件後，rundown 已經不是已播出；工具不會刪，請人工確認）：` +
        misfires.map((m) => `${m.slug}（${m.show}）`).join("、");
    }

    // Held cards (等確認 / 冷卻 / 可疑) cannot be written this round, so they alone do not start the pipeline.
    const pending = items.some((i) => isPendingWrite(i, writtenKeys) && !i.inews?.hold);
    const hasComparableItems = items.some((i) => canOutputBucket(i.bucket));
    // 還沒讀到今天的日期分隔線、或有寫過的稿在文件裡找不到：每一輪都要比對（v0.3.32）。
    // 僅比對模式每輪都比對，確保別台事後寫入的稿也能即時記到 [別台寫入]。
    if (
      shouldCompareInRound({
        mode: currentRefreshMode(),
        addedCount: added.length,
        changedCount: changed.length,
        pending,
        closedShow: Boolean(meta.closed_show),
        dividerOwed: dividerOwed(),
        collabDocReady,
        vanishCount: vanishStreaks.size,
        hasComparableItems,
      })
    ) {
      await runInewsPipeline();
    }
    renderCutWatch();
  } finally {
    inewsRoundActive = false;
    inewsBusy = false;
    if (renderDeferred && !isTypingInList()) render();
  }
}

// --- 操作中暫停（v0.3.15）---
const PAUSE_IDLE_MS = 30_000;
const PAUSE_MAX_MS = 180_000;
let lastMainActivityAt = 0;
let pausedSince = 0;
for (const type of ["mousedown", "keydown", "wheel", "input", "touchstart"]) {
  document.addEventListener(type, () => {
    if (activityPausesAuto(viewMode)) lastMainActivityAt = Date.now();
  }, true);
}

/** 這一輪要不要暫停自動比對與寫入。最長暫停 PAUSE_MAX_MS，之後強制跑一次。 */
async function operatingPause() {
  const now = Date.now();
  let busy = reviewing !== null || now - lastMainActivityAt < PAUSE_IDLE_MS;
  // 每輪都問一次：主視窗在操作時也要更新守門員的同步時間（v0.3.55，被刪除不重寫要用）。
  try {
    const r = await invoke("collab_idle_seconds");
    if (r?.syncedAt || r?.pushedAt) guardSync = { syncedAt: r.syncedAt ?? 0, pushedAt: r.pushedAt ?? 0 };
    const syncedRoom =
      Date.now() - collabRoomChangedAt > 15_000
        ? syncObservedCollabRoom(inewsCfg.collab_room, r?.room)
        : null;
    if (syncedRoom !== null && !collabRoomSaving) {
      collabRoomSaving = true;
      try {
        const cfg = await invoke("get_config");
        cfg.inews.collab_room = syncedRoom;
        await invoke("save_config", { config: cfg });
        applyInewsConfig(cfg);
        logDecision(`[協作] 偵測到協作視窗已跟隨搬家至「${r.room}」，已同步更新房間設定`);
      } catch (syncErr) {
        logDecision(`[協作] 同步更新房間設定失敗：${syncErr}`);
      } finally {
        collabRoomSaving = false;
      }
    }
    if (!busy) busy = r?.idle != null && r.idle * 1000 < PAUSE_IDLE_MS;
  } catch (err) {
    // 問不到協作視窗就當作沒在操作（跟以前一樣）。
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

/// 時間校正（v0.3.9）。失敗只顯示，不停自動刷新：寫入前的比對會自己擋。
async function correctCollabTimes(rows) {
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

function stopInewsAuto(message) {
  el("inewsAutoToggle").checked = false;
  cutObserveActive = false;
  clearTimeout(inewsTimer);
  inewsTimer = null;
  nextRoundAt = null;
  if (message) {
    inewsStatus(message, "error");
    // 停掉自動刷新也記進紀錄（v0.3.40）：以前只有畫面上的紅字，人不在就查不到。
    logDecision(`[停止] 自動刷新已停止：${String(message).replace(/^⚠\s*/, "").replace(/\n+/g, " ")}`);
  }
  renderStatusBar();
  renderCutWatch();
}

/**
 * 同一種狀況只記一次（v0.3.40）：內容跟上次一樣就不記；傳空字串表示狀況解除，下次再發生會再記。
 */
const lastNotes = new Map();
function noteOnce(kind, line) {
  const changed = noteChange(lastNotes, kind, line);
  if (changed) logDecision(changed);
}

async function runInewsPipeline() {
  const observe = isObserveMode();
  // 1. 比對協作文件。視窗沒開或沒登入就停下來，絕不在沒比對的情況下寫入。
  try {
    await compareWithCollabDoc({ silent: false, skipUnknownReview: observe });
    if (observeCompareError) {
      observeCompareError = "";
      noteOnce("observe-compare-err", "");
      renderCutWatch();
    }
  } catch (err) {
    // 協作工具還在載入或沒連上：這一輪跳過，下一輪再試，不停掉自動刷新（v0.3.15）。
    if (isCollabNotReady(err)) {
      const msg = String(err).replace(COLLAB_NOT_READY, "").trim();
      // 守門員補讀等太久（v0.3.33）：紅字，並記進決策紀錄（每次自動刷新只記一次）。
      const longWait = msg.includes("請在協作視窗按 F5");
      inewsStatus(`${longWait ? "⚠" : "⏳"} ${msg}`, longWait ? "error" : "warn");
      if (longWait && !guardWaitLogged) {
        guardWaitLogged = true;
        logDecision(`[等待文件] ${msg}`);
      }
      return;
    }
    if (observe) {
      // 僅比對模式不寫入協作文件：協作視窗未開或尚未登入時先警告、下一輪自動重試，
      // 讓 iNEWS rundown 與稿件仍持續更新，登入後就能立刻補記 [別台寫入]。
      observeCompareError = String(err);
      inewsStatus(
        `⚠ 僅比對模式無法比對協作文件（下一輪會自動重試，請確認協作工具視窗已開啟並登入）：${err}`,
        "error"
      );
      noteOnce("observe-compare-err", `[僅比對] 無法比對協作文件（下一輪重試）：${err}`);
      renderCutWatch();
      return;
    }
    stopInewsAuto(`⚠ 無法比對協作文件，自動刷新已停止：${err}\n請先「開啟協作工具」並登入，再重新打開「自動刷新」。`);
    return;
  }

  // 僅刷新比對模式：比對完成並記下 [別台寫入] 後即結束，絕不產生關鍵字、不寫入協作文件。
  if (observe || isObserveMode()) {
    hideInewsConfirm();
    return;
  }

  // 1b. 工具寫過、文件裡卻連續找不到的稿：放行重寫（v0.3.32）。文件還沒讀好或剛大量變動時不算。
  // 已經推上伺服器（守門員看到推送後「已同步」）才消失的，當作有人刪掉，不重寫（v0.3.55）。
  if (collabDocReady && bulkHoldSeconds === 0) {
    confirmSynced(items, writeSync, guardSync);
    const v = vanishedWrites(items, writtenKeys, vanishStreaks, VANISH_ROUNDS, { ...writeSync, slugOf });
    vanishStreaks = v.streaks;
    for (const key of v.deleted) {
      const item = items.find((i) => writtenKey(i) === key);
      writeSync.deleted.add(key);
      if (item) {
        writeSync.deletedSlugs.add(slugOf(item));
        item.deletedFromDoc = true;
        item.included = false;
      }
      logDecision(
        `[被刪除] ${item ? slugOf(item) : key}：工具寫過、也已經同步到協作工具，之後從文件消失 ${VANISH_ROUNDS} 次比對，` +
          `當作有人刪除，不重寫（要補寫請勾選後手動寫入，或在文件那一行加「抓新」）`
      );
    }
    if (v.deleted.length) saveWriteSession();
    for (const key of v.release) {
      const item = items.find((i) => writtenKey(i) === key);
      // 版本 key、指紋、slug｜版本全部拿掉（v0.3.45），不然寫入前會被當成寫過、默默濾掉。
      releaseForRewrite(key, item, { writtenKeys, writtenSlugs, writtenPrints }, slugOf);
      logDecision(`[重寫] ${item ? slugOf(item) : key}：工具寫過，但文件今天的段落連續 ${VANISH_ROUNDS} 次比對都找不到，重新寫入`);
    }
  }

  // 1c. iNEWS 換了 key、但同一節同一則、內容一模一樣的稿今天已經寫過：當作已寫過（v0.3.41）。
  // 在產生關鍵字之前做，不白花額度。文件還沒同步到那一行時，這是唯一擋得住重寫的地方。
  {
    const adopted = adoptWrittenPrints(items, writtenKeys, writtenPrints);
    if (adopted.length) {
      logDecision(`[略過] ${adopted.length} 則內容跟今天寫過的一樣（iNEWS 換了 key），不再寫：${adopted.map(slugOf).join("、")}`);
    }
  }

  // 2. 待上傳和要重貼的稿產生關鍵字，遵守單次上限；超過的留到下一輪。
  const targets = keywordTargets();
  if (targets.length > 0) {
    if (!hasApiKey) {
      inewsStatus("⚠ 尚未設定 Gemini API key，自動流程無法產生關鍵字，稿件不會自動寫入。", "error");
    } else if (Date.now() >= keywordCooldownUntil) {
      const { batch, remaining } = splitKeywordRun(targets, keywordMaxPerRun);
      const rateLimited = await generateKeywordsFor(batch);
      if (remaining > 0 || rateLimited) keywordCooldownUntil = Date.now() + COOLDOWN_MS;
    }
  }

  // 3. 寫入（或等確認）。在 await 產生關鍵字途中若熱切為僅比對模式，這裡再擋一次絕不寫入。
  if (isObserveMode()) {
    hideInewsConfirm();
    return;
  }
  if (!collabDocReady) {
    hideInewsConfirm();
    inewsStatus(
      `⏳ 協作文件還沒讀到今天（${compareDay}）的日期分隔線，先不寫入：協作工具可能還在載入或同步。` +
        "如果文件裡真的還沒有今天的日期分隔線，請手動加上。",
      "warn"
    );
    if (!collabWaitLogged) {
      collabWaitLogged = true;
      logDecision(`[等待文件] 協作文件還沒讀到今天 ${compareDay} 的日期分隔線，暫停寫入與時間校正`);
    }
    return;
  }
  if (bulkHoldSeconds > 0) {
    hideInewsConfirm();
    inewsStatus(`⏸ 協作文件剛有大量變動（有人整段貼上或刪除），等 ${bulkHoldSeconds} 秒文件穩定再寫入。`, "warn");
    return;
  }
  if (beforeWriteStart()) {
    hideInewsConfirm();
    inewsStatus(`⏳ 每天 ${inewsCfg.write_start} 才開始寫入協作文件；在那之前照常讀 iNEWS、比對、產生關鍵字。`, "warn");
    noteOnce("before-start", `[等待寫入] 還沒到每天開始寫入的時間 ${inewsCfg.write_start}，先不寫`);
    return;
  }
  noteOnce("before-start", "");
  const ready = autoWriteCandidates(items, writtenKeys, noUploadLabel).filter((i) => !beforeWriteStartShow(i));
  const plan = inewsWriteText(ready);
  logHeld(plan.held, ready, plan.written.length === 0 && !plan.text.trim());
  if (plan.written.length === 0 && !plan.text.trim()) {
    hideInewsConfirm();
    if (plan.held.length) showHeldNotice(plan.held);
    return;
  }
  if (inewsCfg.auto_write && !compareHoldsAutoWrite) {
    noteOnce("confirm", "");
    await writeInewsItems(ready);
  } else {
    // 改成等人按確認也記原因（v0.3.40）：以前只在畫面上跳確認列，紀錄裡看起來就是「沒寫」。
    noteOnce(
      "confirm",
      `[等待確認] ${plan.written.length} 則等人按確認才寫：` +
        (!inewsCfg.auto_write ? "設定裡的「自動寫入」沒開" : "協作文件找不到前一天的段落，跨天比對做不了，改成等人確認")
    );
    showInewsConfirm(plan);
  }
}

/// Shows that still have entries waiting for keywords or a compare: their divider
/// waits for those, or a straggler would land under the next show's divider.
function pendingShowsOutside(ready) {
  return pendingShows(items, ready, writtenKeys, writtenSlugs, slugOf);
}

function inewsWriteText(ready) {
  return composeInewsWrite(
    ready,
    { lastShow: lastWrittenShow, closed: closedShows, pending: pendingShowsOutside(ready), programs: programDividers },
    { format: inewsCfg.divider_format, position: inewsCfg.divider_position },
    (group) => buildOutputText(group.map(outputFieldsOf), entryBlankLines)
  );
}

/// A closed show's divider is due even when no story comes with it.
function dividerOwed() {
  return isDividerOwed(
    items,
    writtenKeys,
    { lastShow: lastWrittenShow, closed: closedShows, programs: programDividers },
    { format: inewsCfg.divider_format, position: inewsCfg.divider_position },
    (group) => buildOutputText(group.map(outputFieldsOf), entryBlankLines)
  );
}

function heldText(held) {
  return heldTextFor(held, lastWrittenShow, inewsCfg.sweep_delay_minutes);
}

/// 寫進決策紀錄的一行：幾則、哪些 slug、分隔線。
function writeLogNote(written, dividers) {
  return writeLogNoteFor(written, dividers, dateHeaderOwed, slugOf, (i) => outputFieldsOf(i).time);
}

/**
 * 等待寫入的原因記進決策紀錄（v0.3.35）：11/19 1400 整節卡了一小時，紀錄只有「寫入成功」，
 * 查不到在等誰。內容跟上一次一樣就不重複記。
 */
let lastHeldLog = "";
/** 每則在等什麼一律由 logic.js 的 stuckReasons 判斷（v0.3.41），這裡只帶入 App 狀態。 */
function keywordCooldownSeconds() {
  return Math.max(0, Math.ceil((keywordCooldownUntil - Date.now()) / 1000));
}
function heldReason(held, ready) {
  return heldReasonLine(held, ready, items, writtenKeys, {
    lastShow: lastWrittenShow,
    closed: closedShows,
    hasApiKey,
    cooldownSeconds: keywordCooldownSeconds(),
  });
}
/** 什麼都沒寫、也不是在等上一節收尾時：有稿在等就逐則記原因（v0.3.39）。 */
function stuckLine(ready) {
  const list = stuckReasons(items, ready, writtenKeys, {
    hasApiKey,
    cooldownSeconds: keywordCooldownSeconds(),
    skip: beforeWriteStartShow,
  });
  if (!list.length) return "";
  return `[等待寫入] ${list.length} 則還沒寫：` + list.map((r) => `${r.slug}（${r.why}）`).join("、");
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
  const status = el("compareStatus");
  status.classList.remove("hidden");
  status.className = "compare-status";
  status.textContent = `⏸ ${heldText(held)}`;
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
  // 寫入前再擋一次：同一個版本（或這次 session 寫過的 slug）不重複寫入。
  const fresh = freshForWrite(ready, writtenKeys, writtenSlugs, slugOf);
  // 只記不改（v0.3.46）：writtenSlugs 擋下哪幾則、指紋認不認得。內容沒變就不重複記。
  noteOnce("slug-guard", slugGuardReport(ready, fresh, writtenPrints, slugOf));
  const { text, pieces, lastShow, written, held, dividers } = inewsWriteText(fresh);
  if (!text.trim()) {
    // 以前這裡什麼都不記：11/21 0800、1400 換節各卡十幾分鐘，紀錄一片空白（v0.3.45）。
    const dropped = ready.filter((i) => !fresh.includes(i));
    noteOnce(
      "fresh-empty",
      `[等待寫入] 寫入前再擋一次後沒有可寫的` +
        (dropped.length ? `：${dropped.length} 則這次 session 已寫過同一版本（${dropped.map(slugOf).join("、")}）` : "") +
        (held.length ? `；${held.length} 則等 ${lastWrittenShow} 節收尾` : "")
    );
    if (held.length) showHeldNotice(held);
    return;
  }
  noteOnce("fresh-empty", "");
  const status = el("compareStatus");
  status.classList.remove("hidden");
  status.className = "compare-status";
  status.textContent = written.length ? `寫入 ${written.length} 則到協作文件中…` : "寫入節次分隔線中…";
  try {
    // 寫入前在同一個協作操作裡重新讀一次文件，濾掉另一台電腦剛寫進去的那幾則。
    // 兩台同時開自動寫入時，比對跟寫入之間隔著產生關鍵字的那幾十秒，對方寫了什麼
    // 這邊看不到 —— 把確認挪到動手前一刻，重複寫入的窗口就從幾十秒縮到零點幾秒。
    // 每則稿分開傳（v0.3.14）：後端逐則判斷，不再從整串文字反推哪幾行是同一則。
    const prelist = await prelistForWrite(written);
    const writeAt = Date.now();
    const res = await invoke("append_to_collab_doc_checked", {
      parts: writeParts(pieces, slugOf, (list) => buildOutputText(list.map(outputFieldsOf), entryBlankLines)),
      header: dateHeaderOwed || null,
      prelist,
      logNote: writeLogNote(written, dividers),
    });
    const msg = res.message ?? "整批都已經在文件裡了，這次沒有寫入。";
    if (res.dropped.length) {
      inewsStatus(`寫入前重新比對，已略過文件裡已有的 ${res.dropped.length} 則：${res.dropped.join("、")}`, "warn");
    }
    dateHeaderWritten();
    prelistDoneFor = prelistDoneAfterWrite(prelistDoneFor, prelistAttemptFor, true);
    // 記下寫過的，卡片改成「已在文件、不勾選」：下一輪比對也會得到同樣的結果。
    recordAutoWrite(written, { writtenKeys, writtenSlugs, writtenStories, writtenPrints }, slugOf);
    noteWriteTimes(written, writeAt, writeSync, slugOf);
    lastWrittenShow = lastShow;
    saveWriteSession();
    noteWriteForStatusBar(written.length);
    hideInewsConfirm();
    status.textContent = (written.length ? `✅ 自動寫入 ${written.length} 則：${msg}` : `✅ 已寫入節次分隔線：${msg}`) +
      (held.length ? `\n⏸ ${heldText(held)}` : "");
    renderFunnel();
    render();
  } catch (err) {
    if (isCollabNotReady(err)) {
      // 沒寫：稿子留著（還是待寫入），下一輪再試。
      status.textContent = `⏳ ${String(err).replace(COLLAB_NOT_READY, "").trim()}`;
      return;
    }
    stopInewsAuto(`⚠ 寫入協作文件失敗，自動刷新已停止：${err}\n請確認協作工具視窗已開啟並登入。`);
  }
}

// --- 未知樣式強制審查（v0.3.15）---
//
// 自動刷新時新出現的未知樣式（沒看過的 story key＋版本）排進佇列，一次跳一則擋住畫面
// 的審查視窗：寫入或略過，處理完才關。開窗時響一次、之後每 30 秒響一次，App 不在前景
// 時工作列閃爍。使用者處理的是播出過的稿，不是直播中，所以擋住畫面可以接受。

/** 已經審查過或排進佇列的 `${key}|${version}`。 */
const unknownSeen = new Set();
const unknownQueue = [];
/** 目前審查中的 { key, id }。 */
let reviewing = null;
let reviewBeepTimer = null;
let audioCtx = null;

/** 決策紀錄寫失敗已經在狀態列提示過（每次開 App 一次）。 */
let logFailShown = false;
function logDecision(line) {
  invoke("append_decision_log", { line }).catch((err) => {
    // 不能改成寫紀錄：寫紀錄本身就是失敗的那件事，會一直遞迴。狀態列顯示一次。
    console.warn("決策紀錄寫入失敗", err);
    if (logFailShown) return;
    logFailShown = true;
    inewsStatus(`⚠ 決策紀錄寫不進去，之後的判斷可能沒有留下紀錄：${err}`, "warn");
  });
}

function queueUnknownReviews() {
  if (inewsCfg.unknown_review === false) return;
  for (const t of unknownReviewTargets(items, unknownSeen)) {
    unknownSeen.add(t.key);
    const item = items.find((x) => x.id === t.id);
    const f = item ? item.dto[item.kind] ?? item.dto : null;
    if (t.skip) {
      // 重播樣式、今天文件已有這則（v0.3.31）：邏輯同一般 SOT，不審查。抓新行要重抓就寫，
      // 其他略過。跟審查按「寫入」一樣把勾選定下來，比對每輪重算勾選時才不會被洗掉。
      if (item && t.write) {
        item.included = item.defaultIncluded = item.userIncluded = true;
        logDecision(`[重播抓新] ${f.slug}：文件是抓新行「${item.matchedLine ?? ""}」，照抓新寫入`);
        renderFunnel();
        render();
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

// 審查提示音（v0.3.22）：用 Web Audio 合成，不用音檔。每個音是 [頻率 Hz, 開始秒, 長度秒]。
const REVIEW_SOUNDS = {
  double: { name: "雙響", wave: "sine", notes: [[880, 0, 0.2], [880, 0.28, 0.2]] },
  dingdong: { name: "叮咚", wave: "sine", notes: [[784, 0, 0.45], [523, 0.38, 0.7]] },
  rising: { name: "三連音", wave: "triangle", notes: [[523, 0, 0.16], [659, 0.17, 0.16], [784, 0.34, 0.3]] },
  alarm: { name: "警示", wave: "square", notes: [[880, 0, 0.12], [660, 0.15, 0.12], [880, 0.3, 0.12], [660, 0.45, 0.12]] },
  marimba: { name: "木琴", wave: "triangle", notes: [[1047, 0, 0.12], [1319, 0.13, 0.12], [1568, 0.26, 0.25]] },
};

function playReviewSound(kind, volume) {
  const sound = REVIEW_SOUNDS[kind] ?? REVIEW_SOUNDS.double;
  const peak = Math.min(1, Math.max(0, Number(volume) / 100)) * 0.5;
  if (peak <= 0) return;
  try {
    audioCtx = audioCtx || new (window.AudioContext || window.webkitAudioContext)();
    audioCtx.resume?.();
    const t = audioCtx.currentTime;
    // 方波聽起來比正弦波大聲很多，壓低一點，各種音色同一個音量時差不多大聲。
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
  if (inewsCfg.unknown_review_sound === false) return;
  playReviewSound(inewsCfg.unknown_review_sound_kind, inewsCfg.unknown_review_volume);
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
  if (reviewing) {
    renderUnknownReview();
    return;
  }
  while (unknownQueue.length && !reviewing) {
    const t = unknownQueue.shift();
    // 排隊期間稿子被抽掉或改成別的分類（例如比對後變成已在文件）就不用審了。
    if (items.some((x) => x.id === t.id && x.bucket === "unknown")) reviewing = t;
  }
  if (!reviewing) return;
  renderUnknownReview();
  reviewBeep();
  flashTaskbar();
  clearInterval(reviewBeepTimer);
  reviewBeepTimer = setInterval(reviewBeep, 30_000);
}

function renderUnknownReview() {
  const item = items.find((x) => x.id === reviewing?.id);
  if (!item) {
    // 審查中的卡片不見了（換節、稿子被抽掉）：換下一則。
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
  const item = items.find((x) => x.id === reviewing?.id);
  if (item) {
    item.included = write;
    // 比對每輪都會重算勾選：照審查結果，不要被洗掉。
    item.defaultIncluded = write;
    item.userIncluded = write;
    logDecision(`[審查] ${slugOf(item)} → ${write ? "寫入" : "略過"}`);
  }
  closeUnknownReview();
  renderFunnel();
  render();
  showNextUnknownReview();
}

function closeUnknownReview() {
  reviewing = null;
  clearInterval(reviewBeepTimer);
  reviewBeepTimer = null;
  const box = el("unknownReview");
  if (!box) return;
  box.style.display = "none";
  if (box.contains(document.activeElement)) document.activeElement.blur();
}

// --- 當天 rundown 的 slug 搜尋（v0.3.15）---
//
// 讀 App 每一輪存在本地的 rundown 檔（剪輯工具用的同一份），不打 iNEWS。結果唯讀。

let searchTimer = null;
let searchSeq = 0;
const SEARCH_MAX_ROWS = 300;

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
    // 藏起來時把游標帶出來：留在看不見的搜尋欄，剪輯頁的空白鍵、方向鍵都會被它吃掉（12/10）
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
    if (seq !== searchSeq) return; // 打字很快時，舊的結果晚回來就丟掉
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

let searchHits = [];
/// 這次搜尋的全部結果（排序後才截前 SEARCH_MAX_ROWS 則顯示）。
let searchAllHits = [];
/// 搜尋 rundown 的排序（v0.3.51），規則跟主表格一樣。
let searchSort = { key: "time", dir: "desc" };

function renderSearchHits() {
  const out = el("searchResults");
  const sorted = sortSearchHits(searchAllHits, searchSort, inewsCfg.broadcast_day_start, cardStateOf);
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
  markSortHeads(out, searchSort);
  out.querySelectorAll(".search-load").forEach((btn) => {
    btn.addEventListener("click", () => loadSearchHit(searchHits[Number(btn.dataset.hit)], btn));
  });
  out.querySelectorAll(".sort-th").forEach((btn) => {
    btn.addEventListener("click", () => {
      searchSort = nextSort(searchSort, btn.dataset.sort);
      renderSearchHits();
    });
  });
}

/**
 * 把一則搜尋結果載入成卡片（v0.3.15）：後端先讀搜尋紀錄存的原文，沒有才到 iNEWS 讀。
 * 卡片標成「手動載入」（虛線框），只活在目前這一節；勾選後照一般流程比對、產生關鍵字、
 * 寫在文件最下面（不寫分隔線）。
 */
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
    const item = itemFromDto(entry, items.length);
    item.id = id;
    item.inews = { key: res.key, version: res.version, show: res.show, hold: null, recheck: false, manual: true, manualFor: inewsShow };
    // 畫面上已經有這則（同 key，或同一節同一個 slug）：直接幫它勾上、選起來（v0.3.56）。
    // 以前只說「已經在卡片裡了」，使用者還要自己在表格裡找出來勾。
    const existing = findLoadedCard(items, item);
    if (existing) {
      tickManualLoad(existing);
      selectedId = existing.id;
      selectedByUser = true;
      updateStatsFromItems();
      renderFunnel();
      render();
      meta.textContent = existing.included
        ? `「${hit.slug}」已經在卡片裡了，已幫你勾選，下一輪會比對、寫入。`
        : `「${hit.slug}」已經在卡片裡了（這個分類不能輸出，沒有勾選）。`;
      btn.textContent = existing.included ? "已勾選" : "已在卡片";
      return;
    }
    // 手動載入就是要寫：可以輸出的分類直接勾上，而且比對不會再取消（未知樣式照樣會跳審查）。
    tickManualLoad(item);
    items = sortByTime([...items, item]);
    hasCompared = false;
    // 手動載入的那則直接顯示在右邊編輯欄。
    selectedId = item.id;
    selectedByUser = true;
    updateStatsFromItems();
    renderFunnel();
    render();
    meta.textContent = `已載入「${hit.slug}」（${hit.show} ${hit.air_time || ""}，從${res.source}），下一輪會比對、寫入。`;
    btn.textContent = "已載入";
  } catch (err) {
    meta.textContent = `⚠ 載入失敗：${err}`;
    btn.disabled = false;
    btn.textContent = "載入";
  }
}

/** 這個 slug 在畫面上的卡片狀態；沒有卡片回「—」。 */
function cardStateOf(slug) {
  const card = items.find((i) => slugOf(i) === slug);
  if (!card) return "—";
  return matchLabelOf(card) ?? "有卡片（還沒比對）";
}

el("rundownSearchBtn")?.addEventListener("click", openRundownSearch);


async function confirmInewsWrite() {
  const btn = el("inewsConfirmBtn");
  btn.disabled = true;
  try {
    // 用按下去這一刻的狀態重算，不用顯示時那份：中間可能比對過或改過勾選。
    const ready = autoWriteCandidates(items, writtenKeys, noUploadLabel).filter((i) => !beforeWriteStartShow(i));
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
  clearTimeout(inewsTimer);
  nextRoundAt = null;
  const mode = currentRefreshMode();
  if (mode === "off" || (isCutDrivenObserve() && !cutObserveActive)) {
    renderStatusBar();
    return;
  }
  nextRoundAt = Date.now() + delayMs;
  const dueAt = nextRoundAt;
  renderStatusBar();
  inewsTimer = setTimeout(async () => {
    nextRoundAt = null;
    const late = roundLateNote(dueAt, Date.now());
    if (late) logDecision(late);
    // 這一輪出錯也要排下一輪（v0.3.40）：以前錯誤往外丟，下一輪不會再排，自動刷新默默停掉，
    // 開關卻還是開著，紀錄也什麼都沒有。
    try {
      await inewsRound();
      noteOnce("round-error", "");
    } catch (err) {
      console.error(err);
      inewsStatus(`⚠ 自動刷新這一輪出錯（下一輪會再試）：${err}`, "error");
      noteOnce("round-error", `[錯誤] 自動刷新這一輪出錯（下一輪會再試）：${String(err?.stack ?? err).split("\n").slice(0, 3).join(" ← ")}`);
    }
    const secs = Math.max(3, Number(inewsCfg.poll_seconds) || 10);
    scheduleInewsRound(secs * 1000);
  }, delayMs);
}

async function toggleInewsAuto() {
  if (!el("inewsAutoToggle").checked) {
    if (cutWatch?.running) {
      await syncInewsRefreshLoop("自動刷新已關閉，但自動剪輯仍在運作");
      if (cutObserveActive) {
        inewsStatus("自動刷新已關閉；因自動剪輯運作中，已切換為「僅刷新比對（不寫入）」繼續供剪輯使用。");
      } else if (cutObserveCredError) {
        inewsStatus(`⚠ ${cutObserveCredError}`, "error");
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
  cutObserveActive = false;
  cutObserveCollabOpened = false;
  cutObserveCredError = "";
  observeCompareError = "";
  noteOnce("cut-observe-cred", "");
  noteOnce("observe-compare-err", "");
  hideInewsConfirm();
  inewsSessionStart = true;
  writeSessionRestorePending = true;
  collabDocReady = false;
  collabWaitLogged = false;
  guardWaitLogged = false;
  inewsStatus(
    `自動刷新已開啟，每 ${inewsCfg.poll_seconds} 秒讀一次 iNEWS。` +
      (inewsCfg.observe_only
        ? "（僅刷新比對、不寫入）"
        : inewsCfg.auto_write
          ? "（全自動寫入）"
          : "（產生關鍵字後等你按「確認寫入」）")
  );
  scheduleInewsRound(0);
  renderCutWatch();
}

el("importInewsBtn").addEventListener("click", importInewsOnce);
el("inewsAutoToggle").addEventListener("change", toggleInewsAuto);
el("inewsConfirmBtn").addEventListener("click", confirmInewsWrite);

/// These two live in the settings modal, so their output has to land inside it --
/// writing to the main compare banner would put the result behind the backdrop.
function collabToolStatusEl() {
  const inModal = el("collabToolStatus");
  if (inModal) return { node: inModal, inModal: true };
  const status = el("compareStatus");
  status.classList.remove("hidden");
  status.className = "compare-status";
  return { node: status, inModal: false };
}

function setCollabToolStatus(target, text, isError) {
  target.node.textContent = text;
  if (target.inModal) {
    target.node.style.color = isError ? "var(--danger)" : "var(--muted)";
  } else {
    target.node.className = isError ? "compare-status error" : "compare-status";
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

/// 開啟 App 時要自動做的事（v0.3.28，設定 › 開機與啟動）：打開協作工具視窗、打開自動刷新。
/// 協作工具還在載入時第一輪比對會說「未就緒」、下一輪再試，所以不用等它載完。
async function startupActions(ui) {
  if (ui?.open_collab_on_start || ui?.auto_refresh_on_start) await openCollab();
  if (ui?.auto_refresh_on_start && !el("inewsAutoToggle").checked) {
    el("inewsAutoToggle").checked = true;
    toggleInewsAuto();
  }
}

async function openCollab(status = el("compareStatus")) {
  try {
    const created = await invoke("open_collab_window");
    // 新開的視窗：20 秒後看網頁有沒有真的載進來（v0.4.2，判斷在 logic.js collabHealthView）
    if (created) scheduleCollabHealth(0);
  } catch (err) {
    status.textContent = `⚠ 開啟協作工具視窗失敗：${err}`;
    status.className = "compare-status error";
  }
}

/** 開協作視窗後第幾秒檢查：20 秒一次，還不正常再 60 秒、180 秒各看一次（慢的網路也等得到）。 */
const COLLAB_HEALTH_DELAYS = [20, 60, 180];
let collabHealthTimer = 0;

function scheduleCollabHealth(step) {
  clearTimeout(collabHealthTimer);
  if (step >= COLLAB_HEALTH_DELAYS.length) return;
  const wait = COLLAB_HEALTH_DELAYS[step] - (step ? COLLAB_HEALTH_DELAYS[step - 1] : 0);
  collabHealthTimer = setTimeout(() => checkCollabHealth(step), wait * 1000);
}

/** 這次 App 已經自動清過協作快取（只自動清一次，清了還卡就留給人看）。 */
let collabCacheAutoReset = false;

/** 清協作工具本機快取並重開（自動或設定頁的按鈕）。`reason` 記進決策紀錄。 */
async function resetCollabCache(reason) {
  const status = el("compareStatus");
  status.classList.remove("hidden");
  try {
    logDecision(`[協作] 清除協作工具本機快取並重開：${reason}`);
    await invoke("collab_reset_cache", { reason });
    status.className = "compare-status";
    status.textContent = "協作工具頁面卡住，已清掉這台的本機快取、重新開啟（從伺服器重新下載，約半分鐘）…";
    await openCollab(status);
  } catch (err) {
    logDecision(`[協作] 清除協作工具本機快取失敗：${err}`);
    status.className = "compare-status error";
    status.textContent = `⚠ 清除協作工具本機快取失敗：${err}`;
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
  const v = collabHealthView(h);
  if (v.ok) {
    // 前面報過不正常、後來好了：也記一行，看紀錄才知道是慢不是壞
    if (step > 0) logDecision(`[協作] ${v.text}`);
    return;
  }
  logDecision(`[協作] ${v.text}`);
  // 載完卻卡住＝被這台的舊快取卡住（12/09 另一台證實）：清快取重開一次（判斷在 logic.js）
  if (collabShouldResetCache(h, collabCacheAutoReset)) {
    collabCacheAutoReset = true;
    await resetCollabCache(`健康檢查：${v.text}`);
    return;
  }
  const status = el("compareStatus");
  status.classList.remove("hidden");
  status.className = "compare-status error";
  status.textContent = `⚠ ${v.text}。可以到 設定 → 協作工具與紀錄 按「清除協作快取並重開」；一直這樣請把決策紀錄給負責人看。`;
  scheduleCollabHealth(step + 1);
}

/** 今天已經記過 `[別台寫入]` 的「節次|slug」（換播出日清掉）。不同節次別台抓新重寫時才會再記一次，剪輯程式才不漏剪。 */
const otherWrittenLogged = { day: "", slugs: new Set() };

/**
 * 別台寫進文件的稿也記進這台的決策紀錄（12/09）：剪輯程式只看這台紀錄的寫入，不記就漏剪。
 * 判斷在 logic.js otherWrittenSlugs。格式給剪輯程式讀（news_cut sources.WRITE_RE），改了要一起改。
 */
function noteOtherWritten(targets) {
  if (otherWrittenLogged.day !== compareDay) {
    otherWrittenLogged.day = compareDay;
    otherWrittenLogged.slugs.clear();
  }
  // writtenStories 以 iNEWS key 為鍵，須先轉成「節次|slug」集合（無節次者用 slug），
  // 才不會因鍵型別不合永遠查不到本台已寫稿而誤記 [別台寫入]；同時保留不同節次別台抓新的偵測。
  const ownWritten = new Set();
  for (const s of writtenStories.values()) {
    if (s?.slug) ownWritten.add(s.show ? `${s.show}|${s.slug}` : s.slug);
  }
  for (const t of targets ?? []) {
    if (!t?.inews) {
      const s = slugOf(t);
      if (s && writtenSlugs.has(s)) ownWritten.add(s);
    }
  }
  for (const t of targets ?? []) {
    if (t?.matchStatus === "keep_refresh") {
      // 同節次出現「抓新」標記：清除該節已記紀錄，待別台寫入新版後能再度記出 [別台寫入]。
      const s = slugOf(t);
      if (s) otherWrittenLogged.slugs.delete(t.inews?.show ? `${t.inews.show}|${s}` : s);
    }
  }
  const entries = otherWrittenEntries(targets, ownWritten, otherWrittenLogged.slugs, slugOf, writtenPrints);
  if (!entries.length) return;
  for (const e of entries) otherWrittenLogged.slugs.add(e.showKey);
  logDecision(otherWrittenLogLine(entries, slugOf, (i) => outputFieldsOf(i).time));
}

async function compareWithCollabDoc({ silent = false, skipUnknownReview = false } = {}) {
  const status = el("compareStatus");
  status.classList.remove("hidden");
  status.className = "compare-status";
  status.textContent = "比對中…";
  hasCompared = false;

  // 已濾除 is compared too: it can be rescued by a tick, and an entry that can be
  // written out has to be checked against the doc like any other, or the duplicate
  // guard would have nothing to go on for exactly the entries a human picked by hand.
  const targets = items.filter((i) => canOutputBucket(i.bucket));
  // 累積時間 goes along so a (抓新) line is only a re-grab for a *different* version;
  // the title so a slug reused from yesterday only counts as a re-run when the
  // headline matches too.
  const entries = targets.map((i) => {
    const f = i.dto[i.kind] ?? i.dto;
    // 節次：沒有累積時間的卡片（手動載入）判斷 (抓18) 用。搜尋載入的算在載入當時跟的
    // 那一節，其他手動卡片算現在這一節。
    const show = i.inews?.manualFor || i.inews?.show || inewsShow || "";
    return { slug: f.slug, time: f.time ?? "", title: i.title ?? "", show };
  });

  try {
    const { results, day } = await invoke("compare_with_collab_doc", { entries });
    compareDay = day.today;
    if ((day.today_found || day.header_to_add) && !collabDocReady) {
      collabDocReady = true;
      if (collabWaitLogged) {
        logDecision(
          day.today_found
            ? `[等待文件] 已讀到今天 ${day.today} 的日期分隔線，開始寫入`
            : `[等待文件] 協作文件可讀且將自動補上 ${day.today} 日期分隔線，開始寫入`
        );
      }
    }
    compareHoldsAutoWrite = !!day.hold_auto_write;
    dateHeaderOwed = day.header_to_add && dateHeaderWrittenFor !== day.today ? day.header_to_add : "";
    prelistWanted = !!day.prelist_wanted;
    bulkHoldSeconds = day.bulk_hold_seconds ?? 0;
    const matched = [];
    // Paired by position, not slug: two versions of one slug can now differ.
    for (const [n, item] of targets.entries()) {
      const r = results[n];
      if (!r) continue;
      item.matchStatus = r.status;
      item.matchedLine = r.matched_line;
      item.crossDay = !!r.cross_day;
      item.prelisted = !!r.prelisted;
      item.alreadyInDoc = isAlreadyInDoc(r);
      item.docInShow = typeof r.same_show_in_doc === "boolean" ? r.same_show_in_doc : item.alreadyInDoc;
      item.included = decideInclusion(r, item.defaultIncluded, item.userIncluded);
      // 已濾除 entries are matched so their badge and the duplicate guard are right,
      // but they stay out of the tally: it reads as "how much of today's run is left
      // to do", and BS stories are not part of that unless someone rescues one.
      if (isOutputBucket(item.bucket) || item.included) matched.push(r);
    }
    // 被人刪掉的 slug（v0.3.55）：換了 key 或版本、重開 App 後也不自動寫，卡片標「被刪除」。
    holdDeleted(targets, writeSync.deletedSlugs, slugOf);
    noteOtherWritten(targets);
    const { toCut, keepRefresh, removed, alreadyIn } = summarizeMatches(matched);
    hasCompared = true;
    const autoUnticked = removed + alreadyIn;
    const crossDay = targets.filter((i) => i.crossDay).length;
    status.className = day.warning ? "compare-status warn" : "compare-status";
    status.textContent =
      `比對完成（今天 ${day.today} 的段落）：待處理 ${toCut}・要重貼 ${keepRefresh}・已剔除 ${removed}・已在文件中 ${alreadyIn}` +
      (crossDay > 0 ? `（其中 ${crossDay} 則是前一天已上傳的重播）` : "") +
      (autoUnticked > 0 ? `（已剔除／已在文件中的 ${autoUnticked} 則已自動取消勾選，可手動改回）` : "") +
      (dateHeaderOwed ? `\n今天的日期分隔線還不存在，第一次寫入時會先補上「${dateHeaderOwed}」。` : "") +
      (day.warning ? `\n⚠ ${day.warning}` : "");
    renderFunnel();
    render();
    // 重播樣式的卡片等比對完才決定要不要審查（v0.3.31）；僅比對模式不跳審查。
    if (!skipUnknownReview && !isObserveMode()) queueUnknownReviews();
  } catch (err) {
    status.className = "compare-status error";
    status.textContent = `⚠ 比對失敗：${err}`;
    if (!silent) throw err;
  }
}
// 只綁文稿頁的篩選（有 data-filter 的）：剪輯頁的篩選也用 .stat 的外觀（data-cut-filter），
// 以前一起綁，按剪輯頁的「待確認」會把 activeFilter 設成 undefined、文稿清單整個變空（12/11）。
document.querySelectorAll(".stat[data-filter]").forEach((btn) => {
  btn.addEventListener("click", () => {
    activeFilter = btn.dataset.filter;
    document.querySelectorAll(".stat[data-filter]").forEach((b) => b.classList.toggle("active", b === btn));
    render();
  });
});

async function refreshApiKeyStatus() {
  const status = await invoke("get_api_key_status");
  hasApiKey = status.has_key;
  updateKeywordButton();
  renderEvening();
  return status;
}

// --- Updates ---
//
// Downloads are verified against the public key baked into tauri.conf.json before
// anything is installed, so a tampered or third-party build is rejected outright.

async function showCurrentVersion() {
  try {
    const version = await window.__TAURI__.app.getVersion();
    el("versionLabel").textContent = `目前版本 v${version}`;
  } catch {
    el("versionLabel").textContent = "";
  }
}

/// `silent` is for the automatic check on startup: it must never interrupt with a
/// dialog when there is nothing to report or when the network is simply unreachable.
async function checkForUpdate({ silent }) {
  const status = el("updateStatus");
  const setStatus = (t) => { if (status) status.textContent = t; };
  setStatus("檢查中…");

  let update;
  try {
    update = await window.__TAURI__.updater.check();
  } catch (err) {
    if (!silent) setStatus(`⚠ 檢查更新失敗：${err}`);
    return;
  }

  if (!update) {
    if (!silent) setStatus("已經是最新版本。");
    return;
  }

  const ok = window.confirm(
    `有新版本 v${update.version}（目前 v${update.currentVersion}）。\n\n` +
      (update.body ? `更新內容：\n${update.body}\n\n` : "") +
      "要現在下載並安裝嗎？安裝完成後工具會自動重新啟動。"
  );
  if (!ok) {
    setStatus(`有新版本 v${update.version}，可隨時回到這裡更新。`);
    return;
  }

  try {
    let downloaded = 0;
    let total = 0;
    await update.downloadAndInstall((event) => {
      if (event.event === "Started") {
        total = event.data.contentLength ?? 0;
        showProgress(0, total || 1, "下載更新中…");
      } else if (event.event === "Progress") {
        downloaded += event.data.chunkLength ?? 0;
        showProgress(downloaded, total || 1, total
          ? `下載更新 ${Math.round((downloaded / total) * 100)}%`
          : "下載更新中…");
      } else if (event.event === "Finished") {
        showProgress(1, 1, "安裝中…");
      }
    });
    hideProgress();
    setStatus("更新完成，即將重新啟動…");
    await window.__TAURI__.process.relaunch();
  } catch (err) {
    hideProgress();
    setStatus(`⚠ 更新失敗：${err}`);
  }
}

// Same two actions run many times a day; the guard keeps them from firing while the
// settings modal is open or mid-typing in a field.
document.addEventListener("keydown", (e) => {
  if (!e.ctrlKey || e.altKey || e.shiftKey) return;
  if (el("settingsBackdrop") || modalShown()) return;
  // Both shortcuts drive the 文稿 screen; firing them from 晚報 would write into the
  // shared doc from a screen that is meant to be read-only.
  if (viewMode !== "script") return;

  if (e.key === "Enter") {
    if (el("writeBackBtn").disabled) return;
    e.preventDefault();
    writeBackToCollab();
  } else if (e.key === "r" || e.key === "R") {
    if (el("compareBtn").disabled) return;
    e.preventDefault();
    compareWithCollabDoc();
  }
});

refreshApiKeyStatus();
initFromConfig();
// Silent so a missing network or an up-to-date install never nags on launch; it only
// speaks up when there is genuinely a new version to offer.
checkForUpdate({ silent: true });

// --- Settings modal ---

const PUNCT_LABELS = { ",": "， (逗號)", ":": "： (冒號)", ";": "； (分號)", "?": "？ (問號)", "!": "！ (驚嘆號)", "(": "（ (左括號)", ")": "） (右括號)" };

function settingsModalHtml(config, apiStatus, inewsCred, autostart = false) {
  const inewsSettings = config.inews ?? {};
  const styleField = (label, key, value) => `
    <div class="field">
      <label>${label}（逗號分隔）</label>
      <input type="text" data-cfg="${key}" value="${escapeHtml(value.join(", "))}" />
    </div>`;

  const punctRows = Object.entries(config.punctuation.map)
    .map(([half, full]) => `
      <div class="settings-punct-row">
        <span class="settings-punct-half">${escapeHtml(half)}</span>
        <span>→</span>
        <input type="text" data-punct-key="${escapeHtml(half)}" value="${escapeHtml(full)}" size="3" />
        <span class="muted">${PUNCT_LABELS[half] ?? ""}</span>
      </div>`)
    .join("");

  // 每一組可以收合，一次只展開一組（v0.3.22）；「版本與更新」固定展開。
  const sec = (id, title, body) => `
          <section class="settings-section collapsible" data-sec="${id}">
            <h3 class="settings-toggle" role="button" tabindex="0" aria-expanded="false"><span class="settings-caret">▸</span>${title}</h3>
            <div class="settings-body">${body}</div>
          </section>`;
  const check = (path, on, text) =>
    `<label class="checkbox-row"><input type="checkbox" data-cfg-bool="${path}" ${on ? "checked" : ""} /> ${text}</label>`;
  const num = (label, path, value, min = 0) =>
    `<div class="field"><label>${label}</label><input type="number" min="${min}" data-cfg-num="${path}" value="${value}" /></div>`;
  const text = (label, path, value) =>
    `<div class="field"><label>${label}</label><input type="text" data-cfg="${path}" value="${escapeHtml(value ?? "")}" /></div>`;
  const s = inewsSettings;
  const soundKind = s.unknown_review_sound_kind;
  // 預設值一律來自後端（config.rs 的 serde 預設，get_config 回傳完整設定），前端不再寫一份
  // （AUDIT_REPORT #8；core/tests/frontend_config_fields.rs 檢查每個欄位都有）。
  const volume = s.unknown_review_volume;

  return `
    <div class="modal-backdrop" id="settingsBackdrop">
      <div class="modal">
        <div class="modal-head">
          <h2>設定</h2>
          <button class="modal-close" id="settingsCloseBtn">✕</button>
        </div>
        <div class="modal-body">
          <section class="settings-section">
            <h3>版本與更新</h3>
            <div class="field">
              <div class="keywords-row">
                <button id="checkUpdateBtn" type="button">檢查更新</button>
                <span id="versionLabel" class="muted"></span>
              </div>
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
            <div class="field"><label>跨節合併（例：1200=1400, 1800=2000）</label><input type="text" data-cfg-spans="inews.slot_spans" value="${escapeHtml(formatSlotSpans(s.slot_spans))}" /></div>
            ${check("inews.off_air_on_empty", s.off_air_on_empty, "空節次當停播（2200 關鍵時刻、0100 收播）")}
            <div class="field"><label>停播節目（slug 開頭=名稱，例：關鍵KS=關鍵時刻）</label><input type="text" data-cfg-programs="inews.programs" value="${escapeHtml(Object.entries(s.programs).map(([a, b]) => `${a}=${b}`).join(", "))}" /></div>
            ${text("節目分隔線（{hh} 小時、{name} 名稱）", "inews.program_divider_format", s.program_divider_format)}
            ${num("換節後幾分鐘補掃上一節", "inews.sweep_delay_minutes", s.sweep_delay_minutes)}
            ${check("inews.hold_after_open_live", s.hold_after_open_live,"0:00 的直進／LIVE 播出後，後面的稿等新的硬時間")}
            ${num("直進暫緩上限（分鐘）", "inews.open_live_max_minutes", s.open_live_max_minutes, 1)}
            ${text("播出日分界（HH:MM）", "inews.broadcast_day_start", s.broadcast_day_start)}
            ${text("每天開始寫入（HH:MM，空白＝不限制）", "inews.write_start", s.write_start)}
            <div class="muted">播出日分界到這個時間之前只讀不寫；時間到了從當時的節次開始寫，跟那時才打開工具一樣。</div>
            ${text("節次分隔線（{hh} 小時、{show} 節次）", "inews.divider_format", s.divider_format)}
            <div class="field">
              <label>分隔線位置</label>
              <select data-cfg="inews.divider_position">
                <option value="after" ${s.divider_position === "after" ? "selected" : ""}>節次結束後</option>
                <option value="before" ${s.divider_position === "before" ? "selected" : ""}>節次開始前</option>
              </select>
            </div>
            ${check("inews.cutoff_by_marker", s.cutoff_by_marker, "標記式截止（舊規則，建議關閉）")}
            ${text("標記式截止：預告關鍵字", "inews.cutoff_preview_keyword", s.cutoff_preview_keyword)}
            ${text("標記式截止：廣告列序號開頭", "inews.cutoff_page_prefix", s.cutoff_page_prefix)}`)}
${sec("sources", "帳號與來源", `
            <h4 class="settings-sub">Gemini</h4>
            <div class="field">
              <label>
                狀態：
                ${apiStatus.has_key
                  ? `<span class="badge passed">已設定（${apiStatus.source === "keyring" ? "系統憑證管理員" : "環境變數"}）</span>`
                  : `<span class="badge failed">尚未設定</span>`}
              </label>
              <div class="keywords-row">
                <input type="password" id="apiKeyInput" placeholder="貼上 Gemini API key" />
                <button id="saveApiKeyBtn">儲存</button>
                <button id="clearApiKeyBtn">清除</button>
              </div>
              <div class="muted">存在系統憑證管理員，不寫進設定檔。</div>
              <div id="apiKeyError" class="w"></div>
            </div>
            ${text("模型", "gemini.model", config.gemini.model)}
            ${num("單次產生上限（則，0 = 不限）", "gemini.max_per_run", config.gemini.max_per_run)}
            <div class="muted">免費方案每分鐘有上限，超過的等一分鐘再按一次接續。</div>
            <h4 class="settings-sub">iNEWS</h4>
            <div class="field">
              <label>
                帳號密碼：
                ${inewsCred.has_credentials
                  ? `<span class="badge passed">已設定（${escapeHtml(inewsCred.username)}）</span>`
                  : `<span class="badge failed">尚未設定</span>`}
              </label>
              <div class="keywords-row">
                <input type="text" id="inewsUserInput" placeholder="iNEWS 帳號" autocomplete="off" value="${escapeHtml(inewsCred.username)}" />
                <input type="password" id="inewsPassInput" placeholder="iNEWS 密碼" autocomplete="off" />
                <button id="saveInewsCredBtn" type="button">儲存</button>
                <button id="clearInewsCredBtn" type="button">清除</button>
                <button id="testInewsBtn" type="button">測試連線</button>
              </div>
              <div class="muted">存在系統憑證管理員。改了伺服器先按「儲存設定」再測試。</div>
              <div id="inewsCredStatus" class="muted"></div>
            </div>
            ${text("伺服器", "inews.server", s.server)}
            ${num("連接埠", "inews.port", s.port, 1)}
            ${text("節次所在路徑（點號串接）", "inews.root", s.root)}
            ${text("Queue", "inews.queue", s.queue)}
            ${num("自動刷新間隔（秒）", "inews.poll_seconds", s.poll_seconds, 3)}
            ${text("預列清單 queue（空白＝不補）", "inews.prelist_queue", s.prelist_queue)}
            <div class="muted">今天段落還空著時，第一次寫入前把它最上面那段寫成 <code>(X)slug</code>。</div>
            <h4 class="settings-sub">匯入資料夾</h4>
            <div class="field">
              <label>預設匯入資料夾</label>
              <div class="keywords-row">
                <input type="text" id="defaultFolderInput" data-cfg="import.default_folder" value="${escapeHtml(config.import.default_folder)}" placeholder="（未設定）" />
                <button id="browseDefaultFolderBtn" type="button">瀏覽</button>
              </div>
              <div class="muted">「匯入資料夾」和開啟時的自動匯入都用這裡。</div>
            </div>`)}
${sec("write", "寫入與比對", `
            ${check("inews.auto_write", s.auto_write, "全自動寫入協作文件（不勾＝等你按「確認寫入」）")}
            ${check("inews.observe_only", s.observe_only, "僅刷新比對、不寫入（別台寫入、本機剪輯用：只抓 iNEWS 並比對記 [別台寫入]，不寫入、不校正時間、不產生關鍵字）")}
            ${text("協作工具房間名稱（留空＝預設房間）", "inews.collab_room", s.collab_room)}
            <div class="muted">也可以直接從文稿上方「房間 ▾」快速切換；小幫手發起全員搬家後 App 會自動跟隨並更新這裡。</div>
            ${check("inews.auto_date_header", s.auto_date_header, "沒有今天的日期分隔線時自動補上")}
            ${check("inews.cross_day_title_match", s.cross_day_title_match,"前一天 slug＋標題相同、有處理標記才算重播")}
            ${check("inews.include_floated", s.include_floated, "也匯入 float 列")}
            ${check("inews.fill_computed_time", s.fill_computed_time, "累積時間空白時填入算出的時間")}
            ${num("新稿連續幾輪判定已播出才寫入（1 = 不等）", "inews.write_stable_rounds", s.write_stable_rounds, 1)}
            ${num("rundown 異常門檻（秒）", "inews.anomaly_threshold_seconds", s.anomaly_threshold_seconds, 1)}
            ${num("異常後連續幾輪穩定才恢復", "inews.anomaly_quiet_rounds", s.anomaly_quiet_rounds, 1)}
            ${num("異常冷卻上限（分鐘）", "inews.anomaly_max_cooldown_minutes", s.anomaly_max_cooldown_minutes, 1)}
            ${num("定時複查已結束節次（分鐘，0 = 關閉）", "inews.recheck_interval_minutes", s.recheck_interval_minutes)}
            ${check("inews.correct_time", s.correct_time,"時間校正：已寫入的稿時間跟著 rundown 改")}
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
            ${styleField("判定獨家的備註關鍵字", "annotations.exclusive_terms", config.annotations.exclusive_terms)}
            ${text("獨家前綴", "annotations.exclusive_prefix", config.annotations.exclusive_prefix)}
            ${styleField("判定最新的樣式", "annotations.latest_styles", config.annotations.latest_styles)}
            ${text("最新前綴", "annotations.latest_prefix", config.annotations.latest_prefix)}
            <div class="muted">兩者都成立時只加獨家。</div>`)}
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
            <div class="field">
              <label>半形 → 全形</label>
              ${punctRows}
            </div>
            <h4 class="settings-sub">輸出格式</h4>
            ${num("關鍵字數量", "output.keyword_count", config.output.keyword_count, 1)}
            ${text("關鍵字分隔符號", "output.keyword_separator", config.output.keyword_separator)}
            ${num("則與則之間空白行數", "output.entry_blank_lines", config.output.entry_blank_lines)}
            ${check("output.keyword_csv_line", config.output.keyword_csv_line,"關鍵字下面多一行逗號分隔（中和,忠孝街…，給公司另一套上傳系統）")}`)}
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
            <div class="muted">新電腦要先填這四個；這台的 config.json 已經有，可以留空。</div>
            <h4 class="settings-sub">程式（空白＝用 App 內建的剪輯程式和下載的剪輯元件）</h4>
            ${text("剪輯程式資料夾", "cut.program_dir", config.cut.program_dir)}
            ${text("Python", "cut.python", config.cut.python)}
            ${text("ffmpeg.exe", "cut.ffmpeg", config.cut.ffmpeg)}
            ${text("預覽暫存資料夾（空白＝系統暫存的 news-cut-preview）", "cut.preview_dir", config.cut.preview_dir)}
            <div class="muted">剪輯程式跟著 App 安裝；Python、ffmpeg 這些剪輯元件第一次在剪輯頁按「下載剪輯元件」裝到 App 自己的資料夾（不動系統）。這三個欄位填了就改用你指定的。</div>`)}
${sec("misc", "提醒、外觀與維護", `
            <h4 class="settings-sub">審查與提示音</h4>
            ${check("inews.unknown_review", s.unknown_review, "未知樣式跳出審查視窗（寫入或略過）")}
            ${check("inews.unknown_review_sound", s.unknown_review_sound,"審查視窗開著時每 30 秒響一次")}
            <div class="field">
              <label>提示音</label>
              <div class="keywords-row">
                <select id="soundKindSelect" data-cfg="inews.unknown_review_sound_kind">
                  ${Object.entries(REVIEW_SOUNDS).map(([id, snd]) => `<option value="${id}" ${soundKind === id ? "selected" : ""}>${snd.name}</option>`).join("")}
                </select>
                <button id="previewSoundBtn" type="button">試聽</button>
              </div>
            </div>
            <div class="field">
              <label>音量 <span id="volumeLabel">${volume}</span></label>
              <input type="range" id="soundVolumeInput" min="0" max="100" step="5" data-cfg-num="inews.unknown_review_volume" value="${volume}" />
            </div>
            <h4 class="settings-sub">外觀主題</h4>
            <div class="field">
              <select id="themeSelect" data-cfg="ui.theme">
                ${THEMES.map((t) => `<option value="${t.id}" ${config.ui.theme === t.id ? "selected" : ""}>${t.name}</option>`).join("")}
              </select>
              <div class="muted">立即預覽，按「儲存設定」才固定。</div>
            </div>
            <h4 class="settings-sub">視窗大小</h4>
            <div class="field">
              <div class="keywords-row" id="windowSizeBtns">
                <button type="button" data-size="auto">自動（螢幕小一級）</button>
                <button type="button" data-size="1280x720">1280×720</button>
                <button type="button" data-size="1920x1080">1920×1080</button>
                <button type="button" data-size="2560x1440">2560×1440</button>
                <button type="button" data-size="3840x2160">3840×2160</button>
              </div>
              <div class="muted" id="windowSizeNote">按了馬上套用。用滑鼠拉視窗邊框也可以；關掉 App 時會記住目前的大小，下次照這個大小開。</div>
            </div>
            <h4 class="settings-sub">協作工具與紀錄</h4>
            <div class="field">
              <div class="keywords-row">
                <button id="diagnoseCollabBtn" type="button">診斷協作連線</button>
                <button id="exportCollabBtn" type="button">匯出協作內容</button>
                <button id="resetCollabCacheBtn" type="button">清除協作快取並重開</button>
              </div>
              <div class="muted">比對或寫入出問題時用；匯出可在寫入前留一份 txt 備份。協作工具視窗一片白、診斷說頁面沒回應時，按「清除協作快取並重開」：清掉這台存的舊內容，從伺服器重新載入（約半分鐘）。</div>
              <div id="collabToolStatus" class="muted"></div>
            </div>
            <div class="field">
              <label>決策紀錄（保留 14 天）</label>
              <div class="keywords-row"><button id="openInewsLogBtn" type="button">開啟紀錄資料夾</button><span id="inewsLogStatus" class="muted"></span></div>
            </div>`)}
        </div>
        <div class="modal-foot">
          <button id="resetConfigBtn">還原預設值</button>
          <span class="spacer"></span>
          <span id="settingsStatus" class="muted"></span>
          <button id="saveConfigBtn">儲存設定</button>
        </div>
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
    const isListField = LIST_FIELDS.has(path);
    const value = isListField
      // Settings are typed with a Chinese IME, so accept full-width commas and 、 too;
      // otherwise `發動畫，TIRO` is saved as one entry that never matches anything.
      ? elm.value.split(/[,，、;；\s]+/).map((s) => s.trim()).filter((s) => s !== "")
      : elm.value;
    setPath(cfg, path, value);
  });
  document.querySelectorAll("[data-cfg-spans]").forEach((elm) => {
    const spans = parseSlotSpans(elm.value);
    if (spans === null) throw new Error(`跨節合併格式錯誤：「${elm.value}」，請寫成 1200=1400, 1800=2000`);
    setPath(cfg, elm.dataset.cfgSpans, spans);
  });
  document.querySelectorAll("[data-cfg-programs]").forEach((elm) => {
    const programs = parsePrograms(elm.value);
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

// 設定分組一次只展開一組（v0.3.22）。上次展開的那組記在本機，下次打開設定還是它。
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

/** 畫面上有開著的對話框（設定、搜尋、審查）：快捷鍵讓給它。藏起來的不算。 */
function modalShown() {
  return anyBackdropShown([...document.querySelectorAll(".modal-backdrop")].map((b) => getComputedStyle(b).display));
}

/** 點背景關掉：按下和放開都在背景上才關（在裡面按下、拖到外面放開不關）。 */
function closeOnBackdrop(backdrop, close) {
  let downOnBackdrop = false;
  backdrop.addEventListener("mousedown", (e) => { downOnBackdrop = e.target === backdrop; });
  backdrop.addEventListener("click", (e) => {
    const closes = backdropClickCloses(downOnBackdrop, e.target === backdrop);
    downOnBackdrop = false;
    if (closes) close();
  });
}

async function openSettings() {
  const [config, apiStatus, inewsCred, autostart] = await Promise.all([
    invoke("get_config"),
    invoke("get_api_key_status"),
    invoke("get_inews_credential_status").catch(() => ({ has_credentials: false, username: "" })),
    invoke("get_autostart").catch(() => false),
  ]);
  document.body.insertAdjacentHTML("beforeend", settingsModalHtml(config, apiStatus, inewsCred, autostart));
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

  // Dismissing without saving must not leave an un-persisted theme applied.
  const close = () => {
    applyTheme(config.ui.theme);
    el("settingsBackdrop")?.remove();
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
      close();
      openSettings();
    } catch (err) {
      el("apiKeyError").textContent = `⚠ 儲存失敗：${err}`;
    }
  });
  el("clearApiKeyBtn").addEventListener("click", async () => {
    await invoke("clear_api_key");
    await refreshApiKeyStatus();
    close();
    openSettings();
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
      await syncInewsRefreshLoop("已設定 iNEWS 帳號密碼");
      close();
      await openSettings();
      el("inewsCredStatus").textContent = "已儲存。可以按「測試連線」確認。";
    } catch (err) {
      inewsCredStatus(`⚠ 儲存失敗：${err}`, true);
    }
  });
  el("clearInewsCredBtn").addEventListener("click", async () => {
    try {
      await invoke("clear_inews_credentials");
      stopInewsAuto();
      await syncInewsRefreshLoop("已清除 iNEWS 帳號密碼");
      close();
      openSettings();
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

  el("diagnoseCollabBtn").addEventListener("click", diagnoseCollab);
  el("resetCollabCacheBtn").addEventListener("click", () => {
    if (!window.confirm("清除這台協作工具的本機快取並重開協作視窗？文件內容在伺服器上，不會不見；重開要重新下載，約半分鐘。")) return;
    resetCollabCache("設定頁手動按");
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
  el("exportCollabBtn").addEventListener("click", exportCollabText);
  el("checkUpdateBtn").addEventListener("click", () => checkForUpdate({ silent: false }));
  showCurrentVersion();

  // Preview immediately so the choice can be judged; closing without saving reverts
  // to whatever is on disk, matching the "stays until someone saves" promise.
  el("themeSelect").addEventListener("change", (e) => applyTheme(e.target.value));

  el("browseDefaultFolderBtn").addEventListener("click", async () => {
    const folder = await invoke("pick_folder", { startDir: el("defaultFolderInput").value || null });
    if (folder) el("defaultFolderInput").value = folder;
  });

  el("resetConfigBtn").addEventListener("click", async () => {
    const status = el("settingsStatus");
    try {
      const reset = await invoke("reset_config");
      config.ui.theme = reset.ui.theme;
      applyTheme(reset.ui.theme);
      if (Number.isFinite(reset.gemini?.max_per_run)) {
        keywordMaxPerRun = reset.gemini.max_per_run;
      }
      if (reset.annotations?.no_upload_label !== undefined) {
        noUploadLabel = reset.annotations.no_upload_label;
      }
      applyEveningConfig(reset);
      applyCutConfig(reset);
      applyInewsConfig(reset);
      await syncInewsRefreshLoop("設定已還原預設");
      updateKeywordButton();
      close();
      openSettings();
    } catch (err) {
      status.textContent = `還原失敗：${err}`;
      status.style.color = "var(--danger)";
    }
  });

  el("saveConfigBtn").addEventListener("click", async () => {
    const status = el("settingsStatus");
    try {
      const updated = readConfigFromForm(config);
      await invoke("save_config", { config: updated });
      // Keep the in-memory baseline in step so a later close() doesn't revert the
      // theme the user just committed.
      config.ui.theme = updated.ui.theme;
      applyTheme(updated.ui.theme);
      if (Number.isFinite(updated.gemini?.max_per_run)) {
        keywordMaxPerRun = updated.gemini.max_per_run;
        updateKeywordButton();
      }
      // The label is what decides which entries a batch run skips, so an edited one
      // has to reach the running card set without a restart.
      if (updated.annotations?.no_upload_label !== undefined) {
        noUploadLabel = updated.annotations.no_upload_label;
        updateKeywordButton();
      }
      // First binding imports straight away, like a normal startup. Re-binding only
      // switches the target: importing here would silently replace cards the user may
      // have been editing, so the next 匯入資料夾 picks up the new folder instead.
      const newFolder = updated.import?.default_folder ?? "";
      applyEveningConfig(updated);
      applyCutConfig(updated);
      const prevCollabRoom = normalizeCollabRoom(inewsCfg.collab_room);
      // 新的間隔、寫入模式、分隔線馬上生效，不用重開自動刷新。
      applyInewsConfig(updated);
      if (normalizeCollabRoom(inewsCfg.collab_room) !== prevCollabRoom) {
        collabRoomChangedAt = Date.now();
        logDecision(`[協作] 設定變更協作房間 → ${normalizeCollabRoom(inewsCfg.collab_room) || DEFAULT_COLLAB_ROOM}`);
        await openCollab();
      }
      await syncInewsRefreshLoop("設定已更新");
      if (!currentFolder && newFolder) await importFolder(newFolder);
      else if (newFolder !== currentFolder) setCurrentFolder(newFolder);
      status.textContent = "已儲存";
      status.style.color = "var(--ok)";
    } catch (err) {
      status.textContent = `儲存失敗：${err}`;
      status.style.color = "var(--danger)";
    }
  });
}

// --- 晚報 (evening bulletin) list ---
//
// A second, read-only screen: import the evening anchor's rundown from the same
// folder, compare it against the chosen day's block of the shared doc, and turn the
// stories that went online into the title list. Nothing here writes to the doc; the
// cards and edits are kept on disk (evening.json) so a restart loses nothing.

let viewMode = "script";
/** @type {Array<any>} */
let evItems = [];
/** Each group's hashtag line, keyed by groupKey: { auto: ["#a", ...], manual: string|null }. */
let evGroupTags = {};
/** Date the current cards were imported/compared for, so edits only carry over
 *  between imports of the same day. */
let evItemsDate = "";
let eveningOpts = { exclusivePrefix: "獨家》", latestPrefix: "最新》" };
let eveningBlockedStyles = ["SL", "BS", "改BS", "SOBS", "SO", "DRY", "乾", "乾稿", "PRO", "PROMO", "片頭"];
let eveningExcluded = ["專", "氣象"];
let evSaveTimer = null;
let evStateLoaded = false;
/** True while a 產生關鍵字 run over the groups is in flight. */
let evGroupRun = false;
let evCutRun = false;
let evCutOutDir = "";

function todayIso() {
  const d = new Date();
  const pad = (n) => String(n).padStart(2, "0");
  return `${d.getFullYear()}-${pad(d.getMonth() + 1)}-${pad(d.getDate())}`;
}

function setMode(mode) {
  viewMode = mode;
  const script = mode === "script";
  const evening = mode === "evening";
  const cut = mode === "cut";
  el("scriptToolbar").classList.toggle("hidden", !script);
  el("eveningToolbar").classList.toggle("hidden", !evening);
  el("cutToolbar").classList.toggle("hidden", !cut);
  el("scriptStatus").classList.toggle("hidden", !script);
  el("eveningStatus").classList.toggle("hidden", !evening);
  el("cutStatus").classList.toggle("hidden", !cut);
  // 文稿頁整頁不捲、表格自己捲（v0.3.51）；晚報頁照舊整頁捲；剪輯頁跟文稿頁一樣清單自己捲。
  document.body.classList.toggle("script-mode", script);
  document.body.classList.toggle("cut-mode", cut);
  // 表格藏起來時量不到位置，回到文稿頁再對準一次選取光影。
  if (script) placeGlide();
  el("scriptView").classList.toggle("hidden", !script);
  el("eveningView").classList.toggle("hidden", !evening);
  el("cutView").classList.toggle("hidden", !cut);
  el("modeScriptBtn").classList.toggle("active", script);
  el("modeEveningBtn").classList.toggle("active", evening);
  el("modeCutBtn").classList.toggle("active", cut);
  cutOnShow(cut);
}

function evStatus(text, isError = false) {
  const node = el("evStatus");
  node.classList.remove("hidden");
  node.className = isError ? "compare-status error" : "compare-status";
  node.textContent = text;
}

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

// Debounced so typing in a title does not write the file on every keystroke.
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

/// Restores the saved cards only when they are for today: the date defaults to today,
/// and yesterday's list sitting under today's date would be compared against the
/// wrong block of the doc. The anchor is always restored.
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
  if (!currentFolder) {
    await importConfiguredFolder(); // opens settings with the same hint as 文稿
    return;
  }
  const date = el("evDate").value;
  evStatus("匯入中…");
  let summary;
  try {
    summary = await invoke("import_folder", { folder: currentFolder });
  } catch (err) {
    evStatus(`⚠ 匯入失敗：${err}`, true);
    return;
  }
  await applyEveningSummary(summary, date, "");
}

/// 晚報「抓晚報稿」（v0.3.30 從紀錄抓，v0.3.50 沒紀錄改讀 iNEWS）：App 的本地紀錄裡，那天晚報時段播出的稿，用存下來的
/// 原文產生卡片，接著照原本的規則比對。「匯入資料夾」保留當備用。
async function importEveningFromRecords() {
  const date = el("evDate").value;
  if (!date) {
    evStatus("⚠ 請先選擇日期。", true);
    return;
  }
  evStatus("抓晚報稿中：先找這台電腦的紀錄，沒有的話直接讀 iNEWS…");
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
  const fresh = sortEvening(summary.entries.map(eveningItemFromDto).filter(Boolean));
  // Same day: keep titles and hashtag lines already edited. Another day: start clean.
  const sameDay = evItemsDate === date;
  evItems = sameDay ? mergeEveningEdits(fresh, evItems) : fresh;
  if (!sameDay) evGroupTags = {};
  evItemsDate = date;
  renderEvening();
  saveEveningSoon();
  evStatus(`${note}已匯入 ${evItems.length} 則。比對中…`);
  await compareEvening({ silent: true });
}

async function compareEvening({ silent = false } = {}) {
  const date = el("evDate").value;
  const mmdd = mmddOf(date);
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
      const { status, included } = decideEveningMatch(r.status, item, {
        noUploadLabel,
        blockedStyles: eveningBlockedStyles,
        excludedTerms: eveningExcluded,
      });
      item.status = status;
      item.matchedLine = r.matched_line;
      item.included = included;
    }
    evItemsDate = date;
    const hits = evItems.filter((i) => i.included).length;
    evStatus(
      `比對完成（${mmdd}）：命中 ${hits} 則，未命中 ${evItems.length - hits} 則。` +
        (hits > 0 && hasApiKey
          ? "按「產生關鍵字」替清單每一組產生 hashtag（一組送一次）。"
          : "")
    );
    renderEvening();
    saveEveningSoon();
  } catch (err) {
    const msg = String(err);
    evStatus(
      msg.includes("找不到") && msg.includes("日期分隔線")
        ? `⚠ ${msg}`
        : `⚠ 比對失敗：${msg}${silent ? "（請先「開啟協作工具」再按「比對當天」）" : ""}`,
      true
    );
  }
}

async function generateEveningKeywords(targets) {
  if (targets.length === 0) return;
  const { batch, remaining } = splitKeywordRun(targets, keywordMaxPerRun);
  batch.forEach((i) => { i.keywordStatus = "loading"; });
  renderEvening();
  showProgress(0, batch.length, `產生關鍵字 0 / ${batch.length}`);
  try {
    const results = await invoke("generate_keywords_batch", {
      items: batch.map((i) => ({ id: i.id, title: i.title, body: i.body })),
      count: keywordCount,
    });
    for (const r of results) {
      const item = evItems.find((i) => i.id === r.id);
      if (!item) continue;
      if (r.keywords) {
        item.keywords = r.keywords.join(keywordSeparator);
        item.keywordStatus = "idle";
        item.keywordError = "";
      } else {
        item.keywordStatus = "error";
        item.keywordError = r.error ?? "未知錯誤";
      }
    }
    const failed = results.filter((r) => !r.keywords);
    if (failed.some((r) => isRateLimitError(r.error))) {
      evStatus(`⚠ 已達 Gemini 每分鐘請求上限：${failed.length} 則沒產生成功，請等約一分鐘後再按一次。`, true);
    } else if (remaining > 0) {
      evStatus(`本次已送出 ${batch.length} 則，還有 ${remaining} 則，請等約一分鐘後再按一次「產生關鍵字」。`);
    }
  } catch (err) {
    batch.forEach((i) => { i.keywordStatus = "error"; i.keywordError = String(err); });
    hideProgress();
    evStatus(`⚠ 產生關鍵字失敗：${err}`, true);
  }
  renderEvening();
  saveEveningSoon();
}

const EV_STATUS_LABEL = {
  hit: "命中",
  no_online: "標記不上網",
  not_found: "當天區塊沒有",
  note_no_upload: "備註勿上網",
  style_excluded: "樣式不上晚報",
  special_excluded: "排除不上晚報",
};

/// 晚報 產生關鍵字: one Gemini request per group, sending the group exactly as it
/// will be copied (header line + titles) and getting back 4 keywords for the group
/// as a whole -- its hashtag line. 9 stories in 2 groups cost 2 requests, not 9.
/// Every press regenerates every group; a hand-edited line is kept, since that is
/// the one thing a person deliberately decided.
async function generateEveningGroupKeywords() {
  const opts = evOutputOpts();
  const groups = eveningGroups(evItems);
  if (groups.length === 0 || evGroupRun) return;
  evGroupRun = true;
  renderEveningOutput();
  showProgress(0, groups.length, `產生關鍵字 第 1 / ${groups.length} 組`);
  const requests = groups.map((group, g) => ({
    id: `g${g}`,
    header: buildEveningGroupHead(group, opts).split("\n")[0],
    titles: group.map((i) => i.title),
  }));
  try {
    const results = await invoke("generate_group_keywords", { groups: requests, count: keywordCount });
    const failed = [];
    results.forEach((r, g) => {
      const group = groups[g];
      if (!group) return;
      if (r.keywords) {
        const key = groupKey(group);
        evGroupTags[key] = { auto: r.keywords, manual: evGroupTags[key]?.manual ?? null };
      } else {
        failed.push(`第 ${g + 1} 組：${r.error ?? "未知錯誤"}`);
      }
    });
    evStatus(
      failed.length
        ? `⚠ ${groups.length} 組中有 ${failed.length} 組沒產生成功，請再按一次「產生關鍵字」。\n${failed.join("\n")}`
        : `✅ 已替 ${groups.length} 組產生關鍵字（共送出 ${groups.length} 次請求）。`,
      failed.length > 0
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
  const groups = eveningGroups(evItems);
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
    const step = cutRuntimeStep(await invoke("cut_runtime_status"));
    if (step === "unavailable") {
      evStatus("⚠ 這台還沒有剪輯元件，請到設定 → 剪輯指定 Python 和 ffmpeg。", true);
      return;
    }
    if (step === "download") {
      if (!window.confirm("這台第一次使用剪輯功能，要先下載剪輯元件（Python、ffmpeg，約 80 MB，只要一次）。現在下載？")) return;
      const stopDl = await listen("cut-runtime-progress", (e) => {
        evStatus(cutRuntimeProgressText(e.payload));
      });
      try {
        logDecision("[晚報剪輯] 下載剪輯元件");
        await invoke("cut_runtime_install");
        logDecision("[晚報剪輯] 剪輯元件下載完成");
      } finally {
        stopDl();
      }
    }
    evStatus(`晚報剪輯中（${date}，共 ${groups.length} 支）：正在定位主播與 SOT…`);
    logDecision(`[晚報剪輯] 開始 ${date}（${groups.length} 支）`);
    stopProgress = await listen("evening-cut-progress", (e) => {
      if (e.payload) evStatus(`晚報剪輯中：${e.payload}`);
    });
    const res = await invoke("cut_evening", { date });
    evCutOutDir = res.output_dir || "";
    const msg = formatEveningCutSummary(res);
    evStatus(msg);
    logDecision(`[晚報剪輯] ${msg}`);
  } catch (err) {
    const msg = `⚠ 晚報剪輯失敗：${err}`;
    evStatus(msg, true);
    logDecision(`[晚報剪輯] 失敗：${err}`);
  } finally {
    if (stopProgress) stopProgress();
    evCutRun = false;
    renderEveningOutput();
  }
}

function eveningCardHtml(item) {
  const statusLabel = item.status ? EV_STATUS_LABEL[item.status] : "尚未比對";
  const statusClass =
    ["note_no_upload", "style_excluded", "special_excluded"].includes(item.status) ? "no_online" : item.status ?? "pending";
  const marker = (item.marker ?? "").trim();
  return `
    <div class="card ${item.included ? "ev-hit" : "ev-miss"} ${item.collapsed === false ? "" : "collapsed"}" data-id="${item.id}">
      <div class="card-head">
        <button class="collapse-toggle ev-collapse" data-id="${item.id}" title="展開／收合">${item.collapsed === false ? "▼" : "▶"}</button>
        <label class="include-toggle">
          <input type="checkbox" class="ev-include" data-id="${item.id}" ${item.included ? "checked" : ""} />
          列入
        </label>
        <span class="c-time mono">${escapeHtml(item.time)}</span>
        <span class="slug mono" title="${escapeHtml(item.matchedLine ?? "")}">${escapeHtml(item.slug)}</span>
        <span class="c-style">${escapeHtml(item.style)}</span>
        <span class="c-group"></span>
        <span class="head-rest">
        <span class="badge ${statusClass}" title="${escapeHtml(item.matchedLine ?? "")}">${statusLabel}</span>
        ${marker ? `<span class="badge marker">${escapeHtml(marker)}</span>` : ""}
        ${item.collapsed === false ? "" : `<span class="peek">${escapeHtml(item.title)}</span>`}
        <span class="file-name">${escapeHtml(item.fileName)}</span>
        </span>
      </div>
      <div class="card-body">
        <div class="field">
          <label>標題</label>
          <input type="text" class="ev-title" data-id="${item.id}" value="${escapeHtml(item.title)}" />
        </div>
        <div class="field">
          <label>關鍵字（輔助用，不會進清單；清單的 hashtag 行由「產生關鍵字」逐組產生）</label>
          <div class="keywords-row">
            <input type="text" class="ev-keywords" data-id="${item.id}" value="${escapeHtml(item.keywords)}" placeholder="#關鍵字1 #關鍵字2 #關鍵字3 #關鍵字4" />
            <button class="ev-gen-one" data-id="${item.id}" ${!hasApiKey || item.keywordStatus === "loading" ? "disabled" : ""}>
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
  const key = groupKey(group);
  const entry = evGroupTags[key];
  const value = entry?.manual ?? groupTagLine(entry);
  return `<input type="text" class="ev-tagline" data-key="${escapeHtml(key)}" value="${escapeHtml(value)}"
    placeholder="按「產生關鍵字」產生這組的 hashtag，或直接輸入（例：#烏龜翻#牛肉麵）" />`;
}

function renderEveningOutput() {
  const opts = evOutputOpts();
  const text = buildEveningText(evItems, opts);
  const groups = eveningGroups(evItems);
  el("evPreview").innerHTML = groups
    .map((group, g) => `
        <div class="ev-group">
          <div class="ev-group-head">
            <span>${groups.length > 1 ? `第 ${g + 1} 組・` : ""}${group.length} 則</span>
          </div>
          <pre class="ev-pre">${escapeHtml(buildEveningGroupHead(group, opts))}</pre>
          ${groupTagInputHtml(group)}
        </div>`)
    .join("");
  // Typing in a hashtag line only stores it -- re-rendering here would drop the caret.
  document.querySelectorAll(".ev-tagline").forEach((input) =>
    input.addEventListener("input", (e) => {
      const key = e.target.dataset.key;
      const entry = evGroupTags[key] ?? { auto: [], manual: null };
      // Emptying the line hands it back to the generated keywords.
      entry.manual = e.target.value.trim() === "" ? null : e.target.value;
      evGroupTags[key] = entry;
      const copyable = buildEveningText(evItems, evOutputOpts());
      el("evCopyBtn").disabled = !copyable;
      el("evSaveBtn").disabled = !copyable;
      saveEveningSoon();
    })
  );
  const btn = el("evGenKeywordsBtn");
  btn.disabled = !hasApiKey || evGroupRun || groups.length === 0;
  btn.textContent = evGroupRun ? "產生中…" : groups.length > 1 ? `產生關鍵字（${groups.length} 組）` : "產生關鍵字";
  btn.title = hasApiKey
    ? "替清單每一組產生關鍵字：一組送一次請求，整組的標題一起送"
    : "尚未設定 Gemini API key，請到設定頁輸入";
  const cutBtn = el("evCutBtn");
  cutBtn.disabled = evCutRun || groups.length === 0;
  cutBtn.textContent = evCutRun ? "剪輯中…" : groups.length > 1 ? `剪輯晚報（${groups.length} 支）` : "剪輯晚報";
  el("evOpenCutDirBtn").classList.toggle("hidden", !evCutOutDir);
  el("evSlugs").textContent = buildEveningSlugList(evItems);
  el("evOutput").classList.toggle("hidden", !text);
  el("evCopyBtn").disabled = !text;
  el("evSaveBtn").disabled = !text;
}

function renderEvening() {
  const ordered = sortEvening(evItems);
  const visible = [...ordered.filter((i) => i.included), ...ordered.filter((i) => !i.included)];
  el("evList").innerHTML = visible.map(eveningCardHtml).join("");
  el("evEmptyState").classList.toggle("hidden", evItems.length > 0);
  el("evClearBtn").disabled = evItems.length === 0;
  el("evCompareBtn").disabled = evItems.length === 0;

  const find = (e) => evItems.find((i) => i.id === e.target.dataset.id);
  // Text edits refresh only the preview, not the cards, so the caret stays put.
  const onEdit = (cls, apply) =>
    document.querySelectorAll(cls).forEach((elm) =>
      elm.addEventListener("input", (e) => {
        const item = find(e);
        if (!item) return;
        apply(item, e.target.value);
        renderEveningOutput();
        saveEveningSoon();
      })
    );
  onEdit(".ev-title", (item, v) => { item.title = v; });
  onEdit(".ev-keywords", (item, v) => { item.keywords = v; });
  document.querySelectorAll(".ev-include").forEach((elm) =>
    elm.addEventListener("change", (e) => {
      const item = find(e);
      if (item) item.included = e.target.checked;
      renderEvening();
      saveEveningSoon();
    })
  );
  document.querySelectorAll(".ev-collapse").forEach((elm) =>
    elm.addEventListener("click", (e) => {
      const item = find(e);
      if (!item) return;
      item.collapsed = item.collapsed === false;
      renderEvening();
    })
  );
  document.querySelectorAll(".ev-gen-one").forEach((elm) =>
    elm.addEventListener("click", (e) => {
      const item = find(e);
      if (item) generateEveningKeywords([item]);
    })
  );
  renderEveningOutput();
}

el("modeScriptBtn").addEventListener("click", () => setMode("script"));
el("modeEveningBtn").addEventListener("click", () => setMode("evening"));
el("modeCutBtn").addEventListener("click", () => setMode("cut"));
el("evImportBtn").addEventListener("click", importEvening);
el("evRecordsBtn").addEventListener("click", importEveningFromRecords);
el("evOpenCollabBtn").addEventListener("click", () => openCollab(el("evStatus")));
el("evCompareBtn").addEventListener("click", () => compareEvening());
el("evGenKeywordsBtn").addEventListener("click", generateEveningGroupKeywords);
el("evCutBtn").addEventListener("click", runEveningCut);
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
  // The old hits belong to another day's block; keep the cards but make the user
  // compare again rather than print them under a date they were never checked for.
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
  await navigator.clipboard.writeText(buildEveningText(evItems, evOutputOpts()));
  const btn = el("evCopyBtn");
  btn.textContent = "已複製！";
  setTimeout(() => { btn.textContent = "複製清單"; }, 1200);
});
el("evSaveBtn").addEventListener("click", async () => {
  const opts = evOutputOpts();
  await invoke("save_text_file", {
    defaultName: `${opts.anchor}晚報_${mmddOf(opts.date)}.txt`,
    content: buildEveningExport(evItems, opts),
  });
});
// Last write before the window goes away, so a debounce in flight is not lost.
window.addEventListener("beforeunload", () => { if (evSaveTimer) saveEveningNow(); });

(async () => {
  try {
    const config = await invoke("get_config");
    applyEveningConfig(config);
    applyCutConfig(config);
  } catch (err) {
    console.error("讀取晚報設定失敗", err);
  }
  await loadEvening();
})();

// --- 剪輯頁（剪輯頁_規格.md 第 2 階段：清單、播成品、「對」、開資料夾）-------------------------
// 資料是自動剪輯程式寫的 state 檔，這裡只讀；按「對」寫 review 檔給它算正確率。
// 判斷（分組、標籤、統計）都在 logic.js 的 cutRows／cutLabel／cutStats。

const CUT_RELOAD_MS = 20000;
/** 有重剪需求或搬移進行中時，每 3 秒看一次（§3.2）。 */
const CUT_RELOAD_PENDING_MS = 3000;
/** 同一筆搬移異常 10 分鐘內不重複跳 Windows 系統通知。 */
const CUT_DELIVER_RENOTIFY_MS = 10 * 60 * 1000;
let cutDay = { state: {}, reviews: {}, root: "", pending: [], results: {}, delivered: {}, delivering: null, deliverEnabled: false };
let cutFilter = "all";
let cutSelected = "";
/** 右邊目前畫的那一則（slug + 內容），內容沒變就不重畫，播到一半的影片不會被打斷。 */
let cutShownSig = "";
let cutTimer = null;
let cutLoading = false;
let cutReloadQueued = false;
/** 已跳過 Windows 系統通知的搬移異常（key -> 上次通知時間 ms），用來去重。 */
const cutDeliverAlertSeen = new Map();
let cutMsgIsDeliverAlert = false;

function scheduleCutWatchBgPoll() {
  clearTimeout(cutWatchBgTimer);
  cutWatchBgTimer = null;
  if (!cutEnabled) return;
  const wait = cutWatchBusy() ? CUT_RELOAD_PENDING_MS : 30_000;
  cutWatchBgTimer = setTimeout(async () => {
    if (viewMode !== "cut") await loadCutWatch();
    scheduleCutWatchBgPoll();
  }, wait);
}

function applyCutConfig(config) {
  const on = Boolean(config.cut?.enabled);
  cutEnabled = on;
  el("modeCutBtn").classList.toggle("hidden", !on);
  if (!on) {
    cutWatch = null;
    if (viewMode === "cut") setMode("script");
    syncInewsRefreshLoop("已關閉剪輯分頁");
  } else if (viewMode === "cut") {
    loadCutDay(); // 改了資料夾，馬上照新的讀
  }
  scheduleCutWatchBgPoll();
}

function cutMsg(text, kind = "") {
  const node = el("cutMsg");
  node.className = kind ? `compare-status ${kind}` : "compare-status";
  node.classList.toggle("hidden", !text);
  node.textContent = text;
}

function cutOnShow(visible) {
  if (cutTimer) clearTimeout(cutTimer);
  cutTimer = null;
  if (!visible) {
    const v = el("cutVideo");
    if (v) v.pause();
    return;
  }
  if (!el("cutDate").value) el("cutDate").value = cutDefaultDay(new Date(), inewsCfg.broadcast_day_start);
  loadCutDay();
}

function cutDeliverFor(slug, rec, nowMs = Date.now()) {
  const day = cutDayKey(el("cutDate").value);
  return cutDeliverState(slug, rec, cutDay.reviews[slug], {
    day,
    delivered: cutDay.delivered,
    delivering: cutDay.delivering,
    deliverEnabled: cutDay.deliverEnabled,
    nowMs,
  });
}

function cutHasActiveDeliver() {
  if (cutDay.delivering && cutDay.delivering.slug) return true;
  const nowMs = Date.now();
  for (const [slug, rec] of Object.entries(cutDay.state || {})) {
    if (cutDeliverFor(slug, rec, nowMs).busy) return true;
  }
  return false;
}

/** 偵測搬移失敗（如對方資料夾空間不足）或搬移卡住：跳 Windows 系統通知並更新頁首警示。 */
function syncCutDeliverAlerts() {
  const nowMs = Date.now();
  const alerts = cutDeliverAlerts({
    delivered: cutDay.delivered,
    delivering: cutDay.delivering,
    watchAlerts: cutWatch?.deliver_alerts,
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
    flashTaskbar();
    reviewBeep();
  }
  if (viewMode === "cut") {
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

/** 只在這頁開著、視窗看得到時才重讀；有重剪或搬移在跑就讀快一點。 */
function cutScheduleReload() {
  if (cutTimer) clearTimeout(cutTimer);
  if (viewMode !== "cut") return;
  const wait = cutDay.pending.length || cutWatchBusy() || cutHasActiveDeliver() ? CUT_RELOAD_PENDING_MS : CUT_RELOAD_MS;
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
  const day = cutDayKey(el("cutDate").value);
  const before = cutDay.results;
  try {
    const data = await invoke("cut_load_day", { day });
    cutDay = {
      state: data.state || {},
      reviews: data.reviews || {},
      root: data.root,
      pending: data.pending || [],
      results: data.results || {},
      delivered: data.delivered || {},
      delivering: data.delivering || null,
      deliverEnabled: Boolean(data.deliver_enabled),
    };
    cutLogNewResults(before, cutDay.results);
    cutMsgIsDeliverAlert = false;
    cutMsg(data.state ? "" : `${el("cutDate").value} 還沒有自動剪輯的紀錄。`);
    const now = new Date();
    el("cutUpdated").textContent = now.toTimeString().slice(0, 8);
  } catch (err) {
    cutDay = { state: {}, reviews: {}, root: "", pending: [], results: {}, delivered: {}, delivering: null, deliverEnabled: false };
    cutMsgIsDeliverAlert = false;
    cutMsg(`⚠ 讀不到自動剪輯資料：${err}（設定 → 剪輯 可以改資料夾）`, "error");
  } finally {
    cutLoading = false;
  }
  if (cutReloadQueued) {
    loadCutDay();
    return;
  }
  renderCut();
  await loadCutWatch();
  syncCutDeliverAlerts();
  cutScheduleReload();
}

// --- 自動剪輯監看的開關（判斷在 logic.js cutWatchView）------------------------------------
let cutWatch = null;
/** 按了啟動、狀態檔還沒出現：這時間之前都顯示「啟動中」。 */
let cutWatchStartingUntil = 0;

async function loadCutWatch() {
  try {
    cutWatch = await invoke("cut_watch_status");
    if (cutWatch && cutWatch.delivering !== undefined) {
      cutDay.delivering = cutWatch.delivering || null;
    }
  } catch (err) {
    // 單次暫時性讀檔錯誤不把運作中旗標翻成 false，避免誤停僅比對並重開協作視窗搶焦點。
    cutWatch = { error: String(err), running: Boolean(cutWatch?.running) };
  }
  syncCutDeliverAlerts();
  await syncInewsRefreshLoop("偵測到自動剪輯運作中");
}

function cutWatchBusy() {
  return !!(cutWatch?.stopping || (Date.now() < cutWatchStartingUntil && !cutWatch?.running));
}

function renderCutWatch() {
  const v = cutWatchView(cutWatch, Date.now() < cutWatchStartingUntil, cutRefreshNote());
  el("cutWatch").className = `cut-watch cut-watch-${v.kind}`;
  el("cutWatchText").textContent = v.text;
  const btn = el("cutWatchBtn");
  btn.textContent = v.button;
  btn.disabled = !v.action;
  btn.dataset.action = v.action;
  btn.classList.toggle("primary", v.action === "start");
}

/**
 * 啟動前（0.4.3）：缺剪輯元件就先下載，再讓剪輯程式檢查這台能不能跑。
 * 不能跑就列出原因、記進決策紀錄，回 false（判斷在 logic.js cutRuntimeStep／cutCheckSummary）。
 */
async function cutPrepareStart() {
  const btn = el("cutWatchBtn");
  btn.disabled = true;
  try {
    const step = cutRuntimeStep(await invoke("cut_runtime_status"));
    if (step === "unavailable") {
      cutMsg("⚠ 這台還沒有剪輯元件，這一版也還沒有元件可下載。請在設定 → 剪輯指定 Python 和 ffmpeg。", "error");
      return false;
    }
    if (step === "download") {
      if (!window.confirm("這台第一次用自動剪輯，要先下載剪輯元件（Python、ffmpeg，約 80 MB，只要一次；裝在 App 自己的資料夾，不動系統）。現在下載？")) return false;
      const stop = await listen("cut-runtime-progress", (e) => {
        el("cutWatchText").textContent = cutRuntimeProgressText(e.payload);
      });
      try {
        logDecision("[剪輯] 下載剪輯元件");
        await invoke("cut_runtime_install");
        logDecision("[剪輯] 剪輯元件下載完成");
      } finally {
        stop();
      }
    }
    el("cutWatchText").textContent = "自動剪輯：檢查這台能不能跑…";
    const sum = cutCheckSummary(await invoke("cut_check"));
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

el("cutWatchBtn").addEventListener("click", async () => {
  const action = el("cutWatchBtn").dataset.action;
  if (!action) return;
  if (action === "stop" && !window.confirm("停止自動剪輯？正在做的這一輪會做完才停，之後不會再自動出片。")) return;
  try {
    if (action === "start") {
      if (!(await cutPrepareStart())) {
        await loadCutWatch();
        return;
      }
      await invoke("cut_watch_start");
      cutWatchStartingUntil = Date.now() + 30000;
      logDecision("[剪輯] 從剪輯頁啟動自動剪輯");
    } else {
      await invoke("cut_watch_stop");
      logDecision("[剪輯] 從剪輯頁停止自動剪輯（這一輪做完才停）");
    }
  } catch (err) {
    cutMsg(`⚠ ${action === "start" ? "啟動" : "停止"}自動剪輯失敗：${err}`, "error");
    logDecision(`[剪輯] ${action === "start" ? "啟動" : "停止"}自動剪輯失敗：${err}`);
  }
  await loadCutWatch();
  cutScheduleReload();
});

/** 重剪結果回來（done\ 多了新的結果檔）記一行決策紀錄。第一次讀（開頁）不記，那些是舊的。 */
let cutResultsSeen = null;
function cutLogNewResults(before, now) {
  const seen = cutResultsSeen;
  cutResultsSeen = new Set(Object.values(now).map((r) => r.file));
  if (!seen || before === now) return;
  for (const [slug, r] of Object.entries(now)) {
    if (seen.has(r.file)) continue;
    const st = cutRequestState(slug, [], { [slug]: r }, Date.now());
    logDecision(`[剪輯] 重剪結果：${slug}　${st.text}`);
  }
}

function cutClock(s) {
  return String(s || "").slice(0, 5);
}

function cutSeconds(rec) {
  return Number.isFinite(rec.start) && Number.isFinite(rec.end) ? Math.round(rec.end - rec.start) : null;
}

function renderCut() {
  const s = cutStats(cutDay.state, cutDay.reviews);
  const rate = s.rate === null ? "—" : `${s.rate}%`;
  el("cutStatsLine").textContent = `已剪 ${s.done}｜待確認 ${s.pending}｜不出片 ${s.noclip}｜正確率 ${rate}`;
  el("cutStatsLine").title = `人工看過 ${s.seen} 則：對 ${s.right}、重剪 ${s.wrong}`;
  const rows = cutRows(cutDay.state, cutDay.reviews, { filter: cutFilter, showSkipped: el("cutShowSkipped").checked });
  const list = el("cutList");
  if (!rows.length) {
    list.innerHTML = `<div class="empty-state">${cutFilter === "all" ? "沒有稿。" : "這個篩選沒有稿。"}</div>`;
  } else {
    const pendingSlugs = new Set((cutDay.pending || []).map((p) => p.slug));
    const nowMs = Date.now();
    list.innerHTML = rows
      .map((r) => {
        if (r.type === "divider") return `<div class="cut-divider">==== ${escapeHtml(r.hour || "？")} ====</div>`;
        const secs = cutSeconds(r.rec);
        const deliver = cutDeliverFor(r.slug, r.rec, nowMs);
        const rowLabel = cutLabel(r.rec, cutDay.reviews[r.slug], deliver);
        const busy = pendingSlugs.has(r.slug) || r.rec.status === "等待中" || deliver.busy;
        const rowTitle = deliver.text ? ` title="${escapeHtml(deliver.text)}"` : "";
        return `<button class="cut-row${r.slug === cutSelected ? " selected" : ""}${busy ? " cut-row-busy" : ""}${deliver.alert ? " cut-row-alert" : ""}" data-slug="${escapeHtml(r.slug)}"${rowTitle}>
          <span class="mono" title="${escapeHtml(`寫入 ${r.written}`)}">${escapeHtml(cutClock(r.rec.start_clock || r.written))}</span>
          <span class="cut-slug">${escapeHtml(r.slug)}</span>
          <span class="mono muted">${secs === null ? "" : `${secs}s`}</span>
          <span class="cut-tag cut-${rowLabel.kind}">${escapeHtml(rowLabel.text)}</span>
        </button>`;
      })
      .join("");
  }
  renderCutDetail();
  renderCutDeliverUi();
  renderCutRequestNote();
}

/** 僅更新目前選取那則的搬移按鈕文字與狀態標籤，不重畫影片播放器（避免中斷播放）。 */
function renderCutDeliverUi() {
  const rec = cutDay.state[cutSelected];
  if (!rec) return;
  const review = cutDay.reviews[cutSelected];
  const right = review?.verdict === "對";
  const deliver = cutDeliverFor(cutSelected, rec);
  const label = cutLabel(rec, review, deliver);
  const headTag = el("cutHeadTag");
  if (headTag) {
    headTag.className = `cut-tag cut-${label.kind}`;
    headTag.textContent = label.text;
    headTag.title = deliver.text || "";
  }
  const btn = el("cutRightBtn");
  if (btn) {
    btn.textContent = cutRightButtonText(right, deliver);
    btn.classList.toggle("deliver-moving", right && (deliver.kind === "queued" || deliver.kind === "copying" || deliver.kind === "retrying"));
    btn.classList.toggle("deliver-err", right && deliver.alert);
    btn.title = deliver.text || (right ? "撤回「已確認」" : "這則剪得對（記進正確率）");
  }
  const kv = el("cutDeliverKv");
  if (kv) {
    kv.classList.toggle("hidden", !deliver.text);
    const val = el("cutDeliverVal");
    if (val) val.textContent = deliver.text || "";
  }
}

function renderCutDetail() {
  const box = el("cutDetail");
  const rec = cutDay.state[cutSelected];
  const review = cutDay.reviews[cutSelected];
  const sig = rec ? JSON.stringify([cutSelected, rec, review || null]) : "";
  if (sig === cutShownSig) return;
  cutShownSig = sig;
  if (!rec) {
    box.innerHTML = `<div class="empty-state">左邊點一則來看成品。</div>`;
    return;
  }
  const label = cutLabel(rec, review);
  const secs = cutSeconds(rec);
  const kv = (k, v) => (v ? `<div class="cut-kv"><small>${k}</small><span>${escapeHtml(String(v))}</span></div>` : "");
  const notes = [rec.reason, ...(rec.notes || [])].filter(Boolean);
  const video = rec.output
    ? `<video id="cutVideo" class="cut-video" controls preload="metadata" src="${escapeHtml(convertFileSrc(rec.output, "cutvideo"))}"></video>`
    : `<div class="cut-novideo">${rec.hold ? "前一天寫過又抓新：只給草稿，用下方 ch04 預覽看，準的話按「對」就出片"
        : rec.status === "已剪輯" ? "找不到成品路徑" : "還沒有成品"}</div>`;
  const right = review?.verdict === "對";
  // 時間軸跟著「這則目前的成品」：換一則或成品換新（重剪成功）才重來，20 秒重讀不打斷拖到一半的起訖。
  const editKey = `${cutSelected}|${rec.start}|${rec.end}`;
  if (editKey !== cutEditKey) {
    clearTimeout(cutWidenMediaTimer);
    cutWidenMediaTimer = null;
    cutEditKey = editKey;
    cutEdit = cutEditForRecord(rec);
    cutPlayer = rec.output ? "product" : "preview";
    cutPv = null;
    cutThumbs = null;
    cutShownFrame = null;
    if (cutEdit) cutLoadMedia();
  }
  // 剪輯軟體的樣子（0.4.1 回饋：要像達芬奇／剪映乾淨）：深色區塊＝監看畫面＋走帶列＋時間軸。
  const editor = cutEdit
    ? `<div class="cut-editor">
        <div class="cut-monitor">
          <video id="cutVideo" class="cut-video" preload="metadata"></video>
          <span class="cut-monitor-src" id="cutMonitorSrc"></span>
        </div>
        <div class="cut-transport">
          <div class="cut-seg">
            <button id="cutShowProductBtn">成品</button>
            <button id="cutShowPreviewBtn">ch04</button>
          </div>
          <button id="cutPlayBtn" class="cut-play" title="播放／暫停（空白鍵）">▶</button>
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
        <div class="cut-hint">↑↓ 跳切點　← → 一格　Shift＋← → 一秒　I／O 設起訖　空白 播放　滾輪 左右移　Ctrl＋滾輪 縮放／擴大範圍</div>
      </div>`
    : "";
  box.innerHTML = `
    <div class="cut-head">
      <h3>${escapeHtml(cutSelected)}</h3>
      <span id="cutHeadTag" class="cut-tag cut-${label.kind}">${escapeHtml(label.text)}</span>
    </div>
    ${cutEdit ? editor : video}
    <div class="cut-actions">
      <button id="cutRightBtn" class="${right ? "" : "primary"}" ${rec.status === "已剪輯" ? "" : "disabled"}
        title="${right ? "撤回「已確認」" : "這則剪得對（記進正確率）"}">${escapeHtml(cutRightButtonText(right, cutDeliverFor(cutSelected, rec)))}</button>
      ${cutEdit ? `<button id="cutRecutBtn" title="用時間軸上的起訖重新輸出影片（舊成品搬到 舊版\\）">▶ 重新輸出影片</button>
      <button id="cutUndoBtn" title="起訖回到目前成品的位置">↺ 還原起訖</button>
      <button id="cutWidenBtn" title="時間軸前後各多 30 秒（起點錯很多時用）">↔ 擴大範圍</button>
      <input id="cutGotoTime" class="cut-goto" size="8" placeholder="13:22:16" title="起點直接移到這個時間（文稿上的播出時間）">
      <button id="cutGotoBtn" title="起點移到左邊輸入的時間，長度不變">移到</button>` : ""}
      <button id="cutRevealBtn" ${rec.output ? "" : "disabled"}>📂 開啟成品資料夾</button>
      <span id="cutActionNote" class="muted"></span>
    </div>
    <div id="cutStepper" class="cut-stepper-card hidden"></div>
    <div id="cutRequestNote" class="cut-request-note hidden"></div>
    <div class="cut-info">
      ${kv("節次", rec.show)}
      ${kv("樣式", rec.style)}
      ${kv("寫入", rec.written)}
      ${kv("起訖", rec.start_clock ? `${rec.start_clock} – ${rec.end_clock}` : "")}
      ${kv("長度", secs === null ? "" : `${secs} 秒`)}
      ${kv("2B 帶子", rec.tape_file)}
      ${kv("片尾檢查", rec.check)}
      ${kv("人工確認", review ? `${review.verdict}（${review.by || "?"} ${String(review.at || "").slice(11, 16)}）` : "")}
      <div id="cutDeliverKv" class="cut-kv hidden"><small>上傳搬移</small><span id="cutDeliverVal"></span></div>
      ${kv("成品", rec.output)}
    </div>
    ${notes.length ? `<ul class="cut-notes">${notes.map((n) => `<li>${escapeHtml(n)}</li>`).join("")}</ul>` : ""}`;
  el("cutRightBtn").addEventListener("click", () => cutSaveVerdict(cutSelected, right ? "" : "對"));
  el("cutRevealBtn").addEventListener("click", () => cutReveal(rec.output));
  if (cutEdit) cutWireTimeline(rec);
  renderCutDeliverUi();
  renderCutRequestNote();
}

// --- 時間軸（§4.4）：判斷都在 logic.js（cutEditFor／cutSetEdge／cutKey…），這裡只畫和接事件 ----

/** 這則的起訖（格號）、播放頭、選中端點；只放記憶體，重開 App 回到成品位置（沒送出的修改不保留，刻意）。 */
let cutEdit = null;
let cutEditKey = "";
/** 播放器現在放的：成品 "product"／ch04 預覽 "preview"。 */
let cutPlayer = "product";
/** ch04 預覽片段：{token, loading, error, url, map, ready}。map 見 logic.js cutPreviewMap。 */
let cutPv = null;
/** 縮圖：{token, loading, error, items:[{url, f}]}。 */
let cutThumbs = null;
/** 每次要預覽／縮圖都換新號；回來的號碼不對（已經換別則）就丟掉。 */
let cutMediaSeq = 0;
/** requestVideoFrameCallback 讀到畫面上實際那一格：{want, got}（§4.4.1 第 6 點）。 */
let cutShownFrame = null;
let cutThumbsDrawn = -1;
let cutDrag = null;
let cutWidenMediaTimer = null;

function scheduleCutWidenMedia() {
  clearTimeout(cutWidenMediaTimer);
  cutWidenMediaTimer = setTimeout(() => {
    cutWidenMediaTimer = null;
    if (cutEdit) cutLoadMedia();
  }, 400);
}

function cutLoadMedia() {
  clearTimeout(cutWidenMediaTimer);
  cutWidenMediaTimer = null;
  const edit = cutEdit;
  const day = cutDayKey(el("cutDate").value);
  const token = ++cutMediaSeq;
  const from = cutTimeOf(edit, edit.view.a);
  const to = cutTimeOf(edit, edit.view.b + 1);
  cutPv = { token, loading: true, asked: Date.now(), seconds: Math.round(to - from) };
  cutThumbs = { token, loading: true };
  // 檔名由後端用日期＋起訖決定：看過的那則再回來直接用做好的（12/09）
  invoke("cut_thumbs", { day, from, to, count: 24 })
    .then((r) => {
      if (cutThumbs?.token !== token) return;
      const items = (r.items || []).map((it) => ({
        url: convertFileSrc(`${r.dir}\\${it.file}`, "cutvideo"),
        f: Math.round((it.t - edit.origin) / CUT_FRAME),
      }));
      cutThumbs = { token, items };
      renderCutTimeline();
    })
    .catch((err) => {
      if (cutThumbs?.token !== token) return;
      cutThumbs = { token, error: String(err) };
      logDecision(`[剪輯] 縮圖失敗：${cutSelected}　${err}`);
      renderCutTimeline();
    });
  invoke("cut_preview", { day, from, to })
    .then((r) => {
      if (cutPv?.token !== token || !cutEdit) return;
      const map = cutPreviewMap(cutEdit, r);
      cutPv = {
        token,
        url: convertFileSrc(r.out, "cutvideo"),
        map,
        ready: false,
        // 鏡頭切點（片段格號 → 時間軸格號），↑↓ 跳、時間軸上畫小刻度；片段先播，切點和波形隨後補上（cut_marks）
        shots: [],
        wave: "",
        source: r.source || "",
      };
      if (cutPlayer === "preview") cutUsePreview();
      renderCutTimeline();
      const slug = cutSelected;
      invoke("cut_marks", { clip: r.out })
        .then((m) => {
          if (cutPv?.token !== token) return;
          cutPv.shots = (m.cuts || []).map((c) => c + map.offset);
          cutPv.wave = m.wave ? convertFileSrc(m.wave, "cutvideo") : "";
          renderCutTimeline();
        })
        .catch((err) => logDecision(`[剪輯] 鏡頭切點／波形沒做出來：${slug}　${err}`));
    })
    .catch((err) => {
      if (cutPv?.token !== token) return;
      cutPv = { token, error: String(err) };
      logDecision(`[剪輯] ch04 預覽失敗：${cutSelected}　${err}`);
      renderCutTimeline();
    });
}

function cutWireTimeline(rec) {
  const video = el("cutVideo");
  cutPlayer = rec.output && !cutEdit?.rough ? "product" : "preview";     // 沒成品（不出片）只能看 ch04
  if (rec.output) video.src = `${convertFileSrc(rec.output, "cutvideo")}?v=${encodeURIComponent(rec.finished || "")}`;
  // 播成品時播放頭跟著走：成品第 i 格＝時間軸第 baseIn + i 格。
  video.addEventListener("timeupdate", () => {
    if (cutPlayer !== "product" || !cutEdit || cutDrag) return;
    cutEdit = cutSetHead(cutEdit, cutEdit.baseIn + Math.floor(video.currentTime / CUT_FRAME));
    renderCutTimeline();
  });
  video.addEventListener("play", () => {
    el("cutPlayBtn").textContent = "❚❚";
    cutFollowPlayback(video);
  });
  video.addEventListener("pause", () => {
    el("cutPlayBtn").textContent = "▶";
  });
  const toggle = () => (video.paused ? cutPlay(video) : video.pause());
  video.addEventListener("click", toggle);
  el("cutPlayBtn").addEventListener("click", toggle);
  el("cutShowProductBtn").addEventListener("click", () => cutUseProduct(rec));
  el("cutShowPreviewBtn").addEventListener("click", () => cutUsePreview());
  el("cutRecutBtn").addEventListener("click", () => cutSubmitRecut());
  el("cutUndoBtn").addEventListener("click", () => {
    cutEdit = { ...cutEdit, inF: cutEdit.baseIn, outF: cutEdit.baseOut, sel: "" };
    renderCutTimeline();
  });
  el("cutWidenBtn").addEventListener("click", () => {
    if (!cutCanWiden(cutEdit)) return;
    cutEdit = cutWiden(cutEdit);
    cutThumbsDrawn = -1;
    cutLoadMedia();
    renderCutTimeline();
  });
  const gotoTime = () => {
    const t = cutParseClock(el("cutGotoTime").value);
    if (t === null) {
      el("cutActionNote").textContent = "⚠ 時間格式看不懂，請輸入 13:22:16";
      return;
    }
    el("cutActionNote").textContent = "";
    cutEdit = cutEditMoveTo(cutEdit, t);
    cutPlayer = "preview";
    cutPv = null;
    cutThumbs = null;
    cutShownFrame = null;
    cutThumbsDrawn = -1;
    cutLoadMedia();
    renderCutTimeline();
  };
  el("cutGotoBtn").addEventListener("click", gotoTime);
  el("cutGotoTime").addEventListener("keydown", (e) => {
    if (e.key === "Enter") gotoTime();
  });
  const tl = el("cutTl");
  // 在軌道上、靠近片段兩端 8 px 內＝抓端點（游標變左右箭頭）；尺規或其他地方＝移播放頭。
  const grabAt = (e, rect) => {
    const x = e.clientX - rect.left;
    const onTrack = e.clientY - rect.top > el("cutTlRuler").offsetHeight;
    const dIn = Math.abs(x - cutPos(cutEdit.inF, cutEdit.zoom) * rect.width);
    const dOut = Math.abs(x - cutPos(cutEdit.outF + 1, cutEdit.zoom) * rect.width);
    if (!onTrack || Math.min(dIn, dOut) > 8) return "head";
    return dIn <= dOut ? "in" : "out";
  };
  tl.addEventListener("pointerdown", (e) => {
    if (!cutEdit || e.button !== 0) return;
    const rect = tl.getBoundingClientRect();
    const kind = grabAt(e, rect);
    cutDrag = { kind, rect };
    cutEdit = { ...cutEdit, sel: kind === "head" ? "" : kind };
    tl.setPointerCapture(e.pointerId);
    tl.focus();
    tl.classList.add("dragging");
    cutDragTo(e.clientX - rect.left);
  });
  tl.addEventListener("pointermove", (e) => {
    if (cutDrag) {
      cutDragTo(e.clientX - cutDrag.rect.left);
      return;
    }
    if (cutEdit) tl.classList.toggle("over-edge", grabAt(e, tl.getBoundingClientRect()) !== "head");
  });
  const end = () => {
    cutDrag = null;
    tl.classList.remove("dragging");
    renderCutTimeline();
  };
  tl.addEventListener("pointerup", end);
  tl.addEventListener("pointercancel", end);
  // 滾輪左右移、Ctrl＋滾輪以滑鼠所在那一格為中心縮放；縮到範圍邊界再往下滾自動擴大範圍（防抖重抓預覽）。
  tl.addEventListener(
    "wheel",
    (e) => {
      if (!cutEdit) return;
      e.preventDefault();
      const rect = tl.getBoundingClientRect();
      const n = cutEdit.zoom.b - cutEdit.zoom.a + 1;
      if (e.ctrlKey) {
        const anchor = cutFrameAt(e.clientX - rect.left, rect.width, cutEdit.zoom);
        const res = cutWheelZoom(cutEdit, e.deltaY, anchor);
        cutEdit = res.edit;
        if (res.widened) {
          cutThumbsDrawn = -1;
          scheduleCutWidenMedia();
        }
      } else {
        const d = Math.abs(e.deltaX) > Math.abs(e.deltaY) ? e.deltaX : e.deltaY;
        cutEdit = cutPan(cutEdit, Math.sign(d) * Math.max(Math.round(n * 0.08), 1));
      }
      renderCutTimeline();
    },
    { passive: false },
  );
  renderCutTimeline();
}

function cutPlay(video) {
  video.play().catch((err) => {
    el("cutActionNote").textContent = `⚠ 播不了：${err}`;
  });
}

/** ↑↓ 可以跳的點：鏡頭切點（預覽做好才有）；起點、終點 cutJump 自己會加。 */
function cutJumpPoints() {
  return cutPv?.shots || [];
}

function cutDragTo(x) {
  const f = cutFrameAt(x, cutDrag.rect.width, cutEdit.zoom);
  if (cutDrag.kind === "in") {
    cutEdit = cutSetEdge(cutEdit, "in", f);
    cutEdit = cutSetHead(cutEdit, cutEdit.inF);
  } else if (cutDrag.kind === "out") {
    cutEdit = cutSetEdge(cutEdit, "out", f);
    cutEdit = cutSetHead(cutEdit, cutEdit.outF);
  } else {
    cutEdit = cutSetHead(cutEdit, f);
  }
  cutShowHead();
}

/** 播放頭移動後：換成 ch04 預覽並跳到那一格（預覽還沒好就只動時間軸，縮圖先頂著）。 */
function cutShowHead() {
  if (cutPlayer !== "preview") cutUsePreview();
  else cutSeekHead();
  renderCutTimeline();
}

function cutUseProduct(rec) {
  const video = el("cutVideo");
  if (!video || !rec.output) return;
  cutPlayer = "product";
  delete video.dataset.src;
  video.src = `${convertFileSrc(rec.output, "cutvideo")}?v=${encodeURIComponent(rec.finished || "")}`;
  renderCutTimeline();
}

function cutUsePreview() {
  cutPlayer = "preview";
  const video = el("cutVideo");
  if (!video || !cutPv?.url) {
    renderCutTimeline();
    return;
  }
  if (video.dataset.src === cutPv.url) {
    cutSeekHead();
    return;
  }
  const pv = cutPv;
  video.pause();
  video.dataset.src = pv.url;
  video.src = pv.url;
  video.addEventListener(
    "loadeddata",
    () => {
      if (cutPv !== pv) return;
      pv.ready = true;
      cutSeekHead();
    },
    { once: true },
  );
}

/** 跳到播放頭那一格的正中間，再用 requestVideoFrameCallback 確認畫面上真的是那一格（不是就再跳一次）。 */
function cutSeekHead(retry = 1) {
  const video = el("cutVideo");
  if (!video || cutPlayer !== "preview" || !cutPv?.ready) return;
  const t = cutSeekTime(cutPv.map, cutEdit.head);
  if (t === null) {
    cutShownFrame = { want: cutEdit.head, got: null };
    renderCutTimeline();
    return;
  }
  const want = cutEdit.head;
  if (Math.abs(video.currentTime - t) < CUT_FRAME / 4 && cutShownFrame?.got === want) return;
  video.currentTime = t;
  if (typeof video.requestVideoFrameCallback !== "function") return;
  video.requestVideoFrameCallback((_now, meta) => {
    if (cutPlayer !== "preview" || cutEdit?.head !== want) return;
    const got = cutFrameOfMedia(cutPv.map, meta.mediaTime);
    cutShownFrame = { want, got };
    if (got !== want && retry > 0) {
      cutSeekHead(retry - 1);
      return;
    }
    if (got !== want) logDecision(`[剪輯] 預覽畫面格號對不上：要第 ${want} 格，畫面是第 ${got} 格（${cutSelected}）`);
    renderCutTimeline();
  });
}

/**
 * 把 innerHTML 裡 data-left／data-width 的位置套上去。App 的 CSP 是 style-src 'self'，HTML 字串裡的
 * style="…" 會被整個擋掉（尺規、縮圖、波形全擠在最左邊，12/09 使用者截圖）；用 JS 設 element.style 不受影響。
 */
function placeByData(container) {
  for (const node of container.querySelectorAll("[data-left]")) {
    node.style.left = node.dataset.left;
    if (node.dataset.width) node.style.width = node.dataset.width;
  }
}

function renderCutTimeline() {
  const edit = cutEdit;
  if (!edit || !el("cutTl")) return;
  const win = edit.zoom;
  const pos = (f) => cutPos(f, win) * 100;
  const pct = (f) => `${pos(f).toFixed(4)}%`;
  const winSig = `${win.a}|${win.b}`;
  const width = el("cutTl").clientWidth || 450;

  // 尺規：大刻度有時間，中間小刻度
  const ruler = el("cutTlRuler");
  if (ruler.dataset.sig !== `${winSig}|${width}`) {
    ruler.dataset.sig = `${winSig}|${width}`;
    ruler.innerHTML = cutTicks(edit, width)
      .map(
        (t) =>
          `<span class="cut-tl-tick${t.major ? " major" : ""}" data-left="${(t.pos * 100).toFixed(3)}%">${escapeHtml(t.label)}</span>`,
      )
      .join("");
    placeByData(ruler);
  }

  // 縮圖膠捲：每張從自己那一格排到下一張，放大時跟著拉寬（簽名掛在 DOM 上，詳情重繪後自動補畫）
  const strip = el("cutTlStrip");
  const thumbSig = `${cutThumbs?.items ? cutThumbs.token : cutThumbs?.error ? "err" : "wait"}|${winSig}`;
  if (strip.dataset.sig !== thumbSig) {
    strip.dataset.sig = thumbSig;
    cutThumbsDrawn = thumbSig;
    if (cutThumbs?.items?.length) {
      const items = cutThumbs.items;
      strip.innerHTML = items
        .map((it, i) => {
          const next = i + 1 < items.length ? items[i + 1].f : edit.view.b + 1;
          return `<img alt="" src="${escapeHtml(it.url)}" data-left="${pct(it.f)}" data-width="${(pos(next) - pos(it.f)).toFixed(4)}%">`;
        })
        .join("");
      placeByData(strip);
    } else {
      strip.innerHTML = `<span class="cut-tl-wait">${cutThumbs?.error ? `縮圖失敗：${escapeHtml(cutThumbs.error)}` : "縮圖準備中…"}</span>`;
    }
  }

  // 聲音波形、鏡頭切點：預覽做好才有
  const wave = el("cutTlWave");
  const waveSig = `${cutPv?.wave || ""}|${winSig}`;
  if (wave.dataset.sig !== waveSig) {
    wave.dataset.sig = waveSig;
    wave.innerHTML = cutPv?.wave
      ? `<img alt="" src="${escapeHtml(cutPv.wave)}" data-left="${pct(cutPv.map.offset)}" data-width="${(pos(cutPv.map.offset + cutPv.map.frames) - pos(cutPv.map.offset)).toFixed(4)}%">`
      : "";
    placeByData(wave);
    el("cutTlShots").innerHTML = (cutPv?.shots || [])
      .filter((f) => f >= win.a && f <= win.b)
      .map((f) => `<span data-left="${pct(f)}"></span>`)
      .join("");
    placeByData(el("cutTlShots"));
  }

  // 片段方塊（起點到終點）、外面變暗、播放頭
  const left = pct(edit.inF);
  const clipW = `${(pos(edit.outF + 1) - pos(edit.inF)).toFixed(4)}%`;
  const clip = el("cutTlClip");
  Object.assign(clip.style, { left, width: clipW });
  clip.classList.toggle("sel-in", edit.sel === "in");
  clip.classList.toggle("sel-out", edit.sel === "out");
  el("cutTlDimL").style.width = left;
  el("cutTlDimR").style.left = pct(edit.outF + 1);
  el("cutTlHead").style.left = pct(edit.head);
  el("cutTlHead").classList.toggle("hidden", edit.head < win.a || edit.head > win.b);

  const edited = cutEdited(edit);
  const frames = edit.outF - edit.inF + 1;
  const inT = cutTimeOf(edit, edit.inF);
  el("cutTlLabel").textContent = `${cutSelected}　${(frames * CUT_FRAME).toFixed(2)}s`;
  el("cutTc").textContent = cutTimecode(cutTimeOf(edit, edit.head));
  el("cutIo").classList.toggle("cut-edited", edited);
  el("cutIo").innerHTML = `
    <span><small>IN</small>${cutTimecode(inT)}</span>
    <span><small>OUT</small>${cutTimecode(cutTimeOf(edit, edit.outF))}</span>
    <span><small>DUR</small>${(frames * CUT_FRAME).toFixed(2)}s · ${frames}f</span>
    ${edited ? `<span class="cut-io-flag">已改，按「重新輸出影片」才生效</span>` : ""}`;
  el("cutMonitorSrc").textContent = cutPlayer === "preview" ? "ch04 預覽" : "成品";

  const req = cutRequestState(cutSelected, cutDay.pending, cutDay.results, Date.now());
  const busy = req.kind === "waiting" || req.kind === "stale";
  const mismatch = cutShownFrame && cutShownFrame.got !== null && cutShownFrame.got !== cutShownFrame.want;
  const recut = el("cutRecutBtn");
  recut.disabled = !edited || busy || mismatch;
  recut.classList.toggle("primary", edited && !busy && !mismatch);
  recut.title = busy ? "上一個重剪需求還在處理" : mismatch ? "預覽畫面的格號跟時間軸對不上，不能送出" : "用時間軸上的起訖重新輸出影片（舊成品搬到 舊版\\）";
  el("cutUndoBtn").disabled = !edited;
  const canWiden = cutCanWiden(edit);
  el("cutWidenBtn").disabled = !canWiden;
  el("cutWidenBtn").title = canWiden ? "時間軸前後各多 30 秒（起點錯很多時用）" : "已達預覽最大範圍上限（20 分鐘）";
  el("cutShowProductBtn").classList.toggle("active", cutPlayer === "product");
  el("cutShowPreviewBtn").classList.toggle("active", cutPlayer === "preview");

  let note = "";
  if (cutPlayer === "preview") {
    if (cutPv?.loading) note = `ch04 預覽準備中（${cutPv.seconds} 秒的範圍，約 ${Math.max(3, Math.round(cutPv.seconds / 10))} 秒）…`;
    else if (cutPv?.error) note = `⚠ ch04 預覽失敗：${cutPv.error}`;
    else if (cutShownFrame?.got === null) note = "播放頭在預覽範圍外";
    else if (mismatch) note = `⚠ 畫面是第 ${cutShownFrame.got} 格，時間軸是第 ${cutShownFrame.want} 格：不能送出`;
    else if (cutShownFrame) note = "畫面格號已確認 ✓";
  }
  el("cutFrameNote").textContent = note;
}

/** 重剪進度那一行（出片中／等錄影／剪輯程式沒在跑／結果）與上方四階段步驟進度卡。每次重讀都更新，不重畫整個右邊。 */
function renderCutRequestNote() {
  const node = el("cutRequestNote");
  const st = cutRequestState(cutSelected, cutDay.pending, cutDay.results, Date.now());
  if (node) {
    node.className = `cut-request-note cut-req-${st.kind}${st.kind === "none" ? " hidden" : ""}`;
    node.textContent = st.text;
  }
  const stepper = el("cutStepper");
  if (stepper) {
    const rec = cutDay.state[cutSelected];
    const review = cutDay.reviews[cutSelected];
    const showStepper = st.kind !== "none" || rec?.status === "等待中";
    if (!showStepper) {
      stepper.className = "cut-stepper-card hidden";
      stepper.innerHTML = "";
    } else {
      const p = cutProgressState(rec, review, st);
      stepper.className = `cut-stepper-card kind-${p.kind}`;
      const glyph = (state, i) =>
        state === "done" ? "✓" : state === "active" ? `<span class="cut-step-glyph">↻</span>` : state === "warn" || state === "error" ? "!" : String(i + 1);
      stepper.innerHTML = `
        <div class="cut-stepper-top">
          <div class="cut-stepper-steps">
            ${p.steps
              .map(
                (s, i) =>
                  `<div class="cut-step-node step-${s.state}"><span class="cut-step-dot">${glyph(s.state, i)}</span><span class="cut-step-label">${escapeHtml(s.label)}</span></div>`,
              )
              .join("")}
          </div>
          <span class="cut-stepper-pct">${escapeHtml(p.badge)}</span>
        </div>
        <div class="cut-step-track"><div class="cut-step-fill${p.animated ? " animated" : ""}" id="cutStepFill"></div></div>
        <div class="cut-stepper-foot">
          <span class="cut-stepper-caption">${escapeHtml(p.caption)}</span>
          <span class="cut-stepper-sub">${escapeHtml(p.sub)}</span>
        </div>`;
      const fill = el("cutStepFill");
      if (fill) fill.style.width = `${p.percent}%`;
    }
  }
  if (cutEdit) renderCutTimeline();
}

async function cutSubmitRecut() {
  if (!cutEdit || !cutEdited(cutEdit)) return;
  const slug = cutSelected;
  const day = cutDayKey(el("cutDate").value);
  const req = cutRequestOf(cutEdit);
  const rec = cutDay.state[slug];
  const range = `${cutClockText(req.start)}–${cutClockText(req.end)}（${req.frames} 格）`;
  try {
    await invoke("cut_request", { day, slug, start: req.start, frames: req.frames });
    await invoke("cut_save_review", { day, slug, verdict: "重剪" });
    logDecision(`[剪輯] 送出重剪：${slug}　${rec?.start_clock || "?"}–${rec?.end_clock || "?"} → ${range}`);
  } catch (err) {
    el("cutActionNote").textContent = `⚠ 送不出去：${err}`;
    logDecision(`[剪輯] 送出重剪失敗：${slug}　${range}　${err}`);
    return;
  }
  el("cutActionNote").textContent = "";
  await loadCutDay();
}

/** 時間軸改了還沒送出就要離開這則：先問。 */
function cutLeaveOk() {
  if (!cutEdit || !cutEdited(cutEdit)) return true;
  return window.confirm(`「${cutSelected}」的起訖改了還沒按「重新輸出影片」，要放棄修改嗎？`);
}

// ← → I O 空白 Esc（§4.4）。游標在輸入框或設定視窗裡時不搶。
document.addEventListener("keydown", (e) => {
  if (viewMode !== "cut" || !cutEdit || e.ctrlKey || e.altKey || e.metaKey) return;
  if (modalShown()) return;
  const a = document.activeElement;
  if (a && (a.isContentEditable || ["INPUT", "TEXTAREA", "SELECT"].includes(a.tagName))) return;
  const r = cutKey(cutEdit, e.key, e.shiftKey, cutJumpPoints());
  if (r.action === null) return;
  e.preventDefault();
  if (r.action === "play") {
    const video = el("cutVideo");
    if (video) {
      if (video.paused) cutPlay(video);
      else video.pause();
    }
    return;
  }
  const moved = r.edit.head !== cutEdit.head;
  cutEdit = r.edit;
  if (moved) cutShowHead();
  else renderCutTimeline();
});

/** 預覽播放：播放頭跟著畫面上那一格走（requestVideoFrameCallback 每格回報一次）。 */
function cutFollowPlayback(video) {
  if (cutPlayer !== "preview" || typeof video.requestVideoFrameCallback !== "function") return;
  const step = (_now, meta) => {
    if (cutPlayer !== "preview" || video.paused || !cutEdit || !cutPv?.map) return;
    cutEdit = cutSetHead(cutEdit, cutFrameOfMedia(cutPv.map, meta.mediaTime));
    cutShownFrame = { want: cutEdit.head, got: cutEdit.head };
    renderCutTimeline();
    video.requestVideoFrameCallback(step);
  };
  video.requestVideoFrameCallback(step);
}

async function cutSaveVerdict(slug, verdict) {
  const day = cutDayKey(el("cutDate").value);
  try {
    await invoke("cut_save_review", { day, slug, verdict });
    logDecision(`[剪輯] ${verdict ? `人工確認「${verdict}」` : "撤回人工確認"}：${slug}（${day}）`);
  } catch (err) {
    el("cutActionNote").textContent = `⚠ 存不進去：${err}`;
    logDecision(`[剪輯] 人工確認存檔失敗：${slug}（${day}）${err}`);
    return;
  }
  await loadCutDay();
}

async function cutReveal(path) {
  try {
    await invoke("cut_reveal", { path: path || cutDay.root || "" });
  } catch (err) {
    const note = el("cutActionNote");
    if (note) note.textContent = `⚠ ${err}`;
    else cutMsg(`⚠ ${err}`, "error");
  }
}

el("cutList").addEventListener("click", (e) => {
  const row = e.target.closest(".cut-row");
  if (!row || row.dataset.slug === cutSelected || !cutLeaveOk()) return;
  cutSelected = row.dataset.slug;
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
  cutSelected = "";
  cutResultsSeen = null;
  cutEdit = null;
  cutEditKey = "";
  cutMediaSeq += 1;
  cutPv = null;
  cutThumbs = null;
  loadCutDay();
});
el("cutReloadBtn").addEventListener("click", loadCutDay);
el("cutOpenRootBtn").addEventListener("click", () => cutReveal(""));
