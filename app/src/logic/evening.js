/**
 * Pure decision logic for 晚報 (evening bulletin) filtering, grouping, headlines, and export.
 */
(function (root, factory) {
  const deps = typeof module === "object" && module.exports ? require("./script.js") : (root.AppLogic || {});
  const api = factory(deps);
  if (typeof module === "object" && module.exports) module.exports = api;
  else root.AppLogic = Object.assign(root.AppLogic || {}, api);
})(typeof self !== "undefined" ? self : globalThis, function ({ isNoUpload, sortByTime, kindOf, foldStyle }) {
  /**
   * One evening card from a backend entry DTO, or null for 解析失敗.
   * 已濾除 is kept because evening inclusion is decided by the shared doc, not rundown style.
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
      // 用於同日重匯時分辨標題是否被人工修改（v0.3.36）。
      importedTitle: f.title ?? "",
      body: f.body ?? "",
      keywords: "",
      status: null, // null | "hit" | "no_online" | "unclaimed" | "not_found"
      matchedLine: null,
      included: false,
      keywordStatus: "idle",
      keywordError: "",
    };
  }

  function isEveningHit(status, item, noUploadLabel) {
    return status === "hit" && !isNoUpload({ slug_marker: item.marker }, noUploadLabel);
  }

  function isEveningStyle(style, blocked) {
    const s = foldStyle(style);
    return !(blocked ?? []).some((b) => foldStyle(b) === s);
  }

  /** Strip leading bracketed tags such as `(寰)` / `[二]` to match `core/src/clean.rs`. */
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

  /** 單字排除詞（例 `專`）只比 slug 去前綴後的開頭或組別；多字詞（例 `氣象`）比 slug 或組別任意位置。 */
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

  /** <=8 stay as one group; >=9 split evenly (<=10 per group), extras in later groups (13 -> 6/7). */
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

  function groupKey(group) {
    return group.map((i) => i.slug).join("|");
  }

  function groupTagLine(entry) {
    const manual = entry?.manual;
    const words = manual != null && manual.trim() !== "" ? tagWords(manual) : tagWords((entry?.auto ?? []).join(" "));
    return words.map((w) => `#${w}`).join("");
  }

  function eveningOutgoing(items) {
    return sortByTime((items ?? []).filter((i) => i.included));
  }

  function slashDate(isoDate) {
    return String(isoDate ?? "").replace(/-/g, "/");
  }

  function mmddOf(isoDate) {
    const m = /^\d{4}-(\d{2})-(\d{2})$/.exec(String(isoDate ?? ""));
    return m ? m[1] + m[2] : "";
  }

  function buildEveningText(items, opts = {}) {
    return eveningGroups(items).map((group) => buildEveningGroupText(group, opts)).join("\n\n");
  }

  function eveningGroups(items) {
    return splitIntoGroups(eveningOutgoing(items));
  }

  function findEveningGroupByKey(items, key) {
    return eveningGroups(items).find((g) => groupKey(g) === key) ?? null;
  }

  function buildEveningGroupTitle(group, { date, anchor, exclusivePrefix, latestPrefix } = {}) {
    const head = pickHeadline(group, { exclusivePrefix, latestPrefix });
    if (!head) return "";
    return `${head.title}  ${slashDate(date)}【${anchor ?? ""}晚報】`;
  }

  function buildEveningGroupBody(group, opts = {}) {
    if (!Array.isArray(group) || group.length === 0) return "";
    const lines = group.map((i) => i.title).join("\n");
    const tags = groupTagLine(opts.groupTags?.[groupKey(group)]);
    return tags ? `${lines}\n${tags}` : lines;
  }

  function buildEveningCopyText(group, part, opts = {}) {
    if (part === "title") return buildEveningGroupTitle(group, opts);
    if (part === "body") return buildEveningGroupBody(group, opts);
    return buildEveningGroupText(group, opts);
  }

  function buildEveningGroupHead(group, opts = {}) {
    const title = buildEveningGroupTitle(group, opts);
    if (!title) return "";
    return [title, "", ...group.map((i) => i.title)].join("\n");
  }

  function buildEveningGroupText(group, opts = {}) {
    const title = buildEveningGroupTitle(group, opts);
    if (!title) return "";
    const body = buildEveningGroupBody(group, opts);
    return body ? `${title}\n\n${body}` : title;
  }

  function buildEveningSlugList(items) {
    return splitIntoGroups(eveningOutgoing(items))
      .map((group) => group.map((i) => i.slug).join("\n"))
      .join("\n\n");
  }

  function resolveEveningTitle(itemTitle, docTitle) {
    const cur = String(itemTitle ?? "");
    return cur.trim() !== "" ? cur : String(docTitle ?? "").trim();
  }

  /** 晚報清單依 slug 去重：保留有標題的那筆，都有標題則留較晚出現者（避免草稿撞名）。 */
  function dedupeEveningItems(items) {
    const out = [];
    const indexBySlug = new Map();
    for (const item of items ?? []) {
      const key = foldStyle(item?.slug);
      if (!key) {
        out.push(item);
        continue;
      }
      if (!indexBySlug.has(key)) {
        indexBySlug.set(key, out.length);
        out.push(item);
        continue;
      }
      const prevIdx = indexBySlug.get(key);
      const prevHasTitle = String(out[prevIdx]?.title ?? "").trim() !== "";
      const curHasTitle = String(item?.title ?? "").trim() !== "";
      if (!prevHasTitle && curHasTitle) {
        out[prevIdx] = item;
      } else if (prevHasTitle === curHasTitle) {
        out[prevIdx] = item;
      }
    }
    return out;
  }

  function formatEveningCutSummary(res) {
    const dir = res?.output_dir ? `，輸出：${res.output_dir}` : "";
    if (res?.cancelled) {
      return `⏹ 已緊急停止晚報剪輯（未完成的暫存檔已清理，已完成的前幾支會保留）${dir}。`;
    }
    const groups = Array.isArray(res?.groups) ? res.groups : [];
    const parts = groups.map((g) => {
      const sec = Math.max(0, Math.round(Number(g?.seconds) || 0));
      const mm = String(Math.floor(sec / 60)).padStart(2, "0");
      const ss = String(sec % 60).padStart(2, "0");
      const thumb = g?.thumb ? "＋封面" : "";
      const unrendered = g?.rendered === false && (Array.isArray(g?.still_recording) && g.still_recording.length > 0);
      return unrendered
        ? `第 ${g.group} 支（還沒錄完，未輸出）`
        : `第 ${g.group} 支（${g.located}/${g.total} 則，${mm}:${ss}${thumb}）`;
    });
    const warn = String(res?.warning || "").trim();
    const still = Array.isArray(res?.still_recording) ? res.still_recording : [];
    if (warn || still.length > 0) {
      const note = warn || `ch04 錄影還沒錄完（${still.map((s) => s.slug).filter(Boolean).join("、")}），請稍後再剪`;
      return `⚠ 晚報剪輯未全數完成：${note}｜${parts.join("、")}${dir}`;
    }
    return `✅ 晚報剪輯完成：${parts.join("、")}${dir}`;
  }

  function buildEveningExport(items, opts) {
    const text = buildEveningText(items, opts);
    if (!text) return "";
    return `${text}\n\n----- slug -----\n${buildEveningSlugList(items)}\n`;
  }

  /**
   * 同日重匯保留使用者修改的標題、關鍵字與勾選；空標題或未修改者一律換成新匯入版本（避免舊版空標題蓋掉完整版）。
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

  const EVENING_STATUS_CLASSES = new Set(["hit", "no_online", "not_found", "pending"]);

  /** 晚報卡片狀態 badge class 白名單：防止受污染狀態字串注入 HTML 屬性。 */
  function eveningStatusClass(status) {
    if (["note_no_upload", "style_excluded", "special_excluded", "unclaimed"].includes(status)) return "no_online";
    return EVENING_STATUS_CLASSES.has(status) ? status : "pending";
  }

  return {
    eveningItemFromDto,
    eveningStatusClass,
    isEveningHit,
    isEveningStyle,
    stripLeadingSlugTags,
    isEveningExcluded,
    decideEveningMatch,
    eveningGroupSizes,
    splitIntoGroups,
    pickHeadline,
    tagWords,
    groupKey,
    groupTagLine,
    eveningOutgoing,
    slashDate,
    mmddOf,
    buildEveningText,
    eveningGroups,
    findEveningGroupByKey,
    buildEveningGroupTitle,
    buildEveningGroupBody,
    buildEveningCopyText,
    buildEveningGroupHead,
    buildEveningGroupText,
    buildEveningSlugList,
    buildEveningExport,
    formatEveningCutSummary,
    mergeEveningEdits,
    resolveEveningTitle,
    dedupeEveningItems,
  };
});
