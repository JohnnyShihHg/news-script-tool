/**
 * Pure decision logic for the UI, deliberately free of DOM and Tauri references so
 * it can run under `node --test`. Every bug found in review so far lived in these
 * rules rather than in rendering, so this is where the safety net is worth having.
 *
 * Loaded as a plain script in the app (exposing `window.AppLogic`) and required
 * directly by the tests -- no build step or module-type change to the app.
 */
(function (root, factory) {
  const api = factory();
  if (typeof module === "object" && module.exports) module.exports = api;
  else root.AppLogic = api;
})(typeof self !== "undefined" ? self : globalThis, function () {
  /** Buckets whose entries are part of the normal flow and counted in the funnel. */
  const OUTPUT_BUCKETS = ["passed", "manual", "unknown"];

  function isOutputBucket(bucket) {
    return OUTPUT_BUCKETS.includes(bucket);
  }

  /**
   * Buckets an entry can be written out from *if the user ticks it*.
   *
   * 已濾除 is included: a blocked style is a default, not a verdict, and a BS story
   * does occasionally turn out to be needed. Filtered entries start unticked, so this
   * changes nothing until someone deliberately ticks one — the alternative was
   * editing the blocklist in settings and re-importing just to rescue a single item.
   *
   * 解析失敗 likewise: it also holds rows the rules judged not to be news (blank 樣式,
   * SOU, empty placeholders), which used to vanish silently and once took a real SL
   * story with them. They start unticked and can be rescued the same way.
   */
  const RESCUE_BUCKETS = ["filtered", "failed"];

  function canOutputBucket(bucket) {
    return isOutputBucket(bucket) || RESCUE_BUCKETS.includes(bucket);
  }

  /**
   * spec §6 collapses "not in the doc" and "in the doc but unmarked" into the same
   * ToCut status, but for deciding what to write back they are opposites. Only
   * `matched_line` distinguishes them.
   */
  function isAlreadyInDoc(result) {
    // "in_doc" since v0.3.2; a to_cut that still names a line is the older shape.
    return result.status === "in_doc" || (result.status === "to_cut" && !!result.matched_line);
  }

  /**
   * Whether an entry should stay ticked for output after a comparison.
   *
   * Derived fresh from the result rather than only ever being cleared: if an entry
   * is later removed from the shared doc, comparing again must tick it back on.
   * `defaultIncluded` keeps buckets that start unticked (unknown styles, which need
   * a human call) from being silently opted in.
   */
  function decideInclusion(result, defaultIncluded, userIncluded) {
    // 使用者手動勾過（或取消過）就照使用者的（v0.3.15）：以前已剔除／已在文件的卡片
    // 每次比對都被強制取消勾選，手動勾的還沒按寫入就被洗掉。自動寫入本來就不寫這兩種
    // （isPendingWrite），所以這只影響手動寫入。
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

  /**
   * Whether an entry is marked do-not-publish, by comparing its composed marker with
   * the configured label. Both sides come from the same config, so a user who renames
   * the label keeps working.
   *
   * A blank label means "no marker configured" and must never match, or every entry
   * without a marker at all would read as do-not-publish.
   */
  function isNoUpload(item, noUploadLabel) {
    const label = (noUploadLabel ?? "").trim();
    if (label === "") return false;
    return (item.slug_marker ?? "").trim() === label;
  }

  /**
   * Entries worth spending Gemini quota on. Anything already handled in the shared
   * doc is excluded: re-generating keywords for it burns tokens for output that
   * would only be a duplicate.
   *
   * 勿上網 entries are excluded too. They still get written back normally -- they are
   * only skipped here, because a story that never goes online has no use for
   * keywords, and the run is capped per minute by the free tier: letting them in
   * pushes stories that *do* need keywords into the next batch and another minute of
   * waiting. This is the batch default only; the per-card 產生關鍵字 button still
   * works on them, so it stays a default rather than a verdict.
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
        // TEL 稿不產生關鍵字（v0.3.15，使用者決定）。
        !isTelStyle(i) &&
        // 可疑稿（v0.3.11）不會自動寫，先不花額度產生關鍵字；放行後下一輪再產生。
        i.inews?.hold !== "suspect"
    );
  }

  /**
   * 主視窗的操作算不算「操作中」（暫停自動比對與寫入）。剪輯頁拖時間軸、按方向鍵跟文稿清單、
   * 協作文件都不衝突，不算；不然剪片時自動寫入一直被延後（每次最長 3 分鐘）。
   */
  function activityPausesAuto(mode) {
    return mode !== "cut";
  }

  /**
   * slug 行前面的標記：`(TEL)`（電連類，後端判定）→ 預列區的 `(X)` → 編輯備註的 `(勿上網)` 等。
   * 標記只在輸出時加，slug 本身不動（比對文件用 slug）。
   */
  function slugLineMarker(fields, prelisted) {
    return `${fields?.tel_marker ?? ""}${prelisted ? "(X)" : ""}${fields?.slug_marker ?? ""}`;
  }

  /**
   * 電連類稿：樣式是 TEL（大小寫、全形半形不分），或後端判定要加 `(TEL)` 的稿（樣式電連／電聯、
   * SL／SLIVE＋備註「掐」，v0.4.22）。電連類不產生關鍵字，也不用等關鍵字就能寫入。
   * 以前只看樣式 TEL，電連／電聯和 SL＋掐 slug 前面有 (TEL) 卻照樣打 Gemini（一天約 10 則）。
   */
  function isTelStyle(item) {
    const fields = item?.dto ? item.dto[item.kind] ?? item.dto : item;
    if (String(fields?.tel_marker ?? item?.tel_marker ?? "").trim() !== "") return true;
    const style = String(fields?.style ?? item?.style ?? "")
      .replace(/[！-～]/g, (c) => String.fromCharCode(c.charCodeAt(0) - 0xfee0))
      .trim()
      .toUpperCase();
    return style === "TEL";
  }

  /**
   * Split a keyword run into the slice to send now and the count left over.
   *
   * Producers tidy up roughly every half hour, so one import can hold dozens of
   * scripts — well past the free tier's per-minute request cap. Sending them all
   * would return a screen of 429 cards, so a run is capped and the remainder is
   * reported instead. Re-running picks up exactly the leftovers, because entries
   * that already have keywords are filtered out by selectKeywordTargets.
   *
   * A limit of 0 or less means "no cap" — someone on a paid key should not be
   * throttled by a free-tier number.
   */
  function splitKeywordRun(targets, limit) {
    const list = targets ?? [];
    if (!Number.isFinite(limit) || limit <= 0) return { batch: list, remaining: 0 };
    return { batch: list.slice(0, limit), remaining: Math.max(0, list.length - limit) };
  }

  /**
   * The free tier caps requests per minute; that failure is worth a banner because
   * the fix ("wait a minute, run again") differs from every other error.
   */
  function isRateLimitError(text) {
    const s = String(text ?? "");
    return s.includes("429") || s.includes("每分鐘請求上限");
  }

  /**
   * The entries an output action (複製 / 存檔 / 寫入) would send, right now.
   *
   * One rule, used by every button and by the enabled/disabled state behind them.
   * It used to be spelled out again inside the write-back handler as
   * passed/manual/unknown, which quietly dropped rescued 已濾除 entries: the funnel
   * counted them and buildOutputText wrote them, but 寫入 stayed greyed out and
   * reported "沒有勾選任何要輸出的稿件".
   */
  function outgoingItems(items) {
    return (items ?? []).filter((i) => canOutputBucket(i.bucket) && i.included);
  }

  /**
   * 表格一列的樣子（v0.3.54），四種：
   * - "out"：準備寫入（跟「寫入」鍵、漏斗的「N 則寫入」同一套：可以輸出的分類而且有勾）→ 白字＋向上箭頭動畫。
   * - "written"：文件裡已經有了（已在文件中）→ 白字。
   * - "removed"：文件裡有、但被加標記剔除 → 70%。
   * - "dim"：其他（沒勾、文件裡也沒有：已濾除、未知樣式、待補稿、解析失敗、手動取消勾選）→ 35%。
   */
  function rowTone(item) {
    if (canOutputBucket(item.bucket) && item.included) return "out";
    if (item.alreadyInDoc) return "written";
    if (item.matchStatus === "removed") return "removed";
    return "dim";
  }

  /** Numbers behind the "N 則待處理 → N 則略過 → N 則寫入" line. */
  function computeFunnel(items) {
    // Filtered entries only enter the count once rescued, so the everyday numbers are
    // unchanged — but a rescued one must show up in 寫入, or the funnel would under-
    // report what actually goes into the shared doc.
    const relevant = items.filter(
      (i) => isOutputBucket(i.bucket) || (RESCUE_BUCKETS.includes(i.bucket) && i.included)
    );
    const outgoing = relevant.filter((i) => i.included).length;
    return { pending: relevant.length, skipped: relevant.length - outgoing, outgoing };
  }

  /**
   * The per-entry output of spec §5, entries separated by a blank line: header,
   * title, a blank line (v0.3.3), body, keywords. The blank line is left out when
   * there is no body yet. Header fields are slug / style / time / group; blank
   * fields are dropped.
   */
  function buildOutputText(items, entryBlankLines = 1) {
    const blanks = Number.isFinite(Number(entryBlankLines)) ? Math.max(0, Math.floor(Number(entryBlankLines))) : 1;
    const sep = "\n".repeat(1 + blanks);
    return items
      .filter((i) => canOutputBucket(i.bucket) && i.included)
      .map((i) => {
        // The 編輯備註 marker is prefixed here, at output time only. It is never part
        // of `slug` itself, because `slug` is what gets matched against the shared
        // doc -- a prefixed slug would fail every comparison.
        // 樣式 can legitimately be blank now: a row kept only because 編輯備註 named
        // a format carries no style until a human sets one, and a blank field would
        // otherwise leave a double space in the middle of the header line.
        const head = [`${i.slug_marker ?? ""}${i.slug}`, i.style, i.time, i.group]
          .filter((f) => (f ?? "").trim() !== "");
        const body = (i.body ?? "").trim() !== "" ? ["", i.body] : [i.body];
        // 逗號分隔的關鍵字行（v0.3.34）：空一行接在 # 那行下面，給公司另一套上傳系統用。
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

  /**
   * Order entries by 累積時間 ascending — earliest at the top — because that is the
   * order the tapes get cut in, and both the card list and the written-back output
   * have to follow it.
   *
   * Times are `HH:MM:SS` and compare correctly as plain strings once zero-padded,
   * which iNews already does. Anything without a usable time sorts last rather than
   * first, so a missing field can never silently push an entry to the top of a
   * running order. Ties keep their original order.
   */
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

  /**
   * 畫面上的 rundown 表格（v0.3.49）：一律照播出時間排，節次換了就插一列分隔
   * （{ divider: "1800" }），跟協作文件的 ==== 18 ==== 對得起來。以前是「勾選的排前面」，
   * 順序跟節次不一致，沒辦法加分隔列。資料夾匯入的稿沒有節次，就不插分隔列。
   */
  /**
   * v0.3.51：可以照欄位排序（像 Excel 點欄位標題）。預設 { key: "time", dir: "desc" }＝後播的
   * 在上面。只有照時間排才插節次分隔列（照 slug、樣式排的時候節次是亂的，插了會誤導）。
   * 沒有播出時間的稿一律排最後。其他欄位一樣的，照播出時間（先播的在前）排。
   */
  const BUCKET_RANK = { passed: 0, unknown: 1, manual: 2, filtered: 3, failed: 4 };
  function sortValue(item, key) {
    const f = item.dto?.[item.kind] ?? item;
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

  /**
   * 搜尋 rundown 的結果排序（v0.3.51），規則跟主表格一樣：預設照播出時間、後播的在上。
   * 播出時間在播出日開始（`dayStart`，例 02:00）以前的算隔天，排在當天最後。沒有時間的排最後。
   */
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

  /**
   * 右邊編輯欄預設顯示哪一則（v0.3.49）：還沒選、或選的那則不在畫面上時才用。
   * 先挑第一則「會寫出去、還不在文件裡」的（最可能要改的），沒有就第一則，沒稿就 null。
   * 使用者自己點過的不會被換掉（app.js 只在選取消失時才呼叫）。
   */
  function defaultSelection(items) {
    const pending = items.find((i) => i.included && !i.alreadyInDoc);
    return (pending ?? items[0])?.id ?? null;
  }

  /** The backend enum tag carried on every entry DTO. */
  function kindOf(dto) {
    return dto.kind; // "Passed" | "UnknownStyle" | "NeedsManualContent" | "FilteredByStyle" | "ParseFailed"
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
   *
   * Lives here, as a pure function, because of what happened in v0.1.9: this mapping
   * quietly dropped `slug_marker`, so every rule downstream that reads it — the
   * (勿上網) badge, keeping those entries out of the Gemini batch — saw `undefined`
   * and silently did nothing. The unit tests had built their items by hand, complete
   * with a `slug_marker`, so nothing caught it. Anything a rule reads off an item has
   * to be produced here, by code a test can call.
   */
  function itemFromDto(dto, index) {
    const kind = kindOf(dto);
    const bucket = bucketOf(kind);
    const fields = dto[kind] ?? dto; // enum payload
    // 待補稿 starts unticked: it has no body yet, so writing it out by default would
    // push empty entries into the doc.
    const included = bucket === "passed";
    return {
      dto,
      kind,
      bucket,
      id: `entry-${index}`,
      included,
      /** The import-time default, kept so a re-compare can restore the tick without
       *  opting in buckets (待補稿, unknown styles) that are deliberately off to begin
       *  with. */
      defaultIncluded: included,
      title: fields.title ?? "",
      body: fields.body ?? "",
      slug_marker: fields.slug_marker ?? "",
      keywords: "",
      keywordStatus: "idle", // idle | loading | error
      keywordError: "",
      matchStatus: null, // null | "to_cut" | "keep_refresh" | "removed"
      matchedLine: null,
      alreadyInDoc: false,
      docInShow: null,
      // Collapsed by default: a full day is ~16 entries and reviewing means scanning
      // slugs and statuses, not reading every body. Editing is one click away.
      collapsed: true,
      time: fields.time ?? "",
    };
  }

  // --- 晚報 (evening bulletin) list -------------------------------------------

  /**
   * One evening card from a backend entry DTO, or null for 解析失敗. Every other
   * bucket is kept, 已濾除 included: whether a story counts is decided by the shared
   * doc, not by its rundown style. 解析失敗 stays out because it now holds the rundown
   * structure rows that used to be dropped before they ever reached this list.
   */
  function eveningItemFromDto(dto, index) {
    const kind = kindOf(dto);
    if (kind === "ParseFailed") return null;
    const f = dto[kind] ?? dto;
    return {
      id: `ev-${index}`,
      slug: f.slug ?? "",
      fileName: f.file_name ?? "",
      style: f.style ?? "",
      time: f.time ?? "",
      group: f.group ?? "",
      marker: f.slug_marker ?? "",
      title: f.title ?? "",
      // 匯入時拿到的標題：同一天再匯入時，用來分辨標題是不是使用者改過的（v0.3.36）。
      importedTitle: f.title ?? "",
      body: f.body ?? "",
      // Per-card keywords are an aid only; the list's hashtag line comes from the
      // group (see groupTagLine), not from these.
      keywords: "",
      status: null, // null | "hit" | "no_online" | "not_found"
      matchedLine: null,
      included: false,
      keywordStatus: "idle",
      keywordError: "",
    };
  }

  /**
   * Whether a compare result puts a story on the list: in the day's block, online,
   * and not marked 勿上網 by its own 編輯備註.
   */
  function isEveningHit(status, item, noUploadLabel) {
    return status === "hit" && !isNoUpload({ slug_marker: item.marker }, noUploadLabel);
  }

  /** Fullwidth ASCII folded to halfwidth and case dropped, so `ＳＯＴ` and `sot` read as `SOT`. */
  function foldStyle(s) {
    return String(s ?? "")
      .replace(/[\uFF01-\uFF5E]/g, (c) => String.fromCharCode(c.charCodeAt(0) - 0xfee0))
      .trim()
      .toUpperCase();
  }

  /**
   * Whether a story's rundown style may run in the 晚報 at all. Online is not enough:
   * SL goes online but never runs in the 晚報, and non-SOT studio styles (BS / 改BS /
   * SOBS / SO / DRY / 乾 / 乾稿 / PRO / PROMO / 片頭) never belong on the list either.
   */
  function isEveningStyle(style, blocked) {
    const s = foldStyle(style);
    return !(blocked ?? []).some((b) => foldStyle(b) === s);
  }

  /**
   * Strip leading bracketed tags such as `(寰)` / `（寰）` / `[二]` / `【二】` from a
   * folded slug (matching core/src/clean.rs `strip_leading_tags`), so `(寰)專颱風1800`
   * still reads as starting with `專`.
   */
  function stripLeadingSlugTags(slug) {
    let s = String(slug ?? "").trimStart();
    while (s.length > 0) {
      const open = s[0];
      const close = open === "(" ? ")" : open === "（" ? "）" : open === "[" ? "]" : open === "【" ? "】" : null;
      if (!close) break;
      const end = s.indexOf(close);
      if (end < 0) break;
      s = s.slice(end + 1).trimStart();
    }
    return s;
  }

  /**
   * Whether a story should be excluded from the 晚報 by `evening.excluded_terms`
   * (by default 專題 `專` and weather `氣象`).
   *
   * - Single-character terms (such as `專`): only match at the start of the slug
   *   (ignoring leading bracketed tags) or anywhere in 組, so an ordinary 專家/專訪
   *   story in the middle of a slug is not caught.
   * - Multi-character terms (such as `氣象`): match anywhere in the slug or 組,
   *   catching both `氣象主播-合成主播-3分` and `合成主播氣象1700`.
   */
  function isEveningExcluded(item, terms) {
    const slug = foldStyle(item?.slug);
    const slugHead = stripLeadingSlugTags(slug);
    const group = foldStyle(item?.group);
    return (terms ?? [])
      .map(foldStyle)
      .filter(Boolean)
      .some((t) => {
        if (group.includes(t)) return true;
        return [...t].length <= 1 ? slugHead.startsWith(t) : slug.includes(t);
      });
  }

  /**
   * Decide one evening card's post-compare status and tick state from the doc match
   * result, the card itself, and the evening config rules.
   *
   * A doc hit vetoed by the story's own 勿上網 note, by an excluded term (專題／氣象),
   * or by a blocked style (SL／BS／改BS／DRY…) gets its own status label and stays
   * unticked, while remaining visible so a human can still tick it on manually.
   */
  function decideEveningMatch(docStatus, item, { noUploadLabel = "", blockedStyles = [], excludedTerms = [] } = {}) {
    const online = isEveningHit(docStatus, item, noUploadLabel);
    const styleOk = isEveningStyle(item?.style, blockedStyles);
    const excluded = isEveningExcluded(item, excludedTerms);
    const included = online && styleOk && !excluded;
    const status =
      docStatus !== "hit"
        ? docStatus
        : !online
          ? "note_no_upload"
          : excluded
            ? "special_excluded"
            : !styleOk
              ? "style_excluded"
              : "hit";
    return { status, included };
  }

  /**
   * Group sizes for `n` stories. Up to 8 stay as one group; from 9 the list is split
   * into at least two, at most 10 per group, as evenly as possible with any extra
   * one going to the later groups (13 -> 6/7).
   */
  function eveningGroupSizes(n) {
    if (n <= 0) return [];
    if (n <= 8) return [n];
    const groups = Math.max(2, Math.ceil(n / 10));
    const base = Math.floor(n / groups);
    const extra = n % groups;
    return Array.from({ length: groups }, (_, g) => base + (g >= groups - extra ? 1 : 0));
  }

  function splitIntoGroups(list) {
    const out = [];
    let at = 0;
    for (const size of eveningGroupSizes(list.length)) {
      out.push(list.slice(at, at + size));
      at += size;
    }
    return out;
  }

  /** 獨家 first, then 最新, then simply the first story in running order. */
  function pickHeadline(group, { exclusivePrefix = "獨家》", latestPrefix = "最新》" } = {}) {
    const starts = (p) => p && group.find((i) => (i.title ?? "").trim().startsWith(p));
    return starts(exclusivePrefix) || starts(latestPrefix) || group[0] || null;
  }

  function tagWords(text) {
    return String(text ?? "")
      .split(/[\s#]+/)
      .map((w) => w.trim())
      .filter(Boolean);
  }

  /**
   * Identity of a group for its stored hashtag line: the slugs it holds. Groups are
   * recomputed from the ticks every time, so an index would hand one group's tags to
   * another as soon as a story is ticked or unticked.
   */
  function groupKey(group) {
    return group.map((i) => i.slug).join("|");
  }

  /**
   * A group's hashtag line, `#a#b#c#d`. What was typed by hand wins; otherwise the
   * group's generated keywords. `entry` is `{ auto: string[], manual: string|null }`.
   */
  function groupTagLine(entry) {
    const manual = entry?.manual;
    const words = manual != null && manual.trim() !== "" ? tagWords(manual) : tagWords((entry?.auto ?? []).join(" "));
    return words.map((w) => `#${w}`).join("");
  }

  /** The stories that go out, in running order. */
  function eveningOutgoing(items) {
    return sortByTime((items ?? []).filter((i) => i.included));
  }

  /** `2026-10-17` -> `2026/10/17`, the form printed in the header line. */
  function slashDate(isoDate) {
    return String(isoDate ?? "").replace(/-/g, "/");
  }

  /** `2026-10-17` -> `1017`, the form of the doc's date divider. */
  function mmddOf(isoDate) {
    const m = /^\d{4}-(\d{2})-(\d{2})$/.exec(String(isoDate ?? ""));
    return m ? m[1] + m[2] : "";
  }

  /**
   * The list to copy: one complete block per group --
   *   {headline}  {yyyy/mm/dd}【{anchor}晚報】
   *   (blank)
   *   {title per story}
   *   #{word}#{word}...   (the group's own keywords, one request per group)
   * -- with a blank line between groups. A group with no keywords yet simply has
   * no hashtag line. `opts.groupTags` maps groupKey -> { auto, manual }.
   */
  function buildEveningText(items, opts = {}) {
    return eveningGroups(items).map((group) => buildEveningGroupText(group, opts)).join("\n\n");
  }

  /** The stories that go out, already split into their groups. */
  function eveningGroups(items) {
    return splitIntoGroups(eveningOutgoing(items));
  }

  function buildEveningGroupHead(group, { date, anchor, exclusivePrefix, latestPrefix } = {}) {
    const head = pickHeadline(group, { exclusivePrefix, latestPrefix });
    if (!head) return "";
    return [`${head.title}  ${slashDate(date)}【${anchor ?? ""}晚報】`, "", ...group.map((i) => i.title)].join("\n");
  }

  function buildEveningGroupText(group, opts = {}) {
    const head = buildEveningGroupHead(group, opts);
    if (!head) return "";
    const tags = groupTagLine(opts.groupTags?.[groupKey(group)]);
    return tags ? `${head}\n${tags}` : head;
  }


  /** Slugs in the same groups and order, for looking stories up afterwards. */
  function buildEveningSlugList(items) {
    return splitIntoGroups(eveningOutgoing(items))
      .map((group) => group.map((i) => i.slug).join("\n"))
      .join("\n\n");
  }

  /** Summary text for evening cut result returned by `cut_evening`. */
  function formatEveningCutSummary(res) {
    const groups = Array.isArray(res?.groups) ? res.groups : [];
    const parts = groups.map((g) => {
      const sec = Math.max(0, Math.round(Number(g?.seconds) || 0));
      const mm = String(Math.floor(sec / 60)).padStart(2, "0");
      const ss = String(sec % 60).padStart(2, "0");
      const thumb = g?.thumb ? "＋封面" : "";
      return `第 ${g.group} 支（${g.located}/${g.total} 則，${mm}:${ss}${thumb}）`;
    });
    const dir = res?.output_dir ? `，輸出：${res.output_dir}` : "";
    return `✅ 晚報剪輯完成：${parts.join("、")}${dir}`;
  }

  /** The saved txt: the list as copied, then the slugs at the bottom. */
  function buildEveningExport(items, opts) {
    const text = buildEveningText(items, opts);
    if (!text) return "";
    return `${text}\n\n----- slug -----\n${buildEveningSlugList(items)}\n`;
  }

  /**
   * Re-importing the same day must not throw away what was already edited. Cards are
   * matched by slug and keep their title, keywords and tick; everything
   * else (time, style, marker) comes fresh from the new import.
   *
   * 標題只留「使用者改過的」（v0.3.36）：11/19 18:07 先抓一次，晚報時段的稿還沒寫好、
   * 標題是空的；20:49 再抓拿到完整版，舊的空標題卻被當成編輯留下來。所以空標題、或跟
   * 上次匯入時一模一樣（沒改過）的標題，一律換成這次匯入的。
   */
  function mergeEveningEdits(fresh, previous) {
    const bySlug = new Map((previous ?? []).map((p) => [p.slug, p]));
    return fresh.map((item) => {
      const p = bySlug.get(item.slug);
      if (!p) return item;
      const prevTitle = String(p.title ?? "");
      const edited = prevTitle.trim() !== "" && (p.importedTitle === undefined || prevTitle !== p.importedTitle);
      return {
        ...item,
        title: edited ? prevTitle : item.title,
        keywords: p.keywords,
        status: p.status,
        matchedLine: p.matchedLine,
        included: p.included,
      };
    });
  }

  // --- 從 iNEWS 自動匯入 ---------------------------------------------------------

  /**
   * UI items for an `import_inews` result. Same mapping as a folder import, but the
   * id is the story's iNEWS key rather than its position, so the same story keeps
   * its card -- and everything edited on it -- from one poll to the next.
   */
  function inewsItemsFromSummary(summary) {
    const meta = summary.inews ?? { stories: [], show: "" };
    const byFile = new Map((meta.stories ?? []).map((s) => [s.file_name, s]));
    return (summary.entries ?? []).map((dto, index) => {
      const item = itemFromDto(dto, index);
      const fields = dto[item.kind] ?? dto;
      const story = byFile.get(fields.file_name);
      if (story) {
        item.id = `inews-${story.key}`;
        // 換節最後同步、延遲補掃的稿屬於舊節次，不是這一輪的目前節次。
        // hold（v0.3.11）：這一輪不能自動寫入的原因；recheck：定時複查找到的漏寫稿。
        item.inews = {
          key: story.key,
          version: story.version,
          show: story.show ?? meta.show,
          hold: story.hold ?? null,
          recheck: !!story.recheck,
        };
      }
      return item;
    });
  }

  /** What a poll changed against the versions seen last time: new stories and edited ones. */
  function diffInewsVersions(previous, stories) {
    const added = [];
    const changed = [];
    for (const s of stories ?? []) {
      const was = previous?.get(s.key);
      if (was === undefined) added.push(s.key);
      else if (was !== s.version) changed.push(s.key);
    }
    return { added, changed };
  }

  function writtenKey(item) {
    return item.inews ? `${item.inews.key}|${item.inews.version}` : null;
  }

  /**
   * 工具寫過、文件裡卻找不到的稿（v0.3.32）。11/17 淑麗報氣象0822 08:22 寫入，08:32 前後
   * 連同下一則一起從文件消失；工具記得「這一版寫過」就再也不寫。比對結果是待處理、而且
   * 沒有對到任何一行（真的不在今天的段落裡），連續 `rounds` 次比對都這樣才放行重寫 ——
   * 剛寫完文件還沒同步過來的那一兩輪不算。
   *
   *   streaks -- 上一次的 Map key -> 連續找不到的次數
   *   sync    -- （v0.3.55，可省略）{ synced: Set, deleted: Set }，見 confirmSynced
   * 回傳 { release: 要重寫的 key, deleted: 當作被人刪掉的 key, streaks: 新的 Map }。中間有一次找到就重新算。
   *
   * 被人刪掉不重寫（v0.3.55，使用者 11/28）：11/22 專麗文挺宗憲1600 有人刪了三次、工具寫回去三次。
   * 已經確認推上伺服器（sync.synced）之後才消失的，是有人刪的 → 放進 deleted，不重寫；
   * 從沒確認推上去就消失的，才是 11/17 那種同步弄丟的 → 照舊重寫。已經判成刪除的不再計數。
   */
  function vanishedWrites(items, writtenKeys, streaks, rounds, sync) {
    const next = new Map();
    const release = [];
    const deleted = [];
    for (const i of items ?? []) {
      const key = writtenKey(i);
      if (!key || !writtenKeys?.has(key) || next.has(key) || release.includes(key) || deleted.includes(key)) continue;
      // 判成被刪除的不再計數；重開 App 後只剩存檔的 slug（deletedSlugs），用 slug 認。
      if (sync?.deleted?.has(key) || (sync?.slugOf && sync.deletedSlugs?.has(sync.slugOf(i)))) continue;
      if (i.matchStatus !== "to_cut" || i.matchedLine) continue;
      const n = (streaks?.get(key) ?? 0) + 1;
      if (n >= rounds) (sync?.synced?.has(key) ? deleted : release).push(key);
      else next.set(key, n);
    }
    return { release, deleted, streaks: next };
  }

  /** 推送完成後要再看到「已同步」多久，才算這次寫入真的推上伺服器（毫秒）。 */
  const SYNC_CONFIRM_MARGIN_MS = 3000;

  /**
   * 寫入（自動或手動）後記下時間（v0.3.55）。重寫或手動補寫時，之前的「已同步」「被刪除」都作廢，重新確認。
   * sync：{ writtenAt: Map key -> 毫秒, synced: Set, deleted: Set, deletedSlugs: Set }
   */
  function noteWriteTimes(written, now, sync, slugOf) {
    for (const i of written ?? []) {
      const key = writtenKey(i);
      if (key) {
        sync.writtenAt.set(key, now);
        sync.synced.delete(key);
        sync.deleted.delete(key);
      }
      if (slugOf) sync.deletedSlugs?.delete(slugOf(i));
      delete i.deletedFromDoc;
    }
  }

  /**
   * 確認寫進去的稿已經推上伺服器（v0.3.55）：文件裡找得到這一行，而且守門員（1.6.0）在寫入之後
   * 有推送成功、推送後又看到「已同步」超過 SYNC_CONFIRM_MARGIN_MS。守門員是舊版（沒有時間）就
   * 永遠不確認 —— 消失時照舊重寫，跟以前一樣。
   *   guard：{ syncedAt, pushedAt }（毫秒，可能是 0／null）
   * 回傳這次新確認的 key。
   */
  function confirmSynced(items, sync, guard) {
    const syncedAt = Number(guard?.syncedAt) || 0;
    const pushedAt = Number(guard?.pushedAt) || 0;
    const confirmed = [];
    if (!syncedAt || !pushedAt) return confirmed;
    for (const i of items ?? []) {
      const key = writtenKey(i);
      if (!key || sync.synced.has(key) || !sync.writtenAt.has(key)) continue;
      if (i.matchStatus === "to_cut" && !i.matchedLine) continue; // 文件裡還沒看到這一行
      const at = sync.writtenAt.get(key);
      if (pushedAt >= at && syncedAt >= pushedAt + SYNC_CONFIRM_MARGIN_MS) {
        sync.synced.add(key);
        confirmed.push(key);
      }
    }
    return confirmed;
  }

  /**
   * 被人刪掉的稿，同一個 slug 換了 key 或版本也不自動寫（v0.3.55）：卡片不勾、標「被刪除」。
   * 文件裡有「抓新」（要重貼）或使用者自己勾了的不擋。回傳這次擋下的卡片。
   */
  function holdDeleted(items, deletedSlugs, slugOf) {
    const held = [];
    if (!deletedSlugs?.size) return held;
    for (const i of items ?? []) {
      if (!deletedSlugs.has(slugOf(i)) || i.alreadyInDoc) continue;
      if (i.matchStatus !== "to_cut" || i.userIncluded !== undefined) continue;
      i.included = false;
      i.deletedFromDoc = true;
      held.push(i);
    }
    return held;
  }

  /** 卡片上「比對結果」那一格的字（v0.3.55 起多了「被刪除」）。 */
  function matchLabelOf(item) {
    if (item.alreadyInDoc) return "已在文件中";
    if (item.prelisted) return "預列(X)";
    if (item.deletedFromDoc && item.matchStatus === "to_cut") return "被刪除";
    return { to_cut: "待處理", keep_refresh: "要重貼", removed: "已剔除" }[item.matchStatus];
  }

  /**
   * 放行重寫（v0.3.39）：寫入時卡片被設成「不勾選、已在文件」（defaultIncluded 也是 false），
   * 只刪 writtenKeys 的話，下一次比對還是算成不勾選，永遠不會自動重寫 —— 11/20 龜殼花咬人1800、
   * 顯卡記憶漲1800 08:39 記了 [重寫]，一直到 09:36 有人手動寫入才補上。
   */
  function reopenForRewrite(item) {
    if (!item) return;
    item.defaultIncluded = true;
    item.included = true;
    item.alreadyInDoc = false;
    delete item.userIncluded;
  }

  /**
   * 放行重寫時，把「這次 session 寫過」的記錄全部拿掉（v0.3.45）：版本 key、內容指紋，
   * 還有 writtenSlugs 的「slug｜版本」。以前漏了 writtenSlugs：寫入前那道 freshForWrite 會把
   * 這則默默濾掉、不寫也不記；它又還算「待寫」，上一節永遠收不了尾，下一節整批卡住，
   * 直到有人手動寫入或重開 App（11/21 07:58～08:14 的 0800、14:05～14:18 的 1400；
   * 11/20 09 卡 30 分鐘推測也是）。rec：{ writtenKeys, writtenSlugs, writtenPrints }。
   */
  function releaseForRewrite(key, item, rec, slugOf) {
    rec.writtenKeys.delete(key);
    if (item) {
      rec.writtenPrints.delete(contentPrint(item));
      rec.writtenSlugs.delete(slugOf(item));
      rec.writtenSlugs.delete(`${slugOf(item)}|${item.inews?.version ?? ""}`);
    }
    reopenForRewrite(item);
  }

  /**
   * 這一輪「有稿在等、卻什麼都沒寫」時，逐則說明在等什麼（v0.3.39）。11/20 09:06～09:36 0900
   * 整節沒寫，紀錄只有比對，查不到卡在哪。回傳 [{ slug, why }]，只列還沒寫、這一輪也不能寫的。
   */
  function stuckReasons(items, ready, writtenKeys, opts = {}) {
    const inReady = new Set(ready ?? []);
    const why = (i) =>
      i.inews?.hold === "suspect" ? "可疑稿，等人工確認"
      : i.inews?.hold === "cooldown" ? "rundown 時間異常，暫停"
      : i.inews?.hold ? "等下一輪確認"
      : i.matchStatus == null ? "等比對"
      : i.keywordStatus === "loading" ? "關鍵字產生中"
      : i.keywordStatus === "error" ? `關鍵字失敗：${String(i.keywordError ?? "").slice(0, 80)}`
      : (i.keywords ?? "").trim() !== "" ? "等寫入"
      : !opts.hasApiKey ? "沒有 Gemini API key"
      : opts.cooldownSeconds > 0 ? "等關鍵字（額度冷卻中）"
      : "等關鍵字";
    return (items ?? [])
      .filter((i) => isPendingWrite(i, writtenKeys) && !inReady.has(i) && !(opts.skip && opts.skip(i)))
      .map((i) => ({ slug: String((i.dto?.[i.kind] ?? i.dto ?? {}).slug ?? i.slug ?? ""), why: why(i) }));
  }

  /**
   * 下一節的稿被擋住、在等上一節（`ctx.lastShow`）時寫進決策紀錄的那一行（v0.3.41）。
   * 以前 app.js 的 heldReason 自己判斷每則在等什麼，跟 stuckReasons 的用字已經分歧
   * （冷卻中記成「等確認」、關鍵字產生中記成「等關鍵字」）；現在原因一律由 stuckReasons 決定，
   * 這裡只決定開頭：上一節還沒補掃完是「延遲補掃完成」，補掃完了是「收尾：」逐則列原因。
   * ctx：{ lastShow, closed: Set, hasApiKey, cooldownSeconds }。
   */
  function heldReasonLine(held, ready, items, writtenKeys, ctx) {
    const show = ctx.lastShow;
    const heldShows = [...new Set((held ?? []).map((i) => i.inews?.show))].join("、");
    const n = (held ?? []).length;
    if (!ctx.closed?.has(show)) return `[等待寫入] ${n} 則 ${heldShows} 的稿等 ${show} 節延遲補掃完成`;
    const sameShow = (items ?? []).filter(
      (i) => i.inews?.show === show && i.inews.hold !== "suspect" && !i.inews.recheck && !i.inews.manual
    );
    const list = stuckReasons(sameShow, ready, writtenKeys, { hasApiKey: ctx.hasApiKey, cooldownSeconds: ctx.cooldownSeconds });
    return (
      `[等待寫入] ${n} 則 ${heldShows} 的稿等 ${show} 節收尾：` +
      (list.length ? list.map((r) => `${r.slug}（${r.why}）`).join("、") : "沒有找到在等的稿")
    );
  }

  // --- 從 app.js 搬過來的寫入判斷（v0.3.44）。app.js 只帶入狀態、呼叫這些。---

  /** `07:00` → 420；格式不對（含空白）→ null。 */
  function hhmmToMinutes(text) {
    const m = /^(\d{1,2}):(\d{2})$/.exec(String(text ?? "").trim());
    return m ? Number(m[1]) * 60 + Number(m[2]) : null;
  }

  /**
   * 播出日裡的第幾分鐘（播出日從 `dayStartText` 開始，例 02:00）。設定格式錯時退回 02:00
   * （設定頁會擋，這裡只防壞掉的 config.toml）；預設值本身在後端。
   */
  function broadcastMinute(minutes, dayStartText) {
    const dayStart = hhmmToMinutes(dayStartText) ?? 120;
    return (((minutes - dayStart) % 1440) + 1440) % 1440;
  }

  /** 每天開始寫入的時間在播出日裡的第幾分鐘；沒設（空白）→ null（不限制）。cfg：{ broadcast_day_start, write_start }。 */
  function writeStartMinute(cfg) {
    const start = hhmmToMinutes(cfg?.write_start);
    return start === null ? null : broadcastMinute(start, cfg?.broadcast_day_start);
  }

  /** 現在（當天第幾分鐘）還沒到每天開始寫入的時間（v0.3.26）。 */
  function isBeforeWriteStart(nowMinutes, cfg) {
    const start = writeStartMinute(cfg);
    return start !== null && broadcastMinute(nowMinutes, cfg?.broadcast_day_start) < start;
  }

  /** 這張 iNEWS 卡片屬於開始寫入時間以前的節次（例：開始時間 07:00，0600 節的稿）。手動載入的不算。 */
  function isBeforeWriteStartShow(item, cfg) {
    const start = writeStartMinute(cfg);
    const show = item?.inews?.show ?? "";
    if (start === null || !/^\d{4}$/.test(show) || item.inews?.manual) return false;
    return broadcastMinute(Number(show.slice(0, 2)) * 60 + Number(show.slice(2)), cfg?.broadcast_day_start) < start;
  }

  /**
   * 自動刷新的清單拿掉開始寫入時間以前的節次（v0.3.57）。例：開始時間 07:00，0600 節的稿
   * 正在播 0600 時照樣列出（偶爾要手動寫），換到 0700 之後就不再帶著——它們永遠不會自動寫，
   * 留著只會一直沉在清單最下面、看起來像卡住。手動載入的卡片、目前這一節（currentShow）不動。
   */
  function dropBeforeWriteStartShows(items, cfg, currentShow) {
    return (items ?? []).filter((i) => i?.inews?.show === currentShow || !isBeforeWriteStartShow(i, cfg));
  }

  /**
   * 已收尾的節次欠著分隔線、即使沒有稿要一起寫（state：{ lastShow, closed, programs }）。
   * 跟寫入時用同一個 composeInewsWrite 算，空的一批算得出文字就是欠著。
   */
  function isDividerOwed(items, writtenKeys, state, divider, toText) {
    if (!state?.lastShow || !state.closed?.has(state.lastShow)) return false;
    const pending = pendingShows(items, [], writtenKeys);
    return composeInewsWrite([], { lastShow: state.lastShow, closed: state.closed, pending, programs: state.programs }, divider, toText).text.trim() !== "";
  }

  /** 這次寫入前要不要讀預列清單（v0.3.23）：後端說今天段落還空著，而且這個播出日還沒補過。 */
  function needsPrelist(wanted, day, doneFor) {
    return !!wanted && !!day && doneFor !== day;
  }

  /**
   * 寫入結束後「哪個播出日已經補過預列」（v0.3.44）。以前一讀到預列清單就記成補過，那次寫入
   * 若沒寫成（未就緒、逾時、失敗），當天就再也不補。改成寫入成功才記；沒寫成維持原樣，
   * 下一輪再讀一次。文件裡已經有今天的內容（含別人先補的預列）時，比對和後端寫入前都會判斷
   * 「不需要補」，不會重複。attemptedFor：這次寫入有讀預列清單的播出日（沒讀就是空字串）。
   */
  function prelistDoneAfterWrite(doneFor, attemptedFor, wrote) {
    return wrote && attemptedFor ? attemptedFor : doneFor;
  }

  /**
   * 讀到的預列清單 → 要寫進文件的行（`(X)slug<Tab>樣式`），並標出這一批裡剛好是預列稿的
   * （寫入時加 (X)，會設 `prelisted = true`）。
   */
  function applyPrelist(list, outgoing, slugOf) {
    const slugs = new Set((list ?? []).map((p) => String(p.slug ?? "").trim()));
    for (const i of outgoing ?? []) if (slugs.has(String(slugOf(i) ?? "").trim())) i.prelisted = true;
    return (list ?? []).map((p) => `(X)${p.slug}${p.style ? `\t${p.style}` : ""}`);
  }

  /** 自動寫入前再擋一次：同一個版本（或這次 session 寫過的 slug｜版本）不重複寫。 */
  /**
   * [驗證] 紀錄（v0.3.46）：寫入前 freshForWrite 擋下的稿（ready 裡有、fresh 裡沒有），逐則註明
   * 內容指紋認不認得。用來判斷 writtenSlugs 是不是多餘：如果每次都是「指紋也認得」，就可以拿掉
   * writtenSlugs、只留指紋（11/21 換節卡住就是兩份記錄不一致造成的）。沒擋任何稿回空字串。
   */
  function slugGuardReport(ready, fresh, writtenPrints, slugOf) {
    const kept = new Set(fresh ?? []);
    const dropped = (ready ?? []).filter((i) => !kept.has(i));
    if (!dropped.length) return "";
    const known = (i) => {
      const p = contentPrint(i);
      return p && writtenPrints?.has(p) ? "指紋也認得" : "指紋認不出";
    };
    return `[驗證] slug｜版本擋下 ${dropped.length} 則：` + dropped.map((i) => `${slugOf(i)}（${known(i)}）`).join("、");
  }

  function freshForWrite(ready, writtenKeys, writtenSlugs, slugOf) {
    return (ready ?? []).filter(
      (i) =>
        isPendingWrite(i, writtenKeys) &&
        (i.matchStatus === "keep_refresh" || !writtenSlugs.has(`${slugOf(i)}|${i.inews?.version ?? ""}`))
    );
  }

  /**
   * 寫入成功後的狀態更新（自動、手動共用；v0.3.44 起手動寫入也走這裡）：記下寫過的版本、slug、稿（疑似誤寫用）、內容指紋，並把卡片
   * 改成「已在文件、不勾選」—— 下一輪比對也會得到同樣的結果。rec：{ writtenKeys, writtenSlugs,
   * writtenStories, writtenPrints }（都會被改）。
   */
  function recordAutoWrite(written, rec, slugOf) {
    for (const i of written ?? []) {
      const key = writtenKey(i);
      if (key) rec.writtenKeys.add(key);
      rec.writtenSlugs.add(slugOf(i));
      rec.writtenSlugs.add(`${slugOf(i)}|${i.inews?.version ?? ""}`);
      if (i.inews) rec.writtenStories.set(i.inews.key, { slug: slugOf(i), show: i.inews.show });
      const print = contentPrint(i);
      if (print) rec.writtenPrints.add(print);
      i.included = false;
      i.defaultIncluded = false;
      delete i.userIncluded;
      i.alreadyInDoc = true;
    }
  }

  /**
   * 寫進決策紀錄的一行：幾則、哪些 slug、分隔線、日期分隔線，有 timeOf 再加「｜播出 t1、t2」
   * （跟 slug 同順序，讀不到的寫 -）。剪輯程式用它找播出位置：工具暫停或晚寫入時，寫入時間會比
   * 播出晚很多（12/14 鄭嗆不提名 13:22 播、工具暫停 24 分鐘、13:42 才寫入，剪輯去錯時間點找）。
   */
  function writeLogNote(written, dividers, dateHeader, slugOf, timeOf) {
    const slugs = (written ?? []).map(slugOf);
    const times = timeOf ? (written ?? []).map((i) => String(timeOf(i) ?? "").trim()) : [];
    const aired = times.map((t) => (/^\d{1,2}:\d{2}:\d{2}$/.test(t) ? t : "-"));
    const refreshed = (written ?? []).filter((i) => i?.matchStatus === "keep_refresh").map(slugOf).filter(Boolean);
    return (
      `${slugs.length} 則` +
      (slugs.length ? `（${slugs.join("、")}）` : "") +
      ((dividers ?? []).length ? `｜分隔線 ${dividers.join("、")}` : "") +
      (dateHeader ? `｜日期分隔線 ${dateHeader}` : "") +
      (aired.some((t) => t !== "-") ? `｜播出 ${aired.join("、")}` : "") +
      (refreshed.length ? `｜抓新 ${refreshed.join("、")}` : "")
    );
  }

  /**
   * 自動刷新這一輪比排定的晚了多久才跑：超過 1 分鐘回一行決策紀錄，否則 ""。
   * 12/14 13:18–13:42、12/11 19:15–19:24 整段沒有任何紀錄，事後查不出是計時器被暫停（視窗縮小、
   * 螢幕關閉、休眠）還是這一輪卡住；記下來下次才分得出。
   */
  function roundLateNote(dueAt, now) {
    const late = now - dueAt;
    if (!(late > 60_000)) return "";
    const mins = Math.round(late / 60_000);
    return `[延遲] 自動刷新這一輪晚了 ${mins} 分鐘才開始（排定 ${new Date(dueAt).toTimeString().slice(0, 8)}）：` +
      "計時器被暫停（視窗縮小、螢幕關閉、休眠）或上一輪卡住；這段時間播出的稿會晚寫入";
  }

  /** 畫面上「等上一節補掃完」的說明。 */
  function heldText(held, lastShow, sweepDelayMinutes) {
    const shows = [...new Set((held ?? []).map((i) => i.inews?.show))].join("、");
    return `${(held ?? []).length} 則 ${shows} 的稿等 ${lastShow} 節延遲補掃完成、寫完分隔線後再寫入（換節次後 ${sweepDelayMinutes} 分鐘）。`;
  }

  /**
   * 同一種狀況只記一次（v0.3.40）：跟上次記的一樣就回 ""（不記）；`line` 傳空字串表示狀況解除，
   * 下次再發生會再記。`last` 是 Map（kind → 上次的內容），會被改。回傳要記的那一行。
   */
  function noteChange(last, kind, line) {
    if ((last.get(kind) ?? "") === line) return "";
    last.set(kind, line);
    return line;
  }

  /** 協作工具還在載入或沒連上時，讀取文件的腳本回傳的錯誤帶這個記號（v0.3.15）。 */
  const COLLAB_NOT_READY = "[未就緒]";
  function isCollabNotReady(err) {
    return String(err).includes(COLLAB_NOT_READY);
  }

  /**
   * Ticked, not handled in the doc, and this exact version not yet written. Covers
   * both "waiting for keywords" and "waiting to be written".
   */
  function isPendingWrite(item, writtenKeys) {
    if (!canOutputBucket(item.bucket) || !item.included) return false;
    if (item.alreadyInDoc || item.matchStatus === "removed") return false;
    const key = writtenKey(item);
    return !(key && writtenKeys?.has(key));
  }

  /**
   * Merge a fresh poll into the cards on screen.
   *
   * A story whose iNEWS version is unchanged keeps its card as it is -- keywords,
   * edits, ticks, compare result. An edited story (new version) gets a fresh card,
   * since its script changed under whatever was generated for it. A story gone from
   * the fresh set is dropped, except one from an earlier show still waiting to be
   * written: switching show must not silently lose it.
   *
   * The 累積時間 moves without the version changing when the rundown is retimed. A
   * kept card not yet written takes the fresh time, so it is written with the latest
   * one; a written one is left alone -- the doc line is fixed by 時間校正 (v0.3.9).
   *
   * The hold (等確認 / 冷卻 / 可疑, v0.3.11) always comes from the fresh poll, and a
   * held card is never carried: it was held because this round could not be trusted,
   * so once it is gone from the rundown it is gone.
   */
  function mergeInewsItems(previous, fresh, writtenKeys, opts = {}) {
    const carryPending = opts.carryPending !== false;
    const prevById = new Map((previous ?? []).filter((p) => p.inews).map((p) => [p.id, p]));
    const freshIds = new Set(fresh.map((f) => f.id));
    const freshShows = new Set(fresh.filter((f) => f.inews).map((f) => f.inews.show));
    const merged = fresh.map((f) => {
      const p = prevById.get(f.id);
      if (!(p && f.inews && p.inews.version === f.inews.version)) {
        carryManualLoad(f, previous);
        return f;
      }
      p.inews.hold = f.inews.hold ?? null;
      p.inews.recheck = !!f.inews.recheck;
      if (p.time !== f.time && !writtenKeys?.has(writtenKey(p))) {
        p.time = f.time;
        p.dto = f.dto;
      }
      return p;
    });
    // 僅比對模式（carryPending: false）這台電腦不寫入，不跨節累積未寫卡片。
    const carried = carryPending
      ? (previous ?? []).filter(
          (p) =>
            p.inews && !p.inews.hold && !freshIds.has(p.id) && !freshShows.has(p.inews.show) && isPendingWrite(p, writtenKeys)
        )
      : [];
    return [...carried, ...merged];
  }

  /**
   * Entries the automatic flow may write now: pending, compared against the doc, and
   * done with keywords -- they have some, or need none (勿上網, no body).
   */
  function autoWriteCandidates(items, writtenKeys, noUploadLabel) {
    return (items ?? []).filter(
      (i) =>
        isPendingWrite(i, writtenKeys) &&
        !i.inews?.hold &&
        i.matchStatus != null &&
        i.keywordStatus !== "loading" &&
        ((i.keywords ?? "").trim() !== "" ||
          (i.body ?? "").trim() === "" ||
          isNoUpload(i, noUploadLabel) ||
          isTelStyle(i))
    );
  }

  /**
   * 手動載入的卡片（v0.3.15，搜尋 rundown 點選載入）：只活在載入時的那一節。每一輪合併
   * 完，把還屬於目前節次、這一輪沒出現的手動卡片接回來；換節就不再接，自然清掉。
   * 這一輪的 rundown 裡也有同一則（id 相同）時，以合併的結果為準。
   */
  function keepManualCards(merged, previous, currentShow) {
    const ids = new Set((merged ?? []).map((i) => i.id));
    // 同一節同一個 slug 已經有卡片（iNEWS 換了 key 或版本，carryManualLoad 接過去了）就不再留一張，免得重複。
    const shown = new Set((merged ?? []).filter((i) => i.inews).map((i) => `${i.inews.show}|${cardSlug(i)}`));
    const kept = (previous ?? []).filter(
      (p) =>
        p.inews?.manual &&
        p.inews.manualFor === currentShow &&
        !ids.has(p.id) &&
        !(cardSlug(p) && shown.has(`${p.inews.show}|${cardSlug(p)}`))
    );
    return [...(merged ?? []), ...kept];
  }

  /** 卡片的 slug（跟 app.js slugOf 同一個來源：dto 裡的 slug）。 */
  function cardSlug(item) {
    return String((item?.dto?.[item.kind] ?? item?.dto ?? {}).slug ?? item?.slug ?? "").trim();
  }

  /**
   * 「搜尋 rundown」手動載入＝要寫：可以輸出的分類勾上，而且比對不會再取消（v0.3.15）。
   * 未知樣式照樣會跳審查。
   */
  function tickManualLoad(item) {
    if (!canOutputBucket(item.bucket)) return;
    item.included = true;
    item.defaultIncluded = true;
    item.userIncluded = true;
  }

  /**
   * 載入的那一則畫面上已經有卡片了嗎（v0.3.56）：同一個 key，或同一節同一個 slug（iNEWS key 會換）。
   */
  function findLoadedCard(items, loaded) {
    const slug = cardSlug(loaded);
    return (items ?? []).find(
      (i) => i.id === loaded.id || (slug && i.inews && i.inews.show === loaded.inews?.show && cardSlug(i) === slug)
    );
  }

  /**
   * 手動載入的卡片被 iNEWS 新版本換掉時（v0.3.56）：把「手動載入」和使用者的勾選接到新卡片上。
   * 以前新卡片直接取代、勾選不見，使用者要自己再找出來勾（11/28 296蔡英文投票sou）。
   * 用「節次｜slug」認，不用 key。
   */
  function carryManualLoad(fresh, previous) {
    if (!fresh?.inews) return;
    const slug = cardSlug(fresh);
    const p = (previous ?? []).find(
      (q) => slug && q.inews?.manual && q.id !== fresh.id && q.inews.show === fresh.inews.show && cardSlug(q) === slug
    ) ?? (previous ?? []).find((q) => q.inews?.manual && q.id === fresh.id);
    if (!p) return;
    fresh.inews.manual = true;
    fresh.inews.manualFor = p.inews.manualFor;
    if (typeof p.userIncluded === "boolean") {
      fresh.userIncluded = p.userIncluded;
      fresh.included = p.userIncluded;
      fresh.defaultIncluded = p.defaultIncluded;
    }
  }

  /**
   * 跨節合併設定的文字 ↔ 物件：`1200=1400, 1800=2000` ↔ `{ "1200": "1400", "1800": "2000" }`.
   * Typed with a Chinese IME, so full-width ＝，、 and → are accepted too.
   */
  function parseSlotSpans(text) {
    const spans = {};
    for (const part of String(text ?? "").split(/[,，、;；\s]+/)) {
      const m = part.trim().match(/^(\d{4})\s*(?:=|＝|->|→)\s*(\d{4})$/);
      if (m) spans[m[1]] = m[2];
      else if (part.trim()) return null;
    }
    return spans;
  }

  function formatSlotSpans(spans) {
    return Object.entries(spans ?? {}).map(([a, b]) => `${a}=${b}`).join(", ");
  }

  /**
   * Keeps the 已補掃 set (and its 節目分隔線) in step with one auto round. A show that
   * is current again is a new airing (tomorrow's 2000), so it is no longer closed:
   * without this an App left running overnight saw yesterday's sweep and wrote
   * `==== 20 ====` right after the first 2000 story of the day (v0.3.4).
   */
  function noteInewsRound(closed, programs, meta) {
    if (meta?.show && meta.show !== meta.closed_show) {
      closed.delete(meta.show);
      programs.delete(meta.show);
    }
    if (meta?.closed_show) {
      closed.add(meta.closed_show);
      if (meta.program_divider) programs.set(meta.closed_show, meta.program_divider);
      else programs.delete(meta.closed_show);
    }
  }

  /**
   * 重開後還沒寫過任何一則（lastShow 是空的）時，補掃帶節目分隔線的那一節要當成「寫到
   * 這一節」，不然節目分隔線永遠不會寫（v0.3.37）。11/19 22:03 重開，22:10 補掃 2000、
   * 寫了 出國更划算2100，但 `==== 22 關鍵時刻 ====` 沒寫：2000 被當成「晚到的稿」寫在
   * 最下面，收尾時沒有「目前節次」可以收。已經在文件裡的分隔線，寫入前比對會濾掉。
   */
  function resumeShowForProgram(lastShow, meta) {
    if (lastShow) return lastShow;
    return meta?.closed_show && meta.program_divider ? meta.closed_show : "";
  }

  /**
   * 寫入進度存檔（v0.3.38）：上一則寫到哪一節、哪些節次已收尾、收尾後要接的節目分隔線。
   * 原本只在記憶體，重開 App 就沒了（11/19 22:03 重開，`==== 22 關鍵時刻 ====` 沒寫）。
   */
  function writeSessionSnapshot(day, lastShow, closed, programs, prints, deleted) {
    return {
      version: 1,
      day: String(day ?? ""),
      lastShow: String(lastShow ?? ""),
      closed: [...(closed ?? [])],
      programs: Object.fromEntries(programs ?? []),
      // 寫過的稿的內容指紋（v0.3.41，見 contentPrint）：重開後也認得出已經寫過的稿。
      prints: [...(prints ?? [])],
      // 被人刪掉、不再自動寫的 slug（v0.3.55）：重開後也不寫回去。
      deleted: [...(deleted ?? [])],
    };
  }

  /** FNV-1a 32 位元，十六進位。只拿來比「內容一不一樣」，不是安全用途。 */
  function fnv1a(text) {
    let h = 0x811c9dc5;
    for (let k = 0; k < text.length; k++) {
      h ^= text.charCodeAt(k);
      h = Math.imul(h, 0x01000193) >>> 0;
    }
    return h.toString(16).padStart(8, "0");
  }

  /**
   * 一則稿的內容指紋（v0.3.41）：`節次|slug|標題＋內文的雜湊`。iNEWS 的 story key（連版本）
   * 每次存檔、搬稿都會換，「key|版本」記得的「寫過了」會失效（AUDIT_REPORT #5）；指紋只看
   * 寫出去的東西，內容沒變就認得出來，內容改了（記者改稿）就是新的指紋、照常寫。
   * 沒有 iNEWS 資訊（手動匯入的資料夾卡片）回空字串，不參與。
   */
  function contentPrint(item) {
    if (!item?.inews) return "";
    const slug = String((item.dto?.[item.kind] ?? item.dto ?? {}).slug ?? item.slug ?? "").trim();
    const text = `${String(item.title ?? "").trim()}\n${String(item.body ?? "").trim()}`;
    return `${item.inews.show ?? ""}|${slug}|${fnv1a(text)}`;
  }

  /**
   * 還在等寫入、但同一節同一個 slug、內容一模一樣的稿今天已經寫過（只是 iNEWS 換了 key）：
   * 當作已寫過，把它的 key 記進 writtenKeys（v0.3.41）。回傳被認回的卡片，給決策紀錄用。
   * 要重貼（keep_refresh，文件裡是抓新行）的不認：那是製作人要求重寫。
   * 一定要在產生關鍵字之前跑，不然會白花額度。
   */
  function adoptWrittenPrints(items, writtenKeys, prints) {
    const adopted = [];
    if (!prints?.size) return adopted;
    for (const i of items ?? []) {
      if (!isPendingWrite(i, writtenKeys) || i.matchStatus === "keep_refresh") continue;
      const p = contentPrint(i);
      const key = writtenKey(i);
      if (!p || !key || !prints.has(p)) continue;
      writtenKeys.add(key);
      // 認回已寫過後同步取消勾選並標記已在文件，避免後續 selectKeywordTargets 浪費 Gemini 額度或手動重複寫入。
      i.included = false;
      i.defaultIncluded = false;
      i.alreadyInDoc = true;
      adopted.push(i);
    }
    return adopted;
  }

  /**
   * 重開後第一輪把存檔接回來；不是同一個播出日、格式不對就回 null（照舊從頭）。
   *
   * 「上一則寫到的節次」要還會收尾才接：已收尾、是目前節次、是上一個有效節次，或後端接續的
   * 就是它。App 關了好幾節才重開，那一節不會再補掃，接回來的話它永遠收不了尾，後面每一節
   * 的稿都會被擋住，所以這種情況照舊當成沒寫過。
   */
  function restoreWriteSession(saved, meta) {
    if (!saved || saved.version !== 1 || !meta?.day || saved.day !== meta.day) return null;
    const closed = Array.isArray(saved.closed) ? saved.closed.filter((s) => typeof s === "string" && s) : [];
    const programs = Object.entries(saved.programs && typeof saved.programs === "object" ? saved.programs : {}).filter(
      ([show, text]) => closed.includes(show) && typeof text === "string" && text
    );
    let lastShow = typeof saved.lastShow === "string" ? saved.lastShow : "";
    const willClose =
      closed.includes(lastShow) || lastShow === meta.show || lastShow === meta.previous_show || lastShow === meta.resumed_show;
    if (!willClose) lastShow = "";
    const prints = Array.isArray(saved.prints) ? saved.prints.filter((s) => typeof s === "string" && s) : [];
    const deleted = Array.isArray(saved.deleted) ? saved.deleted.filter((s) => typeof s === "string" && s) : [];
    return { lastShow, closed, programs, prints, deleted };
  }

  /** `關鍵KS=關鍵時刻, XX=某節目` -> { 關鍵KS: "關鍵時刻", ... }; null on a malformed part. */
  function parsePrograms(text) {
    const programs = {};
    for (const part of String(text ?? "").split(/[,，、;；\n]+/)) {
      if (!part.trim()) continue;
      const m = part.match(/^\s*([^=＝]+?)\s*[=＝]\s*(.+?)\s*$/);
      if (!m) return null;
      programs[m[1]] = m[2];
    }
    return programs;
  }

  /** `==== {hh} ====` with `{hh}` = the show's hour (`0800` -> `08`) and `{show}` = its folder name. */
  function formatDivider(format, show) {
    const s = String(show ?? "");
    return String(format ?? "").replaceAll("{hh}", s.slice(0, 2)).replaceAll("{show}", s);
  }

  /**
   * The text one automatic write sends, show by show, with the 節次分隔線 placed so
   * that a show's divider only goes in once its delayed sweep is done (v0.3.1).
   *
   * The shared doc can only grow at the bottom, so anything the sweep picks up has to
   * be written before the divider -- and the next show's stories after it. So while
   * the show last written to (`lastShow`) is still open, stories of a newer show are
   * held back (returned in `held`) rather than written above the divider.
   *
   *   closed   -- shows whose sweep has completed (`closed_show` from the backend)
   *   pending  -- shows that still have entries waiting (keywords, compare) outside
   *               `items`; their divider waits for those too
   *   after    -- once `lastShow` is closed and nothing of it is pending, a divider
   *               naming it goes in, even if no new story comes with it
   *   before   -- a divider naming the new show goes in before its first story
   *   programs -- show -> 節目分隔線 (`==== 22 關鍵時刻 ====`) for the off-air
   *               program that follows that show. After-position: right after the
   *               show's own divider (v0.3.3). Before-position: on its own once the
   *               show is closed, since it names what airs next (v0.3.5)
   *
   * Stories of a show already closed and left behind arrive late (edited after the
   * sweep); they are written where they are, with no divider of their own.
   */
  /**
   * 還有稿在等（關鍵字、比對）的節次：它們的分隔線要等，不然漏網的稿會落到下一節的分隔線
   * 下面。定時複查撿回來的、手動載入的卡片本來就寫在最下面，不擋（v0.3.35：11/19 複查撿回
   * 的 1200 卡片寫不出去，1200 一直收不了尾，1400 整節等到 15:05 才寫）。可疑稿也不擋。
   */
  function pendingShows(items, ready, writtenKeys, writtenSlugs = null, slugOf = null) {
    const inReady = new Set(ready ?? []);
    return new Set(
      (items ?? [])
        .filter(
          (i) =>
            i.inews && !inReady.has(i) && isPendingWrite(i, writtenKeys) &&
            !(
              writtenSlugs &&
              slugOf &&
              i.matchStatus !== "keep_refresh" &&
              writtenSlugs.has(`${slugOf(i)}|${i.inews?.version ?? ""}`)
            ) &&
            i.inews.hold !== "suspect" && !i.inews.recheck && !i.inews.manual
        )
        .map((i) => i.inews.show)
    );
  }

  function composeInewsWrite(items, { lastShow = "", closed = new Set(), pending = new Set(), programs = new Map() } = {}, { format, position }, toText) {
    const groups = [];
    for (const i of items) {
      const show = i.inews?.show ?? "";
      const g = groups.find((x) => x.show === show);
      if (g) g.items.push(i);
      else groups.push({ show, items: [i] });
    }
    // The show being written goes first: its sweep results belong above its divider.
    groups.sort((a, b) => (b.show === lastShow) - (a.show === lastShow));

    const parts = [];
    // The same pieces as `parts`, keeping which stories each one holds (v0.3.14): the
    // write-time re-check judges story by story and cannot rebuild that from the joined
    // text -- one story is "head+title", a blank line, then "body+keywords".
    const pieces = [];
    const written = [];
    const held = [];
    const dividers = [];
    const push = (text, stories) => {
      parts.push(text);
      pieces.push(stories ? { text, items: stories } : { text });
    };
    const divider = (show) => {
      const d = formatDivider(format, show);
      const program = position !== "before" ? programs.get(show) : undefined;
      push(program ? `${d}\n\n${program}` : d);
      dividers.push(d);
      if (program) dividers.push(program);
    };
    let current = lastShow ?? "";
    const done = (show) => closed.has(show) && !pending.has(show);
    const closeIfDone = () => {
      if (!current || !done(current)) return;
      if (position !== "before") {
        divider(current);
        current = "";
      } else if (programs.has(current)) {
        // An off-air program has no story of its own to put a before-divider over.
        const program = programs.get(current);
        push(program);
        dividers.push(program);
        current = "";
      }
    };
    for (const g of groups) {
      // 定時複查找到的漏寫稿（v0.3.11）也一樣：那一節早就結束了，直接寫在最下面。
      // 手動載入的卡片（v0.3.15）也一樣寫在最下面、不寫分隔線。
      const late =
        g.show && g.show !== current && (closed.has(g.show) || g.items.every((i) => i.inews?.recheck || i.inews?.manual));
      if (g.show && g.show !== current && !late) {
        if (current && !done(current)) {
          held.push(...g.items);
          continue;
        }
        if (position === "before") divider(g.show);
        else if (current) divider(current);
        current = g.show;
      }
      push(toText(g.items), g.items);
      written.push(...g.items);
    }
    closeIfDone();
    return {
      text: parts.filter((p) => p.trim() !== "").join("\n\n"),
      pieces: pieces.filter((p) => p.text.trim() !== ""),
      lastShow: current,
      written,
      held,
      dividers,
    };
  }

  /**
   * What the write-time re-check receives (v0.3.14): one part per story (with its slug)
   * and one per divider. Their texts joined by a blank line are exactly the text that
   * would have been written. `toText` renders a list of stories, as for
   * `composeInewsWrite`; a story it renders as nothing (unticked) is left out.
   */
  function writeParts(pieces, slugOf, toText) {
    const parts = [];
    for (const p of pieces ?? []) {
      if (!p.items) {
        if ((p.text ?? "").trim() !== "") parts.push({ text: p.text });
        continue;
      }
      for (const item of p.items) {
        const text = toText([item]);
        if ((text ?? "").trim() !== "") parts.push({ slug: slugOf(item), text });
      }
    }
    return parts;
  }

  /** 重播樣式（v0.3.31）：比對後今天文件已有同 slug 就略過，不跳審查。 */
  const RERUN_STYLES = ["重播"];

  function isRerunStyle(item) {
    const fields = item?.dto ? item.dto[item.kind] ?? item.dto : item;
    return RERUN_STYLES.includes(String(fields?.style ?? item?.style ?? "").trim());
  }

  /**
   * 未知樣式強制審查（v0.3.15）：還沒審查、也還沒排進佇列的未知樣式 iNEWS 卡片，依畫面
   * 順序。key 是 story key＋版本：稿子內容改過（新版本）要重新審查。
   *
   * 重播樣式（v0.3.31）要等比對完才決定，邏輯同一般 SOT：今天的段落有同 slug，是抓新行
   * 而且要重抓（不同節）→ `skip: true, write: true`，照抓新寫入；其他（乾淨一行、有標記、
   * 抓新但同一節）→ `skip: true`，略過不寫。都不審查。今天找不到（包括只有前一天有）→
   * 照舊審查；還沒比對 → 先不排。
   */
  function unknownReviewTargets(items, seen) {
    const out = [];
    for (const i of items ?? []) {
      if (i.bucket !== "unknown" || !i.inews) continue;
      const key = `${i.inews.key}|${i.inews.version}`;
      if (seen?.has(key) || out.some((o) => o.key === key)) continue;
      if (isRerunStyle(i)) {
        if (i.matchStatus == null) continue;
        if (i.matchedLine && !i.crossDay) {
          out.push(i.matchStatus === "keep_refresh" ? { key, id: i.id, skip: true, write: true } : { key, id: i.id, skip: true });
          continue;
        }
      }
      out.push({ key, id: i.id });
    }
    return out;
  }

  /** A card held back this round (等確認 / 冷卻 / 可疑) -> its label, or "" (v0.3.11). */
  function holdLabel(item) {
    return { confirm: "⏳ 等下一輪確認", cooldown: "⏸ rundown 時間異常，暫停寫入", suspect: "⚠ 可疑：時間異常，不寫入" }[
      item?.inews?.hold ?? ""
    ] ?? "";
  }

  /**
   * 疑似誤寫 (v0.3.11): stories this session wrote to the doc whose show the 定時複查
   * just read again, and which are no longer aired there -- what a rundown read in the
   * middle of a move looks like afterwards. Only reported; the doc is never edited.
   *
   *   written -- Map story key -> { slug, show } written this session
   *   recheck -- `meta.recheck`: { shows, aired_keys, aired_slugs }
   *
   * v0.3.35：iNEWS 的 story key 每次存檔、搬稿都會換，只比 key 會把播完又被製作人存檔
   * 或搬到後面節次重播的稿全報成疑似誤寫（11/19 一次報 20 則）。key 還在、或同一節還有
   * 同 slug 的已播出列，都不算。
   */
  function findMisfires(written, recheck) {
    if (!recheck) return [];
    const shows = new Set(recheck.shows ?? []);
    const aired = new Set(recheck.aired_keys ?? []);
    const airedSlugs = new Set(recheck.aired_slugs ?? []);
    return [...(written ?? new Map()).entries()]
      .filter(([key, w]) => shows.has(w.show) && !aired.has(key) && !airedSlugs.has(`${w.show}|${String(w.slug ?? "").trim()}`))
      .map(([key, w]) => ({ key, ...w }));
  }

  /**
   * 這台電腦目前的自動刷新模式：
   * - "full"：正常自動刷新（讀 iNEWS → 比對 → 校正時間 → 產生關鍵字 → 寫入／等確認）。
   * - "observe"：僅刷新與比對，絕不寫入協作文件、不校正時間、不產生關鍵字、不跳未知樣式審查。
   *   適用兩種情況：（1）設定開了「僅刷新比對、不寫入」；（2）自動刷新關著、但本機自動剪輯運作中，
   *   必須持續讀 iNEWS 更新 rundown 並比對協作文件記 `[別台寫入]`，剪輯程式才不會停在 0 則。
   * - "off"：完全不自動讀 iNEWS。
   */
  function inewsRefreshMode({ autoToggle, observeOnly, cutWatchRunning } = {}) {
    if (autoToggle) return observeOnly ? "observe" : "full";
    if (cutWatchRunning) return "observe";
    return "off";
  }

  /**
   * 自動刷新這一輪要不要跑比對協作文件。
   * - "observe"：只要畫面上有可比對的稿或還沒讀到今天的日期分隔線，每一輪都比對，確保別台事後
   *   才寫入（含未知／待補／抓新等）也能即時記到 `[別台寫入]`；因為只讀不寫、不花 Gemini，成本很低。
   * - "full"：維持原本條件（有新增／變動／待寫／收尾／欠分隔線／未就緒／消失追蹤才比對）。
   */
  function shouldCompareInRound({
    mode,
    addedCount,
    changedCount,
    pending,
    closedShow,
    dividerOwed,
    collabDocReady,
    vanishCount,
    hasComparableItems,
  } = {}) {
    if (mode === "observe") return Boolean(hasComparableItems || !collabDocReady);
    if (mode === "full") {
      return Boolean(addedCount || changedCount || pending || closedShow || dividerOwed || !collabDocReady || vanishCount);
    }
    return false;
  }

  /**
   * 剪輯頁監看列右側的 iNEWS 狀態提示（pure）。
   */
  function cutRefreshNote({ cutWatchRunning, mode, show, credError, compareError } = {}) {
    if (!cutWatchRunning) return "";
    if (credError) return `⚠ ${credError}`;
    if (compareError) return "⚠ 協作比對失敗（將自動重試）";
    if (mode === "full") return show ? `iNEWS 自動刷新中（${show}）` : "iNEWS 自動刷新中";
    if (mode === "observe") return show ? `iNEWS 僅比對中（${show}）` : "iNEWS 僅比對中";
    return "";
  }

  /**
   * 最上面狀態列要顯示的字（改版）：純顯示，不參與任何寫入判斷。
   * now：Date；auto：自動刷新開著沒；observe：是否為僅比對模式；cutObserve：是否因自動剪輯自動帶起；
   * observeError：僅比對無法啟動時的錯誤原因（有錯時不亮綠燈）；
   * show：iNEWS 目前節次；nextRoundAt：下一輪的毫秒時間（沒排就 null）；
   * lastWrite：{ at: 毫秒, count: 則數 } 或 null。
   */
  function statusBarView({ now, auto, observe, cutObserve, observeError, show, nextRoundAt, lastWrite }) {
    const pad = (n) => String(n).padStart(2, "0");
    const hms = (d) => `${pad(d.getHours())}:${pad(d.getMinutes())}:${pad(d.getSeconds())}`;
    const hasErr = Boolean(observe && observeError);
    const active = Boolean((auto || observe) && !hasErr);
    const left = active && nextRoundAt ? Math.max(0, Math.ceil((nextRoundAt - now.getTime()) / 1000)) : null;
    let tally = "自動刷新關閉";
    if (hasErr) {
      tally = "僅比對停擺（缺 iNEWS 帳密）";
    } else if (observe) {
      const tag = cutObserve ? "僅比對（供剪輯）" : "僅比對";
      tally = show ? `${tag} ${show}` : `${tag}・連線 iNEWS 中`;
    } else if (auto) tally = show ? `ON AIR ${show}` : "連線 iNEWS 中";
    else if (show) tally = `${show}・自動刷新關閉`;
    return {
      clock: hms(now),
      tally,
      live: !!(active && show),
      next: left === null ? "—" : `${Math.floor(left / 60)}:${pad(left % 60)}`,
      lastWrite: lastWrite ? `${hms(new Date(lastWrite.at))} · ${lastWrite.count} 則` : "—",
    };
  }

  // --- 剪輯頁（剪輯頁_規格.md §4）-------------------------------------------------------
  // 資料是自動剪輯程式的 state\YYYYMMDD.json（{slug: Record}）和 review\YYYYMMDD\*.json。
  // 整理工具只讀 state，只寫 review／requests。

  /** "2026-12-08" → "20261208"（state、review 資料夾的檔名）。 */
  function cutDayKey(iso) {
    return String(iso || "").replace(/-/g, "");
  }

  /**
   * 剪輯頁預設看哪一天："YYYY-MM-DD" 的播出日。播出日分界（例 02:00）以前算前一天：
   * 12/11 00:16 打開剪輯頁要看 12/10（24 節屬於 12/10），不是空白的 12/11。
   */
  function cutDefaultDay(now, dayStartText) {
    const dayStart = hhmmToMinutes(dayStartText) ?? 120;
    const d = new Date(now.getFullYear(), now.getMonth(), now.getDate());
    if (now.getHours() * 60 + now.getMinutes() < dayStart) d.setDate(d.getDate() - 1);
    const p = (n) => String(n).padStart(2, "0");
    return `${d.getFullYear()}-${p(d.getMonth() + 1)}-${p(d.getDate())}`;
  }

  /** 節次的小時："0700" → "07"；讀不到回 ""。 */
  function cutShowHour(show) {
    const m = /^(\d{2})/.exec(String(show || ""));
    return m ? m[1] : "";
  }

  /** 搬移進度超過幾毫秒沒更新就視為卡住（例如網芳掛住或寫爆無回應）。 */
  const CUT_DELIVER_STALL_MS = 25_000;

  /**
   * 單則影片目前的搬移（複製到上傳資料夾）狀態。
   * 回傳 `{ kind, busy, alert, percent, folder, errorKind, tag, rightBtn, text, key }`。
   * kind：`"none" | "queued" | "copying" | "retrying" | "stalled" | "error" | "done" | "skipped"`。
   */
  function cutDeliverState(slug, rec, review, opts) {
    const o = opts || {};
    const day = o.day || "";
    const nowMs = Number.isFinite(o.nowMs) ? o.nowMs : Date.now();
    const vouched = Boolean(
      rec &&
        rec.status === "已剪輯" &&
        rec.output &&
        Number.isFinite(rec.start) &&
        (rec.check === "人工" || review?.verdict === "對"),
    );
    const act = o.delivering;
    const active =
      act && act.slug === slug && (!day || !act.day || act.day === day) ? act : null;
    if (active) {
      const pct = Number.isFinite(active.percent) ? Math.max(0, Math.min(100, Math.round(active.percent))) : 0;
      const folder = String(active.folder || "");
      const updatedMs = Number.isFinite(active.updated_at) ? active.updated_at * 1000 : 0;
      if (updatedMs > 0 && nowMs - updatedMs >= CUT_DELIVER_STALL_MS) {
        const secs = Math.max(1, Math.round((nowMs - updatedMs) / 1000));
        return {
          kind: "stalled",
          busy: true,
          alert: true,
          percent: pct,
          folder,
          errorKind: "stalled",
          tag: "搬移卡住",
          rightBtn: "⚠ 搬移卡住（重試搬移中）",
          text: `搬移至 ${folder || "上傳資料夾"} 超過 ${secs} 秒無進度，請檢查對方空間或連線`,
          key: `${slug}|stalled|${active.started_at || ""}`,
        };
      }
      if (active.retrying) {
        return {
          kind: "retrying",
          busy: true,
          alert: false,
          percent: pct,
          folder,
          errorKind: "",
          tag: pct > 0 ? `重試搬移 ${pct}%` : "重試搬移中",
          rightBtn: pct > 0 ? `↻ 重試搬移中 ${pct}%` : "↻ 重試搬移中…",
          text: `正在重試搬移至 ${folder || "上傳資料夾"}（${pct}%）`,
          key: "",
        };
      }
      return {
        kind: "copying",
        busy: true,
        alert: false,
        percent: pct,
        folder,
        errorKind: "",
        tag: pct > 0 ? `搬移中 ${pct}%` : "搬移中",
        rightBtn: pct > 0 ? `🚚 搬移中 ${pct}%` : "🚚 搬移中…",
        text: `正在搬移至 ${folder || "上傳資料夾"}（${pct}%）`,
        key: "",
      };
    }

    const entry = (o.delivered || {})[slug];
    if (entry && entry.status === "error") {
      const errKind = String(entry.error_kind || "io_error");
      const folder = String(entry.folder || "");
      const msg = String(entry.error || "搬移失敗，背景重試中");
      const tag = errKind === "disk_full" ? "空間不足" : errKind === "missing_dir" ? "無目標夾" : "搬移失敗";
      const rightBtn = errKind === "disk_full" ? "⚠ 空間不足（重試搬移中）" : "⚠ 搬移失敗（重試搬移中）";
      return {
        kind: "error",
        busy: true,
        alert: true,
        percent: 0,
        folder,
        errorKind: errKind,
        tag,
        rightBtn,
        text: msg,
        key: `${slug}|${errKind}|${entry.first_at || msg}`,
      };
    }
    if (entry && (entry.status === "skipped" || entry.skipped)) {
      return {
        kind: "skipped",
        busy: false,
        alert: false,
        percent: 100,
        folder: String(entry.folder || ""),
        errorKind: "",
        tag: "",
        rightBtn: "",
        text: String(entry.skipped || "目標資料夾已有同名檔，未覆蓋"),
        key: "",
      };
    }
    if (entry && entry.stamp) {
      return {
        kind: "done",
        busy: false,
        alert: false,
        percent: 100,
        folder: String(entry.folder || ""),
        errorKind: "",
        tag: "",
        rightBtn: "",
        text: entry.dest ? `已搬移至 ${entry.dest}` : "已搬移至上傳資料夾",
        key: "",
      };
    }
    if (vouched && o.deliverEnabled) {
      return {
        kind: "queued",
        busy: true,
        alert: false,
        percent: 0,
        folder: "",
        errorKind: "",
        tag: "搬移中",
        rightBtn: "🚚 搬移中…",
        text: "已確認，等待背景搬移至上傳資料夾…",
        key: "",
      };
    }
    return { kind: "none", busy: false, alert: false, percent: 0, folder: "", errorKind: "", tag: "", rightBtn: "", text: "", key: "" };
  }

  /**
   * 彙整所有需要跳 Windows 系統通知／頂部警示條的搬移異常（滿碟、寫入失敗、搬移卡住）。
   * 同時相容 `cut_load_day`（當天 delivered + delivering）與 `cut_watch_status`（全域 alert.json + delivering）。
   */
  function cutDeliverAlerts({ delivered, delivering, watchAlerts, nowMs } = {}) {
    const now = Number.isFinite(nowMs) ? nowMs : Date.now();
    const bySlug = new Map();
    const pushAlert = (slug, errorKind, folder, error, key) => {
      if (!slug || bySlug.has(slug)) return;
      const title =
        errorKind === "disk_full"
          ? "⚠ 剪輯搬移失敗：對方資料夾空間不足"
          : errorKind === "stalled"
            ? "⚠ 剪輯搬移卡住"
            : "⚠ 剪輯搬移失敗";
      const body = `${slug}：${error}`;
      bySlug.set(slug, { key, slug, errorKind, folder, title, body, error });
    };

    if (delivering && delivering.slug) {
      const updatedMs = Number.isFinite(delivering.updated_at) ? delivering.updated_at * 1000 : 0;
      if (updatedMs > 0 && now - updatedMs >= CUT_DELIVER_STALL_MS) {
        const secs = Math.max(1, Math.round((now - updatedMs) / 1000));
        const folder = String(delivering.folder || "");
        const msg = `搬移至 ${folder || "上傳資料夾"} 超過 ${secs} 秒無進度，請檢查對方空間或網路`;
        pushAlert(delivering.slug, "stalled", folder, msg, `${delivering.slug}|stalled|${delivering.started_at || ""}`);
      }
    }
    for (const [slug, entry] of Object.entries(delivered || {})) {
      if (!entry || entry.status !== "error") continue;
      const errKind = String(entry.error_kind || "io_error");
      const msg = String(entry.error || "搬移失敗，背景將自動重試");
      pushAlert(slug, errKind, String(entry.folder || ""), msg, `${slug}|${errKind}|${entry.first_at || msg}`);
    }
    for (const item of Object.values(watchAlerts || {})) {
      if (!item || !item.slug) continue;
      const errKind = String(item.error_kind || "io_error");
      const msg = String(item.error || "搬移失敗，背景將自動重試");
      pushAlert(item.slug, errKind, String(item.folder || ""), msg, `${item.slug}|${errKind}|${item.first_at || msg}`);
    }
    return [...bySlug.values()];
  }

  /** 「確認沒問題（對）」按鈕在搬移中／重試中／失敗時的動態文字。 */
  function cutRightButtonText(right, deliver) {
    if (!right) return "✓ 確認沒問題";
    if (deliver && deliver.rightBtn) return deliver.rightBtn;
    return "✓ 已確認（撤回）";
  }

  /**
   * 一則的狀態標籤 {text, kind}。
   * 人工看過（按過對、人工重剪）一律算「已確認」，不管片尾檢查原本怎麼說。
   * 若正在搬移／重試搬移／滿碟失敗，優先顯示搬移狀態讓左側 slug 欄位一眼看得出。
   * 待確認＝片尾幀對不上，或沒有 2B 帶子（LIVE、只靠標題條），跟剪輯程式放「待確認」資料夾的條件一致。
   */
  function cutLabel(rec, review, deliver) {
    if (deliver) {
      if (deliver.kind === "error" || deliver.kind === "stalled") {
        return { text: deliver.tag || "搬移失敗", kind: "deliver-err" };
      }
      if (deliver.kind === "copying" || deliver.kind === "retrying" || deliver.kind === "queued") {
        return { text: deliver.tag || "搬移中", kind: "moving" };
      }
    }
    const status = rec && rec.status;
    if (status === "已剪輯") {
      const verdict = review && review.verdict;
      // 前一天寫過又抓新（12/11）：只算了起訖、沒出片；按「對」後剪輯程式下一輪才出片
      if (rec.hold && !rec.output) {
        return verdict === "對" ? { text: "等出片", kind: "wait" } : { text: "草稿未出片", kind: "pending" };
      }
      if (rec.check === "人工" || verdict === "對" || verdict === "重剪") return { text: "已確認", kind: "reviewed" };
      // 切點是猜的（自動找不到，從最接近播出的地方剪；12/10）：算待確認，標籤寫明是草稿
      if (rec.check === "草稿") return { text: "草稿", kind: "pending" };
      if (rec.check === "對不上" || !rec.tape_file) return { text: "待確認", kind: "pending" };
      if (rec.check === "對上") return { text: "已剪", kind: "done" };
      return { text: "已剪", kind: "plain" };
    }
    if (status === "等待中" || status === "可剪") return { text: "等待中", kind: "wait" };
    if (status === "不出片") return { text: "不出片", kind: "noclip" };
    return { text: "不處理", kind: "skip" };
  }

  /**
   * 剪輯頁排序用的播出時間（當天秒數）：剪好的用起點（rec.start），還沒剪的用寫入時間（"HH:MM:SS"，
   * 24 節是 "24:02:14"）。都沒有回傳 -1。
   */
  function cutAiredAt(rec) {
    if (rec && typeof rec.start === "number" && Number.isFinite(rec.start)) return rec.start;
    const m = /^(\d{1,2}):(\d{2})(?::(\d{2}))?/.exec(String((rec && rec.written) || ""));
    return m ? Number(m[1]) * 3600 + Number(m[2]) * 60 + Number(m[3] || 0) : -1;
  }

  /**
   * 清單：依節次分組（新的節次在上），同節次依播出時間新的在上（cutAiredAt），前面插 `==== 07 ====` 分隔。
   * filter："all"／"pending"（待確認）／"noclip"（不出片）。不處理的只有 showSkipped 才列。
   * 回傳 [{type:"divider", hour}] 與 [{type:"row", slug, written, hour, label, rec}] 交錯。
   */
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
    // 沒有節次的排最後；同節次播出時間新的在上（晚寫入的稿不會插到前面，12/11 青菜園 19:19 播、19:26 寫入）；
    // 同時間照 slug 排，畫面不跳。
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

  /**
   * 上方統計：已剪、待確認、不出片，人工看過幾則、對幾則、重剪幾則、正確率（沒人看過為 null）。
   * 只算 state 裡有的 slug，舊的 review 檔不影響。
   */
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

  // --- 剪輯頁時間軸（§4.4、§4.4.1）----------------------------------------------------
  // 一律用「格號」：以 origin（這則目前成品的起點秒數）為第 0 格，第 n 格＝origin + n × CUT_FRAME。
  // 起點 inF、終點 outF 都是格號，outF 是成品的最後一格（含）。送出時給剪輯程式 start＋frames，
  // 它再對齊到錄影檔自己的格子（每檔差不到 1 毫秒，遠小於半格）。

  /** ch04 一格（29.97）。跟剪輯程式 recording.FRAME 同一個數。 */
  const CUT_FRAME = 1001 / 30000;
  /** 成品最短 3 秒、最長 900 秒（剪輯程式收需求的範圍）。 */
  const CUT_MIN_FRAMES = Math.ceil(3 / CUT_FRAME);
  const CUT_MAX_FRAMES = Math.floor(900 / CUT_FRAME);

  /** 當天 00:00 起算的秒數 → "HH:MM:SS.mmm"；負數（前一天）前面加「前一天 」。 */
  function cutClockText(sec, withMs = true) {
    if (!Number.isFinite(sec)) return "";
    const neg = sec < 0;
    let ms = Math.round((neg ? sec + 86400 : sec) * 1000);
    ms = ((ms % 86400000) + 86400000) % 86400000;
    const p = (n, w = 2) => String(n).padStart(w, "0");
    const text = `${p(Math.floor(ms / 3600000))}:${p(Math.floor(ms / 60000) % 60)}:${p(Math.floor(ms / 1000) % 60)}`;
    return (neg ? "前一天 " : "") + (withMs ? `${text}.${p(ms % 1000, 3)}` : text);
  }

  /** 顯示範圍（格號）：成品前後各留 max(8 秒, 片長 25%)，每「擴大」一次再多 30 秒。 */
  function cutView(baseIn, baseOut, extra = 0) {
    const len = (baseOut - baseIn + 1) * CUT_FRAME;
    const pad = Math.round((Math.max(8, len * 0.25) + 30 * extra) / CUT_FRAME);
    return { a: baseIn - pad, b: baseOut + pad };
  }

  /**
   * 選一則時的編輯狀態；沒有起訖（還沒剪）回 null。
   * head＝播放頭（格號），sel＝選中的端點（"in"／"out"／""）。
   */
  function cutEditFor(rec, extra = 0) {
    if (!rec || !Number.isFinite(rec.start) || !Number.isFinite(rec.end) || rec.end <= rec.start) return null;
    const frames = Math.max(Math.round((rec.end - rec.start) / CUT_FRAME), 1);
    const outF = frames - 1;
    const view = cutView(0, outF, extra);
    return { origin: rec.start, baseIn: 0, baseOut: outF, inF: 0, outF, extra, view, zoom: view, head: 0, sel: "" };
  }

  /**
   * 時間軸：有成品照 cutEditFor；「不出片」的也給一段讓人自己剪（12/14 鄭嗆不提名 判斷去錯時間點，
   * 不出片又開不了時間軸，連人工都剪不了）：從自動猜的位置（guess），沒有就寫入時間開始，長度用帶長
   * （沒有就 90 秒）。rough＝還沒有成品，不用拖過起訖也能送出。
   */
  function cutEditForRecord(rec) {
    const edit = cutEditFor(rec);
    if (edit || !rec || rec.status !== "不出片") return edit;
    const t = Number.isFinite(rec.guess) ? rec.guess : cutAiredAt(rec);
    if (!(t >= 0)) return null;
    return cutEditMoveTo(null, t, rec.tape_seconds > 0 ? rec.tape_seconds : 90);
  }

  /**
   * 「移到」：起點換到 seconds（當天秒數），長度不變（沒有舊的就用 length 秒），整段重來。
   * 移過的一律當成要送出（rough）。
   */
  function cutEditMoveTo(edit, seconds, length) {
    const len = edit ? (edit.outF - edit.inF + 1) * CUT_FRAME : length;
    const next = cutEditFor({ start: seconds, end: seconds + len });
    return next && { ...next, rough: true };
  }

  /** 輸入的時間 "13:22:16"／"13:22"／"132216" → 當天秒數；讀不懂回 null。 */
  function cutParseClock(text) {
    const s = String(text ?? "").trim();
    const m = /^(\d{1,2}):(\d{2})(?::(\d{2})(?:\.(\d{1,3}))?)?$/.exec(s) || /^(\d{2})(\d{2})(\d{2})?$/.exec(s);
    if (!m) return null;
    const [h, mi, se] = [Number(m[1]), Number(m[2]), Number(m[3] || 0)];
    if (h > 29 || mi > 59 || se > 59) return null;
    return h * 3600 + mi * 60 + se + (m[4] ? Number(`0.${m[4]}`) : 0);
  }

  /** 預覽範圍最大總長度（秒），跟剪輯程式 review.preview 的 1200 秒（20 分鐘）上限對齊。 */
  const CUT_PREVIEW_MAX_SECONDS = 1200;

  /** 還能不能再往前後各擴大 30 秒而不超過後端預覽上限（1200 秒）。 */
  function cutCanWiden(edit) {
    if (!edit) return false;
    const next = cutView(edit.baseIn, edit.baseOut, (edit.extra ?? 0) + 1);
    return (next.b - next.a + 1) * CUT_FRAME <= CUT_PREVIEW_MAX_SECONDS;
  }

  /** 「擴大範圍」：顯示範圍前後各多 30 秒（不超過 1200 秒預覽上限），起訖不動，縮放回到看全部。 */
  function cutWiden(edit) {
    if (!cutCanWiden(edit)) return { ...edit, zoom: edit.view };
    const extra = edit.extra + 1;
    const view = cutView(edit.baseIn, edit.baseOut, extra);
    return { ...edit, extra, view, zoom: view };
  }

  /** 時間軸最少顯示幾格（放到最大約 3 秒）。 */
  const CUT_ZOOM_MIN = 90;

  /**
   * 縮放（Ctrl＋滾輪）：時間軸只畫 zoom 這一段（在 view 裡面）。factor < 1 放大、> 1 縮小，
   * anchor 那一格（滑鼠所在）留在畫面上同一個位置。
   */
  function cutZoom(edit, factor, anchor) {
    const { view, zoom } = edit;
    const full = view.b - view.a + 1;
    const n = zoom.b - zoom.a + 1;
    const m = Math.min(Math.max(Math.round(n * factor), CUT_ZOOM_MIN), full);
    const at = Math.min(Math.max(anchor, zoom.a), zoom.b);
    const a = Math.round(at - ((at - zoom.a) / n) * m);
    return { ...edit, zoom: cutClampWindow(view, a, m) };
  }

  /**
   * 時間軸 Ctrl＋滾輪縮放與自動擴大：
   * - deltaY < 0（往上滾）：放大檢視（不重抓預覽）。
   * - deltaY > 0（往下滾）：還沒縮到目前 view 邊界就縮小；若已經看滿整段 view 且未達 1200 秒上限，
   *   自動前後各擴大 30 秒（回傳 `widened: true`，讓前端防抖重抓預覽與縮圖）。
   */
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

  /**
   * 剪輯頁上方的四階段視覺進度條狀態（供「溫潤引導」風格顯示，讓使用者一眼看出目前狀態）。
   * 回傳 `{ kind, percent, badge, caption, sub, animated, steps: [{ label, state }] }`，
   * 其中 `state` 為 `"done" | "active" | "warn" | "error" | "todo"`。
   */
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
      const waitRec = /等錄影/.test(req.text || "");
      return waitRec
        ? make("working", 20, "等錄影", req.text, "階段 1 / 4 · 等待 ch04 錄影完成", true, ["active", "todo", "todo", "todo"])
        : make("working", 62, "輸出中", req.text || "正在重新裁切並加上新聞 BAR，完成後會自動換上新片", "階段 2 / 4 · 重新輸出中", true, ["done", "active", "todo", "todo"]);
    }
    if (req?.kind === "stale") {
      return make("warn", 25, "等待中", req.text, "階段 1 / 4 · 剪輯程式未回應", false, ["warn", "todo", "todo", "todo"]);
    }
    if (req?.kind === "error") {
      return make("error", 85, "需留意", req.text, "階段 3 / 4 · 檢查或重剪異常", false, ["done", "done", "error", "todo"]);
    }
    if (rec.status === "等待中") {
      return make("working", 30, "等待中", rec.reason || "等待 ch04 錄影或 2B 帶子就緒後自動剪輯…", "階段 1 / 4 · 自動排程中", true, ["active", "todo", "todo", "todo"]);
    }
    if (rec.status === "不出片") {
      return make("error", 12, "不出片", rec.reason || "自動找不到這則畫面，可在下方時間軸「移到」定位後按「重新出片」", "尚未輸出 · 可手動定位", false, ["warn", "todo", "todo", "todo"]);
    }
    if (rec.status === "不處理") {
      return make("idle", 0, "不處理", rec.reason || "此類型不自動出片", "已略過", false, ["todo", "todo", "todo", "todo"]);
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

  /** 平移（滾輪）：時間軸往左右移 d 格，不超出 view。 */
  function cutPan(edit, d) {
    const n = edit.zoom.b - edit.zoom.a + 1;
    return { ...edit, zoom: cutClampWindow(edit.view, edit.zoom.a + Math.round(d), n) };
  }

  function cutClampWindow(view, a, n) {
    const start = Math.min(Math.max(a, view.a), view.b - n + 1);
    return { a: start, b: start + n - 1 };
  }

  /**
   * 把一端放到第 f 格（拖拉、I／O、方向鍵都走這裡）。
   * 限制：在顯示範圍內、長度 CUT_MIN_FRAMES～CUT_MAX_FRAMES。
   * 起點放到終點後面（或終點放到起點前面）：放到你按的那格，另一端跟著移、長度不變。
   * 以前會卡在離另一端 3 秒的地方：擴大範圍後在原本成品後面按 I，起點不在按的格上（12/10 使用者回報）。
   */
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
    return { ...edit, inF, outF };
  }

  /** 播放頭移到第 f 格（限制在顯示範圍內）。 */
  function cutSetHead(edit, f) {
    const head = Math.min(Math.max(Math.round(f), edit.view.a), edit.view.b);
    // 播放頭跑出放大的那一段：畫面跟過去，播放頭停在離邊緣 10% 的地方。
    const zoom = edit.zoom || edit.view;
    const n = zoom.b - zoom.a + 1;
    const margin = Math.floor(n * 0.1);
    let next = zoom;
    if (head < zoom.a) next = cutClampWindow(edit.view, head - margin, n);
    else if (head > zoom.b) next = cutClampWindow(edit.view, head - n + 1 + margin, n);
    return { ...edit, head, zoom: next };
  }

  /**
   * ↑ ↓：播放頭跳到上一個／下一個切點（起點、終點、鏡頭切換）。points 是時間軸格號；沒有就不動。
   */
  function cutJump(edit, points, dir) {
    const sorted = [...new Set([edit.inF, edit.outF, ...(points || [])])].sort((x, y) => x - y);
    const target = dir > 0 ? sorted.find((p) => p > edit.head) : [...sorted].reverse().find((p) => p < edit.head);
    return target === undefined ? edit : cutSetHead(edit, target);
  }

  /** 剪輯軟體的時碼 "HH:MM:SS:FF"（FF＝這一秒裡第幾格，0～29）。負數（前一天）前面加「-」。 */
  function cutTimecode(sec) {
    if (!Number.isFinite(sec)) return "";
    const day = ((sec % 86400) + 86400) % 86400;
    const whole = Math.floor(day + 1e-6);
    const ff = Math.min(Math.floor((day - whole + 1e-6) / CUT_FRAME), 29);
    const p = (n) => String(n).padStart(2, "0");
    return `${sec < 0 ? "-" : ""}${p(Math.floor(whole / 3600))}:${p(Math.floor(whole / 60) % 60)}:${p(whole % 60)}:${p(ff)}`;
  }

  /**
   * 鍵盤（§4.4 表）。key 是 KeyboardEvent.key，回 {edit, action}：
   * action＝"play"（空白）、"" 或 null（不是剪輯鍵，交給瀏覽器）。
   * ← →：有選中端點就移那一端，沒有就移播放頭；Shift 一次 30 格（約 1 秒）。
   */
  function cutKey(edit, key, shift, points) {
    const step = shift ? 30 : 1;
    if (key === "ArrowUp") return { edit: cutJump(edit, points, -1), action: "" };
    if (key === "ArrowDown") return { edit: cutJump(edit, points, 1), action: "" };
    if (key === "ArrowLeft" || key === "ArrowRight") {
      const d = key === "ArrowLeft" ? -step : step;
      if (edit.sel === "in") return { edit: cutSetHead(cutSetEdge(edit, "in", edit.inF + d), edit.inF + d), action: "" };
      if (edit.sel === "out") return { edit: cutSetHead(cutSetEdge(edit, "out", edit.outF + d), edit.outF + d), action: "" };
      return { edit: cutSetHead(edit, edit.head + d), action: "" };
    }
    if (key === "i" || key === "I") return { edit: cutSetEdge(edit, "in", edit.head), action: "" };
    if (key === "o" || key === "O") return { edit: cutSetEdge(edit, "out", edit.head), action: "" };
    if (key === " ") return { edit, action: "play" };
    if (key === "Escape") return { edit: { ...edit, sel: "" }, action: "" };
    return { edit, action: null };
  }

  /** 時間軸寬 width（px）上的 x → 格號：每格佔一樣寬，點到哪格算哪格。 */
  function cutFrameAt(x, width, view) {
    const n = view.b - view.a + 1;
    const i = Math.floor((x / Math.max(width, 1)) * n);
    return view.a + Math.min(Math.max(i, 0), n - 1);
  }

  /** 第 f 格的左緣在時間軸上的比例（0～1）。 */
  function cutPos(f, view) {
    return (f - view.a) / (view.b - view.a + 1);
  }

  /** 尺規刻度：依範圍長度每 5／10／30／60／120 秒一個，落在整秒上。回 [{pos, label}]。 */
  function cutTicks(edit, widthPx = 450) {
    const { a, b } = edit.zoom || edit.view;
    const t0 = edit.origin + a * CUT_FRAME;
    const t1 = edit.origin + (b + 1) * CUT_FRAME;
    const span = t1 - t0;
    // 標籤約 70 px 寬，間隔至少這麼寬才不擠（12/08 實看）；大刻度之間再分 5 或 2 個小刻度。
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

  /** 第 f 格的時間（秒）。 */
  function cutTimeOf(edit, f) {
    return edit.origin + f * CUT_FRAME;
  }

  /** 起訖改過了沒（還沒送出重新出片）。 */
  function cutEdited(edit) {
    return !!edit && (!!edit.rough || edit.inF !== edit.baseIn || edit.outF !== edit.baseOut);
  }

  /** 送給剪輯程式的重剪需求：起點那一格的時間、幾格。 */
  function cutRequestOf(edit) {
    const frames = edit.outF - edit.inF + 1;
    return { start: Math.round(cutTimeOf(edit, edit.inF) * 1e6) / 1e6, frames, end: cutTimeOf(edit, edit.inF + frames) };
  }

  /**
   * 預覽片段對到時間軸：剪輯程式回的 pv.start 是片段第 0 格的時間，firstPts 是瀏覽器讀到的第 0 格 mediaTime。
   * 回 {offset}：時間軸第 f 格＝片段第 f − offset 格。
   */
  function cutPreviewMap(edit, pv) {
    return { offset: Math.round((pv.start - edit.origin) / CUT_FRAME), frames: pv.frames, firstPts: pv.firstPts || 0 };
  }

  /** 時間軸第 f 格在預覽片段裡要跳到的時間（那一格的正中間）；片段沒有這格回 null。 */
  function cutSeekTime(map, f) {
    const i = f - map.offset;
    if (i < 0 || i >= map.frames) return null;
    return map.firstPts + (i + 0.5) * CUT_FRAME;
  }

  /** 瀏覽器回報畫面上那一格的 mediaTime → 時間軸格號。 */
  function cutFrameOfMedia(map, mediaTime) {
    return Math.round((mediaTime - map.firstPts) / CUT_FRAME) + map.offset;
  }

  /**
   * 這則的重剪進度（§3.2、§6）：pending／results 來自 cut_load_day。
   * 回 {kind, text}：kind＝"none"／"waiting"（出片中）／"stale"（剪輯程式好像沒在跑）／"ok"／"error"。
   * 送出超過 2 分鐘還沒人處理（也沒有「等錄影」的說明）才算 stale。
   */
  function cutRequestState(slug, pending, results, nowMs) {
    const mine = (pending || []).filter((p) => p && p.slug === slug);
    if (mine.length) {
      const p = mine.reduce((x, y) => (String(y.at || "") > String(x.at || "") ? y : x));
      if (p.waiting) return { kind: "waiting", text: `等錄影：${p.waiting}` };
      const at = Date.parse(String(p.at || "").replace(" ", "T"));
      if (Number.isFinite(at) && nowMs - at > 2 * 60 * 1000) {
        return { kind: "stale", text: "剪輯程式好像沒在跑，重剪需求會等它開了再處理" };
      }
      return { kind: "waiting", text: "出片中…" };
    }
    const r = (results || {})[slug];
    if (!r || !r.result) return { kind: "none", text: "" };
    const res = r.result;
    const when = String(res.finished || "").slice(11, 16);
    if (!res.ok) return { kind: "error", text: `重剪失敗${when ? `（${when}）` : ""}：${res.error || "原因不明"}` };
    const fc = res.frame_check;
    const check = fc ? `，頭尾格比對：${fc.result}` : "";
    return { kind: fc && fc.result !== "對上" ? "error" : "ok", text: `已換新片${when ? `（${when}）` : ""}${check}` };
  }

  /**
   * 自動剪輯監看的狀態列（cut_watch_status 的結果）→ {kind, text, button, action}。
   * kind：on／stopping／off／lost／error；action：按鈕要做 "start"／"stop"／""（不能按）。
   * starting＝剛按啟動、狀態檔還沒出現（最多等 30 秒）。
   */
  function cutWatchView(w, starting, refreshNote = "") {
    if (!w || w.error) return { kind: "error", text: `自動剪輯：讀不到狀態${w && w.error ? `（${w.error}）` : ""}`, button: "啟動", action: "" };
    const st = w.status || {};
    // 剪輯程式 12/09 起從「啟動前 10 分鐘」補（since），舊版只有 from
    const span = st.since
      ? `（${st.since} 起補，做到 ${st.until || "不限"}）`
      : st.from || st.until ? `（${st.from || "?"}–${st.until || "不限"}）` : "";
    if (w.stopping) return { kind: "stopping", text: "自動剪輯：停止中，這一輪做完就停", button: "停止中…", action: "" };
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

  /**
   * 協作視窗健康檢查（collab_health 的結果）→ {ok, kind, text}（v0.4.2）。
   * kind：ok／noreply（頁面腳本沒回應）／blank（載完但空白）／noeditor（有內容沒編輯器，多半要登入）／error。
   * 12/09 別台電腦協作視窗一片白、Edge 卻打得開小幫手；這裡把看得到的都寫進一行，方便從紀錄判斷。
   */
  function collabHealthView(h) {
    if (!h) return { ok: false, kind: "error", text: "協作工具檢查失敗" };
    const secs = h.openedSecs != null ? `開了 ${h.openedSecs} 秒` : "";
    const loads = `開始載入 ${h.started ?? 0} 次、載完 ${h.finished ?? 0} 次`;
    const env = `（${[secs, loads, `WebView2 ${h.webview || "?"}`].filter(Boolean).join("｜")}）`;
    const p = h.probe;
    if (!p) {
      const why = !h.finished
        ? "網頁一直沒有載完"
        : (h.started ?? 0) > 3
          ? "網頁一直重新載入"
          : "頁面忙碌（網頁載完了，但頁面卡住沒有回應；常見原因是這台的協作工具本機快取）";
      return { ok: false, kind: "noreply", text: `協作工具網頁沒有正常開啟：${why}${env}` };
    }
    if (p.error) return { ok: false, kind: "error", text: `協作工具檢查時出錯：${p.error}${env}` };
    if (p.editor) return { ok: true, kind: "ok", text: `協作工具網頁正常${env}` };
    if (!p.text) return { ok: false, kind: "blank", text: `協作工具網頁是空白的（狀態 ${p.ready || "?"}）${env}` };
    return { ok: false, kind: "noeditor", text: `協作工具網頁開了，但找不到編輯區（可能要先登入）${env}` };
  }

  /**
   * 按「啟動」前，剪輯元件要不要先下載（cut_runtime_status 的結果，0.4.3）。
   * ready：可以直接走下一步；download：要先下載；unavailable：要下載但這一版沒有元件可下。
   */
  function cutRuntimeStep(rt) {
    if (!rt || !rt.needed || rt.installed) return "ready";
    return rt.available ? "download" : "unavailable";
  }

  /**
   * 剪輯程式 `check` 的結果 → {ok, blocking, warnings}（每行「名稱：說明」）。
   * blocking：必要的沒過，不能啟動；warnings：不必要的沒過（2B、rundown、今天的紀錄），照樣可以跑。
   */
  function cutCheckSummary(res) {
    const items = Array.isArray(res?.items) ? res.items : [];
    const line = (i) => `${i.name}：${i.detail}`;
    const blocking = items.filter((i) => !i.ok && i.need !== false).map(line);
    const warnings = items.filter((i) => !i.ok && i.need === false).map(line);
    if (!items.length) blocking.push("剪輯程式沒有回檢查結果");
    return { ok: !!res?.ok && !blocking.length, blocking, warnings };
  }

  /** 下載進度文字：`{done, total}` 位元組。 */
  function cutRuntimeProgressText(p) {
    const mb = (n) => (n / 1048576).toFixed(0);
    if (!p?.total) return `下載剪輯元件中… ${mb(p?.done || 0)} MB`;
    return `下載剪輯元件中… ${mb(p.done)} / ${mb(p.total)} MB（${Math.floor((p.done / p.total) * 100)}%）`;
  }

  /**
   * 比對後「已在文件、但不是這台寫的」稿（12/09）：兩台同開自動寫入時，另一台先寫進文件，這台只看到
   * 已在文件、不會記 `[寫入] 成功`；剪輯程式只認這台紀錄裡的寫入，就漏剪了（12/09 三則）。
   * 回這一輪要記一行 `[別台寫入]` 的 slug：輸出區（已播出那些）、已在文件、不是前一天的重播、不是預列、
   * 這台沒寫過、今天還沒記過。`written`：這台寫過的 slug；`logged`：今天已經記過的 slug；
   * `prints`：這台今天寫過的內容指紋（writtenPrints，存檔、重開 App 會接回）。
   * written 只在記憶體：12/09 21:51 重裝 App 重開後，這台 21:37／21:49 才寫的三則被記成別台寫的，
   * 所以也看內容指紋。
   */
  /**
   * 回傳這一輪應該記進 `[別台寫入]` 的精確命中項目（`{ item, slug, showKey }`），
   * 以 `showKey`（`節次|slug`）去重，避免同輪兩節同 slug 被吞掉、或把尚未寫入的另一節提前標成已記、
   * 或在組 `｜播出` 時間時誤取到前一個節次的時間。
   * 同時擋掉：
   * - `docInShow === false`：協作文件命中的是較早節次遺留的舊行（例如 1200 寫過、1500 重播）
   *   或時間未到的 `(抓18)` 標記，並非這一節別台新寫入的稿；
   * - `i.inews?.hold`：異常冷卻／可疑稿／待確認暫緩稿，不提前記 `[別台寫入]`。
   */
  function otherWrittenEntries(items, written, logged, slugOf, prints = new Set()) {
    const out = [];
    const seen = new Set();
    for (const i of items ?? []) {
      const slug = slugOf(i);
      if (!slug || !i.alreadyInDoc || i.crossDay || i.prelisted || i.docInShow === false || !isOutputBucket(i.bucket)) continue;
      if (i.inews?.hold) continue;
      const showKey = i.inews?.show ? `${i.inews.show}|${slug}` : slug;
      if (written.has(slug) || written.has(showKey) || logged.has(slug) || logged.has(showKey) || seen.has(showKey)) continue;
      const print = contentPrint(i);
      if (print && prints.has(print)) continue;
      seen.add(showKey);
      out.push({ item: i, slug, showKey });
    }
    return out;
  }

  function otherWrittenSlugs(items, written, logged, slugOf, prints = new Set()) {
    const out = [];
    for (const e of otherWrittenEntries(items, written, logged, slugOf, prints)) {
      if (!out.includes(e.slug)) out.push(e.slug);
    }
    return out;
  }

  /**
   * 組成 `[別台寫入]` 決策紀錄，順便附上每則精確對應的 rundown 播出時間（`｜播出 HH:MM:SS、-、...`），
   * 規則與 `writeLogNote` 及剪輯程式 `news_cut/sources.py` 的 `WRITE_RE` 一致。
   * `entries` 可傳 `otherWrittenEntries` 的結果或項目陣列。
   */
  function otherWrittenLogLine(entries, slugOf, timeOf) {
    if (!entries?.length) return "";
    const list = entries.map((e) => (e && "item" in e && "slug" in e ? e : { item: e, slug: slugOf(e) }));
    const slugs = list.map((e) => e.slug);
    const times = timeOf
      ? list.map((e) => {
          const t = String(timeOf(e.item) ?? "").trim();
          return /^\d{1,2}:\d{2}:\d{2}$/.test(t) ? t : "-";
        })
      : [];
    const aired = times.some((t) => t !== "-") ? `｜播出 ${times.join("、")}` : "";
    return `[別台寫入] 已在文件、不是這台寫的：${slugs.length} 則（${slugs.join("、")}）${aired}`;
  }

  /**
   * 健康檢查判定協作頁卡住時，要不要自動清本機快取重開（v0.4.3）。
   * 12/09 白畫面：網頁載完、頁面腳本卻不回應＝主執行緒被 Yjs 套用舊快取卡住（平方級，可以卡好幾分鐘）。
   * 只在「載完了才卡」、開了 50 秒以上（第 1 次 20 秒的檢查不算，給慢的電腦一點時間）、
   * 這次 App 還沒自動清過時才清，避免清了還卡就一直重開。
   */
  function collabShouldResetCache(h, alreadyReset) {
    if (alreadyReset || !h || h.probe) return false;
    if (!h.finished || (h.started ?? 0) > 3) return false;
    return (h.openedSecs ?? 0) >= 50;
  }

  /**
   * 點視窗外面（背景）關掉設定頁／搜尋框：按下和放開都在背景上才算（12/09 使用者回報）。
   * 只看 click 的話，在設定頁裡按下、拖出去在背景放開（選字、拉捲軸、拖滑桿）也會被關掉：
   * 瀏覽器把 click 送給按下和放開兩處的共同祖先，也就是背景。
   */
  function backdropClickCloses(downOnBackdrop, upOnBackdrop) {
    return Boolean(downOnBackdrop && upOnBackdrop);
  }

  /**
   * 畫面上有沒有開著的對話框（快捷鍵要不要讓給它）。`displays`：每個 .modal-backdrop 算出來的 display。
   * 搜尋框、審查框關掉只是藏起來（display:none）、還留在頁面上；以前只看「有沒有這個元素」，
   * 開過一次搜尋，剪輯頁的空白鍵就再也不播放、變成整頁往下捲（12/10 使用者回報）。
   */
  function anyBackdropShown(displays) {
    return (displays ?? []).some((d) => d && d !== "none");
  }

  const DEFAULT_COLLAB_ROOM = "helper4-blank-room-20260724";

  /** 跟小幫手前端與 Rust 後端一致的房間名正規化。 */
  function normalizeCollabRoom(raw) {
    return String(raw ?? "")
      .trim()
      .replace(/\s+/g, "-")
      .replace(/[^\w\u4e00-\u9fa5-]/g, "")
      .replace(/-+$/, "");
  }

  /** 工具列顯示的房間短標籤（空白或預設房名顯示「預設」）。 */
  function collabRoomLabel(room) {
    const norm = normalizeCollabRoom(room);
    if (!norm || norm === DEFAULT_COLLAB_ROOM) return "預設";
    return norm;
  }

  /** 依今天日期建議下一個新房名（已同名就加 -2／遞增）。 */
  function suggestCollabRoom(currentRoom, now = new Date()) {
    const ymd =
      `${now.getFullYear()}${String(now.getMonth() + 1).padStart(2, "0")}${String(now.getDate()).padStart(2, "0")}`;
    const base = `helper4-${ymd}`;
    const cur = normalizeCollabRoom(currentRoom);
    if (cur === base) return `${base}-2`;
    const m = cur.match(new RegExp(`^${base}-(\\d+)$`));
    if (m) return `${base}-${Number(m[1]) + 1}`;
    return base;
  }

  /**
   * 協作視窗回報目前實際房間（守門員 2.0.0）時，要不要把 App 設定同步成該房間。
   * 空白或預設房名統一正規成空字串存進 config.inews.collab_room。
   */
  function syncObservedCollabRoom(configuredRoom, observedRoom) {
    const obs = normalizeCollabRoom(observedRoom);
    if (!obs) return null;
    const cfgNorm = normalizeCollabRoom(configuredRoom);
    const cfgEffective = cfgNorm || DEFAULT_COLLAB_ROOM;
    if (obs === cfgEffective) return null;
    return obs === DEFAULT_COLLAB_ROOM ? "" : obs;
  }

  return {
    DEFAULT_COLLAB_ROOM,
    normalizeCollabRoom,
    collabRoomLabel,
    suggestCollabRoom,
    syncObservedCollabRoom,
    anyBackdropShown,
    backdropClickCloses,
    inewsRefreshMode,
    shouldCompareInRound,
    cutRefreshNote,
    otherWrittenEntries,
    otherWrittenSlugs,
    otherWrittenLogLine,
    collabShouldResetCache,
    cutRuntimeStep,
    cutCheckSummary,
    cutRuntimeProgressText,
    collabHealthView,
    cutWatchView,
    CUT_FRAME,
    CUT_MIN_FRAMES,
    CUT_MAX_FRAMES,
    cutClockText,
    cutView,
    cutEditFor,
    cutEditForRecord,
    cutEditMoveTo,
    cutParseClock,
    cutWiden,
    CUT_PREVIEW_MAX_SECONDS,
    cutCanWiden,
    cutZoom,
    cutWheelZoom,
    cutProgressState,
    cutPan,
    cutJump,
    cutTimecode,
    cutSetEdge,
    cutSetHead,
    cutKey,
    cutFrameAt,
    cutPos,
    cutTicks,
    cutTimeOf,
    cutEdited,
    cutRequestOf,
    cutPreviewMap,
    cutSeekTime,
    cutFrameOfMedia,
    cutRequestState,
    cutDayKey,
    cutDefaultDay,
    cutShowHour,
    CUT_DELIVER_STALL_MS,
    cutDeliverState,
    cutDeliverAlerts,
    cutRightButtonText,
    cutLabel,
    cutRows,
    cutAiredAt,
    cutStats,
    statusBarView,
    writeParts,
    unknownReviewTargets,
    vanishedWrites,
    SYNC_CONFIRM_MARGIN_MS,
    noteWriteTimes,
    confirmSynced,
    holdDeleted,
    matchLabelOf,
    reopenForRewrite,
    stuckReasons,
    heldReasonLine,
    hhmmToMinutes,
    broadcastMinute,
    writeStartMinute,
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
    writeLogNote,
    roundLateNote,
    heldText,
    noteChange,
    COLLAB_NOT_READY,
    isCollabNotReady,
    keywordCsv,
    pendingShows,
    isRerunStyle,
    isTelStyle,
    slugLineMarker,
    activityPausesAuto,
    keepManualCards,
    tickManualLoad,
    findLoadedCard,
    holdLabel,
    findMisfires,
    inewsItemsFromSummary,
    diffInewsVersions,
    writtenKey,
    isPendingWrite,
    mergeInewsItems,
    autoWriteCandidates,
    formatDivider,
    parseSlotSpans,
    formatSlotSpans,
    parsePrograms,
    noteInewsRound,
    resumeShowForProgram,
    writeSessionSnapshot,
    restoreWriteSession,
    contentPrint,
    adoptWrittenPrints,
    composeInewsWrite,
    eveningItemFromDto,
    isEveningHit,
    isEveningStyle,
    isEveningExcluded,
    decideEveningMatch,
    eveningGroupSizes,
    splitIntoGroups,
    pickHeadline,
    groupKey,
    groupTagLine,
    eveningOutgoing,
    slashDate,
    mmddOf,
    buildEveningText,
    eveningGroups,
    buildEveningGroupHead,
    buildEveningGroupText,
    buildEveningSlugList,
    buildEveningExport,
    formatEveningCutSummary,
    mergeEveningEdits,
    kindOf,
    bucketOf,
    itemFromDto,
    sortByTime,
    rundownRows,
    defaultSelection,
    sortSearchHits,
    OUTPUT_BUCKETS,
    isOutputBucket,
    canOutputBucket,
    isAlreadyInDoc,
    isNoUpload,
    decideInclusion,
    summarizeMatches,
    selectKeywordTargets,
    splitKeywordRun,
    isRateLimitError,
    computeFunnel,
    rowTone,
    outgoingItems,
    buildOutputText,
  };
});
