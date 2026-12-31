// ==UserScript==
// @name         協作工具守門員
// @namespace    news-script-tool
// @version      2.1.7
// @description  擋住協作工具的毛病：新分頁讀不完要手動重整、改動卡在本機沒上傳、重複行螢光閃爍、捲動被拉回去；並提供視覺化房間抽屜與兩步驟搬家功能。
// @match        https://*.chatgpt.site/*
// @match        http://*.chatgpt.site/*
// @run-at       document-start
// @grant        none
// @updateURL    https://raw.githubusercontent.com/JohnnyShihHg/news-script-tool/main/tools/collab-guard/collab-guard.user.js
// @downloadURL  https://raw.githubusercontent.com/JohnnyShihHg/news-script-tool/main/tools/collab-guard/collab-guard.user.js
// ==/UserScript==

// 自動更新：竄改猴會定期抓上面那個網址比對 @version，比較新才提示／安裝。
// 所以**改完程式一定要把 @version 往上加**，否則大家手上永遠是舊的 —— 竄改猴只看
// 版本號，不看檔案內容有沒有變。

// 為什麼需要這支：協作工具的同步只在它內部的 bootstrapFinalized 亮起時才排程上傳，
// 沒亮就把改動堆在記憶體裡而且不再重試 —— 那一頁變成只收不發，外觀完全正常，別台
// 電腦怎麼重新整理都看不到。它另有一條不看那道閘門的「離開前補送」掛在 window 的
// pagehide 上，所以我們定期補送一個 pagehide 就能把內容推上去。
//
// 這支腳本完全不碰文件內容：不輸入、不刪除、不格式化。它只做三件事 —— 戳同步、
// 限流一個會閃的渲染函式、把被程式拉走的捲動位置拉回來。
(function () {
  "use strict";

  // 2.0.0：背景通知舊房用的隱藏 iframe 跑乾淨的原頁面，不載入守門員介面與自動跳轉。
  if (window.self !== window.top && window.name === "collabGuardNotifyFrame") return;

  // 2.0.2：在 document-start 掛上極輕量的 beforeunload 閘門。
  // 小幫手原頁面無條件在 beforeunload 呼叫 event.preventDefault()，平常使用者手動關分頁或重整
  // 時保留原保護；只有守門員自己執行 safeReload() 或 goToRoom() 切換房間時才暫時放行，
  // 避免無人看守的 App 協作視窗被「要重新載入網站嗎？」原生彈窗卡死、導致自動刷新逾時停止。
  let allowProgrammaticUnload = false;
  let allowProgrammaticUnloadUntil = 0;
  function isProgrammaticUnloadAllowed() {
    return allowProgrammaticUnload || Date.now() < allowProgrammaticUnloadUntil;
  }
  function allowNextUnload(ms = 5000) {
    const duration = Number(ms) > 0 ? Number(ms) : 5000;
    allowProgrammaticUnloadUntil = Math.max(allowProgrammaticUnloadUntil, Date.now() + duration);
    try {
      window.onbeforeunload = null;
    } catch (e) {
      /* 忽略部分環境對 onbeforeunload 的限制 */
    }
  }
  window.__collabGuardAllowUnload = allowNextUnload;
  const originalAddEventListener = window.addEventListener;
  const originalRemoveEventListener = window.removeEventListener;
  const beforeUnloadWrappers = new WeakMap();
  window.addEventListener = function (type, listener, options) {
    if (
      type === "beforeunload" &&
      (typeof listener === "function" || (listener && typeof listener.handleEvent === "function"))
    ) {
      let wrapped = beforeUnloadWrappers.get(listener);
      if (!wrapped) {
        wrapped = function (event) {
          if (isProgrammaticUnloadAllowed()) return undefined;
          if (typeof listener === "function") return listener.call(this, event);
          return listener.handleEvent(event);
        };
        beforeUnloadWrappers.set(listener, wrapped);
      }
      return originalAddEventListener.call(this, type, wrapped, options);
    }
    return originalAddEventListener.apply(this, arguments);
  };
  window.removeEventListener = function (type, listener, options) {
    if (type === "beforeunload" && listener && beforeUnloadWrappers.has(listener)) {
      return originalRemoveEventListener.call(this, type, beforeUnloadWrappers.get(listener), options);
    }
    return originalRemoveEventListener.apply(this, arguments);
  };
  function withProgrammaticUnload(fn) {
    allowProgrammaticUnload = true;
    try {
      window.onbeforeunload = null;
    } catch (e) {
      /* 忽略部分環境對 onbeforeunload 的限制 */
    }
    try {
      return fn();
    } finally {
      setTimeout(() => {
        allowProgrammaticUnload = false;
      }, 5000);
    }
  }
  function safeReload() {
    return withProgrammaticUnload(() => location.reload());
  }

  const CONFIG = {
    pushEverySeconds: 10,      // 多久補送一次
    highlightMinGapMs: 800,    // 重複行螢光最快多久重畫一次（被跳過的到時間一定補畫）
    highlightTypingDeferMs: 900, // 正在連續打字時，螢光重畫延後到停手一下再跑（2.1.0，中文組字中絕不插隊）
    highlightTypingMaxDeferMs: 4000, // 連續不停打字最久仍不超過幾毫秒補畫一次
    scrollUiMinGapMs: 120,     // 捲動時大綱高亮／行動作列最多每幾毫秒算一次（1.9.1，首幀立即、停捲一定補齊）
    typingOutlineDeferMs: 1000, // 打字／組字中暫緩 renderOutline 重建整份大綱，停手後補算一次（2.1.0）
    typingLineBtnDeferMs: 350, // 打字／組字中暫緩 updateLineCopyButton（滑鼠點擊仍立即顯示，2.1.0）
    typingSnapshotDeferMs: 2500, // 打字／組字中把 15 秒整份快照壓縮往後錯開，不影響 180ms 即時同步（2.1.0）
    typingSearchDeferMs: 600,  // 開著站內搜尋列時，打字中暫緩 updateSearchMatches 全文重掃（2.1.0）
    disableSpellcheck: true,   // 關掉編輯區的拼字檢查紅色波浪線
    scrollGuardMs: 1200,       // 使用者停止捲動後多久內的程式捲動視為「被拉走」
    scrollGuardMinJumpPx: 80,  // 跳超過這個距離才攔
    guardOutlineScroll: true,  // 鎖住左側「文件分頁」#outlineList 捲動位置，防止大綱重建、焦點拉動或自動重整造成往上跳動（2.1.7）
    outlineScrollGuardMinJumpPx: 40, // 左欄非使用者操作跳動超過此距離才攔截／還原（2.1.7）
    coldStartReloadSeconds: 20, // 新開分頁超過這麼久還在「正在載入共同文章」就自動重整一次。0 = 關閉
    // 卡在「待同步」（改動沒推上去）超過這麼久、而且 10 秒沒人操作，就自動重整一次。0 = 關閉。
    // 1.5.0 起預設開 60 秒：11/20 App 寫進去的稿別人看不到，要手動重整 App 的協作視窗才推上去。
    // 重整後的上傳路徑沒有補送的 48,000 字上限。只看「待同步」：載入中、連線中、離線重整也沒用。
    autoReloadAfterStuckSeconds: 60,
    reloadCooldownMinutes: 5,  // 兩次自動重載至少間隔這麼久，避免伺服器掛掉時無限重載
    staleSeconds: 90,          // 收到別人的更新、畫面卻一直沒變超過這麼久，就當作「接收停擺」
    staleMinUpdates: 3,        // 而且這段時間至少收到這麼多筆（避免一兩筆不顯示的小更新誤判）
    backfillCooldownMinutes: 2, // 收不到別人的內容時「背景補讀」整份，兩次至少間隔這麼久
    backfillMaxPerHour: 10,    // 背景補讀一小時最多幾次（一次約 10 MB，別拖垮協作工具）
    coldBackfill: true,        // 開頁讀完本機快取後，主動補讀整份一次（1.4.0）
    backfillWhenHidden: false, // 縮小／背景時也補讀。Chrome 背景分頁不補；App 的協作視窗設 true
    backfillTimeoutSeconds: 60, // 補讀請求超過這麼久沒回來就當失敗（1.4.1）
    coldRetrySeconds: 30,      // 開頁補讀失敗或逾時後多久再試
    returnBackfillHiddenSeconds: 60, // 背景分頁切回前景：離開超過這麼久主動補讀一次（1.9.0，0 = 關閉）
    networkRecoveryBackfillSeconds: 30, // 同步輪詢中斷或錯誤恢復後，自動補讀整份一次（2.1.5，0 = 關閉）
    offlineReloadAfterSeconds: 90, // 卡在「連線中／離線」超過這麼久且探測伺服器已可連，自動重整一次（2.1.5，0 = 關閉）
    staleReload: true,         // 補讀後還是收不到：你 30 秒沒打字、沒有待上傳就自動重整
    staleReloadCooldownMinutes: 10, // 這種重整兩次至少間隔這麼久
    debugScroll: false,        // 開了會在 console 印出每一次程式捲動的來源堆疊

    showHud: false,            // 右下角那個狀態小框
    showAlertFrame: false,     // 卡住時整頁紅框。預設不顯示（使用者 11/11 決定）；偵測和自動重整照常
    compactLineButtons: true,  // 行動作按鈕縮小，比較容易塞進左邊空白不蓋到文字
    keepLineButtonsOffText: true, // 行動作列蓋到文字時往左挪開
    fixOutlineCollapse: true,  // 修他「文件分頁」漢堡收合後寬度沒縮的 bug
    fixToolbarLayout: true,    // 修工具列在 Chrome 縮放／大字級下「一般 (F1)」折行、文字大小輸入框爆框、「儲存」與「房間」重疊及搜尋列擠壓（2.1.1／2.1.2）
    fixQuickPanelLayout: true, // 修右側快捷鍵區在大字級／縮放下文字撞快捷鍵標記、右下角自動載入／匯入記事本／在線人數右緣被裁切與捲動遮蓋（2.1.2）
    enableRoomTools: true,     // 上方工具列放「☰ 房間」按鈕打開隱藏側欄，並提供兩步驟搬家與跟隨跳轉（2.0.0）
    roomMoveCountdownSeconds: 5, // 偵測到房間搬家通知時，Chrome 端倒數幾秒後自動跳轉（期間可按「先留在舊房查看」）
    autoFollowRoomMove: false, // App 協作視窗設 true：無人看守時偵測到搬家通知直接跟隨跳轉（沒在寫入、沒待同步才跳）
  };
  // 測試頁用：在載入腳本前設定 window.__collabGuardTestConfig 就能把秒數調短。
  if (window.__collabGuardTestConfig) Object.assign(CONFIG, window.__collabGuardTestConfig);
  const ALLOW_UNTRUSTED_KEYS_FOR_TEST = Boolean(window.__collabGuardTestConfig?.allowUntrustedKeyboard);
  const ALERT_TYPING_ACTIVE_MS = 3_000; // 紅框只認「當下正在該頁面鍵盤輸入」（3 秒內有實際編輯按鍵或中文組字中）
  // App 的協作視窗在載入腳本前設定（1.4.0）。
  if (window.__collabGuardConfig) Object.assign(CONFIG, window.__collabGuardConfig);

  // 給 App 看的狀態（1.4.0）：開頁補讀完成之前，App 不比對、不寫入。
  // 1.6.0：syncedAt＝最後一次看到頁面寫「已同步」（而且沒有收不到別人內容）的時間，
  // pushedAt＝最後一次推送成功的時間（毫秒）。App 用來判斷自己寫的稿有沒有真的推上伺服器：
  // 推上去之後才從文件消失的，是有人刪掉的，不再自動重寫（使用者 11/28 決定）。
  const DEFAULT_COLLAB_ROOM = "helper4-blank-room-20260724";
  const MOVED_TAG_RE = /\[MOVED:([^\]]+)\]/;
  const MIGRATE_DRAFT_KEY = "collabGuardMigrateDraft";
  const PENDING_NOTIFY_KEY = "collabGuardPendingNotify";
  const BOUNCE_NOTIFY_KEY = "collabGuardBounceNotify";
  const STAY_ROOM_KEY = "collabGuardStayRoom";
  const LAST_MIGRATION_KEY = "collabGuardLastMigration";
  const ROOM_MOVE_TRAIL_KEY = "collabGuardRoomMoveTrail";
  const ROOM_MOVE_HALT_KEY = "collabGuardRoomMoveHalt";
  const ROOM_MOVE_LOOP_WINDOW_MS = 5 * 60_000;
  const ROOM_MOVE_MAX_HOPS = 5;

  function normalizeRoomName(value) {
    return String(value || "")
      .trim()
      .replace(/\s+/g, "-")
      .replace(/[^\w\u4e00-\u9fa5-]/g, "");
  }

  function getCurrentRoom() {
    let fromUrl = "";
    try {
      fromUrl = new URLSearchParams(location.search).get("room") || "";
    } catch (e) {
      /* 測試頁或特殊網址取不到 search 參數時退回 localStorage */
    }
    let fromStorage = "";
    try {
      fromStorage = localStorage.getItem("collabWordRoom") || "";
    } catch (e) {
      /* 儲存被封鎖時退回預設房名 */
    }
    return normalizeRoomName(fromUrl || fromStorage) || DEFAULT_COLLAB_ROOM;
  }

  function buildRoomUrl(room) {
    const url = new URL(location.href);
    url.searchParams.set("room", room);
    return url.toString();
  }

  function suggestNextRoom(currentRoom) {
    const d = new Date();
    const ymd =
      `${d.getFullYear()}${String(d.getMonth() + 1).padStart(2, "0")}${String(d.getDate()).padStart(2, "0")}`;
    const base = `helper4-${ymd}`;
    if (currentRoom !== base) {
      const m = currentRoom.match(new RegExp(`^${base}-(\\d+)$`));
      if (m) return `${base}-${Number(m[1]) + 1}`;
      return base;
    }
    return `${base}-2`;
  }

  const currentRoom = getCurrentRoom();
  const publicState = { version: "2.1.7", room: currentRoom, allowUnload: allowNextUnload, coldBackfillDone: !CONFIG.coldBackfill, coldRequestedAt: 0, coldAttempts: 0, coldLastError: "", autoReload: null, syncedAt: 0, pushedAt: 0, receiveStalled: false, staleReason: "", staleSince: 0, backfillInFlight: false, backfillStartedAt: 0, blockedOutlineScrolls: 0, canPush: canNudgePush };
  window.__collabGuard = publicState;

  const RELOAD_MARK_KEY = "collabGuardReloadedAt";
  // 1.5.0：卡在待同步而自動重整時，重整前記下原因；重整後放進 publicState.autoReload，
  // App 讀走後寫進決策紀錄（讀走就清掉，只記一次）。
  const AUTO_RELOAD_REPORT_KEY = "collabGuardAutoReloadReport";
  try {
    const report = sessionStorage.getItem(AUTO_RELOAD_REPORT_KEY);
    if (report) {
      sessionStorage.removeItem(AUTO_RELOAD_REPORT_KEY);
      publicState.autoReload = JSON.parse(report);
    }
  } catch (e) {
    console.warn("[守門員] 讀不到自動重整紀錄", e);
  }
  const SCROLL_MARK_KEY = "collabGuardScrollTop";
  const OUTLINE_SCROLL_MARK_KEY = "collabGuardOutlineScrollTop";

  // 比對刻意放寬到整個 chatgpt.site：原本綁死 /helper4 這個路徑，只要網址帶了不同的
  // 路徑或子頁就整支不執行，而且在竄改猴裡只會顯示「尚未執行過」，看不出原因。
  //
  // 放寬之後改由「這一頁有沒有 Quill 編輯器」決定要不要啟動 —— 以頁面內容判斷比以
  // 網址判斷可靠。Quill 是動態載入的，所以最多等 20 秒。
  function waitForEditor(onReady) {
    let waited = 0;
    const tick = () => {
      if (document.querySelector(".ql-editor")) {
        onReady();
        return;
      }
      waited += 500;
      if (waited > 20_000) {
        if (CONFIG.coldBackfill) {
          // App 專用協作視窗可能因登入頁或慢載入超過 20 秒才掛出編輯器：改每 2 秒續等，
          // 絕不永久放棄而讓 coldBackfillDone 永遠卡死在 false。
          setTimeout(tick, 2000);
          return;
        }
        console.log("[守門員] 這一頁沒有協作編輯器，不啟動");
        return;
      }
      setTimeout(tick, 500);
    };
    tick();
  }

  const state = {
    lastPushAt: 0,
    lastPullAt: 0,
    syncErrorSince: 0,
    offlineStuckSince: 0,
    offlineProbeInFlight: false,
    lastError: "",
    lastUserScrollAt: 0,
    lastUserInputAt: 0,
    lastKeyboardEditAt: 0,
    lastPointerAt: 0,
    composing: false,
    composingInEditor: false,
    receiveStalled: false,
    stuck: false,
    guardedScrollTop: null,
    stuckSince: 0,
    lastHighlightAt: 0,
    blockedScrolls: 0,
    blockedOutlineScrolls: 0,
    allowScrollUntil: 0,
  };

  // 接收停擺偵測用（第 7 節）。count／since：從畫面最後一次跟著更新變動之後，累積收到幾筆
  // 「套上去畫面卻沒變」的更新、第一筆是什麼時候。
  const STALE_RELOAD_KEY = "collabGuardStaleReloadAt";
  const STALE_LOG_KEY = "collabGuardStaleEvents";
  const stale = { count: 0, since: 0, lastDomAt: Date.now(), cursor: "", gap: null, gapConfirmed: false, reason: "" };
  // 補讀狀態放外層，讓推送看門狗 canNudgePush 與第 7 節共用同一份物件（1.9.0）。
  const backfill = { wanted: false, inFlight: false, cold: false, turn: 0, drainingTurn: 0, lastAt: 0, lastDoneAt: 0, count: 0, recent: [], shapeBefore: null, hadUnshownUpdates: false, uselessLast: false };
  // 1.7.0：大筆上傳（多半是整份快照）的紀錄，另外存一份，免得把上面的事件紀錄洗掉。
  // 11/28 Chrome 分頁 15:50 補讀「完成」但畫面還是停在 14:01，小幫手 16:19 重開時跟伺服器
  // 要的整份也缺那一段，其他電腦卻都正常。懷疑伺服器的快照被一個落後的分頁蓋掉，要有紀錄才知道。
  const BIG_PUSH_LOG_KEY = "collabGuardBigPushes";
  const BIG_PUSH_CHARS = 20_000; // 跟 noteIncoming 判斷「整份快照」的門檻一樣

  // 編輯器畫面的樣子：段落數、字數。補讀前後各量一次，看補讀有沒有真的讓畫面變了。
  function editorShape() {
    const ed = document.querySelector(".ql-editor");
    if (!ed) return { lines: 0, chars: 0 };
    return { lines: ed.children.length, chars: (ed.textContent || "").length };
  }

  function pushLog(key, entry) {
    try {
      const list = JSON.parse(localStorage.getItem(key) || "[]");
      list.push({ at: new Date().toISOString(), ...entry });
      localStorage.setItem(key, JSON.stringify(list.slice(-30)));
    } catch (e) {
      console.warn("[守門員] 紀錄存不進去", key, e);
    }
  }

  function bodySize(body) {
    if (typeof body === "string") return body.length;
    if (body && typeof body.size === "number") return body.size; // Blob
    if (body && typeof body.byteLength === "number") return body.byteLength; // ArrayBuffer／TypedArray
    return 0;
  }

  // 1.9.1：識別協作工具的分塊上傳（chunk.uploadId／kind／index／total），把同一組 50 幾塊的快照合併成
  // 1 筆紀錄，避免每傳一塊 240KB 就掃整份 editor.textContent、寫一次 localStorage 又洗版 console。
  function parseChunkMeta(body) {
    if (typeof body !== "string" || !body.includes('"uploadId"')) return null;
    const probe = body.length > 1024 ? `${body.slice(0, 600)} ${body.slice(-400)}` : body;
    const id = probe.match(/"uploadId"\s*:\s*"([^"]+)"/)?.[1];
    if (!id) return null;
    const kind = probe.match(/"kind"\s*:\s*"([^"]+)"/)?.[1] || "";
    const index = Number(probe.match(/"index"\s*:\s*(\d+)/)?.[1]);
    const total = Number(probe.match(/"total"\s*:\s*(\d+)/)?.[1]);
    return {
      uploadId: id,
      kind,
      index: Number.isFinite(index) ? index : null,
      total: Number.isFinite(total) ? total : null,
    };
  }

  const chunkUploads = new Map();
  function recordBigPush(body, size) {
    const lagging = stale.gapConfirmed || stale.count > 0 || (CONFIG.coldBackfill && !publicState.coldBackfillDone);
    const meta = parseChunkMeta(body);
    if (meta && meta.total && meta.total > 1) {
      let acc = chunkUploads.get(meta.uploadId);
      if (!acc) {
        acc = { size: 0, chunks: 0, total: meta.total, kind: meta.kind, lagging: false };
        chunkUploads.set(meta.uploadId, acc);
        if (chunkUploads.size > 20) chunkUploads.delete(chunkUploads.keys().next().value);
      }
      acc.size += size;
      acc.chunks += 1;
      if (lagging) acc.lagging = true;
      const done = (meta.index !== null && meta.index + 1 >= meta.total) || acc.chunks >= meta.total;
      if (!done) {
        if (lagging && acc.chunks === 1) {
          console.warn(`[守門員] 落後分頁正在分塊上傳（${meta.kind || "chunk"}，共 ${meta.total} 塊）`);
        }
        return;
      }
      chunkUploads.delete(meta.uploadId);
      console.info(
        `[守門員] 大筆上傳 ${acc.size} 字（${acc.kind || "分塊"}，分 ${acc.chunks} 塊）` +
        `${acc.lagging ? "（這一頁正在收不到別人的內容）" : ""}`,
      );
      pushLog(BIG_PUSH_LOG_KEY, {
        size: acc.size,
        chunks: acc.chunks,
        kind: acc.kind || undefined,
        lagging: acc.lagging,
        hidden: document.hidden,
        ...editorShape(),
      });
      return;
    }
    console.info(`[守門員] 大筆上傳 ${size} 字${lagging ? "（這一頁正在收不到別人的內容）" : ""}`);
    pushLog(BIG_PUSH_LOG_KEY, { size, lagging, hidden: document.hidden, ...editorShape() });
  }

  // ---- 1. 推送看門狗 ----------------------------------------------------
  //
  // 補送的是「伺服器還缺的部分」，沒缺就什麼都不送，所以多戳沒有副作用。
  // 注意它有 48,000 字元上限、超過會靜默放棄，所以是「不讓它累積」而不是根治。
  // 1.9.0：開頁補讀還沒完成、正在補讀、已確定落後、或頁面還沒載完／斷線時絕不戳推送，
  // 避免落後的舊快取分頁把過期狀態推上伺服器。
  function canNudgePush() {
    if (CONFIG.coldBackfill && !publicState.coldBackfillDone) return false;
    if (backfill.inFlight || backfill.wanted || backfill.drainingTurn) return false;
    if (stale.gapConfirmed || state.receiveStalled) return false;
    if (/^(正在載入共同文章|連線中|離線)/.test(findStatusText())) return false;
    return true;
  }

  function syncPublicReceiveState() {
    const isBackfilling = Boolean(backfill.wanted || backfill.inFlight || backfill.drainingTurn);
    publicState.backfillInFlight = isBackfilling;
    if (isBackfilling) {
      if (!publicState.backfillStartedAt) publicState.backfillStartedAt = Date.now();
    } else {
      publicState.backfillStartedAt = 0;
    }
    const stalled = Boolean(stale.gapConfirmed || state.receiveStalled);
    publicState.receiveStalled = stalled;
    if (stalled) {
      publicState.staleReason =
        stale.reason ||
        (stale.gapConfirmed
          ? `伺服器那段（${stale.gap ? `${stale.gap.from}～${stale.gap.to}` : "?"}）沒拿到`
          : "收不到別人的更新");
      if (!publicState.staleSince) publicState.staleSince = stale.since || Date.now();
    } else {
      publicState.staleReason = "";
      publicState.staleSince = 0;
    }
  }

  function nudgePush() {
    if (!canNudgePush()) return;
    try {
      window.dispatchEvent(new Event("pagehide"));
    } catch (e) {
      /* 忽略：戳失敗不影響頁面 */
    }
  }

  // ---- 2. 看得見的同步狀態 ----------------------------------------------
  //
  // 頁面本身就有狀態文字（已同步／待同步 N 筆／正在載入共同文章／連線中），
  // 但它很小、不會叫。卡住時整頁加紅框，讓靜默失敗變成躲不掉的警告。
  // ---- 0. 冷啟動自救（v1.1.0）----------------------------------------------
  //
  // 新開的分頁要把整份共同文章讀下來，狀態停在「正在載入共同文章」。常常就這樣卡住、
  // 永遠讀不完，要手動重新整理一次才會好（重整會重跑一次載入流程）。這裡在開頁後
  // coldStartReloadSeconds 秒還卡在「正在載入共同文章」、而且這段時間沒有打字時，自動
  // 重整一次。冷啟動時還沒有任何編輯，重整不會掉資料。
  //
  // 一個分頁只自動重整一次：重整後還是卡住就不再重整（紅框照樣提示），避免本來就讀
  // 很久的環境被一直重整。每次讀完花幾秒記在 localStorage（collabGuardColdLoads，
  // 最近 20 筆），之後照實際數字調整秒數。
  //
  // 這一段不等編輯器出現就開始看：卡住的時候編輯器可能根本還沒出來。只認「正在載入
  // 共同文章」這段協作工具才有的文字，30 秒內都沒看到狀態文字就當作不是協作工具，停止。
  const COLD_RELOAD_KEY = "collabGuardColdReloadAt";
  const COLD_LOG_KEY = "collabGuardColdLoads";
  const LOADING_TEXT = "正在載入共同文章";
  const cold = { seconds: null, reloadedBefore: false, typed: false, sawLoading: false };

  // 「這個分頁剛自動重整過」的記號存兩份：sessionStorage，加上 window.name。網站儲存被
  // 封鎖時 sessionStorage 存不進也讀不到，只靠它的話每 20 秒就會重整一次、停不下來；
  // window.name 跟著分頁走、重新整理後還在，不受儲存封鎖影響。頁面原本的 window.name
  // 內容保留，只附加／替換我們這一段。
  // 接收停擺的重整（第 7 節）也用同一套記號，只是 key 不同。
  function readReloadMark(key) {
    let at = 0;
    try {
      at = Number(sessionStorage.getItem(key) || 0);
    } catch (e) {
      /* 儲存被封鎖：改看 window.name */
    }
    if (!at) {
      const m = String(window.name || "").match(new RegExp(`\\s*${key}=(\\d+)`));
      if (m) at = Number(m[1]);
    }
    return at;
  }
  function writeReloadMark(key, at) {
    try {
      sessionStorage.setItem(key, String(at));
    } catch (e) {
      /* 儲存被封鎖：還有 window.name 那份 */
    }
    try {
      const rest = String(window.name || "").replace(new RegExp(`\\s*${key}=(\\d+)`), "");
      window.name = `${rest ? `${rest} ` : ""}${key}=${at}`;
    } catch (e) {
      /* 兩份都存不進去的話，最壞是下一次開頁再重整一次 */
    }
  }
  const readColdMark = () => readReloadMark(COLD_RELOAD_KEY);
  const writeColdMark = (at) => writeReloadMark(COLD_RELOAD_KEY, at);
  {
    const at = readColdMark();
    cold.reloadedBefore = at > 0 && Date.now() - at < 10 * 60_000;
  }
  for (const type of ["keydown", "input", "paste", "drop", "compositionstart"]) {
    window.addEventListener(type, () => { cold.typed = true; }, true);
  }

  // 1.9.1：優先讀協作工具固定的狀態節點 id（#syncStatusBadgeText／#statusText），其次沿用上次掃到的
  // 節點快取；只有在找不到或節點被換掉時才退回全頁掃描，避免每秒對幾千段文章跑 querySelectorAll。
  const STATUS_TEXT_PREFIXES = ["已同步", "同步中", "待同步", LOADING_TEXT, "連線中", "離線"];
  const STATUS_ELEMENT_IDS = ["syncStatusBadgeText", "statusText"];
  let cachedStatusNode = null;
  function matchStatusText(node) {
    if (!node || !node.isConnected || (node.children && node.children.length)) return "";
    const t = (node.textContent || "").trim();
    return STATUS_TEXT_PREFIXES.some((x) => t.startsWith(x)) ? t : "";
  }
  function findStatusText() {
    for (const id of STATUS_ELEMENT_IDS) {
      const hit = matchStatusText(document.getElementById(id));
      if (hit) return hit;
    }
    const cachedHit = matchStatusText(cachedStatusNode);
    if (cachedHit) return cachedHit;
    cachedStatusNode = null;
    const nodes = document.querySelectorAll("span, div, small, p");
    for (const n of nodes) {
      // 狀態文字在編輯器外面；文件內容裡剛好有「離線」之類的字不算。
      if (n.children.length || (n.closest && n.closest(".ql-editor"))) continue;
      const t = (n.textContent || "").trim();
      if (STATUS_TEXT_PREFIXES.some((x) => t.startsWith(x))) {
        cachedStatusNode = n;
        return t;
      }
    }
    return "";
  }

  function recordColdLoad(seconds, reloaded) {
    try {
      const list = JSON.parse(localStorage.getItem(COLD_LOG_KEY) || "[]");
      list.push({ at: new Date().toISOString(), seconds, reloaded, afterAutoReload: cold.reloadedBefore });
      localStorage.setItem(COLD_LOG_KEY, JSON.stringify(list.slice(-20)));
    } catch (e) {
      /* 存不進去只少一筆量測 */
    }
  }

  // ---- 0b. 快取診斷（v1.1.0，只讀）--------------------------------------------
  //
  // 冷啟動慢、要重整才讀得完，懷疑是協作工具的本地快取（IndexedDB）沒寫好，每次開頁都
  // 從頭讀。這裡只「數」這個網站有哪些 IndexedDB、每個物件庫幾筆、整個網站用了多少儲存
  // 空間，不讀任何內容（文件裡有未播出的稿）。讀完 30 秒後跑一次，記在 localStorage
  // collabGuardCacheInfo，HUD 顯示摘要；console 打 collabGuardDiag() 可以再跑一次。
  // 打開的連線數完馬上關；頁面要升級資料庫時也立刻讓開，不擋協作工具自己的存取。
  const CACHE_INFO_KEY = "collabGuardCacheInfo";
  const cacheInfo = { summary: "" };

  function countDatabase(name) {
    return new Promise((resolve) => {
      const out = { name, stores: [], records: 0 };
      let req;
      try {
        req = indexedDB.open(name);
      } catch (e) {
        out.error = String(e);
        resolve(out);
        return;
      }
      // 只有資料庫不存在才會走到這裡：不要替它建立，取消。
      req.onupgradeneeded = () => {
        try { req.transaction.abort(); } catch (e) { /* 已經結束 */ }
      };
      req.onerror = () => {
        out.error = String(req.error);
        resolve(out);
      };
      req.onsuccess = () => {
        const db = req.result;
        db.onversionchange = () => db.close();
        const names = Array.from(db.objectStoreNames);
        if (!names.length) {
          db.close();
          resolve(out);
          return;
        }
        let pending = names.length;
        const finish = () => {
          if (--pending === 0) {
            db.close();
            resolve(out);
          }
        };
        try {
          const tx = db.transaction(names, "readonly");
          for (const s of names) {
            const c = tx.objectStore(s).count();
            c.onsuccess = () => {
              out.stores.push({ name: s, count: c.result });
              out.records += c.result;
              finish();
            };
            c.onerror = () => {
              out.stores.push({ name: s, count: null });
              finish();
            };
          }
        } catch (e) {
          out.error = String(e);
          db.close();
          resolve(out);
        }
      };
    });
  }

  async function collectCacheInfo() {
    const info = { at: new Date().toISOString(), databases: [], usageMB: null };
    try {
      if (navigator.storage && navigator.storage.estimate) {
        const est = await navigator.storage.estimate();
        info.usageMB = Math.round(((est.usage || 0) / 1048576) * 10) / 10;
      }
      const dbs = indexedDB.databases ? await indexedDB.databases() : [];
      for (const d of dbs) {
        if (d.name) info.databases.push(await countDatabase(d.name));
      }
    } catch (e) {
      info.error = String(e);
    }
    const total = info.databases.reduce((n, d) => n + d.records, 0);
    cacheInfo.summary =
      `本地快取：${info.databases.length} 個資料庫、${total} 筆` +
      (info.usageMB !== null ? `、網站用了 ${info.usageMB} MB` : "");
    try {
      localStorage.setItem(CACHE_INFO_KEY, JSON.stringify(info));
    } catch (e) {
      /* 存不進去只少一份診斷 */
    }
    console.info("[守門員] 快取診斷", info);
    return info;
  }
  window.collabGuardDiag = collectCacheInfo;

  function watchColdStart() {
    const navStart = Date.now() - performance.now();
    const timer = setInterval(() => {
      const elapsed = (Date.now() - navStart) / 1000;
      const status = findStatusText();
      const loading = status.startsWith(LOADING_TEXT);
      if (loading) cold.sawLoading = true;
      if (/^(已同步|同步中|待同步)/.test(status)) {
        clearInterval(timer);
        cold.seconds = Math.round(elapsed * 10) / 10;
        console.info(`[守門員] 冷啟動讀取 ${cold.seconds} 秒${cold.reloadedBefore ? "（自動重整之後）" : ""}`);
        recordColdLoad(cold.seconds, false);
        setTimeout(collectCacheInfo, 30_000);
        return;
      }
      if (
        loading &&
        CONFIG.coldStartReloadSeconds > 0 &&
        elapsed > CONFIG.coldStartReloadSeconds &&
        !cold.typed &&
        !cold.reloadedBefore
      ) {
        clearInterval(timer);
        console.warn(`[守門員] 開頁 ${Math.round(elapsed)} 秒還在「${LOADING_TEXT}」，自動重整一次`);
        recordColdLoad(Math.round(elapsed), true);
        writeColdMark(Date.now());
        safeReload();
        return;
      }
      if ((elapsed > 30 && !status && !cold.sawLoading) || elapsed > 600) clearInterval(timer);
    }, 1000);
  }
  watchColdStart();

  // 到這裡只定義了函式與狀態，還沒動到頁面。真正啟動要等編輯器出現。
  waitForEditor(startGuard);

  function startGuard() {
  setInterval(nudgePush, CONFIG.pushEverySeconds * 1000);
  // 開頁補讀（1.4.0，第 7 節）：冷啟動讀到「已同步」就排；狀態文字改了或找不到時，保底
  // 在編輯器出現 15 秒後排。1.9.0：登入頁停超過 30 秒導致 watchColdStart 提前結束時，也直接看目前狀態文字。
  if (CONFIG.coldBackfill) {
    const shownAt = Date.now();
    const coldTimer = setInterval(() => {
      if (cold.seconds !== null || /^(已同步|同步中|待同步)/.test(findStatusText()) || Date.now() - shownAt > 15_000) {
        clearInterval(coldTimer);
        requestColdBackfill();
      }
    }, 500);
  }

  applyLayoutFixes();

  const hud = document.createElement("div");
  hud.style.cssText =
    "position:fixed;right:12px;bottom:12px;z-index:2147483647;font:12px/1.6 system-ui,sans-serif;" +
    "background:rgba(255,255,255,.95);color:#1a1a1a;border:1px solid #d0d0d0;border-radius:8px;" +
    "padding:6px 10px;box-shadow:0 4px 16px rgba(0,0,0,.15);max-width:260px;pointer-events:none";
  hud.style.display = CONFIG.showHud ? "block" : "none";
  document.body.appendChild(hud);

  const alertFrame = document.createElement("div");
  alertFrame.id = "collabGuardAlertFrame";
  alertFrame.style.cssText =
    "position:fixed;inset:0;z-index:2147483646;pointer-events:none;border:4px solid #dc2626;display:none";
  document.body.appendChild(alertFrame);

  const EDIT_CTRL_KEYS = new Set(["v", "x", "z", "y"]);
  const EDIT_SPECIAL_KEYS = new Set(["Enter", "Backspace", "Delete", "Process", "Dead", "Spacebar"]);
  function isDocEditableTarget(node) {
    const el = node instanceof Element ? node : node?.parentElement || document.activeElement;
    if (!(el instanceof Element)) return false;
    return Boolean(el.closest(".ql-editor") || el.id === "sideNoteInput" || el.closest("#sideNoteInput"));
  }
  function isKeyboardInputKey(e) {
    if (!e || typeof e.key !== "string") return false;
    if (e.altKey) return false;
    if (e.ctrlKey || e.metaKey) return EDIT_CTRL_KEYS.has(e.key.toLowerCase());
    if (e.isComposing || EDIT_SPECIAL_KEYS.has(e.key)) return true;
    return e.key.length === 1;
  }
  function isTypingOnPageNow(now = Date.now()) {
    if (document.hidden) return false;
    if (!ALLOW_UNTRUSTED_KEYS_FOR_TEST && typeof document.hasFocus === "function" && !document.hasFocus()) {
      return false;
    }
    if (state.composingInEditor) return true;
    return state.lastKeyboardEditAt > 0 && now - state.lastKeyboardEditAt < ALERT_TYPING_ACTIVE_MS;
  }
  function syncAlertFrame() {
    // 紅框預設不顯示；唯一例外是「收不到別人的內容、且當下正在該頁面編輯區進行鍵盤輸入」——
    // 2.1.3 縮緊判定：只認前景聚焦頁面內的可信任編輯按鍵／中文組字，排除切視窗修飾鍵、
    // 查詢快捷鍵、搜尋框與合成 input 事件，離開分頁或停手即熄滅。
    const typingWhileStalled = state.receiveStalled && isTypingOnPageNow();
    alertFrame.style.display = (state.stuck && CONFIG.showAlertFrame) || typingWhileStalled ? "block" : "none";
  }

  const readPageStatus = findStatusText;

  function ago(ts) {
    if (!ts) return "—";
    const s = Math.round((Date.now() - ts) / 1000);
    return s < 60 ? `${s} 秒前` : `${Math.round(s / 60)} 分前`;
  }

  function refreshHud() {
    const pageStatus = readPageStatus();
    const receiveStalled = checkReceiveStall(pageStatus);
    const stuck = receiveStalled || /待同步|正在載入共同文章|連線中|離線/.test(pageStatus);
    state.receiveStalled = receiveStalled;
    syncPublicReceiveState();
    state.stuck = stuck;
    if (stuck) {
      if (!state.stuckSince) state.stuckSince = Date.now();
    } else {
      state.stuckSince = 0;
    }
    // 1.6.0：給 App 判斷「寫進去的稿推上伺服器了沒」。只認「已同步」，同步中／待同步都不算。
    if (/^已同步/.test(pageStatus) && !receiveStalled) publicState.syncedAt = Date.now();
    // 自動重整只看「待同步」（1.5.0）：改動卡在本機沒推上去，重整才救得回來。
    if (/待同步/.test(pageStatus)) {
      if (!state.pushStuckSince) state.pushStuckSince = Date.now();
    } else {
      state.pushStuckSince = 0;
    }
    // 2.1.5：斷線後若卡在「連線中／離線」且伺服器已可連，探測成功後才自動重整。
    if (/^(連線中|離線)/.test(pageStatus)) {
      if (!state.offlineStuckSince) state.offlineStuckSince = Date.now();
    } else {
      state.offlineStuckSince = 0;
    }
    syncAlertFrame();
    if (CONFIG.showHud) {
      hud.innerHTML =
        `<b>守門員</b>　${pageStatus || "（讀不到狀態）"}<br>` +
        `上次推送 ${ago(state.lastPushAt)}・上次收取 ${ago(state.lastPullAt)}` +
        (cold.seconds !== null ? `<br>開頁讀取 ${cold.seconds} 秒${cold.reloadedBefore ? "（自動重整後）" : ""}` : "") +
        (cacheInfo.summary ? `<br>${cacheInfo.summary}` : "") +
        (state.blockedScrolls ? `<br>已擋下 ${state.blockedScrolls} 次捲動跳動` : "") +
        (state.blockedOutlineScrolls ? `<br>左欄擋下 ${state.blockedOutlineScrolls} 次跳動` : "") +
        (state.lastError ? `<br><span style="color:#991b1b">${state.lastError}</span>` : "") +
        (receiveStalled ? `<br><span style="color:#991b1b">收不到別人的內容：${stale.reason}</span>` : "") +
        (backfill.lastDoneAt ? `<br>上次背景補讀 ${ago(backfill.lastDoneAt)}（共 ${backfill.count} 次）` : "") +
        (stuck && state.stuckSince ? `<br><span style="color:#991b1b">已卡住 ${ago(state.stuckSince)}</span>` : "");
    }

    if (
      CONFIG.autoReloadAfterStuckSeconds > 0 &&
      state.pushStuckSince &&
      Date.now() - state.pushStuckSince > CONFIG.autoReloadAfterStuckSeconds * 1000 &&
      // App 剛寫入或校正（會設 __collabGuardIgnoreDomUntil）的幾秒內不重整，免得寫到一半被打斷。
      Date.now() > (window.__collabGuardIgnoreDomUntil || 0) + 5000 &&
      Date.now() - state.lastUserInputAt > 10_000
    ) {
      // 重載會走兩條上傳路徑：離開前補送，以及重載後 bootstrap 的分塊推送。
      // 後者沒有 48KB 上限，所以積壓太多時只有這條救得回來。
      //
      // 冷卻是必要的：伺服器真的掛掉時狀態會一直是「連線中」，沒有冷卻就會每兩分鐘
      // 重載一次、無限輪迴，而且每次都把文件重新載一遍。
      const lastReload = readReloadMark(RELOAD_MARK_KEY);
      if (Date.now() - lastReload > CONFIG.reloadCooldownMinutes * 60_000) {
        writeReloadMark(RELOAD_MARK_KEY, Date.now());
        try {
          saveScrollMarksBeforeReload();
          const report = {
            at: new Date().toISOString(),
            status: pageStatus,
            seconds: Math.round((Date.now() - state.pushStuckSince) / 1000),
            lastPushAgo: state.lastPushAt ? Math.round((Date.now() - state.lastPushAt) / 1000) : null,
          };
          sessionStorage.setItem(AUTO_RELOAD_REPORT_KEY, JSON.stringify(report));
          logStaleEvent("卡在待同步，自動重整", report);
        } catch (e) {
          console.warn("[守門員] 自動重整前記錄失敗（不影響重整）", e);
        }
        safeReload();
      }
    }

    if (
      CONFIG.offlineReloadAfterSeconds > 0 &&
      state.offlineStuckSince &&
      Date.now() - state.offlineStuckSince > CONFIG.offlineReloadAfterSeconds * 1000 &&
      Date.now() > (window.__collabGuardIgnoreDomUntil || 0) + 5000 &&
      Date.now() - state.lastUserInputAt > 10_000 &&
      !state.offlineProbeInFlight
    ) {
      const lastReload = readReloadMark(RELOAD_MARK_KEY);
      if (Date.now() - lastReload > CONFIG.reloadCooldownMinutes * 60_000) {
        probeAndReloadOffline(pageStatus);
      }
    }
  }
  function probeAndReloadOffline(pageStatus) {
    state.offlineProbeInFlight = true;
    const controller = typeof AbortController === "function" ? new AbortController() : null;
    const abortTimer = controller ? originalSetTimeout.call(window, () => controller.abort(), 5000) : 0;
    const opts = { method: "HEAD", cache: "no-store" };
    if (controller) opts.signal = controller.signal;
    originalFetch.call(window, location.href, opts)
      .then((res) => {
        if (!res || res.status >= 500) return;
        if (!state.offlineStuckSince) return;
        const lastReload = readReloadMark(RELOAD_MARK_KEY);
        if (Date.now() - lastReload <= CONFIG.reloadCooldownMinutes * 60_000) return;
        writeReloadMark(RELOAD_MARK_KEY, Date.now());
        try {
          saveScrollMarksBeforeReload();
          const report = {
            at: new Date().toISOString(),
            status: pageStatus,
            seconds: Math.round((Date.now() - state.offlineStuckSince) / 1000),
            lastPushAgo: state.lastPushAt ? Math.round((Date.now() - state.lastPushAt) / 1000) : null,
          };
          sessionStorage.setItem(AUTO_RELOAD_REPORT_KEY, JSON.stringify(report));
          logStaleEvent("卡在離線或連線中但伺服器已恢復，自動重整", report);
        } catch (e) {
          console.warn("[守門員] 離線恢復自動重整前記錄失敗（不影響重整）", e);
        }
        safeReload();
      })
      .catch((err) => {
        console.warn("[守門員] 離線探測失敗，維持不重整", err);
      })
      .finally(() => {
        if (abortTimer) originalClearTimeout.call(window, abortTimer);
        state.offlineProbeInFlight = false;
      });
  }
  setInterval(refreshHud, 1000);

  // ---- 3. 攔 fetch，知道同步到底有沒有在動 --------------------------------
  const originalFetch = window.fetch;
  window.fetch = function (input, init) {
    const isUrlObj = typeof URL !== "undefined" && input instanceof URL;
    const isReqObj = typeof Request !== "undefined" && input instanceof Request;
    const url = typeof input === "string" ? input : isUrlObj ? input.href : input?.url || "";
    const isSync = url.includes("/api/sync");
    const method = (init?.method || (isReqObj ? input.method : "") || "GET").toUpperCase();
    const isWrite = isSync && method === "POST";
    // 背景補讀（第 7 節）：把頁面自己下一次的拉取改成「從頭拉」，伺服器會回整份快照，
    // 頁面照它平常的流程套上去。只改網址，不自己另外發請求。
    // 1.9.0：支援 URL／Request 物件，並強制 cache: "no-store" 避免 Chrome 回傳舊快取的 after=0 回應。
    let callArgs = arguments;
    const canRewriteUrl = typeof input === "string" || isUrlObj || isReqObj;
    // 網址裡沒有 after= 就改不成「從頭拉」，這一次不算補讀（1.4.1：以前會被當成補讀成功）。
    const turn = isSync && !isWrite && canRewriteUrl && /[?&]after=\d+/.test(url) ? takeBackfillTurn() : 0;
    const isBackfill = turn > 0;
    if (isBackfill) {
      const nextUrl = url.replace(/([?&]after=)\d+/, "$10");
      const nextInit = { ...(init || {}), cache: "no-store" };
      callArgs = isReqObj ? [new Request(nextUrl, input), nextInit] : [nextUrl, nextInit];
    }
    // 1.9.1：補讀回應（after=0）動輒 10 MB，只輕量檢查 updates 與 hasMore，避免重複 JSON.parse 整份快照。
    const parseSyncBody = (res, lightweight) => {
      if (!lightweight) return res.clone().json();
      return res.clone().text().then((txt) => {
        if (txt.length < 50_000) return JSON.parse(txt);
        const edge = `${txt.slice(0, 4096)}\n${txt.slice(-4096)}`;
        const hasUpdates = /"updates"\s*:\s*\[[^\]]*\{/.test(edge);
        const hasMore = /"hasMore"\s*:\s*true\b/.test(edge);
        return { updates: hasUpdates ? [{}] : [], hasMore };
      });
    };
    return originalFetch.apply(window, callArgs).then(
      (res) => {
        if (isSync) {
          if (res.ok) {
            if (isWrite) {
              state.lastPushAt = Date.now();
              publicState.pushedAt = state.lastPushAt;
              const size = bodySize(init?.body);
              if (size >= BIG_PUSH_CHARS) recordBigPush(init?.body, size);
            }
            else {
              const now = Date.now();
              const prevPullAt = state.lastPullAt;
              const hadSyncError = state.syncErrorSince > 0;
              state.lastPullAt = now;
              state.syncErrorSince = 0;
              const isColdSnapshotRead = !isBackfill && !backfill.drainingTurn && /[?&]after=0(?:&|$)/.test(url);
              if (!isColdSnapshotRead) {
                if (!isBackfill && !backfill.drainingTurn) {
                  const pullGapMs = prevPullAt ? now - prevPullAt : 0;
                  const longGap =
                    CONFIG.networkRecoveryBackfillSeconds > 0 &&
                    pullGapMs >= CONFIG.networkRecoveryBackfillSeconds * 1000;
                  if ((hadSyncError || longGap) && (!document.hidden || CONFIG.backfillWhenHidden)) {
                    requestBackfill(
                      hadSyncError
                        ? "同步連線錯誤恢復後補讀"
                        : `輪詢中斷 ${Math.round(pullGapMs / 1000)} 秒恢復後補讀`,
                      { bypassCooldown: true },
                    );
                  }
                }
                // 另外讀一份副本看收到什麼；頁面自己讀的那份不受影響。
                parseSyncBody(res, isBackfill || Boolean(backfill.drainingTurn))
                  .then((p) => noteIncoming(p, url, turn))
                  .catch(() => {
                    if (isBackfill) finishBackfill(false, turn);
                    else if (backfill.drainingTurn) finishBackfill(false, backfill.drainingTurn);
                  });
              }
            }
            state.lastError = "";
          } else {
            state.lastError = `同步 HTTP ${res.status}`;
            if (!state.syncErrorSince) state.syncErrorSince = Date.now();
            if (isBackfill) finishBackfill(false, turn);
            else if (backfill.drainingTurn) finishBackfill(false, backfill.drainingTurn);
          }
        }
        return res;
      },
      (err) => {
        if (isSync) {
          state.lastError = `同步連線失敗：${err}`;
          if (!state.syncErrorSince) state.syncErrorSince = Date.now();
        }
        if (isBackfill) finishBackfill(false, turn);
        else if (backfill.drainingTurn) finishBackfill(false, backfill.drainingTurn);
        throw err;
      },
    );
  };

  // ---- 7. 收不到別人的內容：偵測＋背景補讀（v1.2.0）---------------------------
  //
  // 11/11 實際遇到：Chrome 分頁停在 11:05 的內容，App 的協作視窗已經到 15:15，兩邊都寫
  // 「已同步」。在那個分頁量了 60 秒：輪詢全部成功、收到 3 筆別人的更新，但編輯器畫面
  // 一次都沒變 —— **收得到、套不上去**。
  //
  // 原因（11/11 直接問伺服器確認）：伺服器每收到一份「整份快照」，就把快照之前的逐筆
  // 更新刪掉；之後用 after=N 來拉的人，只拿得到還沒被刪的。分頁如果落後（背景分頁被
  // Chrome 節流成一分鐘才拉一次），中間那段在它拉到之前就被刪了，伺服器也不會補快照給它。
  // 少了那一段，之後別人在那段之後打的字，Yjs 都會卡在「等前面那段」，永遠不顯示。頁面
  // 的狀態燈只看連線和待上傳，所以一直是綠的。
  //
  // 補救不需要重整：after=0 時伺服器會回整份快照，裡面就有漏掉的那段。所以把頁面自己
  // 的下一次拉取改成 after=0，頁面照平常流程套上去，卡住的內容一次全部出現。這跟開頁時
  // 頁面自己做的事一樣，只是不重建編輯器、不打斷打字。
  //
  // 兩種偵測：
  //  a. 漏號：拉回來的第一筆編號 > 自己的進度＋1（中間那段被刪了）。先記著，等下一筆別人
  //     的更新也沒顯示出來，就確定、馬上補讀。漏號但內容照樣顯示，表示漏的那段沒影響，不動。
  //  b. 保底：收到別人的更新 1.5 秒內畫面沒變，累積 staleMinUpdates 筆、超過 staleSeconds 秒。
  //
  // 不能把協作工具拖垮（使用者 11/11 交代）：
  //  - 只改頁面自己的拉取網址，不另外發請求；一次只補一份。
  //  - 背景分頁不補（等你切回來再補），補讀至少間隔 backfillCooldownMinutes，一小時最多
  //    backfillMaxPerHour 次。快照目前約 10 MB，跟重整一次讀的一樣。
  //  - 補讀失敗或補完還是卡住，才走自動重整（30 秒沒打字、沒有待上傳、10 分鐘一次）。
  // turn：第幾次補讀。逾時之後才回來的回應對不上目前這一次，就不算（1.4.1）。
  // shapeBefore：補讀發出去時的畫面（1.7.0）。uselessLast：上一次補讀完成了畫面卻完全沒變，
  // 下次再偵測到收不到就不再補讀（多半是伺服器的快照本身就缺），直接走自動重整。
  const BACKFILL_SETTLE_MS = 3000; // 補讀回來後等頁面套上去再量畫面
  let hiddenSince = document.hidden ? Date.now() : 0;
  document.addEventListener("visibilitychange", () => {
    if (document.hidden) {
      if (!hiddenSince) hiddenSince = Date.now();
      state.composing = false;
      state.composingInEditor = false;
      state.lastKeyboardEditAt = 0;
      syncAlertFrame();
      return;
    }
    const awayMs = hiddenSince ? Date.now() - hiddenSince : 0;
    hiddenSince = 0;
    const longAway = CONFIG.returnBackfillHiddenSeconds > 0 && awayMs >= CONFIG.returnBackfillHiddenSeconds * 1000;
    if (longAway || stale.gap || stale.gapConfirmed || stale.count > 0) {
      const reason = longAway
        ? `背景分頁停了 ${Math.round(awayMs / 1000)} 秒後切回`
        : "切回分頁時偵測到同步落後";
      requestBackfill(reason);
    }
  });

  function logStaleEvent(kind, detail) {
    console.warn(`[守門員] ${kind}`, detail || "");
    try {
      const list = JSON.parse(localStorage.getItem(STALE_LOG_KEY) || "[]");
      list.push({ at: new Date().toISOString(), kind, ...(detail || {}) });
      localStorage.setItem(STALE_LOG_KEY, JSON.stringify(list.slice(-30)));
    } catch (e) {
      /* 存不進去只少一筆紀錄 */
    }
  }

  function sideNoteValue() {
    const box = document.getElementById("sideNoteInput");
    return box ? box.value : "";
  }

  function noteIncoming(payload, url, turn) {
    if (turn) {
      // 2.0.0：全新空白房間的伺服器回應是 updates:[], nextCursor:0, snapshotCursor:0，不算失敗。
      const emptyNewRoom =
        Array.isArray(payload?.updates) &&
        payload.updates.length === 0 &&
        Number(payload?.nextCursor || 0) === 0 &&
        Number(payload?.snapshotCursor || 0) === 0 &&
        !payload?.hasMore;
      const ok = (Array.isArray(payload?.updates) && payload.updates.length > 0) || emptyNewRoom;
      if (ok && payload?.hasMore) {
        // 補讀結果分頁回傳中（hasMore: true）：等最後一頁回來才算完成，避免提早亮 coldBackfillDone。
        backfill.drainingTurn = turn;
        syncPublicReceiveState();
        return;
      }
      finishBackfill(ok, turn);
      return;
    }
    if (backfill.drainingTurn) {
      if (payload && !payload.hasMore) {
        finishBackfill(true, backfill.drainingTurn);
      }
      return;
    }
    if (!payload || payload.hasMore) return;
    const ups = Array.isArray(payload.updates) ? payload.updates : [];
    const after = Number((url.match(/[?&]after=(\d+)/) || [])[1] || 0);
    const snapCursor = Number(payload.snapshotCursor);
    const nextCursor = Number(payload.nextCursor);
    const cursors = ups.map((e) => Number(e?.cursor)).filter((c) => Number.isFinite(c) && c > 0);
    const firstCursor = cursors.length ? Math.min(...cursors) : null;
    // 2.0.2：只在真的出現缺口時才判快照超前：
    //   a) updates 為空，但 snapshotCursor 或 nextCursor 已超過 after（中間更新被快照壓縮刪掉）
    //   b) updates 非空，但最小編號 firstCursor > after + 1 且 snapshotCursor > after（前段被壓縮刪掉）
    // 輕量新房間每 15 秒發快照，常見 updates=[101], snapshotCursor=101（完全銜接、沒缺口），
    // 不能把這種正常輪詢誤判成落後，否則會反覆補讀→畫面沒變→一直呼叫 location.reload()。
    const hasMissingUpdates = firstCursor !== null ? firstCursor > after + 1 : true;
    if (
      after > 0 &&
      hasMissingUpdates &&
      ((Number.isFinite(snapCursor) && snapCursor > after) || (!ups.length && Number.isFinite(nextCursor) && nextCursor > after))
    ) {
      const targetCursor = Number.isFinite(snapCursor) && snapCursor > after ? snapCursor : nextCursor;
      if (!stale.gap) stale.gap = { from: after + 1, to: targetCursor };
      if (!stale.gapConfirmed) {
        stale.gapConfirmed = true;
        syncPublicReceiveState();
        logStaleEvent("伺服器快照已超過本機進度", {
          after,
          snapshotCursor: Number.isFinite(snapCursor) ? snapCursor : null,
          nextCursor: Number.isFinite(nextCursor) ? nextCursor : null,
        });
      }
      if (!document.hidden || CONFIG.backfillWhenHidden) {
        requestBackfill(`伺服器進度（${targetCursor}）已超過本機（${after}）`);
      }
      return;
    }
    if (!ups.length) return;

    if (after > 0 && firstCursor !== null) {
      if (firstCursor > after + 1 && !stale.gap) {
        stale.gap = { from: after + 1, to: firstCursor - 1 };
        // 只印 console 不存：漏號但內容照樣顯示時很常見，存了會把紀錄洗掉。確定有影響才存。
        console.info(`[守門員] 漏號 ${after + 1}～${firstCursor - 1}，看下一筆有沒有顯示`);
      }
    }

    // 自己剛上傳完收到的，多半是伺服器把自己的更新送回來，套上去畫面本來就不會變。
    if (Date.now() - state.lastPushAt < 3000) return;
    // 很大的一筆是整份快照，套上去也不會變。
    const n = ups.filter((e) => typeof e?.update === "string" && e.update.length < 20_000).length;
    if (!n) return;
    const arrivedAt = Date.now();
    const sideBefore = sideNoteValue();
    stale.cursor = String(payload.nextCursor ?? "");
    setTimeout(() => {
      // 畫面（或便條紙）有跟著變：正常。漏號也就沒有影響。
      if (stale.lastDomAt >= arrivedAt || sideNoteValue() !== sideBefore) {
        stale.gap = null;
        return;
      }
      if (!stale.count) stale.since = arrivedAt;
      stale.count += n;
      if (stale.gap && !stale.gapConfirmed) {
        stale.gapConfirmed = true;
        syncPublicReceiveState();
        logStaleEvent("漏號而且收到的內容沒顯示", { missing: `${stale.gap.from}～${stale.gap.to}` });
      }
    }, 1500);
  }

  function watchEditorChanges() {
    const targets = [document.querySelector(".ql-editor"), document.getElementById("frozenTextPanel")];
    const observer = new MutationObserver(() => {
      // 自己打字造成的變動不算「別人的更新有顯示出來」。
      if (Date.now() - state.lastUserInputAt < 1000) return;
      // App 自己寫入、校正時間造成的也不算（1.4.0）：11/17 文件停在前一晚的快取，App 每 1～2
      // 分鐘寫一則，每次都把偵測歸零，守門員一直以為收得到。
      if (Date.now() < (window.__collabGuardIgnoreDomUntil || 0)) return;
      stale.lastDomAt = Date.now();
      stale.count = 0;
      stale.since = 0;
      backfill.uselessLast = false;
    });
    for (const t of targets) {
      if (t) observer.observe(t, { childList: true, subtree: true, characterData: true, attributes: t.id === "frozenTextPanel" });
    }
  }
  watchEditorChanges();

  function requestBackfill(reason, opts = {}) {
    if (backfill.wanted || backfill.inFlight) return true;
    const now = Date.now();
    backfill.recent = backfill.recent.filter((t) => now - t < 3_600_000);
    if (!opts.bypassCooldown && now - backfill.lastAt < CONFIG.backfillCooldownMinutes * 60_000) return false;
    if (backfill.recent.length >= CONFIG.backfillMaxPerHour) return false;
    backfill.wanted = true;
    syncPublicReceiveState();
    logStaleEvent("排定背景補讀", { reason });
    return true;
  }

  // fetch 攔截呼叫：這一次拉取要不要改成補讀。背景分頁不補，等切回來。
  // 回傳這一次補讀的編號，不補回 0。
  function takeBackfillTurn() {
    if (!backfill.wanted || backfill.inFlight || (document.hidden && !CONFIG.backfillWhenHidden)) return 0;
    backfill.wanted = false;
    backfill.inFlight = true;
    syncPublicReceiveState();
    backfill.lastAt = Date.now();
    backfill.recent.push(backfill.lastAt);
    backfill.count += 1;
    const turn = ++backfill.turn;
    backfill.shapeBefore = editorShape();
    backfill.hadUnshownUpdates = stale.count > 0;
    if (backfill.cold) publicState.coldAttempts += 1;
    // 逾時保護（1.4.1）：請求一直沒回來，inFlight 會永遠卡住，之後再也不補讀；開頁補讀
    // 卡住的話 App 也會一直等、一直不寫。
    setTimeout(() => {
      if (backfill.inFlight && backfill.turn === turn) {
        finishBackfill(false, turn, `${CONFIG.backfillTimeoutSeconds} 秒沒回應`);
      }
    }, CONFIG.backfillTimeoutSeconds * 1000);
    return turn;
  }

  // 開頁補讀（1.4.0）：頁面開啟時先顯示本機快取，再跟伺服器要「快取進度之後」的更新；
  // 伺服器早就把那段逐筆更新併成快照刪掉了，中間缺的永遠補不回來，狀態照樣「已同步」。
  // 11/17 06:49 App 開機，協作視窗停在前一晚 20:53 的內容 45 分鐘（夜班補的 2100～2400 都
  // 沒有），這段時間沒有別人的更新進來可以觸發偵測。所以開頁讀完就主動補讀整份一次，跟
  // 沒有快取時開頁一樣（約 10 MB）。不受冷卻、每小時上限限制；失敗 30 秒後再試。
  function requestColdBackfill() {
    if (publicState.coldBackfillDone || backfill.cold) return;
    backfill.cold = true;
    backfill.wanted = true;
    syncPublicReceiveState();
    if (!publicState.coldRequestedAt) publicState.coldRequestedAt = Date.now();
    logStaleEvent("開頁補讀");
  }

  function finishBackfill(ok, turn, why) {
    // 不是目前這一次（逾時之後才回來的）就不理。頁面照樣會把它套上去，只是不算數。
    if (!backfill.inFlight || turn !== backfill.turn) return;
    backfill.inFlight = false;
    backfill.drainingTurn = 0;
    syncPublicReceiveState();
    const wasCold = backfill.cold;
    backfill.cold = false;
    if (!ok) {
      const reason = why || "回應不是可用的快照";
      if (wasCold) publicState.coldLastError = reason;
      logStaleEvent(wasCold ? `開頁補讀失敗，${CONFIG.coldRetrySeconds} 秒後再試` : "背景補讀失敗", { reason });
      if (wasCold) setTimeout(requestColdBackfill, CONFIG.coldRetrySeconds * 1000);
      return;
    }
    if (wasCold) publicState.coldBackfillDone = true;
    backfill.lastDoneAt = Date.now();
    // 頁面接著會把快照套上去，卡住的內容一次出現。重新開始觀察。
    stale.count = 0;
    stale.since = 0;
    stale.gap = null;
    stale.gapConfirmed = false;
    state.receiveStalled = false;
    syncPublicReceiveState();
    syncAlertFrame();
    logStaleEvent(wasCold ? "開頁補讀完成" : "背景補讀完成", { cursor: stale.cursor });
    // 「完成」只代表拿到了資料。等頁面套上去，量畫面有沒有變（1.7.0）。
    const before = backfill.shapeBefore;
    const hadUnshownUpdates = backfill.hadUnshownUpdates;
    setTimeout(() => {
      const after = editorShape();
      const changed = !before || after.lines !== before.lines || after.chars !== before.chars;
      // 2.0.2：只在「確實累積了沒顯示出來的新更新」且補讀後畫面仍不變時才標記 uselessLast，
      // 避免單純的快照進度同步（畫面本來就是最新的）把 uselessLast 鎖死、下次直接逼重整。
      if (!wasCold && hadUnshownUpdates) backfill.uselessLast = !changed;
      logStaleEvent(changed ? "補讀後畫面有變" : "補讀後畫面沒變", {
        cold: wasCold,
        linesBefore: before ? before.lines : null,
        linesAfter: after.lines,
        charsBefore: before ? before.chars : null,
        charsAfter: after.chars,
      });
    }, BACKFILL_SETTLE_MS);
  }

  // 每秒由 refreshHud 呼叫。回傳「現在是不是收不到別人的內容」。
  function checkReceiveStall(pageStatus) {
    const heuristic =
      stale.count >= CONFIG.staleMinUpdates &&
      stale.since > 0 &&
      Date.now() - stale.since >= CONFIG.staleSeconds * 1000;
    const stalled = heuristic || stale.gapConfirmed;
    if (!stalled) {
      stale.reason = "";
      reloadBlockedLogged = false;
      return false;
    }
    stale.reason = stale.gapConfirmed
      ? `伺服器那段（${stale.gap ? `${stale.gap.from}～${stale.gap.to}` : "?"}）沒拿到`
      : `收到 ${stale.count} 筆，畫面都沒變（${Math.round((Date.now() - stale.since) / 1000)} 秒）`;
    if (document.hidden && !CONFIG.backfillWhenHidden) return true; // 背景分頁：等切回來再處理（App 視窗縮小仍允許補讀）
    if (backfill.wanted || backfill.inFlight) return true;
    // 上一次補讀畫面完全沒變（1.7.0）：再補一次多半也一樣，直接等時機重整。
    if (!backfill.uselessLast) {
      if (requestBackfill(stale.reason)) return true;
      // 2.0.2：如果還沒用完每小時補讀配額、只是還在冷卻期內，就等冷卻結束再補讀，不直接逼重整。
      if (backfill.recent.length < CONFIG.backfillMaxPerHour) return true;
    }
    maybeReloadForStale(pageStatus); // 補讀用完次數，或補了沒用
    return true;
  }

  let reloadBlockedLogged = false;
  function maybeReloadForStale(pageStatus) {
    const canReload =
      CONFIG.staleReload &&
      pageStatus.startsWith("已同步") && // 有待上傳的東西時不重整，免得掉資料
      Date.now() > (window.__collabGuardIgnoreDomUntil || 0) + 5000 &&
      Date.now() - state.lastUserInputAt > 30_000 &&
      Date.now() - readReloadMark(STALE_RELOAD_KEY) > CONFIG.staleReloadCooldownMinutes * 60_000;
    if (!canReload) {
      if (!reloadBlockedLogged) {
        reloadBlockedLogged = true;
        logStaleEvent("補讀後還是收不到，等時機重整", { reason: stale.reason });
      }
      return;
    }
    logStaleEvent("補讀後還是收不到，自動重整", { reason: stale.reason });
    writeReloadMark(STALE_RELOAD_KEY, Date.now());
    saveScrollMarksBeforeReload();
    safeReload();
  }

  // ---- 4. 重複行螢光限流 --------------------------------------------------
  //
  // renderDuplicateLineHighlights 每次更新後 140ms 就跑一次，走過全文每一行，
  // 對每個要標記的重複項呼叫 getClientRects（每次都強迫瀏覽器重算版面），然後整層
  // 重建 —— 這就是螢光閃爍。限流成最多每 highlightMinGapMs 一次，標記還在，只是不再狂閃。
  //
  // 被跳過的那次一定補畫（1.3.0）：以前跳過就丟掉，等「下一次有變動」才重畫，你換完行
  // 如果沒人再動文件，螢光就一直停在舊的。現在間隔一到就補畫一次最新的狀態。
  //
  // 認得出它是因為它是具名函式而且頁面沒有壓縮。哪天作者改名或上壓縮，這段會自動
  // 失效（變成沒效果，不會壞）。
  const originalRaf = window.requestAnimationFrame;
  const originalSetTimeout = window.setTimeout;
  const originalClearTimeout = window.clearTimeout;
  let highlightTrailing = 0;
  let highlightDeferredCallback = null;

  // 2.1.0：判斷目前是否處於連續打字或中文 IME 組字狀態，回傳還要暫緩幾毫秒（0 = 立即執行）。
  // 剛用滑鼠點擊過（lastPointerAt > lastUserInputAt）且不在組字中，視為指標操作而非打字。
  function typingWaitMs(deferMs, maxDeferMs = 0, sinceLastRun = 0) {
    if (!(deferMs > 0)) return 0;
    if (state.composing) return Math.min(deferMs, 400);
    if (state.lastPointerAt > state.lastUserInputAt) return 0;
    if (!state.lastUserInputAt) return 0;
    const typingSince = Date.now() - state.lastUserInputAt;
    if (typingSince >= deferMs) return 0;
    if (maxDeferMs > 0 && sinceLastRun >= maxDeferMs) return 0;
    return Math.max(16, deferMs - typingSince);
  }

  // 2.1.0：攔截小幫手走 setTimeout 的重度具名排程，在打字／中文組字期間讓路，停手後自動補跑一次：
  //   - renderOutline：每敲字 260ms 就掃所有 h1/h2/h3 讀 innerText＋getComputedStyle 重建整欄 DOM
  //   - publishServerSnapshot：每 15 秒同步壓縮整份 Yjs 快照（數 MB Base64），錯開打字瞬間但不影響 180ms 即時同步
  //   - updateSearchMatches：開著搜尋列時每 150ms 全文掃描 quill.getText()
  let lastSnapBlockedLogAt = 0;
  const DEFERRED_TIMEOUT_RULES = {
    renderOutline: () => ({
      deferMs: CONFIG.typingOutlineDeferMs,
      maxDeferMs: 5000,
      skipWhenHidden: false,
      wrapOutlineScroll: CONFIG.guardOutlineScroll,
    }),
    publishServerSnapshot: () => ({
      deferMs: CONFIG.typingSnapshotDeferMs,
      maxDeferMs: 10000,
      skipWhenHidden: true,
      blockWhenNotReady: true,
    }),
    updateSearchMatches: () => ({ deferMs: CONFIG.typingSearchDeferMs, maxDeferMs: 3000, skipWhenHidden: false }),
  };
  const deferredTimers = new Map(); // outerId -> currentInnerId
  window.setTimeout = function (callback, delay) {
    const name = typeof callback === "function" ? callback.name : "";
    if (name && Object.prototype.hasOwnProperty.call(DEFERRED_TIMEOUT_RULES, name)) {
      const rule = DEFERRED_TIMEOUT_RULES[name]();
      if (rule.deferMs > 0 || rule.blockWhenNotReady || rule.wrapOutlineScroll) {
        const extraArgs = arguments.length > 2 ? Array.prototype.slice.call(arguments, 2) : [];
        const scheduledAt = Date.now();
        let outerId = 0;
        const invokeCallback = () => {
          if (rule.wrapOutlineScroll) {
            const snap = beforeOutlineRender();
            try {
              callback.apply(window, extraArgs);
            } finally {
              afterOutlineRender(snap);
            }
            return;
          }
          callback.apply(window, extraArgs);
        };
        const runOrDefer = () => {
          // 2.1.5：落後或尚未補讀完成時，絕不讓舊畫面壓成整份快照覆蓋伺服器。
          if (rule.blockWhenNotReady && !canNudgePush()) {
            deferredTimers.delete(outerId);
            const now = Date.now();
            if (now - lastSnapBlockedLogAt > 30_000) {
              lastSnapBlockedLogAt = now;
              logStaleEvent("略過整份快照上傳（頁面尚未補讀完成或落後）", { status: findStatusText() });
            }
            return;
          }
          if (rule.skipWhenHidden && document.hidden) {
            deferredTimers.delete(outerId);
            invokeCallback();
            return;
          }
          const wait = typingWaitMs(rule.deferMs, rule.maxDeferMs, Date.now() - scheduledAt);
          if (wait > 0) {
            const innerId = originalSetTimeout.call(window, runOrDefer, wait);
            deferredTimers.set(outerId, innerId);
            return;
          }
          deferredTimers.delete(outerId);
          invokeCallback();
        };
        outerId = originalSetTimeout.call(window, runOrDefer, delay);
        return outerId;
      }
    }
    return originalSetTimeout.apply(window, arguments);
  };
  window.clearTimeout = function (id) {
    if (deferredTimers.has(id)) {
      originalClearTimeout.call(window, deferredTimers.get(id));
      deferredTimers.delete(id);
    }
    return originalClearTimeout.call(window, id);
  };

  // 1.9.1＋2.1.0：捲動時 syncActiveOutlineItem／updateLineCopyButton 維持前緣立即＋連發節流；
  // 2.1.0 額外在打字／組字期間暫緩 updateLineCopyButton，消掉每敲一鍵的 5 次 offsetWidth 強制重排。
  const scrollUiThrottle = {
    syncActiveOutlineItem: { lastAt: 0, timer: 0, cb: null, deferTyping: false },
    updateLineCopyButton: { lastAt: 0, timer: 0, cb: null, deferTyping: true },
  };
  document.addEventListener("visibilitychange", () => {
    if (!document.hidden && highlightDeferredCallback) {
      const cb = highlightDeferredCallback;
      highlightDeferredCallback = null;
      window.requestAnimationFrame(cb);
    }
  });
  window.requestAnimationFrame = function (callback) {
    const name = callback && callback.name;
    if (name === "renderDuplicateLineHighlights") {
      if (document.hidden) {
        highlightDeferredCallback = callback;
        return originalRaf.call(window, function skippedHidden() {});
      }
      const now = Date.now();
      const since = now - state.lastHighlightAt;
      const waitMs = Math.max(
        since < CONFIG.highlightMinGapMs ? CONFIG.highlightMinGapMs - since : 0,
        typingWaitMs(CONFIG.highlightTypingDeferMs, CONFIG.highlightTypingMaxDeferMs, since),
      );
      if (waitMs > 0) {
        highlightDeferredCallback = callback;
        if (!highlightTrailing) {
          highlightTrailing = originalSetTimeout.call(
            window,
            () => {
              highlightTrailing = 0;
              const cb = highlightDeferredCallback;
              highlightDeferredCallback = null;
              if (cb) window.requestAnimationFrame(cb);
            },
            waitMs,
          );
        }
        return originalRaf.call(window, function skipped() {
          /* 這一輪跳過，間隔到了由上面的計時器補畫 */
        });
      }
      if (highlightTrailing) {
        originalClearTimeout.call(window, highlightTrailing);
        highlightTrailing = 0;
      }
      highlightDeferredCallback = null;
      state.lastHighlightAt = now;
      return originalRaf.call(window, function renderDuplicateLineHighlights(ts) {
        callback(ts);
        anchorHighlightMarks();
      });
    }
    if (CONFIG.scrollUiMinGapMs > 0 && name && Object.prototype.hasOwnProperty.call(scrollUiThrottle, name)) {
      if (document.hidden) return originalRaf.call(window, function skippedHiddenUi() {});
      const slot = scrollUiThrottle[name];
      const now = Date.now();
      const since = now - slot.lastAt;
      const typingWait = slot.deferTyping ? typingWaitMs(CONFIG.typingLineBtnDeferMs) : 0;
      const waitMs = Math.max(
        since < CONFIG.scrollUiMinGapMs ? CONFIG.scrollUiMinGapMs - since : 0,
        typingWait,
      );
      if (waitMs > 0) {
        slot.cb = callback;
        if (!slot.timer) {
          const flushSlot = () => {
            slot.timer = 0;
            const cb = slot.cb;
            if (!cb || document.hidden) {
              slot.cb = null;
              return;
            }
            const moreWait = slot.deferTyping ? typingWaitMs(CONFIG.typingLineBtnDeferMs) : 0;
            if (moreWait > 0) {
              slot.timer = originalSetTimeout.call(window, flushSlot, moreWait);
              return;
            }
            slot.cb = null;
            slot.lastAt = Date.now();
            originalRaf.call(window, cb);
          };
          slot.timer = originalSetTimeout.call(window, flushSlot, waitMs);
        }
        return originalRaf.call(window, function skippedScrollUi() {});
      }
      slot.lastAt = now;
      slot.cb = null;
      return originalRaf.call(window, callback);
    }
    return originalRaf.apply(window, arguments);
  };

  // ---- 4b. 螢光黏住那一行（1.3.0）------------------------------------------
  //
  // 頁面的螢光不是畫在文字上，是另一層用「當下的像素座標」放的色條。你在上面換行、
  // 文字往下移，色條還停在原本的像素位置，要等下一次重畫才跟上 —— 看起來就是螢光
  // 「沒黏著那行」。
  //
  // 這裡在頁面每次畫完後，記下每個色條屬於編輯器的哪一行（.ql-editor 底下的哪個元素）、
  // 離那行頂端多遠；之後編輯器一有變動，就照那行現在的位置把色條挪過去。行被刪掉的
  // 色條先藏起來，等下一次重畫。只移動色條，不碰文件內容（不改編輯器裡的任何元素，
  // 改了 Quill 會當成編輯、同步給所有人）。
  let anchoredMarks = [];
  let lastEditorLines = -1;
  let lastEditorHeight = -1;
  function anchorHighlightMarks() {
    anchoredMarks = [];
    try {
      const layer = document.getElementById("duplicateHighlightLayer");
      const editor = document.querySelector(".ql-editor");
      const page = document.querySelector(".doc-page");
      if (!layer || !editor || !page) return;
      lastEditorLines = editor.children.length;
      lastEditorHeight = editor.scrollHeight;
      const marks = Array.from(layer.children);
      if (!marks.length) return;
      const pageTop = page.getBoundingClientRect().top;
      const blocks = Array.from(editor.children);
      // 1.9.1：改為二分搜尋時按需量測 getBoundingClientRect，只量 log2(N) 個段落而非全文幾千段。
      const rangeCache = new Array(blocks.length);
      const blockRange = (idx) => {
        let pair = rangeCache[idx];
        if (!pair) {
          const r = blocks[idx].getBoundingClientRect();
          pair = [r.top - pageTop, r.bottom - pageTop];
          rangeCache[idx] = pair;
        }
        return pair;
      };
      for (const mark of marks) {
        const top = parseFloat(mark.style.top);
        if (!Number.isFinite(top)) continue;
        // 色條畫在文字底部往上 10px，用它中間那點找所屬的行（二分搜尋，行是由上往下排的）。
        const y = top + 4;
        let lo = 0;
        let hi = blocks.length - 1;
        let found = -1;
        while (lo <= hi) {
          const mid = (lo + hi) >> 1;
          const [topY, botY] = blockRange(mid);
          if (y < topY) hi = mid - 1;
          else if (y >= botY) lo = mid + 1;
          else {
            found = mid;
            break;
          }
        }
        if (found >= 0) {
          const [topY] = blockRange(found);
          anchoredMarks.push({ mark, block: blocks[found], offset: top - topY, lastTop: Math.round(top), hidden: false });
        }
      }
    } catch (e) {
      anchoredMarks = []; // 出錯就退回原本的行為
    }
  }

  let followPending = false;
  let followChildDirty = false;
  function followHighlightMarks(mutations) {
    if (!anchoredMarks.length) return;
    if (Array.isArray(mutations) && mutations.some((m) => m.type === "childList")) {
      followChildDirty = true;
    }
    if (followPending) return;
    followPending = true;
    originalRaf.call(window, () => {
      const hadChildChange = followChildDirty;
      followPending = false;
      followChildDirty = false;
      try {
        const editor = document.querySelector(".ql-editor");
        const page = document.querySelector(".doc-page");
        if (!editor || !page) return;
        const curLines = editor.children.length;
        const curHeight = editor.scrollHeight;
        // 2.1.0：單行內純改字（沒有增刪段落且編輯器高度沒變）不影響各行色條的垂直位置，
        // 直接略過避免每敲一個字就掃整份 anchoredMarks 做 getBoundingClientRect() 重排。
        if (!hadChildChange && curLines === lastEditorLines && curHeight === lastEditorHeight) {
          return;
        }
        lastEditorLines = curLines;
        lastEditorHeight = curHeight;
        const pageTop = page.getBoundingClientRect().top;
        // 1.9.1：兩段式讀寫（Batch Read → Batch Write），避免迴圈內交錯讀座標與寫 style.top 造成連鎖重排。
        const toHide = [];
        const toMove = [];
        for (const a of anchoredMarks) {
          if (!a.block.isConnected) {
            if (!a.hidden) {
              a.hidden = true;
              toHide.push(a.mark);
            }
            continue;
          }
          const want = Math.round(a.block.getBoundingClientRect().top - pageTop + a.offset);
          if (a.lastTop !== want) {
            a.lastTop = want;
            toMove.push([a.mark, want]);
          }
        }
        for (const mark of toHide) mark.style.visibility = "hidden";
        for (const [mark, want] of toMove) mark.style.top = `${want}px`;
      } catch (e) {
        /* 跟不上就等下一次重畫 */
      }
    });
  }
  {
    const editor = document.querySelector(".ql-editor");
    if (editor) {
      new MutationObserver(followHighlightMarks).observe(editor, { childList: true, subtree: true, characterData: true });
    }
  }

  // ---- 4c. 關掉拼字檢查的紅色波浪線（1.3.0）-----------------------------------
  //
  // 瀏覽器對可編輯區預設開拼字檢查，中文稿幾乎每行都被畫紅波浪。spellcheck 只是瀏覽器
  // 的顯示設定，不是文件內容，不會同步給別人。編輯器之外的便條紙也一起關。
  function disableSpellcheck() {
    if (!CONFIG.disableSpellcheck) return;
    for (const node of document.querySelectorAll(".ql-editor, #sideNoteInput")) {
      if (node.getAttribute("spellcheck") !== "false") node.setAttribute("spellcheck", "false");
    }
  }
  disableSpellcheck();
  setInterval(disableSpellcheck, 5000);

  // ---- 5. 捲動防跳 --------------------------------------------------------
  //
  // 頁面裡有十幾處會改 scrollTop，Quill 在遠端更新進來時也會動選取範圍，所以與其猜
  // 是誰幹的，不如攔住動作本身：**直接接管捲動容器的 scrollTop 設定子**。
  //
  // 這樣分得乾乾淨淨 —— 使用者用滾輪、觸控、拖捲軸捲動「不會」經過這個設定子，只有
  // 程式碼指派 scrollTop 才會。第一版用「距離上次使用者捲動幾毫秒」來猜，結果實測
  // 直接失敗：程式的跳動正好就發生在使用者剛捲完那一瞬間，被誤判成使用者自己捲的。
  function findScroller() {
    let node = document.querySelector(".ql-editor");
    while (node && node !== document.body) {
      const style = getComputedStyle(node);
      if (/(auto|scroll)/.test(style.overflowY) && node.scrollHeight > node.clientHeight) return node;
      node = node.parentElement;
    }
    return document.scrollingElement || document.documentElement;
  }

  // 哪些動作算「使用者自己在捲」：滾輪、觸控、拖捲軸、方向鍵。
  //
  // 這裡要很小心地跟「使用者按了一個會捲動的按鈕」分開。第一版把所有 mousedown 和
  // 所有 keydown 都當成使用者在捲，結果點「找下一個重複」那種按鈕時，mousedown 先
  // 讓防跳進入警戒，接著程式要捲到目標行就被擋掉 —— 按鈕看起來整個壞掉。左邊分頁
  // 點標題跳行、Home/End 也一起遭殃。
  //
  // 所以分成兩種：點在控制項上（按鈕、連結、輸入框、分頁清單）是「我要它捲」，
  // 反而要替接下來的程式捲動開綠燈；點在別處才是「我自己在捲」。
  const CONTROL_SELECTOR =
    'button, a, [role="button"], input, select, label, .outline-list, .line-action-bar, .quick-panel';
  const SCROLL_INTENT_KEYS = ["ArrowUp", "ArrowDown", "PageUp", "PageDown", " ", "Spacebar"];

  function markUserScroll() {
    state.lastUserScrollAt = Date.now();
    // 使用者一旦自己捲動，先前因為點按鈕／敲鍵開的綠燈立刻取消。
    // 沒有這一行，點完按鈕或打完字的 1.5 秒內，遠端更新造成的跳動會整個放行 ——
    // 而「打完字往下捲就被拉回去」正好發生在那個空窗期。
    state.allowScrollUntil = 0;
  }
  function allowProgrammaticScrollBriefly() {
    state.allowScrollUntil = Date.now() + 1200;
  }

  ["wheel", "touchmove"].forEach((type) =>
    window.addEventListener(type, markUserScroll, { passive: true, capture: true }),
  );
  window.addEventListener(
    "mousedown",
    (e) => {
      state.lastPointerAt = Date.now();
      state.composing = false;
      if (state.composingInEditor) {
        state.composingInEditor = false;
        syncAlertFrame();
      }
      const onControl = e.target instanceof Element && e.target.closest(CONTROL_SELECTOR);
      if (onControl) allowProgrammaticScrollBriefly();
      else markUserScroll(); // 拖捲軸、點編輯區都算自己捲
    },
    { passive: true, capture: true },
  );
  window.addEventListener(
    "keydown",
    (e) => {
      const trusted = ALLOW_UNTRUSTED_KEYS_FOR_TEST || e.isTrusted;
      if (trusted && isDocEditableTarget(e.target) && isKeyboardInputKey(e)) {
        state.lastKeyboardEditAt = Date.now();
        syncAlertFrame();
      }
      if (SCROLL_INTENT_KEYS.includes(e.key)) {
        // 方向鍵、PageUp/Down、空白鍵是「我自己在捲」。這裡不能同時記成「正在打字」，
        // 否則打字豁免（400ms 內放行程式捲動）會把方向鍵捲動之後的跳動一起放過去。
        markUserScroll();
        return;
      }
      state.lastUserInputAt = Date.now();
      allowProgrammaticScrollBriefly(); // Home/End、快捷鍵、搜尋 Enter 都要讓它捲
    },
    { capture: true },
  );
  window.addEventListener("input", () => { state.lastUserInputAt = Date.now(); }, { capture: true });
  window.addEventListener("compositionstart", (e) => {
    state.composing = true;
    state.lastUserInputAt = Date.now();
    if ((ALLOW_UNTRUSTED_KEYS_FOR_TEST || e.isTrusted) && isDocEditableTarget(e.target)) {
      state.composingInEditor = true;
      state.lastKeyboardEditAt = Date.now();
      syncAlertFrame();
    }
  }, { capture: true });
  window.addEventListener("compositionupdate", (e) => {
    state.composing = true;
    state.lastUserInputAt = Date.now();
    if ((ALLOW_UNTRUSTED_KEYS_FOR_TEST || e.isTrusted) && isDocEditableTarget(e.target)) {
      state.composingInEditor = true;
      state.lastKeyboardEditAt = Date.now();
      syncAlertFrame();
    }
  }, { capture: true });
  window.addEventListener("compositionend", (e) => {
    state.composing = false;
    state.composingInEditor = false;
    state.lastUserInputAt = Date.now();
    if ((ALLOW_UNTRUSTED_KEYS_FOR_TEST || e.isTrusted) && isDocEditableTarget(e.target)) {
      state.lastKeyboardEditAt = Date.now();
      syncAlertFrame();
    }
  }, { capture: true });
  window.addEventListener("blur", () => {
    state.composing = false;
    state.composingInEditor = false;
    state.lastKeyboardEditAt = 0;
    syncAlertFrame();
  });

  // 現在該不該擋：使用者剛剛自己捲過、而且不是正在打字（打字時跳到游標是正常行為）。
  function shouldBlockProgrammaticScroll(from, to) {
    // 使用者剛按了按鈕或敲了導覽鍵：那是「請你捲過去」，不是要擋的跳動。
    if (Date.now() < state.allowScrollUntil) return false;
    if (Math.abs(to - from) < CONFIG.scrollGuardMinJumpPx) return false;
    if (Date.now() - state.lastUserInputAt < 400) return false;
    return Date.now() - state.lastUserScrollAt < CONFIG.scrollGuardMs;
  }

  const scrollTopDescriptor =
    Object.getOwnPropertyDescriptor(Element.prototype, "scrollTop") ||
    Object.getOwnPropertyDescriptor(HTMLElement.prototype, "scrollTop");

  function guardScroller(node) {
    if (!node || node.__collabGuardPatched || !scrollTopDescriptor) return;
    node.__collabGuardPatched = true;
    Object.defineProperty(node, "scrollTop", {
      configurable: true,
      get() {
        return scrollTopDescriptor.get.call(this);
      },
      set(value) {
        const from = scrollTopDescriptor.get.call(this);
        if (shouldBlockProgrammaticScroll(from, Number(value) || 0)) {
          state.blockedScrolls += 1;
          if (CONFIG.debugScroll) {
            console.warn("[守門員] 擋下程式捲動", { from, to: value }, new Error("來源").stack);
          }
          return; // 不動，使用者停在原地
        }
        scrollTopDescriptor.set.call(this, value);
      },
    });
  }

  // ---- 5b. 文件分頁（#outlineList）捲動防跳與錨點維持（2.1.7）----------------
  // 小幫手每次 text-change 後 260ms 都會執行 el.outlineList.innerHTML = "" 整欄重建，
  // 且未保存／還原 scrollTop：清空期間重排、短暫空標題、上方插入新標題、焦點拉動或自動
  // 重整都會讓左欄定期往上跳或歸零。這裡獨立於 .workspace 維護左欄基準位置與可視錨點，
  // 只放行真正的使用者操作（滾輪／觸控／拖捲軸／導覽鍵），其餘一律擋下或拉回。
  const OUTLINE_SCROLL_KEYS = new Set([
    "ArrowUp",
    "ArrowDown",
    "PageUp",
    "PageDown",
    "Home",
    "End",
    " ",
    "Spacebar",
  ]);
  const outlineScroll = {
    list: null,
    observer: null,
    lastUserAt: 0,
    pointerDown: false,
    savedTop: 0,
    anchor: null,
    restoring: false,
    lastRestoreAt: 0,
    lastRestoreTop: 0,
    pendingRaf: 0,
    pendingSnapshot: null,
    reloadRestoring: false,
  };

  function rawGetScrollTop(node) {
    return scrollTopDescriptor && node ? scrollTopDescriptor.get.call(node) : 0;
  }

  function rawSetScrollTop(node, value) {
    if (scrollTopDescriptor && node) scrollTopDescriptor.set.call(node, value);
  }

  function getOutlineList() {
    return document.getElementById("outlineList") || document.querySelector(".outline-list");
  }

  function isOutlineUserScrolling(now = Date.now()) {
    return outlineScroll.pointerDown || (outlineScroll.lastUserAt > 0 && now - outlineScroll.lastUserAt < 700);
  }

  function recordBlockedOutlineScroll(reason, detail) {
    state.blockedOutlineScrolls += 1;
    publicState.blockedOutlineScrolls = state.blockedOutlineScrolls;
    if (CONFIG.debugScroll) {
      console.warn(`[守門員] 擋下左欄捲動（${reason}）`, detail || "", new Error("來源").stack);
    }
  }

  function captureOutlineAnchor(list, top) {
    const items = list.querySelectorAll(".outline-item");
    if (!items.length) return null;
    let idx = -1;
    for (let i = 0; i < items.length; i += 1) {
      if (items[i].offsetTop + items[i].offsetHeight > top + 0.5) {
        idx = i;
        break;
      }
    }
    if (idx < 0) idx = items.length - 1;
    const item = items[idx];
    const textOf = (el) => (el ? (el.textContent || "").trim() : "");
    return {
      top,
      index: idx,
      total: items.length,
      text: textOf(item),
      prevText: idx > 0 ? textOf(items[idx - 1]) : "",
      nextText: idx + 1 < items.length ? textOf(items[idx + 1]) : "",
      offsetInItem: top - item.offsetTop,
    };
  }

  function resolveOutlineTargetTop(list, savedTop, anchor) {
    const items = list.querySelectorAll(".outline-item");
    if (!items.length) return null;
    const maxTop = Math.max(0, list.scrollHeight - list.clientHeight);
    const clamp = (v) => Math.min(maxTop, Math.max(0, v));
    if (anchor && anchor.text) {
      const textOf = (el) => (el ? (el.textContent || "").trim() : "");
      if (anchor.index >= 0 && anchor.index < items.length) {
        const same = items[anchor.index];
        const samePrev = anchor.index > 0 ? textOf(items[anchor.index - 1]) : "";
        const sameNext = anchor.index + 1 < items.length ? textOf(items[anchor.index + 1]) : "";
        if (textOf(same) === anchor.text && samePrev === anchor.prevText && sameNext === anchor.nextText) {
          return clamp(same.offsetTop + anchor.offsetInItem);
        }
      }
      // 僅於鄰近索引 ±20 內尋找同文字項目，避免跨日同名標題（例如兩個 ==== 07 ====）誤跳回前一天。
      const lo = Math.max(0, anchor.index - 20);
      const hi = Math.min(items.length - 1, anchor.index + 20);
      let bestIdx = -1;
      let bestScore = -Infinity;
      for (let j = lo; j <= hi; j += 1) {
        if (textOf(items[j]) !== anchor.text) continue;
        const prevMatch = anchor.prevText && j > 0 && textOf(items[j - 1]) === anchor.prevText ? 1 : 0;
        const nextMatch = anchor.nextText && j + 1 < items.length && textOf(items[j + 1]) === anchor.nextText ? 1 : 0;
        const score = (prevMatch + nextMatch) * 100 - Math.abs(j - anchor.index);
        if (score > bestScore) {
          bestScore = score;
          bestIdx = j;
        }
      }
      if (bestIdx >= 0) {
        return clamp(items[bestIdx].offsetTop + anchor.offsetInItem);
      }
    }
    return clamp(savedTop);
  }

  function applyOutlineRestore(list, targetTop, countAsBlocked, reason, fromTop) {
    if (!list || !scrollTopDescriptor || !Number.isFinite(targetTop)) return;
    const cur = rawGetScrollTop(list);
    if (Math.abs(cur - targetTop) < 1) return;
    outlineScroll.restoring = true;
    outlineScroll.lastRestoreAt = Date.now();
    outlineScroll.lastRestoreTop = targetTop;
    try {
      rawSetScrollTop(list, targetTop);
    } finally {
      outlineScroll.restoring = false;
    }
    if (countAsBlocked) {
      recordBlockedOutlineScroll(reason, { from: fromTop ?? cur, to: targetTop });
    }
  }

  function beforeOutlineRender() {
    if (!CONFIG.guardOutlineScroll) return null;
    const list = getOutlineList();
    if (!list || !scrollTopDescriptor) return null;
    if (list !== outlineScroll.list) attachOutlineList(list);
    if (list.clientHeight === 0) {
      return {
        list,
        savedTop: outlineScroll.savedTop,
        anchor: outlineScroll.anchor,
        userAtStart: isOutlineUserScrolling(),
      };
    }
    const curTop = rawGetScrollTop(list);
    const hasItems = list.querySelectorAll(".outline-item").length > 0;
    const userScrolling = isOutlineUserScrolling();
    if (hasItems && !outlineScroll.reloadRestoring && (userScrolling || (outlineScroll.savedTop === 0 && curTop > 0))) {
      outlineScroll.savedTop = curTop;
      outlineScroll.anchor = captureOutlineAnchor(list, curTop);
    }
    const snapTop = hasItems && !outlineScroll.reloadRestoring ? curTop : outlineScroll.savedTop;
    const snapAnchor =
      hasItems && !outlineScroll.reloadRestoring
        ? captureOutlineAnchor(list, curTop)
        : outlineScroll.anchor;
    if (hasItems && curTop > 0 && !outlineScroll.reloadRestoring) {
      outlineScroll.savedTop = curTop;
      outlineScroll.anchor = snapAnchor;
    }
    return {
      list,
      savedTop: snapTop,
      anchor: snapAnchor,
      userAtStart: userScrolling,
    };
  }

  function afterOutlineRender(snap, opts = {}) {
    if (!CONFIG.guardOutlineScroll || !snap || !snap.list) return;
    const list = snap.list;
    if (snap.userAtStart || isOutlineUserScrolling()) {
      if (list.clientHeight > 0 && list.querySelectorAll(".outline-item").length > 0) {
        const cur = rawGetScrollTop(list);
        outlineScroll.savedTop = cur;
        outlineScroll.anchor = captureOutlineAnchor(list, cur);
      }
      return;
    }
    if (list.clientHeight === 0) return;
    if (!list.querySelectorAll(".outline-item").length) return;
    const want = resolveOutlineTargetTop(list, snap.savedTop, snap.anchor);
    if (want === null) return;
    const cur = rawGetScrollTop(list);
    if (Math.abs(cur - want) >= 1) {
      applyOutlineRestore(list, want, Boolean(opts.countAsBlocked), opts.reason || "大綱重建", cur);
    }
    outlineScroll.savedTop = want;
    outlineScroll.anchor = captureOutlineAnchor(list, want);
    if (!opts.skipRaf) {
      outlineScroll.pendingSnapshot = { list, savedTop: want, anchor: outlineScroll.anchor };
      if (!outlineScroll.pendingRaf) {
        outlineScroll.pendingRaf = originalRaf.call(window, () => {
          outlineScroll.pendingRaf = 0;
          const pending = outlineScroll.pendingSnapshot;
          outlineScroll.pendingSnapshot = null;
          if (!pending || isOutlineUserScrolling()) return;
          const pList = pending.list;
          if (!pList.isConnected || pList.clientHeight === 0) return;
          if (!pList.querySelectorAll(".outline-item").length) return;
          const pWant = resolveOutlineTargetTop(pList, pending.savedTop, pending.anchor);
          if (pWant === null) return;
          const pCur = rawGetScrollTop(pList);
          if (Math.abs(pCur - pWant) >= 1) {
            applyOutlineRestore(pList, pWant, false, "大綱重建補驗", pCur);
          }
          outlineScroll.savedTop = pWant;
          outlineScroll.anchor = captureOutlineAnchor(pList, pWant);
        });
      }
    }
  }

  function restoreOutlineIfCollapsedBack() {
    if (!CONFIG.guardOutlineScroll) return;
    const list = outlineScroll.list || getOutlineList();
    if (!list || list.clientHeight === 0 || outlineScroll.savedTop <= 0) return;
    if (isOutlineUserScrolling()) return;
    if (!list.querySelectorAll(".outline-item").length) return;
    const cur = rawGetScrollTop(list);
    const want = resolveOutlineTargetTop(list, outlineScroll.savedTop, outlineScroll.anchor);
    if (want !== null && Math.abs(cur - want) >= 1) {
      applyOutlineRestore(list, want, false, "面板展開還原", cur);
      outlineScroll.savedTop = want;
      outlineScroll.anchor = captureOutlineAnchor(list, want);
    }
  }

  function attachOutlineList(list) {
    if (!CONFIG.guardOutlineScroll || !list || !scrollTopDescriptor) return;
    if (outlineScroll.list === list && list.__collabGuardOutlinePatched) return;
    if (outlineScroll.observer) {
      outlineScroll.observer.disconnect();
      outlineScroll.observer = null;
    }
    outlineScroll.list = list;
    const initialTop = rawGetScrollTop(list);
    if (initialTop > 0 && !outlineScroll.reloadRestoring) {
      outlineScroll.savedTop = initialTop;
      outlineScroll.anchor = captureOutlineAnchor(list, initialTop);
    }

    if (!list.__collabGuardOutlinePatched) {
      list.__collabGuardOutlinePatched = true;
      Object.defineProperty(list, "scrollTop", {
        configurable: true,
        get() {
          return rawGetScrollTop(this);
        },
        set(value) {
          const from = rawGetScrollTop(this);
          const to = Number(value) || 0;
          if (
            CONFIG.guardOutlineScroll &&
            !outlineScroll.restoring &&
            !isOutlineUserScrolling() &&
            Math.abs(to - from) >= CONFIG.outlineScrollGuardMinJumpPx
          ) {
            recordBlockedOutlineScroll("scrollTop 指派", { from, to });
            return;
          }
          rawSetScrollTop(this, value);
        },
      });

      const markOutlineUser = () => {
        outlineScroll.lastUserAt = Date.now();
      };
      ["wheel", "touchstart", "touchmove"].forEach((type) =>
        list.addEventListener(type, markOutlineUser, { passive: true, capture: true }),
      );
      const onOutlinePointerDown = (e) => {
        // 只認直接點在 #outlineList 本身（捲軸軌道／滑塊／上下鈕），排除點擊子項 .outline-item。
        if (e.target === list) {
          outlineScroll.pointerDown = true;
          outlineScroll.lastUserAt = Date.now();
        }
      };
      list.addEventListener("pointerdown", onOutlinePointerDown, { passive: true, capture: true });
      list.addEventListener("mousedown", onOutlinePointerDown, { passive: true, capture: true });
      list.addEventListener(
        "keydown",
        (e) => {
          if (OUTLINE_SCROLL_KEYS.has(e.key)) {
            outlineScroll.lastUserAt = Date.now();
          }
        },
        { capture: true },
      );
      list.addEventListener(
        "scroll",
        () => {
          if (!CONFIG.guardOutlineScroll || outlineScroll.restoring) return;
          const now = Date.now();
          const curTop = rawGetScrollTop(list);
          if (now - outlineScroll.lastRestoreAt < 50 && Math.abs(curTop - outlineScroll.lastRestoreTop) < 2) {
            return;
          }
          if (list.clientHeight === 0) return;
          if (!list.querySelectorAll(".outline-item").length) return;
          if (isOutlineUserScrolling(now)) {
            outlineScroll.reloadRestoring = false;
            outlineScroll.savedTop = curTop;
            outlineScroll.anchor = captureOutlineAnchor(list, curTop);
            return;
          }
          if (outlineScroll.reloadRestoring) return;
          if (outlineScroll.savedTop <= 0) {
            if (curTop > 0) {
              outlineScroll.savedTop = curTop;
              outlineScroll.anchor = captureOutlineAnchor(list, curTop);
            }
            return;
          }
          const want = resolveOutlineTargetTop(list, outlineScroll.savedTop, outlineScroll.anchor);
          if (want === null) return;
          const maxTop = Math.max(0, list.scrollHeight - list.clientHeight);
          if (Math.abs(curTop - want) >= CONFIG.outlineScrollGuardMinJumpPx) {
            applyOutlineRestore(list, want, true, "原生跳動", curTop);
          } else if (curTop === maxTop && outlineScroll.savedTop > maxTop) {
            outlineScroll.savedTop = curTop;
            outlineScroll.anchor = captureOutlineAnchor(list, curTop);
          }
        },
        { passive: true },
      );
    }

    const observer = new MutationObserver(() => {
      if (!CONFIG.guardOutlineScroll || outlineScroll.restoring) return;
      if (list.clientHeight === 0) return;
      if (!list.querySelectorAll(".outline-item").length) return;
      if (isOutlineUserScrolling()) {
        const cur = rawGetScrollTop(list);
        outlineScroll.savedTop = cur;
        outlineScroll.anchor = captureOutlineAnchor(list, cur);
        return;
      }
      if (outlineScroll.savedTop <= 0) return;
      const want = resolveOutlineTargetTop(list, outlineScroll.savedTop, outlineScroll.anchor);
      if (want === null) return;
      const cur = rawGetScrollTop(list);
      if (Math.abs(cur - want) >= 1) {
        applyOutlineRestore(list, want, false, "大綱變動還原", cur);
        outlineScroll.savedTop = want;
        outlineScroll.anchor = captureOutlineAnchor(list, want);
      }
    });
    observer.observe(list, { childList: true });
    outlineScroll.observer = observer;
  }

  function saveScrollMarksBeforeReload() {
    try {
      if (scroller) sessionStorage.setItem(SCROLL_MARK_KEY, String(scroller.scrollTop));
    } catch (e) {
      /* 存不進去只是重整後回到頁首 */
    }
    try {
      const list = getOutlineList();
      const cur = list && list.clientHeight > 0 ? rawGetScrollTop(list) : 0;
      const top = cur > 0 ? cur : outlineScroll.savedTop;
      if (top > 0) sessionStorage.setItem(OUTLINE_SCROLL_MARK_KEY, String(Math.round(top)));
      else sessionStorage.removeItem(OUTLINE_SCROLL_MARK_KEY);
    } catch (e) {
      /* 存不進去只是重整後左欄回到頁首 */
    }
  }

  if (CONFIG.guardOutlineScroll) {
    const endOutlinePointer = () => {
      if (outlineScroll.pointerDown) {
        outlineScroll.pointerDown = false;
        outlineScroll.lastUserAt = Date.now();
      }
    };
    window.addEventListener("pointerup", endOutlinePointer, { passive: true, capture: true });
    window.addEventListener("mouseup", endOutlinePointer, { passive: true, capture: true });
    window.addEventListener("blur", endOutlinePointer);
    attachOutlineList(getOutlineList());
    const mainLayout = document.querySelector(".main");
    if (mainLayout) {
      new MutationObserver(() => {
        if (!mainLayout.classList.contains("outline-collapsed")) {
          restoreOutlineIfCollapsedBack();
          originalRaf.call(window, restoreOutlineIfCollapsedBack);
        }
      }).observe(mainLayout, { attributes: true, attributeFilter: ["class"] });
    }
    document.addEventListener("visibilitychange", () => {
      if (!document.hidden) {
        restoreOutlineIfCollapsedBack();
        originalRaf.call(window, restoreOutlineIfCollapsedBack);
      }
    });
  }

  let scroller = findScroller();
  guardScroller(scroller);
  setInterval(() => {
    const next = findScroller();
    if (next !== scroller) {
      scroller = next;
      guardScroller(scroller);
    }
    if (CONFIG.guardOutlineScroll) {
      const nextOutline = getOutlineList();
      if (nextOutline && nextOutline !== outlineScroll.list) {
        attachOutlineList(nextOutline);
      }
    }
  }, 5000);

  // scrollIntoView 不經過 scrollTop，單獨擋一次：遠端更新後把游標捲回視野就是走這條。
  const originalScrollIntoView = Element.prototype.scrollIntoView;
  Element.prototype.scrollIntoView = function (...args) {
    if (
      CONFIG.guardOutlineScroll &&
      outlineScroll.list &&
      outlineScroll.list.contains(this) &&
      !isOutlineUserScrolling()
    ) {
      recordBlockedOutlineScroll("scrollIntoView");
      return;
    }
    if (
      scroller &&
      scroller.contains(this) &&
      shouldBlockProgrammaticScroll(0, CONFIG.scrollGuardMinJumpPx) // 只看「使用者剛捲過且沒在打字」
    ) {
      state.blockedScrolls += 1;
      if (CONFIG.debugScroll) console.warn("[守門員] 擋下 scrollIntoView", new Error("來源").stack);
      return;
    }
    return originalScrollIntoView.apply(this, args);
  };

  // ---- 6. 版面修正 --------------------------------------------------------
  function applyLayoutFixes() {
    const rules = [];

    if (CONFIG.fixQuickPanelLayout) {
      // 2.1.2：Chrome 調大字級或啟用最小字級（含 80% 縮放觸發最小字級）時，右側快捷鍵面板出現三類跑版：
      //  1. .quick-insert-btn 未指定 font-size 直接繼承根字級（大字級可膨到 20–24px），且 .quick-insert-label 寫死
      //     white-space:nowrap、.quick-insert-key 寫死寬 34px，導致「【合成深度報導】」「【健康管理師 合成甲】」撞上 F9/F12、
      //     F10–F12/TXT 撐破按鍵框；
      //  2. .quick-panel-footer 是 display:grid 卻沒寫 grid-template-columns:minmax(0,1fr)，內部 .auto-txt-panel
      //     （「自動載入 TXT」＋「更換資料夾」）min-content 寬度超過 226px，把整個 footer 欄撐出視窗右緣，連帶讓
      //     「匯入記事本 TXT」與「3 人在線」一起被右緣裁切；
      //  3. .quick-panel-footer 原為 position:fixed，矮視窗捲動時會浮在「分隔線」上方遮蓋，且寬度與捲軸不同步。
      // 改以螢幕寬度自適應欄寬（桌機微幅放寬至 clamp(256px,21vw,284px)，窄窗維持 220px）、footer 改為面板內
      // position:sticky 貼底＋minmax(0,1fr) 鎖定寬度、按鈕與各列允許自適應高度與安全折行，並全程限定 @media screen
      // 避開列印樣式與 .quick-panel-collapsed 收合狀態。
      rules.push(
        ":root{--cg-quick-panel-w:clamp(256px,21vw,284px)}",
        "@media screen{" +
          ".main:not(.outline-collapsed):not(.quick-panel-collapsed){grid-template-columns:220px minmax(0,1fr) var(--cg-quick-panel-w) !important}" +
          ".outline-item{height:auto !important;min-height:34px !important}" +
          ".main:not(.quick-panel-collapsed) .quick-panel{display:flex !important;flex-direction:column !important;overflow-y:auto !important;overflow-x:hidden !important;padding:0 12px !important}" +
          ".main:not(.quick-panel-collapsed) .quick-panel-header{flex:0 0 auto !important;padding:14px 4px 8px !important;margin-bottom:0 !important}" +
          ".main:not(.quick-panel-collapsed) .quick-panel-inner{flex:1 0 auto !important;display:flex !important;flex-direction:column !important;gap:8px !important;min-width:0 !important;padding-bottom:0 !important}" +
          ".quick-panel-footer{position:sticky !important;bottom:0 !important;left:auto !important;right:auto !important;z-index:4 !important;width:100% !important;max-width:100% !important;min-width:0 !important;margin-top:auto !important;padding:10px 0 14px !important;background:#f7f8fa !important;display:grid !important;grid-template-columns:minmax(0,1fr) !important;gap:8px !important;box-sizing:border-box !important}" +
          ".quick-insert-btn{width:100% !important;max-width:100% !important;min-width:0 !important;height:auto !important;min-height:40px !important;display:grid !important;grid-template-columns:minmax(0,1fr) auto !important;align-items:center !important;column-gap:8px !important;padding:8px 10px !important;font-size:14px !important;line-height:1.35 !important;box-sizing:border-box !important}" +
          ".quick-insert-btn.bracket-align{padding-left:4px !important;padding-right:10px !important}" +
          ".quick-insert-btn.bracket-align .quick-insert-label{transform:none !important}" +
          ".quick-insert-label{width:100% !important;min-width:0 !important;max-width:100% !important;white-space:normal !important;overflow-wrap:anywhere !important;word-break:break-word !important;overflow:hidden !important;text-align:left !important}" +
          ".social-note-btn .quick-insert-label{white-space:normal !important;overflow-wrap:anywhere !important;overflow:hidden !important;font-size:13px !important;letter-spacing:-0.2px !important}" +
          ".quick-insert-key{width:auto !important;min-width:34px !important;height:auto !important;min-height:22px !important;padding:2px 6px !important;line-height:1.15 !important;white-space:nowrap !important;justify-self:end !important;box-sizing:border-box !important}" +
          ".notepad-import-btn{height:auto !important;min-height:40px !important;width:100% !important;max-width:100% !important;box-sizing:border-box !important}" +
          ".auto-txt-panel{height:auto !important;min-height:40px !important;width:100% !important;max-width:100% !important;min-width:0 !important;display:flex !important;flex-wrap:wrap !important;align-items:center !important;justify-content:space-between !important;gap:5px 6px !important;padding:6px 8px !important;box-sizing:border-box !important}" +
          ".auto-txt-toggle-row{flex:1 1 auto !important;min-width:0 !important;gap:5px !important;white-space:nowrap !important}" +
          ".auto-txt-toggle-row input{flex:0 0 auto !important}" +
          ".auto-txt-folder-row{flex:0 0 auto !important;margin-left:auto !important;max-width:100% !important}" +
          ".auto-txt-folder-row button{height:auto !important;min-height:28px !important;padding:2px 7px !important;max-width:100% !important;line-height:1.2 !important;white-space:nowrap !important;box-sizing:border-box !important}" +
          ".sync-status-badge{width:100% !important;max-width:100% !important;min-width:0 !important;height:auto !important;min-height:36px !important;flex-wrap:wrap !important;gap:4px 7px !important;padding:7px 9px !important;box-sizing:border-box !important}" +
          "#syncStatusBadgeText{min-width:0 !important;overflow-wrap:anywhere !important}" +
          ".sync-online-count{flex:0 0 auto !important;margin-left:auto !important;white-space:nowrap !important}" +
          ".unfreeze-text-btn{height:auto !important;min-height:28px !important;padding:3px 9px !important}" +
        "}",
        "@media screen and (max-width:860px){" +
          ".main:not(.outline-collapsed):not(.quick-panel-collapsed){grid-template-columns:150px minmax(0,1fr) 220px !important}" +
          ".main:not(.quick-panel-collapsed) .quick-panel{padding:0 8px !important}" +
          ".main:not(.quick-panel-collapsed) .quick-panel-header{padding:10px 4px 8px !important}" +
          ".quick-panel-footer{padding:8px 0 10px !important}" +
        "}",
      );
    }

    if (CONFIG.fixOutlineCollapse) {
      // 他的 CSS 把收合後的欄寬寫成跟展開時一模一樣：
      //   .main                   { grid-template-columns: 220px minmax(0,1fr) clamp(235px,20vw,250px) }
      //   .main.outline-collapsed { grid-template-columns: 220px minmax(0,1fr) clamp(235px,20vw,250px) }
      // 所以按漢堡只會把標題和清單 display:none，那 220px 的空欄還杵在那裡 ——
      // 看起來就像「按了沒反應」。右邊快捷面板的收合有把欄寬改成 42px，所以是好的。
      //
      // 兩邊可以各自收合，所以**四種組合都要寫**。第一版只寫了左邊收合那一種，
      // 結果把第三欄寫死成展開寬度：兩邊同時收合時，右邊會被這條規則蓋回去、縮不了。
      // 三個 class 的選擇器比兩個 class 的更具體，所以組合那條會贏。
      rules.push(
        "@media screen{" +
          ".main.outline-collapsed:not(.quick-panel-collapsed){grid-template-columns:42px minmax(0,1fr) var(--cg-quick-panel-w,clamp(235px,20vw,250px)) !important}" +
          ".main.outline-collapsed.quick-panel-collapsed{grid-template-columns:42px minmax(0,1fr) 42px !important}" +
          // 欄寬縮到 42px 之後，他原本的內距（左右各 10px + 標題列 4px）只留 14px，
          // 塞不下 30px 的漢堡按鈕。照他右邊面板收合時的做法：內距縮小、按鈕置中。
          ".main.outline-collapsed .outline-panel{padding:16px 5px !important}" +
          ".main.outline-collapsed .outline-header{padding:0 !important;justify-content:center !important}" +
        "}",
        "@media screen and (max-width:860px){" +
          ".main.outline-collapsed:not(.quick-panel-collapsed){grid-template-columns:42px minmax(0,1fr) 220px !important}" +
          ".main.outline-collapsed.quick-panel-collapsed{grid-template-columns:42px minmax(0,1fr) 42px !important}" +
        "}",
      );
    }

    if (CONFIG.compactLineButtons) {
      // 行動作按鈕變窄，左邊空白才塞得下整排 —— 塞得下，他自己的程式就會把它放在
      // 文字左邊，不會退而求其次壓在文字上。治本的一半。
      // 2.1.1：補上 white-space:nowrap，避免 Chrome 80% 縮放觸發最小字級時「複製」兩字折行。
      rules.push(
        ".line-copy-btn{min-width:34px !important;padding:0 6px !important;font-size:12px !important;white-space:nowrap !important}",
        ".line-duplicate-nav-btn{min-width:28px !important;padding:0 4px !important;white-space:nowrap !important}",
        ".line-search-btn,.line-heading-btn{min-width:28px !important;padding:0 4px !important;white-space:nowrap !important}",
      );
    }

    if (CONFIG.fixToolbarLayout) {
      // 2.1.1／2.1.2：Chrome 縮放或調大最小字級（繁中 Chrome 80% → 15 CSS px、大字級設定 → 16–18+ CSS px）下，
      // 固定像素寬高的 Quill 工具列項目會塞不下相對放大的文字，導致：
      //  1. 段落樣式下拉（.ql-picker.ql-header，「一般 (F1)」）折成兩行並向下溢出工具列底線；
      //  2. 文字大小輸入框（.font-size-control input[type=number]，寬 45px 高 24px）右側又被瀏覽器原生上下箭頭佔走
      //     約 16px，數字偏左擠壓甚至爆框，且左右 -/+ 鈕吃到 Quill Snow 的 float:left SVG 偏移；
      //  3. 「儲存」等含文字按鈕吃回 Quill Snow 的固定寬（28px）或 float:left SVG，文字下沉並向右溢出壓到「☰ 房間」；
      //  4. 站內搜尋列（.search-panel）計數欄寫死 32px，大字級會撞上箭頭鈕；
      //  5. 窄視窗工具列換行時若高度寫死，第二排會壓到下方文件區。
      // 只修工具列容器高度、.ql-formats 群組對齊、文字型下拉（排除色彩／圖示下拉）、文字大小控制組、
      // 有文字標籤的按鈕（不動純圖示鈕）與站內搜尋列。
      rules.push(
        "#toolbar{height:auto !important;max-height:none !important;min-height:42px !important}",
        "#toolbar .ql-formats{display:inline-flex !important;align-items:center !important;vertical-align:middle !important;flex-wrap:nowrap !important;flex-shrink:0 !important;width:auto !important}",
        "#toolbar .ql-formats::after{display:none !important;content:none !important}",
        "#toolbar .ql-picker:not(.ql-icon-picker):not(.ql-color-picker){width:auto !important;min-width:98px !important;max-width:none !important;height:auto !important;min-height:28px !important;float:none !important;vertical-align:middle !important;flex-shrink:0 !important}",
        "#toolbar .ql-picker:not(.ql-icon-picker):not(.ql-color-picker) .ql-picker-label{position:relative !important;display:inline-flex !important;align-items:center !important;width:auto !important;min-width:100% !important;height:auto !important;min-height:28px !important;padding:2px 24px 2px 8px !important;white-space:nowrap !important;line-height:1.25 !important;box-sizing:border-box !important}",
        "#toolbar .ql-picker:not(.ql-icon-picker):not(.ql-color-picker) .ql-picker-label::before{white-space:nowrap !important;line-height:1.25 !important}",
        "#toolbar .ql-picker:not(.ql-icon-picker):not(.ql-color-picker) .ql-picker-label svg{position:absolute !important;right:4px !important;top:50% !important;margin-top:0 !important;transform:translateY(-50%) !important;width:16px !important;height:16px !important;pointer-events:none !important}",
        "#toolbar .ql-picker:not(.ql-icon-picker):not(.ql-color-picker) .ql-picker-options{min-width:100% !important;white-space:nowrap !important}",
        "#toolbar .ql-picker:not(.ql-icon-picker):not(.ql-color-picker) .ql-picker-item{height:auto !important;min-height:24px !important;line-height:1.35 !important;white-space:nowrap !important}",
        "#toolbar .font-size-control{display:inline-flex !important;align-items:center !important;gap:4px !important;height:auto !important;min-height:28px !important;width:auto !important;flex-shrink:0 !important}",
        "#toolbar .font-size-control .font-size-step-btn{display:inline-flex !important;align-items:center !important;justify-content:center !important;float:none !important;width:26px !important;min-width:26px !important;height:28px !important;padding:0 !important;flex:0 0 auto !important;box-sizing:border-box !important}",
        "#toolbar .font-size-control .font-size-step-btn svg{width:14px !important;height:14px !important;float:none !important;display:block !important}",
        "#toolbar .font-size-control input[type=\"number\"]::-webkit-inner-spin-button,#toolbar .font-size-control input[type=\"number\"]::-webkit-outer-spin-button{-webkit-appearance:none !important;margin:0 !important}",
        "#toolbar .font-size-control input,#toolbar #fontSizeInput{-moz-appearance:textfield !important;appearance:textfield !important;width:3.4em !important;min-width:48px !important;max-width:72px !important;height:auto !important;min-height:28px !important;padding:2px 6px !important;line-height:1.25 !important;text-align:center !important;float:none !important;flex:0 0 auto !important;box-sizing:border-box !important}",
        "#toolbar button.cg-toolbar-text-btn,#toolbar #saveDocBtn,#toolbar #saveBtn{display:inline-flex !important;align-items:center !important;justify-content:center !important;gap:4px !important;width:auto !important;min-width:max-content !important;max-width:none !important;height:auto !important;min-height:28px !important;padding:3px 9px !important;float:none !important;vertical-align:middle !important;white-space:nowrap !important;line-height:1.25 !important;box-sizing:border-box !important;flex-shrink:0 !important}",
        "#toolbar button.cg-toolbar-text-btn svg,#toolbar #saveDocBtn svg,#toolbar #saveBtn svg{width:14px !important;height:14px !important;flex:none !important;display:block !important;float:none !important}",
        "#toolbar button.cg-toolbar-text-btn span,#toolbar #saveDocBtn span,#toolbar #saveBtn span{white-space:nowrap !important;line-height:1.25 !important}",
        "#toolbar .search-panel{grid-template-columns:14px minmax(88px,1fr) auto repeat(3,24px) !important;width:auto !important;min-width:250px !important;max-width:calc(100% - 4px) !important;height:auto !important}",
        "#toolbar .search-panel input{min-width:0 !important;height:auto !important;min-height:24px !important;line-height:1.25 !important}",
        "#toolbar .search-panel .search-count{min-width:32px !important;padding:0 4px !important;white-space:nowrap !important}",
        "#toolbar .search-panel button{display:inline-flex !important;align-items:center !important;justify-content:center !important;float:none !important;width:24px !important;height:24px !important;padding:0 !important}",
        "#toolbar .search-panel button svg{width:14px !important;height:14px !important;float:none !important;display:block !important}",
      );
    }

    if (!rules.length) return;
    if (!document.getElementById("collabGuardLayoutStyles")) {
      const style = document.createElement("style");
      style.id = "collabGuardLayoutStyles";
      style.textContent = rules.join("\n");
      document.head.appendChild(style);
    }

    if (CONFIG.fixToolbarLayout) fixToolbarButtons();
    if (CONFIG.keepLineButtonsOffText) keepLineButtonsOffText();
  }

  // 2.1.1：辨識工具列裡有文字標籤的按鈕（如「自動標題」「凍結」「儲存」），掛上 .cg-toolbar-text-btn
  // 改為 inline-flex 自適應寬度，避開純圖示鈕（B/I/U/S、清單、對齊）與單符號鈕（-/+）及搜尋欄按鈕。
  function hasToolbarButtonLabelText(btn) {
    if (!btn || btn.id === "collabGuardDrawerBtn") return false;
    if (btn.closest && btn.closest(".toolbar-search-slot")) return false;
    if (btn.id === "saveDocBtn" || btn.id === "saveBtn") return true;
    let text = "";
    const collect = (node) => {
      for (const child of node.childNodes) {
        if (child.nodeType === 3) {
          text += child.nodeValue || "";
        } else if (child.nodeType === 1 && child.tagName.toLowerCase() !== "svg") {
          collect(child);
        }
      }
    };
    collect(btn);
    text = text.trim();
    if (!text) {
      for (const pseudo of ["::before", "::after"]) {
        try {
          const raw = getComputedStyle(btn, pseudo).content || "";
          const cleaned = raw.replace(/^["']|["']$/g, "").trim();
          if (cleaned && cleaned !== "none" && cleaned !== "normal") {
            text = cleaned;
            break;
          }
        } catch (e) {
          /* 部分環境無法讀取偽元素樣式時略過 */
        }
      }
    }
    if (!text) return false;
    if (/[\u4e00-\u9fff\u3400-\u4dbf]/.test(text)) return true;
    if (/[A-Za-z0-9]{2,}/.test(text)) return true;
    return text.length >= 2 && !/^[\s+\-−×✕▲▼◀▶↑↓←→•·]+$/.test(text);
  }

  function fixToolbarButtons() {
    const toolbar = document.getElementById("toolbar");
    if (!toolbar) return;
    const tagIn = (root) => {
      if (!root || root.nodeType !== 1) return;
      if (root.tagName === "BUTTON") {
        if (hasToolbarButtonLabelText(root)) root.classList.add("cg-toolbar-text-btn");
        return;
      }
      for (const btn of root.querySelectorAll("button")) {
        if (hasToolbarButtonLabelText(btn)) btn.classList.add("cg-toolbar-text-btn");
      }
    };
    tagIn(toolbar);
    new MutationObserver((mutations) => {
      for (const m of mutations) {
        for (const node of m.addedNodes) {
          if (node.nodeType === 1) tagIn(node);
        }
      }
    }).observe(toolbar, { childList: true, subtree: true });
  }

  // 治本的另一半：縮小之後還是塞不下時（放大檢視時左邊空白很窄），他的程式會把動作列
  // 直接貼在可視區左緣，壓在文字上。這裡在他定位完之後再把它往左挪到文字左邊；真的
  // 沒有空間就壓低透明度，至少看得到底下的字，滑鼠移上去才變清楚。
  function keepLineButtonsOffText() {
    const bar = document.getElementById("lineActionBar");
    const editor = document.querySelector(".ql-editor");
    if (!bar || !editor) return;

    let adjusting = false;
    const reposition = () => {
      if (adjusting) return;

      // 他有一條分支：「文件分頁收合時，就把動作列停進那一欄裡」
      // （canUseCollapsedOutline，可用寬度 = 欄寬 - 8*2）。以前那一欄收合後還是
      // 220px，塞得下；我們把它修成真的縮到 42px 之後，可用寬度只剩 26px，於是
      // 動作列被壓成 26px 寬又加上 wrap 變多行，整個咬在最左邊。
      //
      // 把那個擠壓解掉：拿掉 wrap、清掉他寫死的寬度，讓它回到自然寬度，再由下面的
      // 邏輯決定位置。收合後的那一欄本來就是空的（只有頂端一個漢堡），動作列蓋在
      // 上面沒有任何損失。
      if (bar.classList.contains("wrap")) bar.classList.remove("wrap");
      if (bar.style.width) bar.style.width = "";

      const barRect = bar.getBoundingClientRect();
      if (!barRect.width || !barRect.height) return;
      const textLeft = editor.getBoundingClientRect().left;

      // 一律貼齊文字左緣：不只是「不要蓋到字」，還要離你正在看的那一行夠近。
      // 他原本可能把它丟在左邊很遠的地方（收合分頁欄那條分支就是），眼睛要跑很遠。
      const wanted = Math.round(textLeft - barRect.width - 6);
      if (Math.abs(barRect.left - wanted) <= 1 && !bar.style.opacity) return;

      adjusting = true;
      if (wanted >= 2) {
        bar.style.left = `${wanted}px`;
        bar.style.opacity = "";
      } else {
        // 真的沒空間（放大到左邊幾乎沒有留白）：留在原處但淡化，讓底下的字看得見。
        bar.style.opacity = "0.35";
      }
      requestAnimationFrame(() => { adjusting = false; });
    };

    bar.addEventListener("mouseenter", () => { bar.style.opacity = "1"; });
    bar.addEventListener("mouseleave", () => { reposition(); });
    new MutationObserver(reposition).observe(bar, { attributes: true, attributeFilter: ["style", "class"] });
  }

  function restoreScrollAfterReload() {
    let saved = null;
    let savedOutline = null;
    try {
      saved = sessionStorage.getItem(SCROLL_MARK_KEY);
      sessionStorage.removeItem(SCROLL_MARK_KEY);
    } catch (e) {
      /* 儲存被封鎖時略過主區還原 */
    }
    try {
      savedOutline = sessionStorage.getItem(OUTLINE_SCROLL_MARK_KEY);
      sessionStorage.removeItem(OUTLINE_SCROLL_MARK_KEY);
    } catch (e) {
      /* 儲存被封鎖時略過左欄還原 */
    }
    if (saved) {
      // 自動重載把你的捲動位置弄丟了，補回去。等文件載完才有高度可捲。
      let tries = 0;
      const tick = () => {
        const target = Number(saved);
        if (scroller && scroller.scrollHeight > target) {
          allowProgrammaticScrollBriefly(); // 這次捲動是「還原」，不要被防跳攔下來
          scroller.scrollTop = target;
          return;
        }
        if (++tries < 40) originalSetTimeout.call(window, tick, 250);
      };
      tick();
    }
    if (CONFIG.guardOutlineScroll && savedOutline) {
      const target = Number(savedOutline);
      if (Number.isFinite(target) && target > 0) {
        outlineScroll.savedTop = target;
        outlineScroll.anchor = null;
        outlineScroll.reloadRestoring = true;
        let tries = 0;
        const tickOutline = () => {
          if (isOutlineUserScrolling()) {
            outlineScroll.reloadRestoring = false;
            return;
          }
          const list = getOutlineList();
          if (list && list !== outlineScroll.list) attachOutlineList(list);
          if (list && list.clientHeight > 0 && list.querySelectorAll(".outline-item").length > 0) {
            const maxTop = Math.max(0, list.scrollHeight - list.clientHeight);
            if (list.scrollHeight > target || maxTop > 0) {
              const finalTop = Math.min(maxTop, target);
              applyOutlineRestore(list, finalTop, false, "重整還原", rawGetScrollTop(list));
              outlineScroll.savedTop = finalTop;
              outlineScroll.anchor = captureOutlineAnchor(list, finalTop);
              if (list.scrollHeight > target || ++tries >= 40) {
                outlineScroll.reloadRestoring = false;
                return;
              }
            }
          }
          if (++tries < 40) originalSetTimeout.call(window, tickOutline, 250);
          else outlineScroll.reloadRestoring = false;
        };
        tickOutline();
      }
    }
  }

  // ---- 8. 重整後恢復「自動載入 TXT」的勾選（1.8.0）-----------------------------
  //
  // 頁面的「自動載入 TXT」不記得有沒有開：重新整理（守門員自動重整或自己按 F5）之後一律
  // 變回「未開啟」，沒人重新勾就不再抓檔，同事以為壞掉（使用者 12/01 回報）。
  //
  // 這裡記下「使用者自己」勾或取消（只認真的點擊，isTrusted），存在這個分頁的
  // sessionStorage；重整後資料夾載入完，原本是勾著的就照頁面自己的流程勾回去（設 checked、
  // 送 change 事件）。資料夾權限瀏覽器還記得就會直接開始監看；不記得的話頁面會自己取消
  // 勾選，不另外提醒（使用者 12/01 決定）。守門員不讀檔、不刪檔。
  const AUTO_TXT_KEY = "collabGuardAutoTxtOn";
  const AUTO_TXT_NO_FOLDER = "尚未選擇資料夾";

  function rememberAutoTxtChoice() {
    document.addEventListener(
      "change",
      (e) => {
        if (!e.isTrusted || !(e.target instanceof HTMLInputElement) || e.target.id !== "autoTxtToggle") return;
        try {
          sessionStorage.setItem(AUTO_TXT_KEY, e.target.checked ? "1" : "0");
        } catch (err) {
          console.warn("[守門員] 記不下自動載入 TXT 的勾選", err);
        }
      },
      true,
    );
  }

  function restoreAutoTxtAfterReload() {
    let wanted = false;
    try {
      wanted = sessionStorage.getItem(AUTO_TXT_KEY) === "1";
    } catch (e) {
      console.warn("[守門員] 讀不到自動載入 TXT 的勾選", e);
    }
    if (!wanted) return;
    // 頁面從瀏覽器資料庫讀回資料夾是非同步的，讀完資料夾名稱才會換掉。最多等 30 秒。
    let tries = 0;
    const tick = () => {
      const toggle = document.getElementById("autoTxtToggle");
      const folder = document.getElementById("autoTxtFolderName");
      const folderReady = folder && folder.textContent.trim() && folder.textContent.trim() !== AUTO_TXT_NO_FOLDER;
      if (toggle && !toggle.disabled && folderReady) {
        if (!toggle.checked) {
          toggle.checked = true;
          toggle.dispatchEvent(new Event("change", { bubbles: true }));
          logStaleEvent("重整後恢復自動載入 TXT 勾選", { folder: folder.textContent.trim() });
        }
        return;
      }
      if (++tries < 60) setTimeout(tick, 500);
      else console.info("[守門員] 自動載入 TXT：30 秒內沒等到資料夾，不恢復勾選");
    };
    tick();
  }

  // ---- 9. 房間抽屜、兩步驟搬家（含全文與便條紙）與視覺化跟隨跳轉（2.0.0）--------
  //
  // 小幫手原本用 CSS `display: none` 藏起 `.sidebar`（房間／線上成員／備份／同步紀錄）與
  // `.topbar`（標題／分享連結），且舊房累積數十萬個 Yjs 墓碑會拖慢全部電腦。
  // 這裡提供完全視覺化、免碰網址的操作：
  //  1. 上方編輯工具列 `#toolbar` 尾端加一顆「☰ 房間」按鈕，點開浮動抽屜顯示原側欄＋搬家工具；
  //  2. 步驟 1（搬去新房）：抓 Quill 完整 Delta（含格式、0 墓碑）＋右側便條紙存進 sessionStorage，
  //     切到新房確認空房且已同步後自動帶入，並顯示「步驟 2」頂部確認橫幅；
  //  3. 步驟 2（通知舊房全員）：使用者確認新房無誤後按下，背景開同源隱藏 iframe（失敗可改直接往返）
  //     把舊房隱藏標題 `#documentTitle` 標上 `[MOVED:新房名]` 透過 Yjs 廣播給所有在線與後來進房的人；
  //  4. 視覺化跳轉／留房：Chrome 端出現 5 秒倒數橫幅＋「先留在舊房查看」按鈕（記在 sessionStorage，
  //     完全不用在網址打參數）；App 協作視窗（autoFollowRoomMove）在空閒且已同步時自動跟隨。

  function readSessionJson(key) {
    try {
      const raw = sessionStorage.getItem(key);
      return raw ? JSON.parse(raw) : null;
    } catch (e) {
      console.warn("[守門員] 讀不到暫存資料", key, e);
      return null;
    }
  }

  function writeSessionJson(key, val) {
    try {
      if (val === null) sessionStorage.removeItem(key);
      else sessionStorage.setItem(key, JSON.stringify(val));
      return true;
    } catch (e) {
      console.warn("[守門員] 存不進暫存資料", key, e);
      return false;
    }
  }

  function readLastMigration() {
    try {
      const raw = localStorage.getItem(LAST_MIGRATION_KEY);
      return raw ? JSON.parse(raw) : null;
    } catch (e) {
      console.warn("[守門員] 讀不到上次搬家紀錄", e);
      return null;
    }
  }

  function writeLastMigration(info) {
    try {
      localStorage.setItem(LAST_MIGRATION_KEY, JSON.stringify(info));
    } catch (e) {
      console.warn("[守門員] 記不下上次搬家紀錄", e);
    }
  }

  function getQuillInstance() {
    try {
      if (typeof window.Quill !== "undefined" && typeof window.Quill.find === "function") {
        const container = document.querySelector("#editor");
        if (container) {
          const q = window.Quill.find(container);
          if (q && typeof q.getContents === "function") return q;
        }
      }
    } catch (e) {
      console.warn("[守門員] 取不到 Quill 實例", e);
    }
    return null;
  }

  function readMovedTargetFromPage() {
    const titleInput = document.getElementById("documentTitle");
    const raw = (titleInput && titleInput.value) || document.title || "";
    const m = raw.match(MOVED_TAG_RE);
    if (!m) return "";
    return normalizeRoomName(m[1]);
  }

  function stripMovedTag(titleText) {
    const cleaned = String(titleText || "")
      .replace(/\s*\[MOVED:[^\]]+\]\s*/g, " ")
      .trim();
    return cleaned || "小幫手4號";
  }

  function applyTitleInDoc(doc, win, nextTitle) {
    const titleEl = doc.getElementById("documentTitle");
    if (!titleEl) return false;
    titleEl.value = nextTitle;
    titleEl.dispatchEvent(new Event("input", { bubbles: true }));
    try {
      win.dispatchEvent(new Event("pagehide"));
    } catch (e) {
      /* 忽略補送例外，正常防抖仍會推送 */
    }
    return true;
  }

  function isStayingInCurrentRoom() {
    try {
      return sessionStorage.getItem(STAY_ROOM_KEY) === currentRoom;
    } catch (e) {
      return false;
    }
  }

  function setStayRoom(room) {
    try {
      if (room) sessionStorage.setItem(STAY_ROOM_KEY, room);
      else sessionStorage.removeItem(STAY_ROOM_KEY);
    } catch (e) {
      console.warn("[守門員] 記不下留房選擇", e);
    }
  }

  function goToRoom(room, opts = {}) {
    if (opts.stay) setStayRoom(room);
    else setStayRoom("");
    if (opts.persist !== false) {
      try {
        localStorage.setItem("collabWordRoom", room);
      } catch (e) {
        console.warn("[守門員] 寫不進 collabWordRoom", e);
      }
    }
    const targetUrl = buildRoomUrl(room);
    withProgrammaticUnload(() => {
      if (opts.replace) location.replace(targetUrl);
      else location.href = targetUrl;
    });
  }

  let roomBannerEl = null;
  function ensureRoomBanner() {
    if (roomBannerEl && roomBannerEl.isConnected) return roomBannerEl;
    roomBannerEl = document.createElement("div");
    roomBannerEl.id = "collabGuardRoomBanner";
    roomBannerEl.className = "cg-banner hidden";
    document.body.appendChild(roomBannerEl);
    return roomBannerEl;
  }

  function hideRoomBanner() {
    if (roomBannerEl) {
      roomBannerEl.classList.add("hidden");
      roomBannerEl.textContent = "";
    }
  }

  function showRoomBanner(tone, text, buttons = []) {
    const bar = ensureRoomBanner();
    bar.className = `cg-banner cg-banner-${tone}`;
    bar.textContent = "";
    const msg = document.createElement("span");
    msg.className = "cg-banner-msg";
    msg.textContent = text;
    bar.appendChild(msg);
    const actions = document.createElement("span");
    actions.className = "cg-banner-actions";
    for (const b of buttons) {
      const btn = document.createElement("button");
      btn.type = "button";
      btn.className = `cg-btn ${b.primary ? "cg-btn-primary" : ""}`;
      btn.textContent = b.label;
      if (b.disabled) btn.disabled = true;
      btn.addEventListener("click", b.onClick);
      actions.appendChild(btn);
    }
    bar.appendChild(actions);
  }

  function notifyOldRoomViaIframe(fromRoom, toRoom, mode) {
    return new Promise((resolve, reject) => {
      const frame = document.createElement("iframe");
      frame.name = "collabGuardNotifyFrame";
      frame.className = "cg-hidden-frame";
      frame.src = buildRoomUrl(fromRoom);
      let settled = false;
      let wrote = false;
      let pollId = 0;
      let timeoutId = 0;
      const cleanup = () => {
        clearInterval(pollId);
        clearTimeout(timeoutId);
        try {
          frame.remove();
        } catch (e) {
          /* iframe 已移除 */
        }
      };
      const fail = (reason) => {
        if (settled) return;
        settled = true;
        cleanup();
        reject(new Error(reason));
      };
      const succeed = () => {
        if (settled) return;
        settled = true;
        cleanup();
        resolve();
      };
      const readFrameStatus = (doc) => {
        const a = doc.getElementById("syncStatusBadgeText");
        const b = doc.getElementById("statusText");
        return ((a && a.textContent) || (b && b.textContent) || "").trim();
      };
      timeoutId = setTimeout(() => fail("背景載入舊房逾時（45 秒）"), 45_000);
      document.body.appendChild(frame);
      pollId = setInterval(() => {
        try {
          const doc = frame.contentDocument;
          const win = frame.contentWindow;
          if (!doc || !win) return;
          const st = readFrameStatus(doc);
          const titleEl = doc.getElementById("documentTitle");
          if (!wrote) {
            if (!titleEl || !/^已同步/.test(st)) return;
            const base = stripMovedTag(titleEl.value);
            const nextTitle = mode === "clear" ? base : `${base} [MOVED:${toRoom}]`;
            applyTitleInDoc(doc, win, nextTitle);
            wrote = true;
            setTimeout(() => {
              const st2 = readFrameStatus(doc);
              if (/^已同步/.test(st2)) succeed();
              else setTimeout(succeed, 2500);
            }, 1800);
          }
        } catch (err) {
          fail(`無法存取舊房畫面：${err}`);
        }
      }, 500);
    });
  }

  function startBounceNotify(fromRoom, toRoom, mode) {
    writeSessionJson(BOUNCE_NOTIFY_KEY, { fromRoom, toRoom, mode, createdAt: Date.now() });
    goToRoom(fromRoom, { stay: true, persist: false });
  }

  function clearMoveNoticeInCurrentRoom() {
    if (!confirm(`確定解除目前房間「${currentRoom}」的全體搬家跳轉通知嗎？`)) return;
    const titleEl = document.getElementById("documentTitle");
    if (!titleEl) {
      alert("找不到此頁面的標題欄位，無法解除通知。");
      return;
    }
    const base = stripMovedTag(titleEl.value);
    applyTitleInDoc(document, window, base);
    setStayRoom("");
    clearRoomMoveLoopState();
    logStaleEvent("已解除此房間的搬家跳轉通知", { room: currentRoom });
    showRoomBanner("ok", `已解除「${currentRoom}」的搬家跳轉通知。`, [
      { label: "關閉", onClick: hideRoomBanner },
    ]);
  }

  function renderStep2Banner(pending) {
    showRoomBanner(
      "step2",
      `步驟 1 完成：已將全文與便條紙帶入新房間「${pending.toRoom}」。請確認內容無誤且顯示「已同步」後，通知舊房「${pending.fromRoom}」全員切換：`,
      [
        {
          label: "步驟 2：通知舊房全員跳轉過來",
          primary: true,
          onClick: async () => {
            const st = findStatusText();
            if (/待同步|同步中|連線中|離線|正在載入/.test(st)) {
              alert(`新房間目前狀態是「${st}」，請等顯示「已同步」再按步驟 2，避免別人先看到空房。`);
              return;
            }
            if (!confirm(`步驟 2：即將在舊房間「${pending.fromRoom}」廣播搬家通知，所有裝有守門員的同事與文稿工具都會自動切換到「${pending.toRoom}」。\n\n確定通知全員嗎？`)) {
              return;
            }
            showRoomBanner("info", `正在背景通知舊房間「${pending.fromRoom}」（約 5～15 秒，請勿關閉分頁）…`, []);
            try {
              await notifyOldRoomViaIframe(pending.fromRoom, pending.toRoom, "set");
              writeSessionJson(PENDING_NOTIFY_KEY, null);
              logStaleEvent("已完成兩步驟搬家並通知舊房全員", pending);
              showRoomBanner("ok", `已通知舊房「${pending.fromRoom}」全員自動切換至「${pending.toRoom}」！`, [
                { label: "關閉", onClick: hideRoomBanner },
              ]);
            } catch (err) {
              console.warn("[守門員] 背景通知舊房失敗", err);
              showRoomBanner("warn", `背景通知舊房未完成（${err.message}）。可改用直接往返舊房寫入通知：`, [
                {
                  label: "直接往返舊房寫入並返回",
                  primary: true,
                  onClick: () => startBounceNotify(pending.fromRoom, pending.toRoom, "set"),
                },
                { label: "重試背景通知", onClick: () => renderStep2Banner(pending) },
                { label: "取消", onClick: () => { writeSessionJson(PENDING_NOTIFY_KEY, null); hideRoomBanner(); } },
              ]);
            }
          },
        },
        {
          label: "暫不通知（關閉）",
          onClick: () => {
            writeSessionJson(PENDING_NOTIFY_KEY, null);
            hideRoomBanner();
          },
        },
      ],
    );
  }

  function startRoomMigrationStep1(rawTarget) {
    const targetRoom = normalizeRoomName(rawTarget);
    if (!targetRoom) {
      alert("請先輸入新房間名稱（英數字、中文或 -）。");
      return;
    }
    if (targetRoom === currentRoom) {
      alert(`目前已經在「${currentRoom}」，請輸入不同的新房間名稱。`);
      return;
    }
    const q = getQuillInstance();
    const editorEl = document.querySelector(".ql-editor");
    const delta = q ? q.getContents() : null;
    const plainText = q ? q.getText() : (editorEl ? editorEl.innerText : "");
    const sideNote = sideNoteValue();
    const msg =
      `步驟 1：將把目前房間「${currentRoom}」的完整編輯內容（含格式）與右側便條紙帶往新房間「${targetRoom}」。\n\n` +
      "此時尚未通知其他同事跳轉，等你到新房間確認內容無誤後，再按「步驟 2」通知全員。\n\n確定前往新房間嗎？";
    if (!confirm(msg)) return;
    const ok = writeSessionJson(MIGRATE_DRAFT_KEY, {
      fromRoom: currentRoom,
      toRoom: targetRoom,
      delta,
      plainText,
      sideNote,
      createdAt: Date.now(),
    });
    if (!ok) {
      alert("暫存搬家內容失敗（可能超出瀏覽器暫存空間），請改用手動複製貼上。");
      return;
    }
    clearRoomMoveLoopState();
    goToRoom(targetRoom, { persist: true });
  }

  function maybeRunBounceNotify() {
    const task = readSessionJson(BOUNCE_NOTIFY_KEY);
    if (!task || task.fromRoom !== currentRoom || Date.now() - task.createdAt > 5 * 60_000) return false;
    showRoomBanner("info", `正在寫入搬家通知至舊房「${currentRoom}」，完成後自動返回「${task.toRoom}」…`, []);
    let tries = 0;
    const timer = setInterval(() => {
      tries += 1;
      const st = findStatusText();
      const titleEl = document.getElementById("documentTitle");
      if (titleEl && /^已同步/.test(st)) {
        clearInterval(timer);
        const base = stripMovedTag(titleEl.value);
        const nextTitle = task.mode === "clear" ? base : `${base} [MOVED:${task.toRoom}]`;
        applyTitleInDoc(document, window, nextTitle);
        writeSessionJson(BOUNCE_NOTIFY_KEY, null);
        writeSessionJson(PENDING_NOTIFY_KEY, null);
        setTimeout(() => {
          goToRoom(task.toRoom, { replace: true, persist: true });
        }, 2000);
        return;
      }
      if (tries > 90) {
        clearInterval(timer);
        writeSessionJson(BOUNCE_NOTIFY_KEY, null);
        showRoomBanner("warn", "寫入舊房通知逾時，請稍後重試。", [
          { label: "返回新房", primary: true, onClick: () => goToRoom(task.toRoom, { replace: true, persist: true }) },
        ]);
      }
    }, 500);
    return true;
  }

  function maybeApplyMigrationDraft() {
    const draft = readSessionJson(MIGRATE_DRAFT_KEY);
    if (draft && draft.toRoom === currentRoom && Date.now() - draft.createdAt < 10 * 60_000) {
      showRoomBanner("info", `步驟 1：正在等新房間「${currentRoom}」同步就緒，準備帶入全文與便條紙…`, []);
      let tries = 0;
      const tick = () => {
        tries += 1;
        const st = findStatusText();
        const q = getQuillInstance();
        const editorEl = document.querySelector(".ql-editor");
        const ready = /^已同步/.test(st) && (!CONFIG.coldBackfill || publicState.coldBackfillDone) && (q || editorEl);
        if (ready) {
          const existingText = q ? q.getText().trim() : (editorEl ? (editorEl.textContent || "").trim() : "");
          const existingNote = sideNoteValue().trim();
          writeSessionJson(MIGRATE_DRAFT_KEY, null);
          if (existingText || existingNote) {
            showRoomBanner(
              "warn",
              `新房間「${currentRoom}」已經有內容，為避免覆蓋未自動帶入（建議改換一個全新的房間名稱）。`,
              [{ label: "知道了", onClick: hideRoomBanner }],
            );
            return;
          }
          window.__collabGuardIgnoreDomUntil = Date.now() + 4000;
          if (q && draft.delta && Array.isArray(draft.delta.ops)) {
            q.setContents(draft.delta, "user");
          } else if (q && draft.plainText) {
            q.setText(draft.plainText, "user");
          } else if (editorEl && draft.plainText) {
            editorEl.textContent = draft.plainText;
          }
          const noteEl = document.getElementById("sideNoteInput");
          if (noteEl && typeof draft.sideNote === "string" && draft.sideNote.length > 0) {
            noteEl.value = draft.sideNote;
            noteEl.dispatchEvent(new Event("input", { bubbles: true }));
          }
          const pending = { fromRoom: draft.fromRoom, toRoom: draft.toRoom, createdAt: Date.now() };
          writeSessionJson(PENDING_NOTIFY_KEY, pending);
          writeLastMigration({ fromRoom: draft.fromRoom, toRoom: draft.toRoom, at: new Date().toISOString() });
          logStaleEvent("步驟 1：已將全文與便條紙帶入新房間", { fromRoom: draft.fromRoom, toRoom: draft.toRoom });
          renderStep2Banner(pending);
          return;
        }
        if (tries < 60) {
          setTimeout(tick, 500);
        } else {
          showRoomBanner("warn", "等待新房間連線逾時，尚未自動帶入全文。", [
            { label: "重試帶入", primary: true, onClick: () => { tries = 0; tick(); } },
            { label: "取消", onClick: () => { writeSessionJson(MIGRATE_DRAFT_KEY, null); hideRoomBanner(); } },
          ]);
        }
      };
      tick();
      return;
    }
    const pending = readSessionJson(PENDING_NOTIFY_KEY);
    if (pending && pending.toRoom === currentRoom && Date.now() - pending.createdAt < 60 * 60_000) {
      renderStep2Banner(pending);
    }
  }

  const moveState = { target: "", countdown: 0, timer: 0, renderedMode: "" };
  function clearMoveCountdown() {
    if (moveState.timer) {
      clearInterval(moveState.timer);
      moveState.timer = 0;
    }
  }

  function readRoomMoveHalt() {
    const raw = readSessionJson(ROOM_MOVE_HALT_KEY);
    if (!raw || typeof raw !== "object" || !Array.isArray(raw.visited)) return null;
    return raw;
  }

  function writeRoomMoveHalt(info) {
    writeSessionJson(ROOM_MOVE_HALT_KEY, info);
  }

  function readRoomMoveTrail(now = Date.now()) {
    const raw = readSessionJson(ROOM_MOVE_TRAIL_KEY);
    if (!Array.isArray(raw)) return [];
    return raw.filter(
      (e) =>
        e &&
        typeof e.from === "string" &&
        typeof e.to === "string" &&
        Number.isFinite(e.at) &&
        now - e.at >= 0 &&
        now - e.at < ROOM_MOVE_LOOP_WINDOW_MS,
    );
  }

  function clearRoomMoveLoopState() {
    writeSessionJson(ROOM_MOVE_TRAIL_KEY, null);
    writeSessionJson(ROOM_MOVE_HALT_KEY, null);
  }

  function detectRoomMoveLoop(fromRoom, toRoom, now = Date.now()) {
    // 已判定循環的停住狀態不過期（重整頁面也維持停住），只有標記改指向未去過的房間、
    // 冷補完後標記消失、或使用者手動前往才會解除。
    const halt = readRoomMoveHalt();
    if (halt) {
      if (halt.visited.includes(fromRoom) && halt.visited.includes(toRoom)) {
        return {
          reason: halt.reason || "cycle",
          visited: halt.visited,
          chain: halt.chain || `${fromRoom}→${toRoom}`,
          persisted: true,
        };
      }
      clearRoomMoveLoopState();
    }
    const trail = readRoomMoveTrail(now);
    const visited = new Set([fromRoom]);
    for (const e of trail) {
      visited.add(e.from);
      visited.add(e.to);
    }
    const isCycle = visited.has(toRoom);
    const tooManyHops = trail.length >= ROOM_MOVE_MAX_HOPS;
    if (!isCycle && !tooManyHops) return null;
    const reason = isCycle ? "cycle" : "max_hops";
    const chain = [...trail.map((e) => e.from), fromRoom, toRoom].join("→");
    const visitedList = [...visited];
    writeRoomMoveHalt({ room: fromRoom, target: toRoom, visited: visitedList, reason, chain, at: now });
    return { reason, visited: visitedList, trail, chain };
  }

  function recordRoomMoveHop(fromRoom, toRoom, now = Date.now()) {
    const trail = readRoomMoveTrail(now);
    trail.push({ from: fromRoom, to: toRoom, at: now });
    writeSessionJson(ROOM_MOVE_TRAIL_KEY, trail.slice(-ROOM_MOVE_MAX_HOPS));
  }

  function followRoomMove(target) {
    recordRoomMoveHop(currentRoom, target);
    goToRoom(target, { replace: true, persist: true });
  }

  function watchRoomMovedBanner() {
    if (!CONFIG.enableRoomTools) return;
    if (readSessionJson(BOUNCE_NOTIFY_KEY)) return;
    const target = readMovedTargetFromPage();
    if (!target || target === currentRoom) {
      // 標記消失須等開頁補讀完成才解除循環停住，避免重整剛載入尚未拿到標題就誤解除。
      if ((!CONFIG.coldBackfill || publicState.coldBackfillDone) && readRoomMoveHalt()) {
        clearRoomMoveLoopState();
      }
      if (moveState.target) {
        clearMoveCountdown();
        moveState.target = "";
        moveState.renderedMode = "";
        hideRoomBanner();
      }
      return;
    }
    if (isStayingInCurrentRoom()) {
      clearMoveCountdown();
      if (moveState.renderedMode !== `stay:${target}`) {
        moveState.target = target;
        moveState.renderedMode = `stay:${target}`;
        showRoomBanner("stay", `目前停留在舊房間「${currentRoom}」（已搬家至「${target}」）`, [
          {
            label: `前往新房「${target}」`,
            primary: true,
            onClick: () => {
              clearRoomMoveLoopState();
              goToRoom(target, { replace: true, persist: true });
            },
          },
          { label: "解除搬家通知", onClick: clearMoveNoticeInCurrentRoom },
        ]);
      }
      return;
    }

    // 2.1.4：開頁補讀尚未完成時，頁面標題可能是本機舊快取的過期 [MOVED:...] 標記，
    // 等 coldBackfillDone 確認拿到最新狀態後再決定是否跟隨搬家。
    if (CONFIG.coldBackfill && !publicState.coldBackfillDone) return;

    // 2.1.4：用 sessionStorage 追蹤近期自動跟隨路徑，擋下 A↔B 或 A→B→C→A 循環與過多連續跳轉；
    // 判定循環後持久化停住（不因時間過期恢復），正常搬家（A→B、A→B→C）不受影響。
    const loopInfo = detectRoomMoveLoop(currentRoom, target);
    if (loopInfo) {
      clearMoveCountdown();
      if (moveState.renderedMode !== `loop:${target}`) {
        moveState.target = target;
        moveState.renderedMode = `loop:${target}`;
        logStaleEvent("偵測到房間搬家循環，停止自動跳轉", {
          fromRoom: currentRoom,
          toRoom: target,
          reason: loopInfo.reason,
          chain: loopInfo.chain,
        });
        showRoomBanner(
          "warn",
          `偵測到房間互相搬家循環（${loopInfo.chain}），已停止自動跳轉並停留在「${currentRoom}」`,
          [
            {
              label: `手動前往「${target}」`,
              onClick: () => {
                clearRoomMoveLoopState();
                goToRoom(target, { replace: true, persist: true });
              },
            },
            { label: "解除搬家通知", onClick: clearMoveNoticeInCurrentRoom },
          ],
        );
      }
      return;
    }

    const st = findStatusText();
    const busy =
      /待同步|同步中/.test(st) ||
      Date.now() < (window.__collabGuardIgnoreDomUntil || 0) + 2000 ||
      Date.now() - state.lastUserInputAt < 5000;

    if (CONFIG.autoFollowRoomMove) {
      if (!busy) {
        logStaleEvent("App 協作視窗自動跟隨房間搬家", { fromRoom: currentRoom, toRoom: target });
        followRoomMove(target);
      }
      return;
    }

    if (moveState.target !== target || moveState.renderedMode !== "countdown") {
      clearMoveCountdown();
      moveState.target = target;
      moveState.renderedMode = "countdown";
      moveState.countdown = Math.max(1, CONFIG.roomMoveCountdownSeconds);
      const renderCountdown = () => {
        const curStatus = findStatusText();
        const curBusy =
          /待同步|同步中/.test(curStatus) ||
          Date.now() - state.lastUserInputAt < 5000;
        const msg = curBusy
          ? `此房間已搬家至「${target}」（偵測到編輯中或待同步，完成後自動切換）`
          : `此房間已搬家至新房間「${target}」，${moveState.countdown} 秒後自動切換…`;
        showRoomBanner("move", msg, [
          {
            label: "立即前往新房",
            primary: true,
            onClick: () => {
              clearMoveCountdown();
              clearRoomMoveLoopState();
              goToRoom(target, { replace: true, persist: true });
            },
          },
          {
            label: "先留在舊房查看",
            onClick: () => {
              clearMoveCountdown();
              setStayRoom(currentRoom);
              moveState.renderedMode = "";
              watchRoomMovedBanner();
            },
          },
        ]);
      };
      renderCountdown();
      moveState.timer = setInterval(() => {
        if (isStayingInCurrentRoom()) {
          clearMoveCountdown();
          return;
        }
        const curStatus = findStatusText();
        const curBusy =
          /待同步|同步中/.test(curStatus) ||
          Date.now() - state.lastUserInputAt < 5000;
        if (curBusy) {
          renderCountdown();
          return;
        }
        moveState.countdown -= 1;
        if (moveState.countdown <= 0) {
          clearMoveCountdown();
          if (detectRoomMoveLoop(currentRoom, target)) {
            watchRoomMovedBanner();
            return;
          }
          followRoomMove(target);
          return;
        }
        renderCountdown();
      }, 1000);
    }
  }

  function injectRoomStyles() {
    if (document.getElementById("collabGuardRoomStyles")) return;
    const style = document.createElement("style");
    style.id = "collabGuardRoomStyles";
    style.textContent =
      "#toolbar .cg-toolbar-group{display:inline-flex !important;align-items:center !important;vertical-align:middle !important;flex-shrink:0 !important;margin-right:8px !important}" +
      "#toolbar #collabGuardDrawerBtn.cg-toolbar-btn{display:inline-flex !important;align-items:center !important;justify-content:center !important;gap:4px !important;width:auto !important;min-width:max-content !important;height:auto !important;min-height:28px !important;padding:3px 9px !important;margin:0 !important;float:none !important;vertical-align:middle !important;flex-shrink:0 !important;border:1px solid transparent !important;border-radius:6px !important;background:transparent !important;color:#303540 !important;font-family:inherit !important;font-size:12px !important;font-weight:800 !important;line-height:1.25 !important;white-space:nowrap !important;cursor:pointer !important;box-sizing:border-box !important}" +
      "#toolbar #collabGuardDrawerBtn.cg-toolbar-btn svg{width:14px !important;height:14px !important;flex:none !important;display:block !important;float:none !important}" +
      "#toolbar #collabGuardDrawerBtn.cg-toolbar-btn:hover{background:#f1f4f8 !important;border-color:#d7dbe3 !important;color:#111827 !important}" +
      "#toolbar #collabGuardDrawerBtn.cg-toolbar-btn.is-open{background:#e8f2ff !important;border-color:#8eb8ee !important;color:#1769aa !important}" +
      ".sidebar.cg-drawer-open{display:block !important;position:fixed !important;top:52px !important;right:16px !important;width:336px !important;max-width:calc(100vw - 32px) !important;max-height:calc(100vh - 70px) !important;overflow:auto !important;z-index:2147483640 !important;background:#ffffff !important;border:1px solid #d1d5db !important;border-radius:12px !important;box-shadow:0 16px 40px rgba(0,0,0,.2) !important;padding:14px !important}" +
      ".cg-drawer-head{display:flex;align-items:center;justify-content:space-between;gap:8px;padding-bottom:10px;margin-bottom:10px;border-bottom:1px solid #e5e7eb}" +
      ".cg-drawer-title{font:700 14px/1.3 system-ui,sans-serif;color:#111827}" +
      ".cg-drawer-close{border:1px solid #d1d5db;background:#fff;border-radius:6px;padding:2px 8px;cursor:pointer;font-size:12px}" +
      ".cg-card{background:#f9fafb;border:1px solid #e5e7eb;border-radius:8px;padding:10px;margin-bottom:12px;font:12px/1.5 system-ui,sans-serif;color:#1f2937}" +
      ".cg-card h3{margin:0 0 6px;font-size:13px;color:#111827}" +
      ".cg-room-badge{font-family:ui-monospace,Consolas,monospace;background:#eef2ff;color:#3730a3;padding:2px 6px;border-radius:4px;word-break:break-all}" +
      ".cg-row{display:flex;gap:6px;align-items:center;margin-top:6px;flex-wrap:wrap}" +
      ".cg-input{flex:1;min-width:140px;padding:5px 8px;border:1px solid #d1d5db;border-radius:6px;font:12px/1.4 ui-monospace,Consolas,monospace}" +
      ".cg-btn{padding:5px 10px;border:1px solid #d1d5db;border-radius:6px;background:#fff;color:#1f2937;font:600 12px/1.3 system-ui,sans-serif;cursor:pointer}" +
      ".cg-btn:hover:not(:disabled){background:#f3f4f6}" +
      ".cg-btn-primary{background:#2563eb;border-color:#2563eb;color:#fff}" +
      ".cg-btn-primary:hover:not(:disabled){background:#1d4ed8}" +
      ".cg-muted{color:#6b7280;font-size:11px;margin-top:6px}" +
      ".cg-banner{position:fixed;top:10px;left:50%;transform:translateX(-50%);z-index:2147483645;display:flex;align-items:center;gap:10px;flex-wrap:wrap;max-width:calc(100vw - 32px);padding:9px 14px;border-radius:10px;font:600 13px/1.4 system-ui,sans-serif;box-shadow:0 8px 24px rgba(0,0,0,.18);border:1px solid #d1d5db;background:#fff;color:#111827}" +
      ".cg-banner.hidden{display:none}" +
      ".cg-banner-step2{background:#ecfdf5;border-color:#10b981;color:#065f46}" +
      ".cg-banner-move{background:#eff6ff;border-color:#3b82f6;color:#1e3a8a}" +
      ".cg-banner-stay{background:#fffbeb;border-color:#f59e0b;color:#78350f}" +
      ".cg-banner-warn{background:#fef2f2;border-color:#ef4444;color:#991b1b}" +
      ".cg-banner-ok{background:#ecfdf5;border-color:#10b981;color:#065f46}" +
      ".cg-banner-actions{display:flex;gap:6px;flex-wrap:wrap}" +
      ".cg-hidden-frame{position:fixed;left:-9999px;top:-9999px;width:1px;height:1px;border:0;opacity:0;pointer-events:none}";
    document.head.appendChild(style);
  }

  function setupRoomDrawer() {
    if (!CONFIG.enableRoomTools) return;
    injectRoomStyles();
    const toolbar = document.getElementById("toolbar");
    const sidebar = document.querySelector(".sidebar");
    if (!toolbar || !sidebar) return;

    if (!document.getElementById("collabGuardDrawerBtn")) {
      const group = document.createElement("span");
      group.className = "ql-formats cg-toolbar-group";
      const btn = document.createElement("button");
      btn.id = "collabGuardDrawerBtn";
      btn.type = "button";
      btn.className = "cg-toolbar-btn";
      btn.title = "開啟隱藏的房間控制、線上成員、備份與兩步驟搬家工具";
      btn.innerHTML =
        '<svg viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="2" stroke-linecap="round" stroke-linejoin="round" aria-hidden="true">' +
        '<line x1="4" y1="6" x2="20" y2="6"></line><line x1="4" y1="12" x2="20" y2="12"></line><line x1="4" y1="18" x2="20" y2="18"></line>' +
        "</svg><span>房間</span>";
      const setOpen = (open) => {
        sidebar.classList.toggle("cg-drawer-open", open);
        btn.classList.toggle("is-open", open);
      };
      btn.addEventListener("mousedown", (e) => e.stopPropagation());
      btn.addEventListener("click", (e) => {
        e.stopPropagation();
        setOpen(!sidebar.classList.contains("cg-drawer-open"));
      });
      document.addEventListener("keydown", (e) => {
        if (e.key === "Escape" && sidebar.classList.contains("cg-drawer-open")) setOpen(false);
      });
      group.appendChild(btn);
      // 插在「儲存」右邊、搜尋欄前面，與原生 .ql-formats 按鈕齊平。
      const searchSlot = toolbar.querySelector(".toolbar-search-slot");
      if (searchSlot) toolbar.insertBefore(group, searchSlot);
      else toolbar.appendChild(group);

      if (!sidebar.querySelector(".cg-drawer-head")) {
        const head = document.createElement("div");
        head.className = "cg-drawer-head";
        const title = document.createElement("span");
        title.className = "cg-drawer-title";
        title.textContent = "房間與控制面板";
        const closeBtn = document.createElement("button");
        closeBtn.type = "button";
        closeBtn.className = "cg-drawer-close";
        closeBtn.textContent = "✕ 關閉";
        closeBtn.addEventListener("click", () => setOpen(false));
        head.append(title, closeBtn);

        const card = document.createElement("div");
        card.className = "cg-card";
        const h3 = document.createElement("h3");
        h3.textContent = "兩步驟搬家（換新房清卡頓）";
        const curLine = document.createElement("div");
        curLine.textContent = "目前房間：";
        const badge = document.createElement("span");
        badge.className = "cg-room-badge";
        badge.textContent = currentRoom;
        curLine.appendChild(badge);

        const copyRow = document.createElement("div");
        copyRow.className = "cg-row";
        const copyBtn = document.createElement("button");
        copyBtn.type = "button";
        copyBtn.className = "cg-btn";
        copyBtn.textContent = "複製目前房間網址";
        copyBtn.addEventListener("click", () => {
          const shareUrl = buildRoomUrl(currentRoom);
          if (navigator.clipboard && navigator.clipboard.writeText) {
            navigator.clipboard.writeText(shareUrl).then(
              () => { copyBtn.textContent = "已複製網址"; setTimeout(() => { copyBtn.textContent = "複製目前房間網址"; }, 1800); },
              () => prompt("請手動複製此房間網址：", shareUrl),
            );
          } else {
            prompt("請手動複製此房間網址：", shareUrl);
          }
        });
        copyRow.appendChild(copyBtn);

        const lastMig = readLastMigration();
        if (lastMig && lastMig.fromRoom && lastMig.fromRoom !== currentRoom) {
          const backBtn = document.createElement("button");
          backBtn.id = "collabGuardBackOldBtn";
          backBtn.type = "button";
          backBtn.className = "cg-btn";
          backBtn.textContent = `回舊房查看（${lastMig.fromRoom}）`;
          backBtn.addEventListener("click", () => {
            clearRoomMoveLoopState();
            goToRoom(lastMig.fromRoom, { stay: true, persist: false });
          });
          copyRow.appendChild(backBtn);
        }

        const inputRow = document.createElement("div");
        inputRow.className = "cg-row";
        const roomInput = document.createElement("input");
        roomInput.id = "collabGuardNewRoomInput";
        roomInput.type = "text";
        roomInput.className = "cg-input";
        roomInput.value = suggestNextRoom(currentRoom);
        roomInput.placeholder = "輸入新房名（如 helper4-20261217）";
        const step1Btn = document.createElement("button");
        step1Btn.id = "collabGuardMigrateBtn";
        step1Btn.type = "button";
        step1Btn.className = "cg-btn cg-btn-primary";
        step1Btn.textContent = "步驟 1：帶全文與便條紙前往新房";
        step1Btn.addEventListener("click", () => startRoomMigrationStep1(roomInput.value));
        inputRow.append(roomInput, step1Btn);

        const hint = document.createElement("div");
        hint.className = "cg-muted";
        hint.textContent = "先帶全文＋便條紙去新房確認無誤，再按上方「步驟 2」通知舊房全員自動切換。下方原「文件房間」僅切換自己。";

        card.append(h3, curLine, copyRow, inputRow, hint);
        sidebar.prepend(card);
        sidebar.prepend(head);
      }
    }
  }

  if (CONFIG.enableRoomTools) {
    setupRoomDrawer();
    if (!maybeRunBounceNotify()) {
      maybeApplyMigrationDraft();
      watchRoomMovedBanner();
      setInterval(watchRoomMovedBanner, 1000);
    }
  }

  rememberAutoTxtChoice();
  restoreAutoTxtAfterReload();

  // 放在最後：它要用到第 5 節才建立的 scroller。
  restoreScrollAfterReload();

  console.log("[守門員] 已啟動：推送看門狗、同步狀態、螢光限流、捲動防跳、版面修正、房間搬家");
  }
})();
