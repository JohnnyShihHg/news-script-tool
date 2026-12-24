/**
 * Pure decision logic for 文稿 (main rundown scripts): buckets, DTO mapping,
 * keyword targeting, output formatting, and sorting.
 */
(function (root, factory) {
  const api = factory();
  if (typeof module === "object" && module.exports) module.exports = api;
  else root.AppLogic = Object.assign(root.AppLogic || {}, api);
})(typeof self !== "undefined" ? self : globalThis, function () {
  /** Buckets whose entries are part of the normal flow and counted in the funnel. */
  const OUTPUT_BUCKETS = ["passed", "manual", "unknown"];

  function isOutputBucket(bucket) {
    return OUTPUT_BUCKETS.includes(bucket);
  }

  /** 讀取卡片的 DTO 欄位物件（或退回卡片本身）。 */
  function fieldsOf(item) {
    return (item?.dto ? item.dto[item.kind] ?? item.dto : item) ?? {};
  }

  /**
   * 已濾除／解析失敗預設不勾選，但保留完整卡片讓使用者可手動勾選救回（含誤判的空白樣式／SOU）。
   */
  const RESCUE_BUCKETS = ["filtered", "failed"];

  function canOutputBucket(bucket) {
    return isOutputBucket(bucket) || RESCUE_BUCKETS.includes(bucket);
  }

  /** Fullwidth ASCII folded to halfwidth and case dropped, so `ＳＯＴ` and `sot` read as `SOT`. */
  function foldStyle(s) {
    return String(s ?? "")
      .replace(/[\uFF01-\uFF5E]/g, (c) => String.fromCharCode(c.charCodeAt(0) - 0xfee0))
      .trim()
      .toUpperCase();
  }

  /** 讀不到寫入時間寫 `-`，供 writeLogNote 與 otherWrittenLogLine 共用（格式給 cutter `WRITE_RE` 解析）。 */
  function formatAiredPart(items, timeOf) {
    if (!timeOf) return "";
    const aired = (items ?? []).map((i) => {
      const t = String(timeOf(i) ?? "").trim();
      return /^\d{1,2}:\d{2}:\d{2}$/.test(t) ? t : "-";
    });
    return aired.some((t) => t !== "-") ? `｜播出 ${aired.join("、")}` : "";
  }

  /**
   * spec §6 collapses "not in the doc" and "in the doc but unmarked" into the same
   * ToCut status; only `matched_line` distinguishes them.
   */
  function isAlreadyInDoc(result) {
    return result.status === "in_doc" || (result.status === "to_cut" && !!result.matched_line);
  }

  /** 真正的抓新重寫（預列區 `(X)` 雖共用 keep_refresh 狀態但絕不是抓新）。 */
  function isRefreshItem(item) {
    return item?.matchStatus === "keep_refresh" && !item?.prelisted;
  }

  /** Whether an entry should stay ticked for output after a comparison. */
  function decideInclusion(result, defaultIncluded, userIncluded) {
    // 使用者手動勾過（或取消過）就照使用者的（v0.3.15），只影響手動寫入。
    if (typeof userIncluded === "boolean") return userIncluded;
    const handled = isAlreadyInDoc(result) || result.status === "removed";
    return !handled && defaultIncluded;
  }

  /** Tally for the status line, keyed the same way the badges are labelled. */
  function summarizeMatches(results) {
    const counts = { toCut: 0, keepRefresh: 0, removed: 0, alreadyIn: 0 };
    for (const r of results) {
      if (isAlreadyInDoc(r)) counts.alreadyIn++;
      else if (r.status === "to_cut") counts.toCut++;
      else if (r.status === "keep_refresh") counts.keepRefresh++;
      else if (r.status === "removed") counts.removed++;
    }
    return counts;
  }

  /** Whether an entry is marked do-not-publish; blank label never matches. */
  function isNoUpload(item, noUploadLabel) {
    const label = (noUploadLabel ?? "").trim();
    if (label === "") return false;
    return (item.slug_marker ?? "").trim() === label;
  }

  /**
   * 值得送 Gemini 的待處理稿：排除已在文件、勿上網（省免費額度）、TEL（電連不需關鍵字）、可疑稿（放行再產生）。
   * 單筆卡片上的「產生關鍵字」按鈕仍可手動點。
   */
  function selectKeywordTargets(items, noUploadLabel) {
    return items.filter(
      (i) =>
        canOutputBucket(i.bucket) &&
        i.included &&
        (i.body ?? "").trim() !== "" &&
        (i.keywords ?? "").trim() === "" &&
        i.keywordStatus !== "loading" &&
        i.matchStatus !== "removed" &&
        !i.alreadyInDoc &&
        !isNoUpload(i, noUploadLabel) &&
        !isTelStyle(i) &&
        i.inews?.hold !== "suspect"
    );
  }

  /** 剪輯頁操作不暫停文稿自動比對與寫入；文稿頁／晚報頁操作照常暫停。 */
  function activityPausesAuto(mode) {
    return mode !== "cut";
  }

  /** slug 行前綴標記順序：`(TEL)` → 預列 `(X)` → 編輯備註 `(勿上網)`；只加在輸出，不動 slug。 */
  function slugLineMarker(fields, prelisted) {
    return `${fields?.tel_marker ?? ""}${prelisted ? "(X)" : ""}${fields?.slug_marker ?? ""}`;
  }

  /**
   * 電連類稿：樣式是 TEL（不分大小寫全半形），或後端已標 `(TEL)`（電連／電聯、SL＋掐）。
   * 電連類不產生關鍵字，也不用等關鍵字就能寫入。
   */
  function isTelStyle(item) {
    const f = fieldsOf(item);
    if (String(f.tel_marker ?? item?.tel_marker ?? "").trim() !== "") return true;
    return foldStyle(f.style ?? item?.style) === "TEL";
  }

  /** Split a keyword run into the slice to send now and the count left over (<= 0 means no cap). */
  function splitKeywordRun(targets, limit) {
    const list = targets ?? [];
    if (!Number.isFinite(limit) || limit <= 0) return { batch: list, remaining: 0 };
    return { batch: list.slice(0, limit), remaining: Math.max(0, list.length - limit) };
  }

  /** Recognise free-tier per-minute rate limit errors (429). */
  function isRateLimitError(text) {
    const s = String(text ?? "");
    return s.includes("429") || s.includes("每分鐘請求上限");
  }

  /** 可供「複製／存檔／寫入」輸出的已勾選稿件，三處按鈕與停用狀態必須共用此規則。 */
  function outgoingItems(items) {
    return (items ?? []).filter((i) => canOutputBucket(i.bucket) && i.included);
  }

  /** 表格一列的色調（v0.3.54）：out 準備寫入 / written 已在文件 / removed 已剔除 / dim 其餘。 */
  function rowTone(item) {
    if (canOutputBucket(item.bucket) && item.included) return "out";
    if (item.alreadyInDoc) return "written";
    if (item.matchStatus === "removed") return "removed";
    return "dim";
  }

  /** Numbers behind the "N 則待處理 → N 則略過 → N 則寫入" line. */
  function computeFunnel(items) {
    const relevant = items.filter(
      (i) => isOutputBucket(i.bucket) || (RESCUE_BUCKETS.includes(i.bucket) && i.included)
    );
    const outgoing = relevant.filter((i) => i.included).length;
    return { pending: relevant.length, skipped: relevant.length - outgoing, outgoing };
  }

  /** Per-entry output: header, title, blank line (when body non-empty), body, keywords, optional csv. */
  function buildOutputText(items, entryBlankLines = 1) {
    const blanks = Number.isFinite(Number(entryBlankLines)) ? Math.max(0, Math.floor(Number(entryBlankLines))) : 1;
    const sep = "\n".repeat(1 + blanks);
    return items
      .filter((i) => canOutputBucket(i.bucket) && i.included)
      .map((i) => {
        // 標記僅在輸出時前綴；空白樣式或欄位略過避免出現多餘空白。
        const head = [`${i.slug_marker ?? ""}${i.slug}`, i.style, i.time, i.group]
          .filter((f) => (f ?? "").trim() !== "");
        const body = (i.body ?? "").trim() !== "" ? ["", i.body] : [i.body];
        const csv = i.keywords_csv ? keywordCsv(i.keywords) : "";
        return [head.join(" "), i.title, ...body, i.keywords, ...(csv ? ["", csv] : [])].join("\n");
      })
      .join(sep);
  }

  /** `#中和 #忠孝街 #瓦斯槍` → `中和,忠孝街,瓦斯槍`（v0.3.34）。不管原本用什麼分隔。 */
  function keywordCsv(keywords) {
    return String(keywords ?? "")
      .split(/[\s,，、]+/)
      .map((k) => k.replace(/^[#＃]+/, "").trim())
      .filter((k) => k !== "")
      .join(",");
  }

  /** 依累積時間升冪排序（切帶順序）；無時間一律排最後，同時間保留原順序。 */
  function sortByTime(items) {
    const key = (i) => {
      const t = (i.time ?? "").trim();
      return /^\d{1,2}:\d{2}:\d{2}$/.test(t) ? t.padStart(8, "0") : null;
    };
    return items
      .map((item, index) => ({ item, index, k: key(item) }))
      .sort((a, b) => {
        if (a.k === null && b.k === null) return a.index - b.index;
        if (a.k === null) return 1;
        if (b.k === null) return -1;
        if (a.k === b.k) return a.index - b.index;
        return a.k < b.k ? -1 : 1;
      })
      .map((w) => w.item);
  }

  /** 依欄位排序（預設 time desc）；僅照時間排時插入節次分隔列，無時間一律排最後。 */
  const BUCKET_RANK = { passed: 0, unknown: 1, manual: 2, filtered: 3, failed: 4 };
  function sortValue(item, key) {
    const f = fieldsOf(item);
    switch (key) {
      case "included": return item.included ? "0" : "1";
      case "status": return `${BUCKET_RANK[item.bucket] ?? 9}${item.alreadyInDoc ? 1 : 0}`;
      case "slug": return String(f.slug ?? item.slug ?? "");
      case "style": return String(f.style ?? item.style ?? "");
      case "group": return String(f.group ?? item.group ?? "");
      default: return "";
    }
  }

  function rundownRows(items, sort = { key: "time", dir: "desc" }) {
    const desc = sort?.dir === "desc";
    const key = sort?.key ?? "time";
    const byTime = sortByTime(items);
    if (key !== "time") {
      const rank = new Map(byTime.map((item, n) => [item, n]));
      const sorted = [...items].sort((a, b) => {
        const c = sortValue(a, key).localeCompare(sortValue(b, key), "zh-Hant");
        return (desc ? -c : c) || rank.get(a) - rank.get(b);
      });
      return sorted.map((item) => ({ item }));
    }
    const timed = (i) => /^\d{1,2}:\d{2}:\d{2}$/.test((i.time ?? "").trim());
    const ordered = desc ? [...byTime.filter(timed).reverse(), ...byTime.filter((i) => !timed(i))] : byTime;
    const rows = [];
    let last = null;
    for (const item of ordered) {
      const show = item.inews?.show ?? "";
      if (show && show !== last) rows.push({ divider: show });
      if (show) last = show;
      rows.push({ item });
    }
    return rows;
  }

  /** 搜尋 rundown 排序：預設照播出時間降冪；dayStart（例 02:00）前算隔天排最後。 */
  function sortSearchHits(hits, sort = { key: "time", dir: "desc" }, dayStart = "02:00", cardStateOf = () => "") {
    const desc = sort?.dir === "desc";
    const key = sort?.key ?? "time";
    const timeKey = (h) => {
      const t = (h.air_time ?? "").trim();
      if (!/^\d{1,2}:\d{2}:\d{2}$/.test(t)) return null;
      const p = t.padStart(8, "0");
      return p < dayStart.padStart(5, "0") ? `1${p}` : `0${p}`;
    };
    const value = (h) => {
      switch (key) {
        case "show": return String(h.show ?? "");
        case "slug": return String(h.slug ?? "");
        case "style": return String(h.style ?? "");
        case "updated": return String(h.updated ?? "");
        case "card": return String(cardStateOf(h.slug) ?? "");
        default: return timeKey(h);
      }
    };
    return hits
      .map((h, n) => ({ h, n, v: value(h) }))
      .sort((a, b) => {
        if (a.v === null || a.v === "") return b.v === null || b.v === "" ? a.n - b.n : 1;
        if (b.v === null || b.v === "") return -1;
        const c = a.v.localeCompare(b.v, "zh-Hant");
        return (desc ? -c : c) || a.n - b.n;
      })
      .map((w) => w.h);
  }

  /** 右邊編輯欄預設選第一則「會寫出去且不在文件」的稿，沒有就第一則。 */
  function defaultSelection(items) {
    const pending = items.find((i) => i.included && !i.alreadyInDoc);
    return (pending ?? items[0])?.id ?? null;
  }

  function kindOf(dto) {
    return dto.kind;
  }

  function bucketOf(kind) {
    switch (kind) {
      case "Passed": return "passed";
      case "UnknownStyle": return "unknown";
      case "NeedsManualContent": return "manual";
      case "FilteredByStyle": return "filtered";
      case "ParseFailed": return "failed";
      default: return "unknown";
    }
  }

  /**
   * Build one UI item from a backend entry DTO.
   * Must carry every field rules read downstream (e.g. `slug_marker`) so unit tests exercise the real mapping.
   */
  function itemFromDto(dto, index) {
    const kind = kindOf(dto);
    const bucket = bucketOf(kind);
    const fields = dto[kind] ?? dto;
    const included = bucket === "passed";
    return {
      dto,
      kind,
      bucket,
      id: `entry-${index}`,
      included,
      defaultIncluded: included,
      title: fields.title ?? "",
      body: fields.body ?? "",
      slug_marker: fields.slug_marker ?? "",
      keywords: "",
      keywordStatus: "idle",
      keywordError: "",
      matchStatus: null,
      matchedLine: null,
      alreadyInDoc: false,
      docInShow: null,
      collapsed: true,
      time: fields.time ?? "",
    };
  }

  /** 跳脫 HTML 特殊字元（任何型別皆先轉字串，避免非字串拋錯）。 */
  function escapeHtml(s) {
    return String(s ?? "").replace(/[&<>"']/g, (c) => ({
      "&": "&amp;", "<": "&lt;", ">": "&gt;", '"': "&quot;", "'": "&#39;",
    }[c]));
  }

  /** CSS 選擇器字元跳脫：優先用瀏覽器原生 CSS.escape，無 DOM 環境退回 CSSOM 相容實作。 */
  function cssEscape(value) {
    const str = String(value ?? "");
    if (typeof CSS !== "undefined" && typeof CSS.escape === "function") {
      return CSS.escape(str);
    }
    let out = "";
    for (let i = 0; i < str.length; i++) {
      const code = str.charCodeAt(i);
      if (code === 0x0000) {
        out += "\uFFFD";
      } else if (
        (code >= 0x0001 && code <= 0x001f) ||
        code === 0x007f ||
        (i === 0 && code >= 0x0030 && code <= 0x0039) ||
        (i === 1 && code >= 0x0030 && code <= 0x0039 && str.charCodeAt(0) === 0x002d)
      ) {
        out += `\\${code.toString(16)} `;
      } else if (i === 0 && str.length === 1 && code === 0x002d) {
        out += `\\${str[i]}`;
      } else if (
        code >= 0x0080 ||
        code === 0x002d ||
        code === 0x005f ||
        (code >= 0x0030 && code <= 0x0039) ||
        (code >= 0x0041 && code <= 0x005a) ||
        (code >= 0x0061 && code <= 0x007a)
      ) {
        out += str[i];
      } else {
        out += `\\${str[i]}`;
      }
    }
    return out;
  }

  /** 卡片的 slug（與 DTO 欄位同源）。 */
  function cardSlug(item) {
    return String(fieldsOf(item).slug ?? item?.slug ?? "").trim();
  }

  return {
    OUTPUT_BUCKETS,
    RESCUE_BUCKETS,
    isOutputBucket,
    fieldsOf,
    canOutputBucket,
    foldStyle,
    formatAiredPart,
    isAlreadyInDoc,
    isRefreshItem,
    decideInclusion,
    summarizeMatches,
    isNoUpload,
    selectKeywordTargets,
    activityPausesAuto,
    slugLineMarker,
    isTelStyle,
    splitKeywordRun,
    isRateLimitError,
    outgoingItems,
    rowTone,
    computeFunnel,
    buildOutputText,
    keywordCsv,
    sortByTime,
    sortValue,
    rundownRows,
    sortSearchHits,
    defaultSelection,
    kindOf,
    bucketOf,
    itemFromDto,
    escapeHtml,
    cssEscape,
    cardSlug,
  };
});
