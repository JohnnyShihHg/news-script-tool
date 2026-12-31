/**
 * Pure decision logic for 剪輯頁 (cut list, delivery state/alerts, watch bar,
 * runtime setup checks, and frame-based timeline math).
 */
(function (root, factory) {
  const deps =
    typeof module === "object" && module.exports
      ? Object.assign({}, require("./script.js"), require("./inews.js"))
      : (root.AppLogic || {});
  const api = factory(deps);
  if (typeof module === "object" && module.exports) module.exports = api;
  else root.AppLogic = Object.assign(root.AppLogic || {}, api);
})(typeof self !== "undefined" ? self : globalThis, function ({ hhmmToMinutes }) {
  /** "2026-12-08" → "20261208"（state、review 資料夾的檔名）。 */
  function cutDayKey(iso) {
    return String(iso || "").replace(/-/g, "");
  }

  /** 播出日分界（例 02:00）以前算前一天（24 節屬於前一個播出日）。 */
  function cutDefaultDay(now, dayStartText) {
    const dayStart = hhmmToMinutes(dayStartText) ?? 120;
    const d = new Date(now.getFullYear(), now.getMonth(), now.getDate());
    if (now.getHours() * 60 + now.getMinutes() < dayStart) d.setDate(d.getDate() - 1);
    const p = (n) => String(n).padStart(2, "0");
    return `${d.getFullYear()}-${p(d.getMonth() + 1)}-${p(d.getDate())}`;
  }

  function cutShowHour(show) {
    const m = /^(\d{2})/.exec(String(show || ""));
    return m ? m[1] : "";
  }

  /** 搬移進度超過幾毫秒沒更新就視為卡住（例如網芳掛住或寫爆無回應）。 */
  const CUT_DELIVER_STALL_MS = 25_000;

  function cutDeliverStopped(review) {
    return review?.deliver === "stop";
  }

  function cutCanDeliver(rec, review) {
    return Boolean(
      rec &&
        rec.status === "已剪輯" &&
        rec.output &&
        Number.isFinite(rec.start) &&
        (rec.check === "人工" || review?.verdict === "對"),
    );
  }

  function cutDeliverControl(deliver) {
    const kind = deliver?.kind || "none";
    if (["queued", "copying", "retrying", "stalled", "error", "paused"].includes(kind)) {
      return {
        show: true,
        action: "stop",
        text: "⏹ 停止搬移",
        title: "停止將這則影片搬移／重試到上傳資料夾（不影響已確認或重剪紀錄）",
        disabled: false,
        kind: "stop",
      };
    }
    if (kind === "stopping") {
      return {
        show: true,
        action: "",
        text: "⏹ 停止搬移中…",
        title: "已送出停止搬移要求，正在中止目前傳輸",
        disabled: true,
        kind: "stopping",
      };
    }
    if (kind === "stopped") {
      return {
        show: true,
        action: "resume",
        text: "▶ 繼續搬移",
        title: "重新排入這則影片搬移到上傳資料夾",
        disabled: false,
        kind: "resume",
      };
    }
    return { show: false, action: "", text: "", title: "", disabled: false, kind: "" };
  }

  /**
   * 單則影片目前的搬移（複製到上傳資料夾）狀態。
   * kind：`"none" | "paused" | "queued" | "copying" | "retrying" | "stopping" | "stopped" | "stalled" | "error" | "done" | "skipped"`。
   */
  function cutDeliverState(slug, rec, review, opts) {
    const o = opts || {};
    const day = o.day || "";
    const nowMs = Number.isFinite(o.nowMs) ? o.nowMs : Date.now();
    const make = (kind, extra = {}) => ({
      kind,
      busy: false,
      alert: false,
      percent: 0,
      folder: "",
      errorKind: "",
      tag: "",
      rightBtn: "",
      text: "",
      key: "",
      ...extra,
    });
    const stopped = cutDeliverStopped(review);
    const eligible = cutCanDeliver(rec, review);
    const vouched = eligible && !stopped;
    const act = o.delivering;
    const active = act && act.slug === slug && (!day || !act.day || act.day === day) ? act : null;
    if (active) {
      const pct = Number.isFinite(active.percent) ? Math.max(0, Math.min(100, Math.round(active.percent))) : 0;
      const folder = String(active.folder || "");
      if (!vouched) {
        if (o.watchRunning !== false) {
          return make("stopping", {
            busy: true,
            alert: false,
            percent: pct,
            folder,
            tag: "停止搬移中",
            rightBtn: "⏹ 停止搬移中…",
            text: "已要求停止搬移，正在中止目前傳輸…",
          });
        }
      } else {
        const updatedMs = Number.isFinite(active.updated_at) ? active.updated_at * 1000 : 0;
        if (updatedMs > 0 && nowMs - updatedMs >= CUT_DELIVER_STALL_MS) {
          const secs = Math.max(1, Math.round((nowMs - updatedMs) / 1000));
          return make("stalled", {
            busy: true,
            alert: true,
            percent: pct,
            folder,
            errorKind: "stalled",
            tag: "搬移卡住",
            rightBtn: "⚠ 搬移卡住（重試搬移中）",
            text: `搬移至 ${folder || "上傳資料夾"} 超過 ${secs} 秒無進度，請檢查對方空間或連線`,
            key: `${slug}|stalled|${active.started_at || ""}`,
          });
        }
        if (active.retrying) {
          return make("retrying", {
            busy: true,
            percent: pct,
            folder,
            tag: pct > 0 ? `重試搬移 ${pct}%` : "重試搬移中",
            rightBtn: pct > 0 ? `↻ 重試搬移中 ${pct}%` : "↻ 重試搬移中…",
            text: `正在重試搬移至 ${folder || "上傳資料夾"}（${pct}%）`,
          });
        }
        return make("copying", {
          busy: true,
          percent: pct,
          folder,
          tag: pct > 0 ? `搬移中 ${pct}%` : "搬移中",
          rightBtn: pct > 0 ? `🚚 搬移中 ${pct}%` : "🚚 搬移中…",
          text: `正在搬移至 ${folder || "上傳資料夾"}（${pct}%）`,
        });
      }
    }

    const entry = (o.delivered || {})[slug];
    if (entry && entry.status === "error" && (vouched || (!rec && !stopped))) {
      const errKind = String(entry.error_kind || "io_error");
      const folder = String(entry.folder || "");
      const msg = String(entry.error || "搬移失敗，背景重試中");
      const watchStopped = o.watchRunning === false;
      const retrySuffix = watchStopped ? "（未啟動同步）" : "（重試搬移中）";
      return make("error", {
        busy: !watchStopped,
        alert: true,
        folder,
        errorKind: errKind,
        tag: errKind === "disk_full" ? "空間不足" : errKind === "missing_dir" ? "無目標夾" : "搬移失敗",
        rightBtn: errKind === "disk_full" ? `⚠ 空間不足${retrySuffix}` : `⚠ 搬移失敗${retrySuffix}`,
        text: msg,
        key: `${slug}|${errKind}|${entry.first_at || msg}`,
      });
    }
    if (entry && (entry.status === "skipped" || entry.skipped)) {
      return make("skipped", {
        percent: 100,
        folder: String(entry.folder || ""),
        text: String(entry.skipped || "目標資料夾已有同名檔，未覆蓋"),
      });
    }
    if (entry && entry.stamp) {
      return make("done", {
        percent: 100,
        folder: String(entry.folder || ""),
        text: entry.dest ? `已搬移至 ${entry.dest}` : "已搬移至上傳資料夾",
      });
    }
    if (eligible && stopped && o.deliverEnabled) {
      return make("stopped", {
        busy: false,
        alert: false,
        tag: "已停止搬移",
        rightBtn: "",
        text: "已停止搬移至上傳資料夾（可按「繼續搬移」重新排入）",
      });
    }
    if (vouched && o.deliverEnabled) {
      if (o.watchRunning === false) {
        return make("paused", {
          busy: false,
          tag: "待搬移",
          rightBtn: "⏸ 未啟動同步（待搬移）",
          text: "已確認，但自動剪輯未啟動，啟動後才會自動搬移至上傳資料夾",
        });
      }
      return make("queued", {
        busy: true,
        tag: "等待搬移",
        rightBtn: "⏳ 等待搬移…",
        text: "已確認，排隊等待背景搬移至上傳資料夾…",
      });
    }
    return make("none");
  }

  /** 彙整需要跳 Windows 通知／頂部警示條的搬移異常（滿碟、失敗、卡住）。 */
  function cutDeliverAlerts({ delivered, delivering, watchAlerts, state, reviews, day, nowMs } = {}) {
    const now = Number.isFinite(nowMs) ? nowMs : Date.now();
    const bySlug = new Map();
    const isSuppressed = (slug, itemDay) => {
      if (itemDay && day && itemDay !== day) return false;
      const rev = reviews?.[slug];
      if (cutDeliverStopped(rev)) return true;
      if (state && Object.prototype.hasOwnProperty.call(state, slug)) {
        return !cutCanDeliver(state[slug], rev);
      }
      return false;
    };
    const pushAlert = (slug, errorKind, folder, error, key, itemDay = "") => {
      if (!slug || bySlug.has(slug) || isSuppressed(slug, itemDay)) return;
      const title =
        errorKind === "disk_full"
          ? "⚠ 剪輯搬移失敗：對方資料夾空間不足"
          : errorKind === "stalled"
            ? "⚠ 剪輯搬移卡住"
            : "⚠ 剪輯搬移失敗";
      bySlug.set(slug, { key, slug, errorKind, folder, title, body: `${slug}：${error}`, error });
    };

    if (delivering && delivering.slug) {
      const updatedMs = Number.isFinite(delivering.updated_at) ? delivering.updated_at * 1000 : 0;
      if (updatedMs > 0 && now - updatedMs >= CUT_DELIVER_STALL_MS) {
        const secs = Math.max(1, Math.round((now - updatedMs) / 1000));
        const folder = String(delivering.folder || "");
        const msg = `搬移至 ${folder || "上傳資料夾"} 超過 ${secs} 秒無進度，請檢查對方空間或網路`;
        pushAlert(
          delivering.slug,
          "stalled",
          folder,
          msg,
          `${delivering.slug}|stalled|${delivering.started_at || ""}`,
          String(delivering.day || ""),
        );
      }
    }
    for (const [slug, entry] of Object.entries(delivered || {})) {
      if (!entry || entry.status !== "error") continue;
      const errKind = String(entry.error_kind || "io_error");
      const msg = String(entry.error || "搬移失敗，背景將自動重試");
      pushAlert(slug, errKind, String(entry.folder || ""), msg, `${slug}|${errKind}|${entry.first_at || msg}`, day || "");
    }
    for (const [rawKey, item] of Object.entries(watchAlerts || {})) {
      if (!item || !item.slug) continue;
      const keyDay = rawKey.includes("|") ? rawKey.slice(0, rawKey.indexOf("|")) : "";
      const itemDay = String(item.day || keyDay || "");
      const errKind = String(item.error_kind || "io_error");
      const msg = String(item.error || "搬移失敗，背景將自動重試");
      pushAlert(item.slug, errKind, String(item.folder || ""), msg, `${item.slug}|${errKind}|${item.first_at || msg}`, itemDay);
    }
    return [...bySlug.values()];
  }

  function cutRightButtonText(right, deliver) {
    if (!right) return "✓ 確認沒問題";
    if (deliver && deliver.rightBtn) return deliver.rightBtn;
    return "✓ 已確認（撤回）";
  }

  /** 一則的狀態標籤 {text, kind}；搬移中／異常優先顯示，人工看過一律算「已確認」。 */
  function cutLabel(rec, review, deliver, req) {
    if (deliver) {
      if (deliver.kind === "error" || deliver.kind === "stalled") {
        return { text: deliver.tag || "搬移失敗", kind: "deliver-err" };
      }
      if (deliver.kind === "stopped") {
        return { text: deliver.tag || "已停止搬移", kind: "deliver-stopped" };
      }
      if (deliver.kind === "paused") {
        return { text: deliver.tag || "待搬移", kind: "deliver-paused" };
      }
      if (deliver.kind === "copying" || deliver.kind === "retrying" || deliver.kind === "queued" || deliver.kind === "stopping") {
        return { text: deliver.tag || "搬移中", kind: "moving" };
      }
    }
    if (req && req.kind === "waiting") {
      return req.waitingRecording ? { text: "等封檔出片", kind: "wait" } : { text: "出片中", kind: "moving" };
    }
    if (req && req.kind === "stale" && req.waitingRecording) {
      return { text: "暫停等封檔", kind: "pending" };
    }
    const status = rec && rec.status;
    if (status === "已剪輯") {
      const verdict = review && review.verdict;
      if (rec.hold && !rec.output) {
        return verdict === "對" ? { text: "等出片", kind: "wait" } : { text: "草稿未出片", kind: "pending" };
      }
      if (rec.check === "人工" || verdict === "對" || verdict === "重剪") return { text: "已確認", kind: "reviewed" };
      if (rec.check === "草稿") return { text: "草稿", kind: "pending" };
      if (rec.check === "對不上" || !rec.tape_file) return { text: "待確認", kind: "pending" };
      if (rec.check === "對上") return { text: "已剪", kind: "done" };
      return { text: "已剪", kind: "plain" };
    }
    if (status === "等待中" || status === "可剪") return { text: "等待中", kind: "wait" };
    if (status === "不出片") return { text: "不出片", kind: "noclip" };
    return { text: "不處理", kind: "skip" };
  }

  /** 剪輯清單時間短字："HH:MM"。 */
  function cutClock(s) {
    return String(s || "").slice(0, 5);
  }

  /** 剪輯記錄片長（整數秒）；無起訖時為 null。 */
  function cutSeconds(rec) {
    return rec && Number.isFinite(rec.start) && Number.isFinite(rec.end) ? Math.round(rec.end - rec.start) : null;
  }

  /** 剪輯詳情區顯示在 slug 下方的標題文字（空白時回傳空字串，不重複顯示 slug）。 */
  function cutDetailTitle(rec) {
    return String(rec?.title || "").trim();
  }

  /** ch04 預覽格號與載入狀態的右欄精簡提示字（避免撐寬走帶列出現橫向捲軸）。 */
  function cutFrameNote({ player, pv, shownFrame } = {}) {
    if (player !== "preview") return "";
    if (pv?.loading) return `預覽準備中（約 ${Math.max(3, Math.round(pv.seconds / 10))}s）…`;
    if (pv?.error) return "⚠ 預覽失敗";
    if (shownFrame?.got === null) return "超出預覽範圍";
    if (shownFrame && shownFrame.got !== shownFrame.want) {
      return "⚠ 格號不符";
    }
    return shownFrame ? "格號已確認 ✓" : "";
  }

  /** ch04 預覽格號與載入狀態的完整說明（供滑鼠 hover tooltip 顯示）。 */
  function cutFrameNoteTitle({ player, pv, shownFrame } = {}) {
    if (player !== "preview") return "";
    if (pv?.loading) return `ch04 預覽準備中（${pv.seconds} 秒的範圍，約 ${Math.max(3, Math.round(pv.seconds / 10))} 秒）…`;
    if (pv?.error) return `⚠ ch04 預覽失敗：${pv.error}`;
    if (shownFrame?.got === null) return "播放頭在預覽範圍外";
    if (shownFrame && shownFrame.got !== shownFrame.want) {
      return `⚠ 畫面是第 ${shownFrame.got} 格，時間軸是第 ${shownFrame.want} 格：不能送出`;
    }
    return shownFrame ? "畫面格號已確認 ✓" : "";
  }

  function cutAiredAt(rec) {
    if (rec && typeof rec.start === "number" && Number.isFinite(rec.start)) return rec.start;
    const m = /^(\d{1,2}):(\d{2})(?::(\d{2}))?/.exec(String((rec && rec.written) || ""));
    return m ? Number(m[1]) * 3600 + Number(m[2]) * 60 + Number(m[3] || 0) : -1;
  }

  /** 依節次分組（新節次在上），同節次依播出時間（新在上），前面插 `==== hh ====` 分隔。 */
  function cutRows(state, reviews, opts) {
    const o = opts || {};
    const filter = o.filter || "all";
    const rows = [];
    for (const [slug, rec] of Object.entries(state || {})) {
      const label = cutLabel(rec, (reviews || {})[slug]);
      if (label.kind === "skip" && !o.showSkipped) continue;
      if (filter === "pending" && label.kind !== "pending") continue;
      if (filter === "noclip" && label.kind !== "noclip") continue;
      const written = String(rec.written || "");
      rows.push({ type: "row", slug, written, at: cutAiredAt(rec), hour: cutShowHour(rec.show), label, rec });
    }
    rows.sort((a, b) => {
      if (!a.hour !== !b.hour) return a.hour ? -1 : 1;
      if (a.hour !== b.hour) return a.hour < b.hour ? 1 : -1;
      if (a.at !== b.at) return a.at < b.at ? 1 : -1;
      return a.slug < b.slug ? -1 : a.slug > b.slug ? 1 : 0;
    });
    const out = [];
    let last = null;
    for (const r of rows) {
      if (r.hour !== last) {
        out.push({ type: "divider", hour: r.hour });
        last = r.hour;
      }
      out.push(r);
    }
    return out;
  }

  function cutStats(state, reviews) {
    const s = { done: 0, pending: 0, noclip: 0, seen: 0, right: 0, wrong: 0, rate: null };
    for (const [slug, rec] of Object.entries(state || {})) {
      const review = (reviews || {})[slug];
      const kind = cutLabel(rec, review).kind;
      if (rec.status === "已剪輯") s.done += 1;
      if (kind === "pending") s.pending += 1;
      if (kind === "noclip") s.noclip += 1;
      const v = review && review.verdict;
      if (v === "對") s.right += 1;
      else if (v === "重剪" || rec.check === "人工") s.wrong += 1;
    }
    s.seen = s.right + s.wrong;
    s.rate = s.seen ? Math.round((s.right / s.seen) * 100) : null;
    return s;
  }

  // --- 剪輯頁時間軸（格號＝origin + n * CUT_FRAME） ---
  const CUT_FRAME = 1001 / 30000;
  const CUT_MIN_FRAMES = Math.ceil(3 / CUT_FRAME);
  const CUT_MAX_FRAMES = Math.floor(900 / CUT_FRAME);

  function cutClockText(sec, withMs = true) {
    if (!Number.isFinite(sec)) return "";
    const neg = sec < 0;
    let ms = Math.round((neg ? sec + 86400 : sec) * 1000);
    ms = ((ms % 86400000) + 86400000) % 86400000;
    const p = (n, w = 2) => String(n).padStart(w, "0");
    const text = `${p(Math.floor(ms / 3600000))}:${p(Math.floor(ms / 60000) % 60)}:${p(Math.floor(ms / 1000) % 60)}`;
    return (neg ? "前一天 " : "") + (withMs ? `${text}.${p(ms % 1000, 3)}` : text);
  }

  const CUT_PREVIEW_MAX_SECONDS = 1200;

  function cutView(baseIn, baseOut, extra = 0) {
    const lenFrames = baseOut - baseIn + 1;
    const len = lenFrames * CUT_FRAME;
    const rawPad = Math.round((Math.max(8, len * 0.25) + 30 * extra) / CUT_FRAME);
    const maxTotalFrames = Math.floor(CUT_PREVIEW_MAX_SECONDS / CUT_FRAME);
    const maxPad = Math.max(0, Math.floor((maxTotalFrames - lenFrames) / 2));
    const pad = Math.min(rawPad, maxPad);
    return { a: baseIn - pad, b: baseOut + pad };
  }

  function cutEditFor(rec, extra = 0) {
    if (!rec || !Number.isFinite(rec.start) || !Number.isFinite(rec.end) || rec.end <= rec.start) return null;
    const frames = Math.max(Math.round((rec.end - rec.start) / CUT_FRAME), 1);
    const outF = frames - 1;
    const view = cutView(0, outF, extra);
    return { origin: rec.start, baseIn: 0, baseOut: outF, inF: 0, outF, extra, view, zoom: view, head: 0, sel: "" };
  }

  /** 解析播出時間錨點（支援秒數、HH:MM:SS / 24:xx 字串，或含日期的字串結尾時間）。 */
  function cutParseAnchorTime(val) {
    if (typeof val === "number") {
      return Number.isFinite(val) && val >= -7200 ? val : null;
    }
    const text = String(val ?? "").trim();
    if (!text) return null;
    const direct = cutParseClock(text);
    if (direct !== null) return direct;
    const tail = /(\d{1,2}:\d{2}(?::\d{2}(?:\.\d{1,3})?)?)$/.exec(text);
    return tail ? cutParseClock(tail[1]) : null;
  }

  /** 有成品照 cutEditFor；「等待中」「可剪」「不出片」「不處理」也給預設範圍讓人手動定位介入。 */
  function cutEditForRecord(rec) {
    const edit = cutEditFor(rec);
    if (
      edit ||
      !rec ||
      (rec.status !== "不出片" && rec.status !== "不處理" && rec.status !== "等待中" && rec.status !== "可剪")
    ) {
      return edit;
    }
    const dur = Number.isFinite(rec.tape_seconds) && rec.tape_seconds > 0
      ? Math.min(Math.max(rec.tape_seconds, 3), 900)
      : 90;
    if (rec.guess !== undefined && rec.guess !== null) {
      if (!Number.isFinite(rec.guess) || rec.guess < -7200) return null;
      const g = cutEditMoveTo(null, rec.guess, dur);
      return g && { ...g, untouchedRough: true };
    }
    const airedSec = cutParseAnchorTime(rec.aired);
    if (airedSec !== null) {
      const a = cutEditMoveTo(null, airedSec, dur);
      return a && { ...a, untouchedRough: true };
    }
    const writtenSec = cutAiredAt(rec);
    if (!(writtenSec >= 0)) return null;
    const w = cutEditMoveTo(null, writtenSec, dur);
    return w && { ...w, untouchedRough: true };
  }

  function cutEditMoveTo(edit, seconds, length) {
    const len = edit ? (edit.outF - edit.inF + 1) * CUT_FRAME : length;
    const next = cutEditFor({ start: seconds, end: seconds + len });
    return next && { ...next, rough: true };
  }

  function cutParseClock(text) {
    const raw = String(text ?? "").trim();
    const m = /^(\d{1,2}):(\d{2})(?::(\d{2})(?:\.(\d{1,3}))?)?$/.exec(raw) || /^(\d{2})(\d{2})(\d{2})?$/.exec(raw);
    if (!m) return null;
    const [h, mi, se] = [Number(m[1]), Number(m[2]), Number(m[3] || 0)];
    if (h > 29 || mi > 59 || se > 59) return null;
    return h * 3600 + mi * 60 + se + (m[4] ? Number(`0.${m[4]}`) : 0);
  }

  /**
   * 解析「移到」時間輸入；在跨午夜脈絡（24 節或錨點 >= 21:00）輸入 00:00:00～05:59:59 時自動補 +86400。
   */
  function cutResolveGotoClock(text, rec, edit) {
    const sec = cutParseClock(text);
    if (sec === null) return null;
    if (sec >= 6 * 3600) return sec;
    const showHourText = cutShowHour(rec?.show);
    const showHourNum = showHourText ? Number(showHourText) : NaN;
    let anchor = null;
    if (edit && Number.isFinite(edit.origin)) anchor = edit.origin;
    else if (rec && Number.isFinite(rec.start)) anchor = rec.start;
    else if (rec && Number.isFinite(rec.guess)) anchor = rec.guess;
    else {
      const parsedAired = cutParseAnchorTime(rec?.aired);
      if (parsedAired !== null) anchor = parsedAired;
      else {
        const writtenSec = cutAiredAt(rec);
        if (writtenSec >= 0) anchor = writtenSec;
      }
    }
    const overnight = (Number.isFinite(showHourNum) && showHourNum >= 24) || (anchor !== null && anchor >= 21 * 3600);
    return overnight ? sec + 86400 : sec;
  }

  function cutCanWiden(edit) {
    if (!edit) return false;
    const next = cutView(edit.baseIn, edit.baseOut, (edit.extra ?? 0) + 1);
    return (next.a < edit.view.a || next.b > edit.view.b) && (next.b - next.a + 1) * CUT_FRAME <= CUT_PREVIEW_MAX_SECONDS;
  }

  function cutWiden(edit) {
    if (!cutCanWiden(edit)) return { ...edit, zoom: edit.view };
    const extra = edit.extra + 1;
    const view = cutView(edit.baseIn, edit.baseOut, extra);
    return { ...edit, extra, view, zoom: view };
  }

  const CUT_ZOOM_MIN = 90;

  function cutZoom(edit, factor, anchor) {
    const { view, zoom } = edit;
    const full = view.b - view.a + 1;
    const n = zoom.b - zoom.a + 1;
    const m = Math.min(Math.max(Math.round(n * factor), CUT_ZOOM_MIN), full);
    const at = Math.min(Math.max(anchor, zoom.a), zoom.b);
    const a = Math.round(at - ((at - zoom.a) / n) * m);
    return { ...edit, zoom: cutClampWindow(view, a, m) };
  }

  function cutWheelZoom(edit, deltaY, anchor) {
    if (!edit) return { edit, widened: false };
    if (deltaY > 0) {
      const atFull = edit.zoom.a <= edit.view.a && edit.zoom.b >= edit.view.b;
      if (atFull && cutCanWiden(edit)) {
        return { edit: cutWiden(edit), widened: true };
      }
      return { edit: cutZoom(edit, 1.25, anchor), widened: false };
    }
    if (deltaY < 0) {
      return { edit: cutZoom(edit, 0.8, anchor), widened: false };
    }
    return { edit, widened: false };
  }

  const CUT_PROGRESS_STEPS = ["讀取錄影", "裁切並加新聞BAR", "畫面檢查", "完成輸出"];

  function cutProgressState(rec, review, req) {
    const make = (kind, percent, badge, caption, sub, animated, states) => ({
      kind,
      percent,
      badge,
      caption,
      sub,
      animated,
      steps: CUT_PROGRESS_STEPS.map((label, i) => ({ label, state: states[i] })),
    });
    if (!rec) {
      return make("idle", 0, "—", "請從左側點選一則新聞檢視成品或調整區間", "尚未選取", false, ["todo", "todo", "todo", "todo"]);
    }
    if (req?.kind === "waiting") {
      const waitRec = Boolean(req.waitingRecording) || /等錄影/.test(req.text || "");
      return waitRec
        ? make(
            "working",
            20,
            "等封檔",
            req.text,
            "階段 1 / 4 · 已鎖定人工剪點，等待所選區間錄影封檔後自動出片",
            true,
            ["active", "todo", "todo", "todo"],
          )
        : make("working", 62, "輸出中", req.text || "正在重新裁切並加上新聞 BAR，完成後會自動換上新片", "階段 2 / 4 · 重新輸出中", true, ["done", "active", "todo", "todo"]);
    }
    if (req?.kind === "stale") {
      return req.waitingRecording
        ? make(
            "warn",
            20,
            "未啟動",
            req.text,
            "階段 1 / 4 · 自動剪輯未啟動，啟動後才會繼續等封檔出片",
            false,
            ["warn", "todo", "todo", "todo"],
          )
        : make("warn", 25, "等待中", req.text, "階段 1 / 4 · 剪輯程式未回應", false, ["warn", "todo", "todo", "todo"]);
    }
    if (req?.kind === "error") {
      return make("error", 85, "需留意", req.text, "階段 3 / 4 · 檢查或重剪異常", false, ["done", "done", "error", "todo"]);
    }
    if (rec.status === "等待中") {
      const waitCap = rec.reason
        ? `${rec.reason}（可直接在下方時間軸預覽、拉頭尾手動送出）`
        : "等待 ch04 錄影或 2B 帶子就緒（可直接在下方時間軸預覽、拉頭尾手動送出）";
      return make("working", 30, "等待中", waitCap, "階段 1 / 4 · 自動排程中（可手動介入）", true, ["active", "todo", "todo", "todo"]);
    }
    if (rec.status === "不出片") {
      return make("error", 12, "不出片", rec.reason || "自動找不到這則畫面，可在下方時間軸「移到」定位後按「重新出片」", "尚未輸出 · 可手動定位", false, ["warn", "todo", "todo", "todo"]);
    }
    if (rec.status === "不處理") {
      return make(
        "idle",
        0,
        "不處理",
        rec.reason ? `${rec.reason}（可在下方時間軸「移到」手動定位後按「重新輸出影片」）` : "此類型不自動出片，可在下方時間軸手動定位後按「重新輸出影片」",
        "已略過 · 可手動定位",
        false,
        ["todo", "todo", "todo", "todo"],
      );
    }
    if (rec.status === "已剪輯") {
      const confirmed = review?.verdict === "對" || rec.check === "人工";
      if (confirmed) {
        const sub = req?.kind === "ok" ? `階段 4 / 4 · ${req.text}` : "階段 4 / 4 · 已確認完成";
        return make("confirmed", 100, "100%", "已完成輸出且已人工確認沒問題", sub, false, ["done", "done", "done", "done"]);
      }
      if (rec.hold || rec.check === "對不上" || rec.check === "草稿" || !rec.tape_file) {
        const cap = rec.hold
          ? "前一天寫過又抓新（草稿）：請確認畫面無誤後按「對」才會正式出片"
          : rec.check === "草稿"
            ? "自動找不到精準切點，已先產出草稿：請拖拉時間軸起點／終點校正後按「重新出片」"
            : "影片已產出但需要確認：請檢查畫面起訖後按「對」或拖拉微調重出";
        return make("pending", 75, "待確認", cap, "階段 3 / 4 · 建議確認畫面", false, ["done", "done", "warn", "todo"]);
      }
      const sub = req?.kind === "ok" ? `階段 4 / 4 · ${req.text}` : "階段 4 / 4 · 自動輸出完成";
      return make("done", 100, "100%", "已完成自動輸出與片尾檢查，確認無誤可按「對」，或拖拉時間軸微調重出", sub, false, ["done", "done", "done", "done"]);
    }
    return make("idle", 0, "—", rec.reason || "", "", false, ["todo", "todo", "todo", "todo"]);
  }

  function cutPan(edit, d) {
    const n = edit.zoom.b - edit.zoom.a + 1;
    return { ...edit, zoom: cutClampWindow(edit.view, edit.zoom.a + Math.round(d), n) };
  }

  function cutClampWindow(view, a, n) {
    const start = Math.min(Math.max(a, view.a), view.b - n + 1);
    return { a: start, b: start + n - 1 };
  }

  /** 把一端放到第 f 格（範圍內、長度 CUT_MIN_FRAMES～CUT_MAX_FRAMES；越過另一端時整段平移保持長度）。 */
  function cutSetEdge(edit, edge, f) {
    const { a, b } = edit.view;
    let { inF, outF } = edit;
    const len = outF - inF;
    const n = Math.round(f);
    if (edge === "in") {
      if (n > outF - CUT_MIN_FRAMES + 1) {
        inF = Math.min(Math.max(n, a), b - CUT_MIN_FRAMES + 1);
        outF = Math.min(inF + len, b);
      } else {
        inF = Math.max(n, a, outF - CUT_MAX_FRAMES + 1);
      }
    } else if (n < inF + CUT_MIN_FRAMES - 1) {
      outF = Math.max(Math.min(n, b), a + CUT_MIN_FRAMES - 1);
      inF = Math.max(outF - len, a);
    } else {
      outF = Math.min(n, b, inF + CUT_MAX_FRAMES - 1);
    }
    return { ...edit, inF, outF, untouchedRough: false };
  }

  function cutSetHead(edit, f) {
    const head = Math.min(Math.max(Math.round(f), edit.view.a), edit.view.b);
    const zoom = edit.zoom || edit.view;
    const n = zoom.b - zoom.a + 1;
    const margin = Math.floor(n * 0.1);
    let next = zoom;
    if (head < zoom.a) next = cutClampWindow(edit.view, head - margin, n);
    else if (head > zoom.b) next = cutClampWindow(edit.view, head - n + 1 + margin, n);
    return { ...edit, head, zoom: next };
  }

  /** 只保留 IN～OUT 區間以外的鏡頭切點（區間內不干擾片頭／片尾微調）。 */
  function cutOuterShots(edit, shots) {
    if (!edit || !Array.isArray(shots)) return [];
    return shots.filter((p) => p < edit.inF || p > edit.outF);
  }

  function cutJump(edit, points, dir) {
    const sorted = [...new Set([edit.inF, edit.outF, ...cutOuterShots(edit, points)])].sort((x, y) => x - y);
    const target = dir > 0 ? sorted.find((p) => p > edit.head) : [...sorted].reverse().find((p) => p < edit.head);
    return target === undefined ? edit : cutSetHead(edit, target);
  }

  function cutTimecode(sec) {
    if (!Number.isFinite(sec)) return "";
    const day = ((sec % 86400) + 86400) % 86400;
    const whole = Math.floor(day + 1e-6);
    const ff = Math.min(Math.floor((day - whole + 1e-6) / CUT_FRAME), 29);
    const p = (n) => String(n).padStart(2, "0");
    return `${sec < 0 ? "-" : ""}${p(Math.floor(whole / 3600))}:${p(Math.floor(whole / 60) % 60)}:${p(whole % 60)}:${p(ff)}`;
  }

  const CUT_SHUTTLE_SPEEDS = [1, 2, 4, 8, 16];
  const CUT_SLOW_RATE = 0.25;
  const CUT_SHUTTLE_HOLD_MS = 220;
  const CUT_REVERSE_MAX_WALL_DT = 0.1;

  /** 將按鍵（含中文輸入法下的 e.code）正規化為剪輯頁快捷鍵。 */
  function cutNormalizeKey(key, code) {
    if (typeof key === "string") {
      const low = key.toLowerCase();
      if (low === "j" || low === "k" || low === "l" || low === "i" || low === "o") return low;
    }
    if (code === "KeyJ") return "j";
    if (code === "KeyK") return "k";
    if (code === "KeyL") return "l";
    if (code === "KeyI") return "i";
    if (code === "KeyO") return "o";
    return key;
  }

  function cutShuttleInitial() {
    return { rate: 0, mode: "idle" };
  }

  /**
   * 業界標準 J-K-L 預覽播放狀態機（最高 16x，不影響輸出影片速度）：
   * - fwd（L）：暫停／倒轉／慢動作時 → +1x；已正向播放時依 1→2→4→8→16 次方加速。
   * - rev（J）：暫停／正向／慢動作時 → -1x；已倒轉播放時依 -1→-2→-4→-8→-16 次方加速。
   * - stop（K）：無論快轉或倒轉，立即暫停（rate = 0）。
   * - slow_fwd / slow_rev（按住 K 再按住 L / J）：±0.25x 極慢速預覽。
   * - toggle（空白鍵／播放鍵）：播著就停，停著就正常 +1x。
   */
  function cutShuttleNext(state, cmd) {
    const cur = state && Number.isFinite(state.rate) ? state : cutShuttleInitial();
    if (cmd === "stop") return { rate: 0, mode: "idle" };
    if (cmd === "toggle") {
      return cur.rate !== 0 ? { rate: 0, mode: "idle" } : { rate: 1, mode: "shuttle" };
    }
    if (cmd === "slow_fwd") return { rate: CUT_SLOW_RATE, mode: "slow" };
    if (cmd === "slow_rev") return { rate: -CUT_SLOW_RATE, mode: "slow" };
    if (cmd === "fwd") {
      if (cur.mode !== "shuttle" || !(cur.rate > 0)) return { rate: 1, mode: "shuttle" };
      const next = CUT_SHUTTLE_SPEEDS.find((s) => s > cur.rate) ?? CUT_SHUTTLE_SPEEDS[CUT_SHUTTLE_SPEEDS.length - 1];
      return { rate: next, mode: "shuttle" };
    }
    if (cmd === "rev") {
      if (cur.mode !== "shuttle" || !(cur.rate < 0)) return { rate: -1, mode: "shuttle" };
      const abs = Math.abs(cur.rate);
      const next = CUT_SHUTTLE_SPEEDS.find((s) => s > abs) ?? CUT_SHUTTLE_SPEEDS[CUT_SHUTTLE_SPEEDS.length - 1];
      return { rate: -next, mode: "shuttle" };
    }
    return { rate: cur.rate, mode: cur.mode || "idle" };
  }

  /** Chromium 音訊重採樣在 0.5x～4x 外會靜音或拖慢解碼；超過 4x、慢動作與倒轉一律靜音保流暢。 */
  function cutShuttleShouldMute(rate) {
    if (!Number.isFinite(rate) || rate === 0) return false;
    return rate < 0 || rate < 0.5 || rate > 4;
  }

  /** 走帶列倍速徽章狀態。 */
  function cutShuttleBadge(state, { buffering = false } = {}) {
    const rate = state && Number.isFinite(state.rate) ? state.rate : 0;
    if (!rate) return { visible: false, text: "", kind: "idle", buffering: false };
    const abs = Math.abs(rate);
    const label = abs < 1 ? `${rate > 0 ? "+" : "-"}${abs}x` : `${rate}x`;
    const kind = state.mode === "slow" ? "slow" : rate < 0 ? "rev" : rate > 1 ? "fwd" : "play";
    return {
      visible: true,
      text: buffering ? `${label} …` : label,
      kind,
      buffering: Boolean(buffering),
    };
  }

  /**
   * 倒轉播放單步計算（seek 完成後依真實經過時間推進，含載入卡頓上限夾制與次格餘數累積）：
   * - 正常解碼時維持真實倍速（-0.25x／-1x／-2x／-4x／-8x／-16x），無時間漂移。
   * - 遇到載入／硬碟 I/O 停頓時，elapsedSec 夾在 maxWallDt（預設 100ms），避免乘上高倍速暴衝跳格。
   * - 未滿 1 格時不發無效 seek，把不足 1 格的餘數存進 carrySec 給下一次累加。
   */
  function cutReverseStep({
    currentTime,
    minTime = 0,
    rate,
    elapsedSec,
    carrySec = 0,
    frameDur = CUT_FRAME,
    maxWallDt = CUT_REVERSE_MAX_WALL_DT,
  } = {}) {
    if (!(rate < 0) || !Number.isFinite(currentTime) || !Number.isFinite(minTime) || !(frameDur > 0)) {
      return { targetTime: currentTime, carrySec: 0, shouldSeek: false, reachedStart: false };
    }
    if (currentTime <= minTime + frameDur * 0.1) {
      return { targetTime: minTime, carrySec: 0, shouldSeek: false, reachedStart: true };
    }
    const dt = Number.isFinite(elapsedSec) ? Math.min(Math.max(elapsedSec, 0), maxWallDt) : 0;
    const totalDelta = (Number.isFinite(carrySec) ? carrySec : 0) + dt * rate;
    const stepFrames = Math.trunc(Math.abs(totalDelta) / frameDur);
    if (stepFrames < 1) {
      return { targetTime: currentTime, carrySec: totalDelta, shouldSeek: false, reachedStart: false };
    }
    const movedSec = stepFrames * frameDur;
    const nextCarry = totalDelta + movedSec;
    const rawNext = currentTime - movedSec;
    if (rawNext <= minTime + frameDur * 0.25) {
      return { targetTime: minTime, carrySec: 0, shouldSeek: true, reachedStart: true };
    }
    return { targetTime: rawNext, carrySec: nextCarry, shouldSeek: true, reachedStart: false };
  }

  /** 成品模式（不切 ch04）單格微調目標時間與格號。 */
  function cutProductStepTime(currentTime, duration, dir, frameDur = CUT_FRAME) {
    if (!Number.isFinite(currentTime) || !Number.isFinite(duration) || !(duration > 0) || !(frameDur > 0)) return null;
    const maxIdx = Math.max(0, Math.floor((duration - frameDur * 0.25) / frameDur));
    const curIdx = Math.min(Math.max(Math.floor((currentTime + frameDur * 0.1) / frameDur), 0), maxIdx);
    const nextIdx = Math.min(Math.max(curIdx + (dir < 0 ? -1 : 1), 0), maxIdx);
    const time = nextIdx === 0 ? 0 : Math.min((nextIdx + 0.5) * frameDur, Math.max(duration - 0.001, 0));
    return { index: nextIdx, time };
  }

  function cutKey(edit, key, shift, points, code) {
    const k = cutNormalizeKey(key, code);
    const step = shift ? 30 : 1;
    if (k === "ArrowUp") return { edit: cutJump(edit, points, -1), action: "" };
    if (k === "ArrowDown") return { edit: cutJump(edit, points, 1), action: "" };
    if (k === "ArrowLeft" || k === "ArrowRight") {
      const d = k === "ArrowLeft" ? -step : step;
      if (edit.sel === "in") return { edit: cutSetHead(cutSetEdge(edit, "in", edit.inF + d), edit.inF + d), action: "" };
      if (edit.sel === "out") return { edit: cutSetHead(cutSetEdge(edit, "out", edit.outF + d), edit.outF + d), action: "" };
      return { edit: cutSetHead(edit, edit.head + d), action: "" };
    }
    if (k === "i") return { edit: cutSetEdge(edit, "in", edit.head), action: "" };
    if (k === "o") return { edit: cutSetEdge(edit, "out", edit.head), action: "" };
    if (k === "j") return { edit, action: "shuttle_rev" };
    if (k === "k") return { edit, action: "shuttle_stop" };
    if (k === "l") return { edit, action: "shuttle_fwd" };
    if (k === " ") return { edit, action: "play" };
    if (k === "Escape") return { edit: { ...edit, sel: "" }, action: "" };
    return { edit, action: null };
  }

  function cutFrameAt(x, width, view) {
    const n = view.b - view.a + 1;
    const i = Math.floor((x / Math.max(width, 1)) * n);
    return view.a + Math.min(Math.max(i, 0), n - 1);
  }

  /** 邊界拖曳像素 → 影格：in 對齊 pos(inF)，out 對齊 pos(outF + 1)（減 1 回到 outF，避免點擊／拖曳跳 +1 格）。 */
  function cutEdgeFrameAt(edge, x, width, view) {
    const n = view.b - view.a + 1;
    const edgeIdx = Math.round((x / Math.max(width, 1)) * n) + view.a;
    const f = edge === "out" ? edgeIdx - 1 : edgeIdx;
    return Math.min(Math.max(f, view.a), view.b);
  }

  /**
   * 判斷指標在時間軸上的抓取目標：`"in"`、`"out"` 或 `"head"`。
   * 左右邊線 ±8px 內直接命中；若顯示外側「起點／終點」膠囊，膠囊高度帶的邊線外側 44px 內也命中。
   */
  function cutGrabTarget(edit, { x, y, width, rulerH, trackTop, trackHeight, hasCapsules = false } = {}) {
    if (!edit || !(y > rulerH)) return "head";
    const w = Math.max(width || 0, 1);
    const xIn = cutPos(edit.inF, edit.zoom) * w;
    const xOut = cutPos(edit.outF + 1, edit.zoom) * w;
    const edgeTol = 8;
    const capReach = 44;
    const onCapBand =
      hasCapsules &&
      Number.isFinite(trackTop) &&
      Number.isFinite(trackHeight) &&
      Math.abs(y - (trackTop + trackHeight / 2)) <= 14;
    const hitIn = Math.abs(x - xIn) <= edgeTol || (onCapBand && x >= xIn - capReach && x <= xIn + edgeTol);
    const hitOut = Math.abs(x - xOut) <= edgeTol || (onCapBand && x >= xOut - edgeTol && x <= xOut + capReach);
    if (!hitIn && !hitOut) return "head";
    if (hitIn && !hitOut) return "in";
    if (hitOut && !hitIn) return "out";
    return Math.abs(x - xIn) <= Math.abs(x - xOut) ? "in" : "out";
  }

  /** ch04 預覽按下播放時，若播放頭在 OUT 之前，本輪播到 OUT 自動暫停；停在 OUT 或之後再按則繼續往後播。 */
  function cutShouldStopAtOut(edit, player = "preview") {
    return player === "preview" && !!edit && edit.head < edit.outF;
  }

  /** ch04 逐格回呼中判斷是否已達 OUT 自動暫停點。 */
  function cutHitOutStop(edit, frame, stopAtOut) {
    return !!stopAtOut && !!edit && Number.isFinite(frame) && frame >= edit.outF;
  }

  /**
   * 拖曳時間軸（播放頭或 IN／OUT 邊線）後應如何更新播放狀態：
   * - 拖 IN／OUT 邊線（精準對刀）：一律主動暫停，關閉 stopAtOut。
   * - 拖白色播放頭：維持原本播放狀態；若正在 ch04 預覽播放中，依目前播放頭位置重算 stopAtOut
   *   （拖進 OUT 之前 → 啟用到 OUT 自動停；拖到 OUT 或之後 → 繼續往後看）。
   */
  function cutDragPlaybackState(kind, edit, { player = "preview", playing = false } = {}) {
    if (kind === "in" || kind === "out") {
      return { pause: true, stopAtOut: false };
    }
    return {
      pause: false,
      stopAtOut: playing ? cutShouldStopAtOut(edit, player) : false,
    };
  }

  /** 重建 DOM（例如按「對」或輪詢更新）時，是否應把既有 ch04 預覽重新掛回 <video>。 */
  function cutShouldReattachPreview({ player, pv, mediaSeq } = {}) {
    return player === "preview" && Boolean(pv && pv.url && pv.token === mediaSeq);
  }

  /** ch04 預覽載入失敗或僅載入至最新封檔位置時，點擊「ch04」按鈕是否應重新觸發載入。 */
  function cutShouldRetryPreview({ pv, edit } = {}) {
    return Boolean(pv && (pv.error || Number.isFinite(pv.clampedTo)) && edit);
  }

  /** 預覽尾端被截斷至最新封檔位置時的提示文字（未截斷則回傳空字串）。 */
  function cutPreviewClampNotice(pv) {
    if (!pv || !Number.isFinite(pv.clampedTo)) return "";
    if (pv.clampedNotice) return String(pv.clampedNotice);
    const clock = pv.clampedClock || cutClockText(pv.clampedTo, false);
    return clock ? `${clock} 之後仍在錄影封檔中，目前已載入至最新封檔位置` : "";
  }

  function cutPos(f, view) {
    return (f - view.a) / (view.b - view.a + 1);
  }

  function cutTicks(edit, widthPx = 450) {
    const { a, b } = edit.zoom || edit.view;
    const t0 = edit.origin + a * CUT_FRAME;
    const t1 = edit.origin + (b + 1) * CUT_FRAME;
    const span = t1 - t0;
    const most = Math.max(Math.floor(widthPx / 90), 2);
    const steps = [1, 2, 5, 10, 15, 30, 60, 120, 300, 600];
    const step = steps.find((s) => span / s <= most) || 600;
    const minor = step % 5 === 0 ? step / 5 : step / 2;
    const ticks = [];
    for (let t = Math.ceil(t0 / minor) * minor; t < t1; t += minor) {
      const major = Math.abs(t / step - Math.round(t / step)) < 1e-6;
      ticks.push({ pos: (t - t0) / span, label: major ? cutClockText(t, false) : "", major });
    }
    return ticks;
  }

  function cutTimeOf(edit, f) {
    return edit.origin + f * CUT_FRAME;
  }

  function cutEdited(edit) {
    return !!edit && (!!edit.rough || edit.inF !== edit.baseIn || edit.outF !== edit.baseOut);
  }

  function cutCanUndo(edit) {
    if (!edit || !cutEdited(edit)) return false;
    if (edit.untouchedRough && edit.inF === edit.baseIn && edit.outF === edit.baseOut) return false;
    return true;
  }

  function cutProductHeadFrame(edit, rec, productTimeSec) {
    const t = Number.isFinite(productTimeSec) ? productTimeSec : 0;
    const frameOffset = Math.max(0, Math.floor((t + CUT_FRAME * 0.25) / CUT_FRAME));
    if (!edit) return frameOffset;
    const base = rec && Number.isFinite(rec.start) ? Math.round((rec.start - edit.origin) / CUT_FRAME) : edit.baseIn;
    return base + frameOffset;
  }

  function cutCanPatchDetail({ prevSlug, nextSlug, hasEditorDom, hasEdit } = {}) {
    return Boolean(prevSlug && prevSlug === nextSlug && hasEditorDom && hasEdit);
  }

  function cutEditKeyOf(slug, rec) {
    const slugKey = String(slug || "");
    if (rec && Number.isFinite(rec.start) && Number.isFinite(rec.end) && rec.end > rec.start) {
      return `${slugKey}|${rec.start}|${rec.end}`;
    }
    const guessVal = rec && Number.isFinite(rec.guess) ? rec.guess : "";
    const airedVal = rec?.aired ?? "";
    const writtenVal = rec?.written ?? "";
    const tapeVal = rec && Number.isFinite(rec.tape_seconds) ? rec.tape_seconds : 0;
    return `${slugKey}|rough|${guessVal}|${airedVal}|${writtenVal}|${tapeVal}`;
  }

  function cutRequestOf(edit) {
    const frames = edit.outF - edit.inF + 1;
    return { start: Math.round(cutTimeOf(edit, edit.inF) * 1e6) / 1e6, frames, end: cutTimeOf(edit, edit.inF + frames) };
  }

  /** 剪輯詳情區內容簽章（忽略純輪詢時間戳 updated，保留 finished 以偵測新成品）。 */
  function cutDetailSig(slug, rec, review) {
    if (!rec) return "";
    const { updated: _updated, ...stable } = rec;
    return JSON.stringify([slug || "", stable, review || null]);
  }

  /** 使用者是否仍有尚未送出重剪的起訖修改。 */
  function cutHasUnsubmittedEdit(edit, slug, submitted) {
    if (!edit || !cutEdited(edit)) return false;
    if (edit.untouchedRough && edit.inF === edit.baseIn && edit.outF === edit.baseOut) return false;
    if (submitted && submitted.slug === slug) {
      const req = cutRequestOf(edit);
      if (Math.abs(req.start - submitted.start) < 1e-6 && req.frames === submitted.frames) {
        return false;
      }
    }
    return true;
  }

  /** 背景輪詢更新時，是否應保留現有時間軸編輯狀態（不覆蓋未送出的起訖或進行中的互動）。 */
  function cutShouldPreserveEdit({ edit, editKey, slug, nextKey, submitted, activeInteraction = false } = {}) {
    if (!edit || !editKey) return false;
    if (editKey === nextKey) return true;
    if (!editKey.startsWith(`${slug}|`)) return false;
    if (activeInteraction) return true;
    return cutHasUnsubmittedEdit(edit, slug, submitted);
  }

  function cutPreviewMap(edit, pv) {
    return { offset: Math.round((pv.start - edit.origin) / CUT_FRAME), frames: pv.frames, firstPts: pv.firstPts || 0 };
  }

  function cutSeekTime(map, f) {
    const i = f - map.offset;
    if (i < 0 || i >= map.frames) return null;
    return map.firstPts + (i + 0.5) * CUT_FRAME;
  }

  function cutFrameOfMedia(map, mediaTime) {
    return Math.round((mediaTime - map.firstPts) / CUT_FRAME) + map.offset;
  }

  /**
   * 將 video.currentTime 或 cutSeekTime() 產生的影格中點時間轉回格號（不影響 requestVideoFrameCallback 用的 cutFrameOfMedia）。
   */
  function cutFrameOfSeekTime(map, currentTime) {
    const idx = Math.floor((currentTime - map.firstPts) / CUT_FRAME + 1e-4);
    const clamped = Math.min(Math.max(idx, 0), Math.max((map.frames || 1) - 1, 0));
    return clamped + map.offset;
  }

  function cutRequestState(slug, pending, results, nowMs, opts = {}) {
    const watchRunning = opts && typeof opts === "object" ? opts.watchRunning : undefined;
    const mine = (pending || []).filter((p) => p && p.slug === slug);
    if (mine.length) {
      const p = mine.reduce((x, y) => {
        const ax = String(x.at || "");
        const ay = String(y.at || "");
        if (ay !== ax) return ay > ax ? y : x;
        return String(y.file || "") > String(x.file || "") ? y : x;
      });
      const pendingMeta = {
        start: Number.isFinite(p.start) ? p.start : null,
        frames: Number.isFinite(p.frames) ? p.frames : null,
        file: String(p.file || ""),
      };
      if (p.waiting) {
        const range = Number.isFinite(p.start) && Number.isFinite(p.end)
          ? `（${cutClockText(p.start, false)}–${cutClockText(p.end, false)}）`
          : "";
        if (watchRunning === false) {
          return {
            kind: "stale",
            waitingRecording: true,
            ...pendingMeta,
            text: `等錄影${range}：自動剪輯未在運作，啟動後才會繼續等封檔出片`,
          };
        }
        return { kind: "waiting", waitingRecording: true, ...pendingMeta, text: `等錄影${range}：${p.waiting}` };
      }
      if (watchRunning === false) {
        return {
          kind: "stale",
          waitingRecording: false,
          ...pendingMeta,
          text: "自動剪輯未在運作，啟動後才會處理重剪需求",
        };
      }
      const at = Date.parse(String(p.at || "").replace(" ", "T"));
      if (Number.isFinite(at) && nowMs - at > 2 * 60 * 1000) {
        return {
          kind: "stale",
          waitingRecording: false,
          ...pendingMeta,
          text: "剪輯程式好像沒在跑，重剪需求會等它開了再處理",
        };
      }
      return { kind: "waiting", waitingRecording: false, ...pendingMeta, text: "出片中…" };
    }
    const r = (results || {})[slug];
    if (!r || !r.result) return { kind: "none", text: "" };
    const res = r.result;
    if (res.cancelled === true) return { kind: "none", text: "" };
    const when = String(res.finished || "").slice(11, 16);
    if (!res.ok) return { kind: "error", text: `重剪失敗${when ? `（${when}）` : ""}：${res.error || "原因不明"}` };
    const fc = res.frame_check;
    const check = fc ? `，頭尾格比對：${fc.result}` : "";
    return { kind: fc && fc.result !== "對上" ? "error" : "ok", text: `已換新片${when ? `（${when}）` : ""}${check}` };
  }

  function cutRecutActionState({ edit, rec, req, shownFrame } = {}) {
    const edited = cutEdited(edit);
    const mismatch = Boolean(shownFrame && shownFrame.got !== null && shownFrame.got !== shownFrame.want);
    const isRendering = Boolean(req && req.kind === "waiting" && !req.waitingRecording);
    const isQueuedEditable = Boolean(req && (req.waitingRecording || req.kind === "stale"));
    const cur = edit ? cutRequestOf(edit) : null;
    const sameAsQueued = Boolean(
      isQueuedEditable &&
        cur &&
        Number.isFinite(req.start) &&
        Number.isFinite(req.frames) &&
        Math.abs(cur.start - req.start) < 1e-4 &&
        cur.frames === req.frames,
    );
    const text = isQueuedEditable ? "▶ 更新排隊剪點" : "▶ 重新輸出影片";
    const disabled = !edited || mismatch || isRendering || (isQueuedEditable && sameAsQueued);
    const primary = !disabled;
    let title = "";
    if (isRendering) {
      title = "上一個重剪需求正在轉檔出片";
    } else if (mismatch) {
      title = "預覽畫面的格號跟時間軸對不上，不能送出";
    } else if (isQueuedEditable) {
      title = sameAsQueued
        ? "目前時間軸起訖與排隊中的需求相同；調整起訖後可更新排隊剪點，或按「取消排隊」"
        : "用目前調整後的起訖覆蓋排隊中的舊需求，重新等封檔出片";
    } else if (rec?.status === "等待中") {
      title = "直接用時間軸上的起訖手動出片並鎖定為人工（區間未封檔則排隊等封檔後自動出片）";
    } else {
      title = "用時間軸上的起訖重新輸出影片（舊成品搬到 舊版\\）";
    }
    return {
      disabled,
      primary,
      text,
      title,
      showCancel: isQueuedEditable,
      sameAsQueued,
      isQueuedEditable,
    };
  }

  function cutWatchView(w, starting, refreshNote = "") {
    if (!w || w.error) return { kind: "error", text: `自動剪輯：讀不到狀態${w && w.error ? `（${w.error}）` : ""}`, button: "啟動", action: "" };
    const st = w.status || {};
    const span = st.since
      ? `（${st.since} 起補，做到 ${st.until || "不限"}）`
      : st.from || st.until ? `（${st.from || "?"}–${st.until || "不限"}）` : "";
    if (w.stopping && w.outdated) {
      return { kind: "stopping", text: "自動剪輯：偵測到舊版，平滑重啟交棒中…", button: "重啟中…", action: "" };
    }
    if (w.stopping) return { kind: "stopping", text: "自動剪輯：停止中，這一輪做完就停", button: "停止中…", action: "" };
    if (w.running && w.outdated) {
      const oldVer = st.version ? `v${st.version}` : "舊版（無版號）";
      const newVer = w.expected_version ? `v${w.expected_version}` : "新版";
      return {
        kind: "outdated",
        text: `自動剪輯：背景仍為 ${oldVer}（請重啟套用 ${newVer}）${span}`,
        button: "重啟更新",
        action: "restart",
      };
    }
    if (w.running) {
      const round = st.round ? `，上一輪 ${st.round}` : "";
      const note = refreshNote ? `｜${refreshNote}` : "";
      return { kind: "on", text: `自動剪輯：運作中${span}${round}${note}`, button: "停止", action: "stop" };
    }
    if (starting) return { kind: "stopping", text: "自動剪輯：啟動中…", button: "啟動中…", action: "" };
    if (w.lost) return { kind: "lost", text: "自動剪輯：沒在跑（上次沒有正常結束，可能當掉或被關掉）", button: "啟動", action: "start" };
    const ended = st.ended ? `，${String(st.ended).slice(5, 16)}` : "";
    const why = st.reason ? `：${st.reason}` : "";
    return { kind: "off", text: `自動剪輯：已停止${why}${ended}`, button: "啟動", action: "start" };
  }

  function cutRuntimeStep(rt) {
    if (!rt) return "ready";
    if (!rt.needed && rt.custom_python_missing_rapidocr) return "custom_no_rapidocr";
    if (!rt.needed || rt.installed) return "ready";
    return rt.available ? "download" : "unavailable";
  }

  function cutRuntimeMeta(rt) {
    const ver = rt?.version ? `v${rt.version}` : "新版";
    const zip = rt?.zip_name || (rt?.version ? `cutter-runtime-${rt.version}.zip` : "剪輯元件 .zip");
    const sizeText = Number.isFinite(rt?.size_mb) && rt.size_mb > 0 ? `約 ${rt.size_mb} MB` : "完整元件包";
    return { ver, zip, sizeText };
  }

  function cutRuntimeConfirmText(rt, mode = "cut") {
    const { ver, zip, sizeText } = cutRuntimeMeta(rt);
    const hasOld = Boolean(rt?.has_old_version);
    if (mode === "settings") {
      return hasOld
        ? `要下載並更新剪輯元件 ${ver}（${sizeText}，${zip}，完成後會自動清理舊版）嗎？`
        : `要下載並安裝剪輯元件 ${ver}（${sizeText}，${zip}）嗎？`;
    }
    if (mode === "evening") {
      return hasOld
        ? `偵測到舊版剪輯元件，要先下載升級為 ${ver}（內含 Python、ffmpeg、OCR 與語音模型，${sizeText}，${zip}，只要一次；會自動取代舊版）。現在下載？`
        : `這台第一次使用剪輯功能，要先下載剪輯元件 ${ver}（Python、ffmpeg、OCR 與語音模型，${sizeText}，${zip}，只要一次）。現在下載？`;
    }
    return hasOld
      ? `偵測到舊版剪輯元件，要先下載升級為 ${ver}（內含 Python、ffmpeg、OCR 與語音模型，${sizeText}，${zip}，只要一次；裝在 App 自己的資料夾，不動系統）。現在下載？`
      : `這台第一次用自動剪輯，要先下載剪輯元件 ${ver}（Python、ffmpeg、OCR 與語音模型，${sizeText}，${zip}，只要一次；裝在 App 自己的資料夾，不動系統）。現在下載？`;
  }

  function cutRuntimeSwitchConfirmText(rt, mode = "cut") {
    const { ver, sizeText } = cutRuntimeMeta(rt);
    const action = rt?.installed
      ? `改用本機已安裝的內建剪輯元件 ${ver}`
      : `改用內建剪輯元件 ${ver}（${sizeText}，首次會自動下載一次）`;
    const prefix = mode === "evening" ? "晚報剪輯" : mode === "settings" ? "剪輯設定" : "自動剪輯";
    return `${prefix}偵測到目前指定的自訂 Python 缺少 RapidOCR，會退回準確度較低的 Windows OCR。\n\n要清空自訂 Python 設定並${action}嗎？（按「取消」會維持自訂 Python 繼續）`;
  }

  function cutRuntimeUnavailableText(rt) {
    const { ver, zip } = cutRuntimeMeta(rt);
    return `⚠ 這台還沒有剪輯元件 ${ver}，目前版本尚未開放線上元件下載。請到「設定 → 剪輯 → 程式」從本機 ${zip} 離線安裝，或指定 Python 和 ffmpeg。`;
  }

  function cutRuntimeStatusView(rt) {
    const { ver, zip, sizeText } = cutRuntimeMeta(rt);
    const offlineHint = `新環境若無法連 GitHub 下載剪輯元件，可直接挑選預先保存的 ${zip}（${sizeText}）離線安裝。`;
    if (!rt) {
      return {
        kind: "unknown",
        badgeClass: "failed",
        label: "讀取失敗",
        detail: "讀不到剪輯元件狀態（預覽模式或後端未就緒）。",
        canDownload: false,
        downloadLabel: "下載／更新剪輯元件",
        offlineHint,
      };
    }
    if (!rt.needed && rt.custom_python_missing_rapidocr) {
      return {
        kind: "custom_no_rapidocr",
        badgeClass: "pending",
        label: "自訂 Python 缺 RapidOCR",
        detail: rt.installed
          ? `目前「Python」欄位指定的自訂環境缺少 rapidocr_onnxruntime，會退回 Windows OCR；本機已備妥內建元件 ${ver}，建議改用內建剪輯元件。`
          : `目前「Python」欄位指定的自訂環境缺少 rapidocr_onnxruntime，會退回 Windows OCR；建議改用內建剪輯元件 ${ver}（${sizeText}）。`,
        canDownload: !rt.installed && Boolean(rt.available),
        downloadLabel: rt.installed ? "已安裝最新元件" : "下載／更新剪輯元件",
        suggestSwitch: true,
        offlineHint,
      };
    }
    if (!rt.needed) {
      return {
        kind: "custom",
        badgeClass: "manual",
        label: "改用自訂 Python",
        detail: rt.installed
          ? `目前「Python」欄位已指定自訂路徑，將直接使用自訂 Python（本機另有 ${ver}）。`
          : "目前「Python」欄位已指定自訂路徑，不需使用下載的剪輯元件。",
        canDownload: Boolean(rt.available),
        downloadLabel: "下載／更新剪輯元件",
        offlineHint,
      };
    }
    if (rt.installed) {
      return {
        kind: "installed",
        badgeClass: "passed",
        label: `已安裝 ${ver}`,
        detail: rt.dir ? `已安裝至 ${rt.dir}（含 Python、ffmpeg、OCR 與語音模型）。` : `已安裝剪輯元件 ${ver}。`,
        canDownload: false,
        downloadLabel: "已安裝最新元件",
        offlineHint: `已安裝 ${ver}；如需移轉到其他電腦，可保存 ${zip}（${sizeText}）供離線安裝。`,
      };
    }
    if (!rt.available) {
      return {
        kind: "unavailable",
        badgeClass: rt.has_old_version ? "pending" : "failed",
        label: rt.has_old_version ? `尚未安裝 ${ver}（可升級）` : `尚未安裝 ${ver}`,
        detail: `目前版本尚未開放線上元件下載，請使用「從本機 .zip 離線安裝剪輯元件」安裝 ${zip}（${sizeText}）。`,
        canDownload: false,
        downloadLabel: "下載／更新剪輯元件",
        offlineHint,
      };
    }
    if (rt.has_old_version) {
      return {
        kind: "upgrade",
        badgeClass: "pending",
        label: `尚未安裝 ${ver}（可升級）`,
        detail: `偵測到舊版剪輯元件，按「下載／更新剪輯元件」即可升級為 ${ver}（${sizeText}），完成後會自動清理舊版。`,
        canDownload: true,
        downloadLabel: "下載／更新剪輯元件",
        offlineHint,
      };
    }
    return {
      kind: "missing",
      badgeClass: "failed",
      label: `尚未安裝 ${ver}`,
      detail: `尚未安裝剪輯元件 ${ver}（${sizeText}），請按「下載／更新剪輯元件」或從本機 .zip 離線安裝。`,
      canDownload: true,
      downloadLabel: "下載／更新剪輯元件",
      offlineHint,
    };
  }

  function cutCheckSummary(res) {
    const items = Array.isArray(res?.items) ? res.items : [];
    const line = (i) => `${i.name}：${i.detail}`;
    const blocking = items.filter((i) => !i.ok && i.need !== false).map(line);
    const warnings = items.filter((i) => !i.ok && i.need === false).map(line);
    if (!items.length) blocking.push("剪輯程式沒有回檢查結果");
    return { ok: !!res?.ok && !blocking.length, blocking, warnings };
  }

  function cutRuntimeProgressText(p) {
    const mb = (n) => (n / 1048576).toFixed(0);
    if (!p?.total) return `下載剪輯元件中… ${mb(p?.done || 0)} MB`;
    return `下載剪輯元件中… ${mb(p.done)} / ${mb(p.total)} MB（${Math.floor((p.done / p.total) * 100)}%）`;
  }

  return {
    cutDayKey,
    cutDefaultDay,
    cutShowHour,
    CUT_DELIVER_STALL_MS,
    cutDeliverStopped,
    cutCanDeliver,
    cutDeliverControl,
    cutDeliverState,
    cutDeliverAlerts,
    cutRightButtonText,
    cutLabel,
    cutClock,
    cutSeconds,
    cutDetailTitle,
    cutFrameNote,
    cutFrameNoteTitle,
    cutAiredAt,
    cutRows,
    cutStats,
    CUT_FRAME,
    CUT_MIN_FRAMES,
    CUT_MAX_FRAMES,
    cutClockText,
    cutView,
    cutEditFor,
    cutParseAnchorTime,
    cutEditForRecord,
    cutEditMoveTo,
    cutParseClock,
    cutResolveGotoClock,
    CUT_PREVIEW_MAX_SECONDS,
    cutCanWiden,
    cutWiden,
    CUT_ZOOM_MIN,
    cutZoom,
    cutWheelZoom,
    CUT_PROGRESS_STEPS,
    cutProgressState,
    cutPan,
    cutClampWindow,
    cutSetEdge,
    cutSetHead,
    cutOuterShots,
    cutJump,
    cutTimecode,
    CUT_SHUTTLE_SPEEDS,
    CUT_SLOW_RATE,
    CUT_SHUTTLE_HOLD_MS,
    CUT_REVERSE_MAX_WALL_DT,
    cutNormalizeKey,
    cutShuttleInitial,
    cutShuttleNext,
    cutShuttleShouldMute,
    cutShuttleBadge,
    cutReverseStep,
    cutProductStepTime,
    cutKey,
    cutFrameAt,
    cutEdgeFrameAt,
    cutGrabTarget,
    cutShouldStopAtOut,
    cutHitOutStop,
    cutDragPlaybackState,
    cutShouldReattachPreview,
    cutShouldRetryPreview,
    cutPreviewClampNotice,
    cutPos,
    cutTicks,
    cutTimeOf,
    cutEdited,
    cutCanUndo,
    cutProductHeadFrame,
    cutCanPatchDetail,
    cutEditKeyOf,
    cutRequestOf,
    cutDetailSig,
    cutHasUnsubmittedEdit,
    cutShouldPreserveEdit,
    cutPreviewMap,
    cutSeekTime,
    cutFrameOfMedia,
    cutFrameOfSeekTime,
    cutRequestState,
    cutRecutActionState,
    cutWatchView,
    cutRuntimeStep,
    cutRuntimeConfirmText,
    cutRuntimeSwitchConfirmText,
    cutRuntimeUnavailableText,
    cutRuntimeStatusView,
    cutCheckSummary,
    cutRuntimeProgressText,
  };
});
