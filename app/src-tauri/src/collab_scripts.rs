//! 注入協作 WebView 的 JS 腳本常數與建構器。

/// 協作工具守門員腳本，直接內嵌注入 App 協作視窗。
pub(crate) const COLLAB_GUARD_SCRIPT: &str =
    include_str!("../../../tools/collab-guard/collab-guard.user.js");

/// 開頁前於 document start 清除 IndexedDB 舊快取（防 y-indexeddb 套用大量墓碑卡死主執行緒），每視窗僅清一次。
pub(crate) const COLLAB_CLEAR_CACHE_SCRIPT: &str = r#"
(function () {
  try {
    if (sessionStorage.getItem("nstCollabCacheCleared")) return;
    sessionStorage.setItem("nstCollabCacheCleared", String(Date.now()));
  } catch (e) {
    console.warn("[App] 讀不到 sessionStorage，照樣清快取", e);
  }
  var prefix = "collab-word-helper4:";
  var fallback = "helper4-blank-room-20260724";
  var room = new URLSearchParams(location.search).get("room");
  try { room = room || localStorage.getItem("collabWordRoom"); } catch (e) { console.warn("[App] 讀不到 localStorage", e); }
  var norm = String(room || fallback).trim().replace(/\s+/g, "-").replace(/[^\w一-龥-]/g, "") || fallback;
  function drop(name) {
    var req = indexedDB.deleteDatabase(name);
    req.onsuccess = function () { console.info("[App] 已清除協作工具本機快取", name); };
    req.onerror = function () { console.warn("[App] 清除協作工具本機快取失敗", name, req.error); };
    req.onblocked = function () { console.warn("[App] 清除快取被擋住（還有別的連線）", name); };
  }
  drop(prefix + norm);
  if (indexedDB.databases) {
    indexedDB.databases().then(function (list) {
      list.forEach(function (d) { if (d.name && d.name.indexOf(prefix) === 0 && d.name !== prefix + norm) drop(d.name); });
    }, function (e) { console.warn("[App] 列不出 IndexedDB", e); });
  }
})();
"#;

/// 守門員專用設定：縮小時也補讀，且收到 [MOVED:新房名] 時自動切換。
pub(crate) const COLLAB_GUARD_CONFIG_SCRIPT: &str =
    "window.__collabGuardConfig = { backfillWhenHidden: true, autoFollowRoomMove: true };";

pub(crate) const COLLAB_ACTIVITY_SCRIPT: &str = r#"
(function () {
  var mark = function () { window.__nstLastInputAt = Date.now(); };
  ['keydown', 'input', 'mousedown', 'wheel', 'paste', 'touchstart'].forEach(function (t) {
    window.addEventListener(t, mark, true);
  });
})();
"#;

pub(crate) const COLLAB_IDLE_SCRIPT: &str = r#"
(function () {
  var t = window.__nstLastInputAt || 0;
  var secs = t ? Math.floor((Date.now() - t) / 1000) : 999999;
  var out = String(secs);
  var g = window.__collabGuard;
  if (g && (g.syncedAt || g.pushedAt || g.room)) {
    out += ',' + (g.syncedAt || 0) + ',' + (g.pushedAt || 0) + ',' + (g.room || '');
  }
  if (g && g.autoReload) {
    out += '|' + JSON.stringify(g.autoReload);
    g.autoReload = null;
  }
  if (window.__TAURI__ && window.__TAURI__.core && window.__TAURI__.core.invoke) {
    window.__TAURI__.core.invoke('receive_scraped_text', { text: { Ok: out }, id: window.__nstReqId })
      .catch(function () {});
  }
})();
"#;

/// 透過 `Quill.getText()` 讀取整份文件（側欄大綱只列 h1-h3，純文字寫入會漏讀）；未載入完成回 `[未就緒]`。
pub(crate) const SCRAPE_SCRIPT: &str = r#"
(function() {
  function send(payload) {
    if (!(window.__TAURI__ && window.__TAURI__.core && window.__TAURI__.core.invoke)) {
      console.error('[news-script-tool] window.__TAURI__.core.invoke unavailable in collab webview.', payload);
      return;
    }
    window.__TAURI__.core.invoke('receive_scraped_text', { text: payload, id: window.__nstReqId })
      .catch((e) => console.error('[news-script-tool] receive_scraped_text invoke rejected', e));
  }
  try {
    var notReady = ['正在載入共同文章', '連線中', '離線'];
    var readyPrefixes = ['已同步', '同步中', '待同步'];
    var statusIds = ['syncStatusBadgeText', 'statusText'];
    var statusResolved = false;
    for (var s = 0; s < statusIds.length; s++) {
      var sn = document.getElementById(statusIds[s]);
      if (!sn || (sn.children && sn.children.length)) continue;
      var st = (sn.textContent || '').trim();
      for (var j = 0; j < notReady.length; j++) {
        if (st.indexOf(notReady[j]) === 0) {
          send({ Err: '[未就緒] 協作工具顯示「' + st + '」，文件還沒讀完或沒連上，這一輪先不比對、不寫入。' });
          return;
        }
      }
      for (var r = 0; r < readyPrefixes.length; r++) {
        if (st.indexOf(readyPrefixes[r]) === 0) {
          statusResolved = true;
          break;
        }
      }
      if (statusResolved) break;
    }
    if (!statusResolved) {
      var nodes = document.querySelectorAll('span, div, small, p');
      for (var i = 0; i < nodes.length; i++) {
        var n = nodes[i];
        if (n.children.length || (n.closest && n.closest('.ql-editor, .outline-list'))) continue;
        var t = (n.textContent || '').trim();
        for (var k = 0; k < notReady.length; k++) {
          if (t.indexOf(notReady[k]) === 0) {
            send({ Err: '[未就緒] 協作工具顯示「' + t + '」，文件還沒讀完或沒連上，這一輪先不比對、不寫入。' });
            return;
          }
        }
      }
    }
    var g = window.__collabGuard;
    if (g && g.coldBackfillDone === false) {
      var mins = g.coldRequestedAt ? Math.floor((Date.now() - g.coldRequestedAt) / 60000) : 0;
      var tail = mins >= 3
        ? '已經等了 ' + mins + ' 分鐘（試了 ' + (g.coldAttempts || 0) + ' 次' + (g.coldLastError ? '，上次：' + g.coldLastError : '') + '），請在協作視窗按 F5 重新整理。'
        : '這一輪先不比對、不寫入。';
      send({ Err: '[未就緒] 守門員還在補讀整份協作文件（開頁時顯示的可能是舊的快取），' + tail });
      return;
    }
    if (g && (g.receiveStalled || g.backfillInFlight)) {
      var why = g.receiveStalled
        ? ('守門員偵測到協作頁收不到別人的更新' + (g.staleReason ? '（' + g.staleReason + '）' : ''))
        : '守門員正在背景補讀整份協作文件';
      var waitSince = g.receiveStalled ? (g.staleSince || g.backfillStartedAt || 0) : (g.backfillStartedAt || 0);
      var waitMins = waitSince ? Math.floor((Date.now() - waitSince) / 60000) : 0;
      var waitTail = waitMins >= 3
        ? '已經等了 ' + waitMins + ' 分鐘，請在協作視窗按 F5 重新整理。'
        : '這一輪先不比對、不寫入。';
      send({ Err: '[未就緒] ' + why + '，' + waitTail });
      return;
    }
    if (typeof Quill === 'undefined' || !Quill.find) {
      send({ Err: '協作工具頁面上找不到 Quill，無法讀取文件內容。' });
      return;
    }
    var container = document.querySelector('#editor');
    if (!container) { send({ Err: '找不到編輯器容器 #editor。' }); return; }
    var q = Quill.find(container);
    if (!q || typeof q.getText !== 'function') {
      send({ Err: '取不到 Quill 編輯器實例，無法讀取文件內容。' });
      return;
    }
    var text = q.getText();
    if (!text || !text.trim()) {
      send({ Err: '協作工具文件目前是空的，請確認已經連上房間且文件已同步完成。' });
      return;
    }
    send({ Ok: text });
  } catch (e) {
    send({ Err: String(e) });
  }
})();
"#;

/// 寫入與時間校正腳本共用的前導函式（`app/tests/fake-quill.html` 涵蓋兩者）：
/// - `send(payload)`：連同 `window.__nstReqId` 回傳結果；`findQuill` 從 `#editor` 取得實例。
/// - `nudgePush()`：派送 `pagehide` 補送事件觸發立即上傳（小幫手上限 48,000 字元）。
const COLLAB_EDIT_PRELUDE: &str = r#"
      function send(payload) {
        if (!(window.__TAURI__ && window.__TAURI__.core && window.__TAURI__.core.invoke)) return;
        window.__TAURI__.core.invoke('receive_scraped_text', { text: payload, id: window.__nstReqId })
          .catch(function(e) { console.error('[news-script-tool] reply failed', e); });
      }
      function findQuill(action, method) {
        if (typeof Quill === 'undefined' || !Quill.find) {
          send({ Err: '協作工具頁面上找不到 Quill，無法' + action + '。' });
          return null;
        }
        var container = document.querySelector('#editor');
        if (!container) { send({ Err: '找不到編輯器容器 #editor。' }); return null; }
        var q = Quill.find(container);
        if (!q || typeof q[method] !== 'function') {
          send({ Err: '取不到 Quill 編輯器實例，無法' + action + '。' });
          return null;
        }
        return q;
      }
      function nudgePush() {
        try {
          var g = window.__collabGuard;
          if (g && (
            (typeof g.canPush === 'function' && !g.canPush()) ||
            g.coldBackfillDone === false ||
            g.receiveStalled ||
            g.backfillInFlight
          )) {
            return;
          }
          window.dispatchEvent(new Event('pagehide'));
        }
        catch (nudgeErr) { console.warn('[news-script-tool] pagehide nudge failed', nudgeErr); }
      }"#;

pub(crate) fn build_append_script(text: &str) -> String {
    let payload = serde_json::to_string(text).unwrap_or_else(|_| "\"\"".into());
    format!(
        r#"
    (function() {{
{prelude}
      try {{
        window.__collabGuardIgnoreDomUntil = Date.now() + 3000;
        var q = findQuill('寫入', 'insertText');
        if (!q) return;
        var importedText = {payload};
        var insertIndex = Math.max(0, q.getLength() - 1);
        var existingText = q.getText(0, insertIndex);
        var separator = existingText.trim() ? '\n\n' : '';
        var prevHeader = (separator && typeof q.getFormat === 'function')
          ? ((q.getFormat(insertIndex) || {{}}).header || null)
          : null;
        var textToInsert = separator + importedText;
        q.insertText(insertIndex, textToInsert, 'user');

        // 對齊協作頁「自動標題」規則，將時間行與分隔線設為 h1 以出現在側欄大綱。
        // 末尾若是標題行，Quill 插入換行可能讓空白分隔行與新內文繼承標題格式；
        // 先核對原末尾標題未遺失，再只清除實際繼承到 header 的新行。
        var timecodePattern = /\d{{1,3}}\s*[:：]\s*[0-5]\d\s*[:：]\s*[0-5]\d/;
        var separatorPattern = /(?:[=＝]\s*){{3,}}/;
        var headingCount = 0;
        try {{
          var hasHeaderAt = function (pos) {{
            if (typeof q.getFormat !== 'function') return true;
            var fmt = q.getFormat(pos);
            return !!(fmt && fmt.header);
          }};
          if (prevHeader && typeof q.getFormat === 'function') {{
            var afterPrev = q.getFormat(insertIndex);
            if (!afterPrev || afterPrev.header !== prevHeader) {{
              q.formatLine(insertIndex, 1, 'header', prevHeader, 'user');
            }}
          }}
          if (separator && hasHeaderAt(insertIndex + 1)) {{
            q.formatLine(insertIndex + 1, 1, 'header', false, 'user');
          }}
          var lines = q.getLines(insertIndex + separator.length, importedText.length);
          lines.forEach(function (line) {{
            var lineStart = q.getIndex(line);
            var lineText = q.getText(lineStart, line.length()).replace(/\n$/, '');
            if (timecodePattern.test(lineText) || separatorPattern.test(lineText)) {{
              q.formatLine(lineStart, Math.max(1, lineText.length), 'header', 1, 'user');
              headingCount += 1;
            }} else if (hasHeaderAt(lineStart)) {{
              q.formatLine(lineStart, Math.max(1, lineText.length), 'header', false, 'user');
            }}
          }});
        }} catch (fmtErr) {{
          console.error('[news-script-tool] heading formatting failed', fmtErr);
        }}

        nudgePush();
        var lineCount = importedText.split('\n').length;
        send({{ Ok: '已寫入 ' + lineCount + ' 行到文件最下方（其中 ' + headingCount + ' 行設為標題）。' }});
      }} catch (e) {{
        send({{ Err: String(e) }});
      }}
    }})();
    "#,
        prelude = COLLAB_EDIT_PRELUDE
    )
}

/// 切換協作視窗房間／網址前的準備腳本：
/// 放行守門員的 `beforeunload` 攔截（避免原生「要離開網站嗎？」彈窗卡住 `navigate`），
/// 同步更新 `localStorage.collabWordRoom`，並立即回報完成。
pub(crate) fn build_room_switch_prepare_script(target_room: &str) -> String {
    let persist_stmt = if target_room.is_empty() {
        "localStorage.removeItem('collabWordRoom');".to_string()
    } else {
        format!(
            "localStorage.setItem('collabWordRoom', {});",
            serde_json::to_string(target_room).unwrap_or_else(|_| "\"\"".into())
        )
    };
    format!(
        r#"
(function () {{
  try {{
    if (typeof window.__collabGuardAllowUnload === 'function') window.__collabGuardAllowUnload(10000);
    window.onbeforeunload = null;
  }} catch (e) {{
    console.warn('[news-script-tool] allow unload failed', e);
  }}
  try {{
    {persist_stmt}
  }} catch (e) {{
    console.warn('[news-script-tool] persist collabWordRoom failed', e);
  }}
  if (window.__TAURI__ && window.__TAURI__.core && window.__TAURI__.core.invoke) {{
    window.__TAURI__.core.invoke('receive_scraped_text', {{ text: {{ Ok: 'ok' }}, id: window.__nstReqId }})
      .catch(function (e) {{ console.warn('[news-script-tool] room switch ack failed', e); }});
  }}
}})();
"#
    )
}

pub(crate) fn build_correct_script(fixes: &[news_script_core::doc_match::TimeCorrection]) -> String {
    let payload = serde_json::to_string(fixes).unwrap_or_else(|_| "[]".into());
    format!(
        r#"
    (function() {{
{prelude}
      try {{
        window.__collabGuardIgnoreDomUntil = Date.now() + 3000;
        var q = findQuill('校正時間', 'updateContents');
        if (!q) return;
        var Delta = Quill.import('delta');
        var fixes = {payload};
        var results = fixes.map(function (f) {{
          try {{
            var line = q.getLines()[f.line];
            if (!line) return {{ ok: false, reason: '文件沒有第 ' + (f.line + 1) + ' 行了' }};
            var start = q.getIndex(line);
            var lineLen = Math.max(0, line.length() - 1);
            var text = q.getText(start, lineLen);
            if (text !== f.line_text) return {{ ok: false, reason: '該行內容已變動：' + text }};
            if (text.substr(f.offset, f.old_time.length) !== f.old_time) return {{ ok: false, reason: '舊時間不在原位' }};
            if (q.getText(start, f.offset) !== text.slice(0, f.offset)) return {{ ok: false, reason: '時間前方含非文字元素，無法精準定位' }};
            var at = start + f.offset;
            if (q.getText(at, f.old_time.length) !== f.old_time) return {{ ok: false, reason: '實際位置文字與舊時間不符' }};
            var ops = q.getContents(at, f.old_time.length).ops;
            var attrs = (ops[0] && ops[0].attributes) || {{}};
            q.updateContents(new Delta().retain(at).delete(f.old_time.length).insert(f.new_time, attrs), 'user');
            var expected = text.slice(0, f.offset) + f.new_time + text.slice(f.offset + f.old_time.length);
            var updatedLine = q.getLines()[f.line];
            var afterLen = updatedLine ? Math.max(0, updatedLine.length() - 1) : expected.length;
            if (q.getText(start, afterLen) !== expected) return {{ ok: false, reason: '改完後內容跟預期不同' }};
            return {{ ok: true }};
          }} catch (e) {{
            return {{ ok: false, reason: String(e) }};
          }}
        }});
        nudgePush();
        send({{ Ok: JSON.stringify(results) }});
      }} catch (e) {{
        send({{ Err: String(e) }});
      }}
    }})();
    "#,
        prelude = COLLAB_EDIT_PRELUDE
    )
}
