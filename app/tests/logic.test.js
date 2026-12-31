const test = require("node:test");
const assert = require("node:assert");
const L = require("../src/logic.js");

// --- isAlreadyInDoc: the distinction spec §6's status alone cannot express ---

test("an entry present in the doc but unmarked is not the same as one that is absent", () => {
  const absent = { status: "to_cut", matched_line: null };
  const present = { status: "to_cut", matched_line: "合成焦點報導1200 SOT 11:32:45" };

  assert.equal(L.isAlreadyInDoc(absent), false);
  assert.equal(L.isAlreadyInDoc(present), true);
});

test("a marked entry is not reported as already-in-doc, it is reported as removed", () => {
  const marked = { status: "removed", matched_line: "00 合成焦點報導1200 SOT 11:32:45" };
  assert.equal(L.isAlreadyInDoc(marked), false);
});

test("a story a person added by hand (in_doc) is never written again", () => {
  // 2026/10/26 蔣萬安直進: not written automatically (unknown style), typed in by hand.
  const r = { status: "in_doc", matched_line: "蔣萬安直進 直進 16:00:00", cross_day: false };
  assert.equal(L.isAlreadyInDoc(r), true);
  assert.equal(L.decideInclusion(r, true), false);
  assert.deepEqual(L.summarizeMatches([r, { status: "to_cut", matched_line: null }]), {
    toCut: 1, keepRefresh: 0, removed: 0, alreadyIn: 1,
  });
  const item = { bucket: "passed", included: false, alreadyInDoc: true, matchStatus: "in_doc", keywords: "k", body: "b" };
  assert.equal(L.isPendingWrite(item, new Set()), false);
  assert.deepEqual(L.autoWriteCandidates([item], new Set(), "(勿上網)"), []);
});

// --- decideInclusion: regression tests for the "tick only ever cleared" bug ---

test("comparing again re-ticks an entry that has since been removed from the doc", () => {
  // It was in the doc on the first compare, so it got unticked...
  const first = { status: "to_cut", matched_line: "合成焦點報導1200 SOT 11:32:45" };
  assert.equal(L.decideInclusion(first, true), false);

  // ...a colleague deletes it, and comparing again must bring the tick back rather
  // than leaving the entry silently skipped.
  const second = { status: "to_cut", matched_line: null };
  assert.equal(L.decideInclusion(second, true), true);
});

test("entries handled in the doc are unticked so they are not written twice", () => {
  assert.equal(L.decideInclusion({ status: "removed", matched_line: "00 x" }, true), false);
  assert.equal(
    L.decideInclusion({ status: "to_cut", matched_line: "x" }, true),
    false,
    "already in the doc"
  );
});

test("an entry flagged for re-paste stays ticked", () => {
  assert.equal(L.decideInclusion({ status: "keep_refresh", matched_line: "抓新 x" }, true), true);
});

test("comparing never opts in a bucket that starts unticked", () => {
  // Unknown-style entries need a human call; a comparison result must not tick them.
  assert.equal(L.decideInclusion({ status: "to_cut", matched_line: null }, false), false);
  assert.equal(L.decideInclusion({ status: "keep_refresh", matched_line: "抓新" }, false), false);
});

// --- summarizeMatches ---

test("counts split already-in-doc out of the to-cut total", () => {
  const counts = L.summarizeMatches([
    { status: "to_cut", matched_line: null },
    { status: "to_cut", matched_line: null },
    { status: "to_cut", matched_line: "already here" },
    { status: "keep_refresh", matched_line: "抓新 x" },
    { status: "removed", matched_line: "00 x" },
  ]);

  assert.deepEqual(counts, { toCut: 2, keepRefresh: 1, removed: 1, alreadyIn: 1 });
});

// --- selectKeywordTargets: this is what protects the API quota ---

function entry(over) {
  return {
    bucket: "passed",
    included: true,
    body: "內文",
    keywords: "",
    matchStatus: "to_cut",
    alreadyInDoc: false,
    ...over,
  };
}

test("every card marked (TEL) skips keywords and writes without them; 勿上網 rules unchanged", () => {
  // 12/11：電連／電聯、SL／SLIVE＋掐 的稿 slug 前面有 (TEL)，以前只看樣式 TEL，照樣打 Gemini。
  const card = (style, telMarker, over = {}) =>
    entry({ kind: "Passed", dto: { Passed: { style, tel_marker: telMarker, slug: "合成電連1400" } }, ...over });
  const tel = [card("TEL", "(TEL)"), card("電連", "(TEL)"), card("電聯", "(TEL)"), card("SL", "(TEL)"), card("slive", "(TEL)"), card("ｔｅｌ", "")];
  for (const c of tel) assert.equal(L.isTelStyle(c), true, `${c.dto.Passed.style} ${c.dto.Passed.tel_marker}`);
  assert.equal(L.selectKeywordTargets(tel).length, 0, "電連類一則都不打 API");
  // 沒加 (TEL) 的 SL（沒有「掐」）、SOT 照常產生關鍵字。
  const normal = [card("SL", ""), card("SOT", "")];
  assert.equal(L.selectKeywordTargets(normal).length, 2);
  // 寫入：電連類不用等關鍵字；一般稿沒關鍵字要等。
  const ready = (items) => L.autoWriteCandidates(items, new Set(), NO_UPLOAD).length;
  assert.equal(ready(tel.map((c) => ({ ...c, matchStatus: "to_cut" }))), tel.length);
  assert.equal(ready(normal), 0);
  // 勿上網照舊：不產生關鍵字、不用等關鍵字。
  const noUpload = card("SOT", "", { slug_marker: NO_UPLOAD });
  assert.equal(L.isTelStyle(noUpload), false, "勿上網不是電連");
  assert.equal(L.selectKeywordTargets([noUpload], NO_UPLOAD).length, 0);
  assert.equal(ready([noUpload]), 1);
  // 標籤沒設定時勿上網不算（原本的規則），照常產生關鍵字。
  assert.equal(L.selectKeywordTargets([noUpload], "").length, 1);
});

test("entries already in the doc never reach the API", () => {
  const items = [entry({ alreadyInDoc: true }), entry({ matchStatus: "removed" }), entry()];
  assert.equal(L.selectKeywordTargets(items).length, 1);
});

test("entries that already have keywords are not regenerated", () => {
  // Re-running after a rate limit must only retry the ones that failed.
  const items = [entry({ keywords: "#合成關鍵字一 #合成關鍵字二" }), entry()];
  assert.equal(L.selectKeywordTargets(items).length, 1);
});

test("unticked entries and empty bodies are skipped", () => {
  const items = [entry({ included: false }), entry({ body: "   " }), entry()];
  assert.equal(L.selectKeywordTargets(items).length, 1);
});

test("failed entries are keyword targets only once ticked", () => {
  const items = [entry({ bucket: "failed", included: false }), entry({ bucket: "manual" })];
  assert.equal(L.selectKeywordTargets(items).length, 1);
  items[0].included = true;
  assert.equal(L.selectKeywordTargets(items).length, 2);
});

// --- 勿上網: kept out of batch keyword runs, but still written back ---

const NO_UPLOAD = "(勿上網)";

test("a 勿上網 entry is not sent to the API in a batch run", () => {
  const items = [entry({ slug_marker: NO_UPLOAD }), entry()];
  assert.equal(L.selectKeywordTargets(items, NO_UPLOAD).length, 1);
});

test("a 勿上網 entry is still written back to the doc", () => {
  // Skipping the API must not turn into skipping the entry: it goes out as usual,
  // just with an empty keyword line.
  const item = {
    ...entry({ slug_marker: NO_UPLOAD }),
    slug: "合成焦點報導1800", title: "合成標題", style: "SOT", time: "07:49:58", group: "政",
  };
  assert.equal(L.buildOutputText([item]).split("\n")[0], "(勿上網)合成焦點報導1800 SOT 07:49:58 政");
});

test("電連類的 (TEL) 放在 slug 行最前面，(X)、(勿上網) 照舊接在後面", () => {
  assert.equal(L.slugLineMarker({ tel_marker: "(TEL)", slug_marker: "" }, false), "(TEL)");
  assert.equal(L.slugLineMarker({ tel_marker: "(TEL)", slug_marker: NO_UPLOAD }, true), `(TEL)(X)${NO_UPLOAD}`);
  assert.equal(L.slugLineMarker({ tel_marker: "", slug_marker: NO_UPLOAD }, true), `(X)${NO_UPLOAD}`);
  assert.equal(L.slugLineMarker({}, false), "");
  // 帳面樣式不改：SL 還是 SL，只多了開頭的 (TEL)
  const item = {
    ...entry({ slug_marker: L.slugLineMarker({ tel_marker: "(TEL)", slug_marker: "" }, false) }),
    slug: "合成電連報導1400", title: "合成標題", style: "SL", time: "14:02:56", group: "社",
  };
  assert.equal(L.buildOutputText([item]).split("\n")[0], "(TEL)合成電連報導1400 SL 14:02:56 社");
  // (勿上網) 的判斷看 slug_marker 本身，不受 (TEL) 影響
  assert.equal(L.isNoUpload(entry({ slug_marker: NO_UPLOAD, tel_marker: "(TEL)" }), NO_UPLOAD), true);
});

test("剪輯頁的操作不算操作中，文稿頁、晚報頁照舊算", () => {
  assert.equal(L.activityPausesAuto("cut"), false);
  assert.equal(L.activityPausesAuto("script"), true);
  assert.equal(L.activityPausesAuto("evening"), true);
});

test("other markers are unaffected", () => {
  const items = [entry({ slug_marker: "(可上網)" }), entry({ slug_marker: "(版權問題)" })];
  assert.equal(L.selectKeywordTargets(items, NO_UPLOAD).length, 2);
});

test("a renamed label still matches, because both sides come from the same config", () => {
  const items = [entry({ slug_marker: "★禁上網★" })];
  assert.equal(L.selectKeywordTargets(items, "★禁上網★").length, 0);
});

test("a blank label matches nothing rather than everything", () => {
  // Entries with no marker at all have slug_marker "", so a blank label comparing
  // equal would silently empty every keyword run.
  const items = [entry(), entry({ slug_marker: "" })];
  assert.equal(L.selectKeywordTargets(items, "").length, 2);
  assert.equal(L.selectKeywordTargets(items, undefined).length, 2);
});

test("isNoUpload ignores surrounding whitespace on both sides", () => {
  assert.equal(L.isNoUpload({ slug_marker: " (勿上網) " }, NO_UPLOAD), true);
  assert.equal(L.isNoUpload({}, NO_UPLOAD), false);
});

// --- 已濾除 rescue: a blocked style is a default, not a verdict ---

test("a filtered entry is not output or sent to the API while it stays unticked", () => {
  const items = [entry({ bucket: "filtered", included: false })];
  assert.equal(L.selectKeywordTargets(items).length, 0);
  assert.equal(L.buildOutputText(items.map((i) => ({ ...i, slug: "s", title: "t" }))), "");
});

test("ticking a filtered entry lets it be written out and get keywords", () => {
  const items = [entry({ bucket: "filtered", included: true })];
  assert.equal(L.selectKeywordTargets(items).length, 1);
  const out = L.buildOutputText([
    { bucket: "filtered", included: true, slug: "後送2天嬰11", style: "BS", time: "11:00:00", group: "生", title: "標題", body: "內文", keywords: "#合成關鍵字" },
  ]);
  assert.ok(out.includes("後送2天嬰11"), out);
  assert.ok(out.includes("內文"), out);
});

test("the keyword line gets a comma-separated copy below it", () => {
  // v0.3.34：# 那行給手動剪輯上傳的人，逗號那行給公司另一套上傳系統。
  const base = {
    bucket: "passed", included: true, slug: "合成街頭恐嚇16", style: "SL", time: "15:23:23", group: "",
    title: "最新》合成街頭男子驚嚇路人！ 警查扣玩具槍.氣瓶", body: "合成街道現場…",
    keywords: "#合成區 #合成街 #玩具槍 #恐嚇案",
  };
  assert.equal(
    L.buildOutputText([{ ...base, keywords_csv: true }]),
    "合成街頭恐嚇16 SL 15:23:23\n最新》合成街頭男子驚嚇路人！ 警查扣玩具槍.氣瓶\n\n合成街道現場…\n#合成區 #合成街 #玩具槍 #恐嚇案\n\n合成區,合成街,玩具槍,恐嚇案"
  );
  // 設定關掉、或沒有關鍵字（勿上網、TEL）就不加。
  assert.ok(!L.buildOutputText([base]).includes("合成區,"));
  assert.equal(L.buildOutputText([{ ...base, keywords: "", keywords_csv: true }]).split("\n").pop(), "");
  assert.equal(L.keywordCsv("#a　#b,#c ＃d"), "a,b,c,d");
});

test("the funnel ignores filtered entries until one is rescued", () => {
  const base = [entry({ bucket: "passed", included: true }), entry({ bucket: "filtered", included: false })];
  assert.deepEqual(L.computeFunnel(base), { pending: 1, skipped: 0, outgoing: 1 });

  // Once ticked it has to appear in 寫入, or the funnel under-reports what goes in.
  const rescued = [entry({ bucket: "passed", included: true }), entry({ bucket: "filtered", included: true })];
  assert.deepEqual(L.computeFunnel(rescued), { pending: 2, skipped: 0, outgoing: 2 });
});

test("a rescued filtered entry is part of what 複製／存檔／寫入 send", () => {
  // The write-back handler used to re-spell this rule as passed/manual/unknown, so a
  // ticked 已濾除 story was written by buildOutputText but counted as nothing by the
  // button in front of it: 寫入 stayed disabled and reported 沒有勾選任何要輸出的稿件.
  const items = [
    entry({ bucket: "passed", included: true }),
    entry({ bucket: "filtered", included: true }),
    entry({ bucket: "filtered", included: false }),
    entry({ bucket: "unknown", included: true }),
    entry({ bucket: "manual", included: true }),
    entry({ bucket: "failed", included: true }),
    entry({ bucket: "failed", included: false }),
  ];
  const out = L.outgoingItems(items);
  assert.equal(out.length, 5);
  assert.deepEqual(out.map((i) => i.bucket), ["passed", "filtered", "unknown", "manual", "failed"]);
});

test("outgoingItems agrees with what buildOutputText actually writes", () => {
  const items = [
    entry({ bucket: "filtered", included: true, slug: "後送2天嬰11", style: "BS", time: "11:00:00", title: "標題", body: "內文" }),
    entry({ bucket: "passed", included: false, slug: "略過", style: "SOT", time: "12:00:00", title: "t", body: "b" }),
  ];
  const written = L.buildOutputText(items).split(/\n\n(?=\S+ \S+ \d\d:\d\d:\d\d)/).filter((s) => s.trim() !== "");
  assert.equal(written.length, L.outgoingItems(items).length);
});

test("a ticked 解析失敗 entry is written out; an unticked one is not", () => {
  // 解析失敗 now also holds rows that used to be dropped silently (a real SL story
  // went missing that way), so it has to be rescuable like 已濾除.
  const items = [
    { bucket: "failed", included: true, slug: "合成連宜蘭21SL", style: "", time: "21:31:57", group: "", title: "t", body: "b", keywords: "" },
    { bucket: "failed", included: false, slug: "CM1", title: "", body: "", keywords: "" },
  ];
  assert.equal(L.buildOutputText(items), "合成連宜蘭21SL 21:31:57\nt\n\nb\n");
});

test("a 解析失敗 entry from the backend starts unticked but carries its fields", () => {
  const dto = {
    kind: "ParseFailed",
    file_name: "x.txt", slug: "合成片頭", style: "", time: "15:10:00", group: "",
    title: "合成標題", slug_marker: "", body: "內文", raw_title: "", raw_body: "",
    warnings: ["樣式空白，slug 與編輯備註也判斷不出樣式，判定為節目結構"],
  };
  const item = L.itemFromDto(dto, 0);
  assert.equal(item.bucket, "failed");
  assert.equal(item.included, false);
  assert.equal(item.title, "合成標題");
  assert.equal(item.body, "內文");
});

// --- splitKeywordRun: keeps a half-hour batch from hitting the per-minute cap ---

test("a run is capped at the limit and reports what is left", () => {
  const targets = Array.from({ length: 23 }, () => entry());
  const { batch, remaining } = L.splitKeywordRun(targets, 15);
  assert.equal(batch.length, 15);
  assert.equal(remaining, 8);
});

test("a batch under the limit is sent whole with nothing left over", () => {
  const { batch, remaining } = L.splitKeywordRun([entry(), entry()], 15);
  assert.equal(batch.length, 2);
  assert.equal(remaining, 0);
});

test("a limit of zero means no cap, for anyone on a paid key", () => {
  const targets = Array.from({ length: 40 }, () => entry());
  const { batch, remaining } = L.splitKeywordRun(targets, 0);
  assert.equal(batch.length, 40);
  assert.equal(remaining, 0);
});

test("re-running picks up exactly the leftovers", () => {
  // The second press must cover the remainder and nothing else: selectKeywordTargets
  // drops whatever already has keywords, so the two steps compose.
  const targets = Array.from({ length: 23 }, () => entry());
  const first = L.splitKeywordRun(targets, 15);
  first.batch.forEach((i) => { i.keywords = "#合成關鍵字"; });
  const second = L.splitKeywordRun(L.selectKeywordTargets(targets), 15);
  assert.equal(second.batch.length, 8);
  assert.equal(second.remaining, 0);
});

test("an empty or missing target list is safe", () => {
  assert.deepEqual(L.splitKeywordRun([], 15), { batch: [], remaining: 0 });
  assert.deepEqual(L.splitKeywordRun(undefined, 15), { batch: [], remaining: 0 });
});

// --- isRateLimitError ---

test("recognises the quota failure from either the status code or the message", () => {
  assert.equal(L.isRateLimitError("Gemini API 錯誤（429）：RESOURCE_EXHAUSTED"), true);
  assert.equal(L.isRateLimitError("已達 Gemini 每分鐘請求上限（429）。"), true);
});

test("does not mistake other failures for a quota failure", () => {
  assert.equal(L.isRateLimitError("Gemini API 錯誤（404）：model not found"), false);
  assert.equal(L.isRateLimitError("連線失敗：timeout"), false);
  assert.equal(L.isRateLimitError(undefined), false);
});

// --- computeFunnel ---

test("the funnel counts only output-eligible buckets", () => {
  const items = [
    entry(),
    entry({ included: false }),
    // Filtered and failed count only once rescued.
    entry({ bucket: "filtered", included: false }),
    entry({ bucket: "failed", included: false }),
  ];
  assert.deepEqual(L.computeFunnel(items), { pending: 2, skipped: 1, outgoing: 1 });
});

// --- buildOutputText: spec §5 ---

test("each entry renders header, title, blank line, body, keywords, with a blank line between entries", () => {
  const items = [
    {
      bucket: "passed",
      included: true,
      slug: "合成焦點報導1800",
      style: "SOT",
      time: "07:49:58",
      group: "政",
      title: "合成標題範例",
      body: "這是合成的內文範例",
      keywords: "#合成關鍵字一 #合成關鍵字二",
    },
    {
      bucket: "passed",
      included: true,
      slug: "合成車輛報導1800",
      style: "SOT",
      time: "10:57:44",
      group: "",
      title: "合成標題範例二",
      body: "這是合成的內文範例二",
      keywords: "#合成關鍵字三 #合成關鍵字四",
    },
  ];

  assert.equal(
    L.buildOutputText(items),
    "合成焦點報導1800 SOT 07:49:58 政\n合成標題範例\n\n這是合成的內文範例\n#合成關鍵字一 #合成關鍵字二\n\n" +
      "合成車輛報導1800 SOT 10:57:44\n合成標題範例二\n\n這是合成的內文範例二\n#合成關鍵字三 #合成關鍵字四"
  );
});

test("a blank group leaves no trailing space in the header line", () => {
  const out = L.buildOutputText([
    { bucket: "passed", included: true, slug: "s", style: "SOT", time: "01:00:00", group: "  ", title: "t", body: "b", keywords: "k" },
  ]);
  assert.equal(out.split("\n")[0], "s SOT 01:00:00");
});

test("unticked entries are left out of the output entirely", () => {
  const out = L.buildOutputText([
    { bucket: "passed", included: false, slug: "s", style: "SOT", time: "01:00:00", group: "", title: "t", body: "b", keywords: "k" },
  ]);
  assert.equal(out, "");
});

// --- sortByTime: running order drives which tape gets cut when ---

test("entries are ordered by 累積時間 with the earliest first", () => {
  const items = [
    { time: "10:57:44", slug: "c" },
    { time: "06:48:32", slug: "a" },
    { time: "19:02:27", slug: "d" },
    { time: "07:01:27", slug: "b" },
  ];
  assert.deepEqual(L.sortByTime(items).map((i) => i.slug), ["a", "b", "c", "d"]);
});

test("single-digit hours still sort before later ones", () => {
  const items = [{ time: "12:00:00", slug: "noon" }, { time: "9:30:00", slug: "morning" }];
  assert.deepEqual(L.sortByTime(items).map((i) => i.slug), ["morning", "noon"]);
});

test("entries without a usable time sort last, never first", () => {
  // A missing field must not quietly promote an entry to the top of a running order.
  const items = [
    { time: "", slug: "blank" },
    { time: "08:00:00", slug: "real" },
    { time: "not a time", slug: "junk" },
  ];
  assert.deepEqual(L.sortByTime(items).map((i) => i.slug), ["real", "blank", "junk"]);
});

test("equal times keep their original order", () => {
  const items = [
    { time: "08:00:00", slug: "first" },
    { time: "08:00:00", slug: "second" },
  ];
  assert.deepEqual(L.sortByTime(items).map((i) => i.slug), ["first", "second"]);
});

test("sorting does not mutate the array it was given", () => {
  const items = [{ time: "10:00:00", slug: "b" }, { time: "09:00:00", slug: "a" }];
  L.sortByTime(items);
  assert.deepEqual(items.map((i) => i.slug), ["b", "a"]);
});

// --- slug_marker: composed at output only, never fused into the slug ---

test("the 編輯備註 marker is prefixed onto the slug line in the output", () => {
  const out = L.buildOutputText([
    {
      bucket: "passed", included: true,
      slug: "合成焦點報導1800", slug_marker: "(勿上網)",
      style: "SOT", time: "07:49:58", group: "政",
      title: "合成標題範例", body: "內文", keywords: "#關鍵字",
    },
  ]);
  assert.equal(out.split("\n")[0], "(勿上網)合成焦點報導1800 SOT 07:49:58 政");
});

test("an entry with no marker renders exactly as before", () => {
  const out = L.buildOutputText([
    {
      bucket: "passed", included: true,
      slug: "合成焦點報導1800", slug_marker: "",
      style: "SOT", time: "07:49:58", group: "政",
      title: "t", body: "b", keywords: "k",
    },
  ]);
  assert.equal(out.split("\n")[0], "合成焦點報導1800 SOT 07:49:58 政");
});

test("a missing slug_marker field does not print 'undefined'", () => {
  // Older cached entries, or any bucket that never carried the field.
  const out = L.buildOutputText([
    { bucket: "passed", included: true, slug: "s", style: "SOT", time: "01:00:00", group: "", title: "t", body: "b", keywords: "k" },
  ]);
  assert.equal(out.split("\n")[0], "s SOT 01:00:00");
});

test("the marker never becomes part of the slug used for doc matching", () => {
  // Compare sends `slug` to the shared doc; if the marker were fused in, every
  // comparison would miss and the tool would re-write entries already in the doc.
  const item = { slug: "合成焦點報導1800", slug_marker: "(勿上網)" };
  assert.equal(item.slug, "合成焦點報導1800");
});

// --- rundownRows: running order regardless of ticks, a divider row whenever the show changes ---

test("rundownRows keeps running order whatever is ticked and puts a divider before each show", () => {
  const items = [
    { slug: "c18", time: "17:46:00", included: true, inews: { show: "1800" } },
    { slug: "a17", time: "16:58:00", included: false, inews: { show: "1700" } },
    { slug: "b18", time: "17:44:00", included: false, inews: { show: "1800" } },
    { slug: "x", time: "", included: true, inews: { show: "1800" } },
  ];
  const show = (rows) => rows.map((r) => r.divider ? `==${r.divider}` : r.item.slug);
  const asc = show(L.rundownRows(items, { key: "time", dir: "asc" }));
  // 1700 的稿沒勾也排在前面：畫面順序跟寫進文件的順序一樣，分隔列才不會誤導。
  assert.deepEqual(asc, ["==1700", "a17", "==1800", "b18", "c18", "x"]);
  // v0.3.51 預設倒序：後播的在上面，節次分隔列跟著倒過來；沒有時間的還是排最後。
  assert.deepEqual(show(L.rundownRows(items)), ["==1800", "c18", "b18", "==1700", "a17", "==1800", "x"]);
  // Display only: the input's own order is untouched.
  assert.deepEqual(items.map((i) => i.slug), ["c18", "a17", "b18", "x"]);
  // 資料夾匯入的稿沒有節次：不插分隔列。
  assert.deepEqual(L.rundownRows([{ slug: "f", time: "09:00:00" }]).map((r) => r.item.slug), ["f"]);
});

test("rundownRows sorts by a clicked column like a spreadsheet, without show dividers", () => {
  const items = [
    { slug: "乙", time: "17:46:00", style: "SOT", inews: { show: "1800" } },
    { slug: "甲", time: "17:44:00", style: "SL", inews: { show: "1800" } },
    { slug: "丙", time: "16:58:00", style: "SOT", inews: { show: "1700" } },
  ];
  const rows = L.rundownRows(items, { key: "style", dir: "asc" });
  assert.ok(rows.every((r) => r.item), "no dividers when not sorted by time");
  // 樣式一樣的照播出時間（先播的在前）。
  assert.deepEqual(rows.map((r) => r.item.slug), ["甲", "丙", "乙"]);
  assert.deepEqual(L.rundownRows(items, { key: "style", dir: "desc" }).map((r) => r.item.slug), ["丙", "乙", "甲"]);
});

test("search hits sort newest first by default, and a story after midnight counts as the end of the day", () => {
  const hits = [
    { slug: "a", show: "0900", air_time: "09:10:00" },
    { slug: "b", show: "0000", air_time: "00:20:00" },
    { slug: "c", show: "2200", air_time: "22:05:00" },
    { slug: "d", show: "0900", air_time: "" },
  ];
  assert.deepEqual(L.sortSearchHits(hits, undefined, "02:00").map((h) => h.slug), ["b", "c", "a", "d"]);
  assert.deepEqual(L.sortSearchHits(hits, { key: "time", dir: "asc" }, "02:00").map((h) => h.slug), ["a", "c", "b", "d"]);
  assert.deepEqual(L.sortSearchHits(hits, { key: "slug", dir: "desc" }).map((h) => h.slug), ["d", "c", "b", "a"]);
});

// --- itemFromDto: the layer v0.1.9's tests skipped over ---
// The (勿上網) rules below were all unit-tested and all correct; what broke was the
// step before them, which never copied slug_marker onto the item. These tests start
// from a backend DTO rather than a hand-built item, so that gap cannot reopen.

/** The shape core/src/model.rs serialises for a passed entry. */
function passedDto(fields = {}) {
  return {
    kind: "Passed",
    Passed: {
      slug: "合成焦點報導1200",
      slug_marker: "",
      style: "SOT",
      time: "11:32:45",
      group: "生",
      title: "合成標題",
      body: "合成內文",
      ...fields,
    },
  };
}

test("a (勿上網) marker on the backend DTO survives the mapping onto a UI item", () => {
  const item = L.itemFromDto(passedDto({ slug_marker: "(勿上網)" }), 0);
  assert.equal(item.slug_marker, "(勿上網)");
  assert.equal(item.bucket, "passed");
  assert.equal(item.title, "合成標題");
  assert.equal(item.time, "11:32:45");
});

test("an entry mapped from a (勿上網) DTO is kept out of the batch keyword run", () => {
  const items = [
    L.itemFromDto(passedDto({ slug_marker: "(勿上網)" }), 0),
    L.itemFromDto(passedDto({ slug: "合成生活消息0830" }), 1),
  ];
  const targets = L.selectKeywordTargets(items, "(勿上網)");
  assert.equal(targets.length, 1);
  assert.equal(targets[0].dto.Passed.slug, "合成生活消息0830");
});

test("a (勿上網) entry is still reported as such, so the card can badge it", () => {
  const item = L.itemFromDto(passedDto({ slug_marker: "(勿上網)" }), 0);
  assert.equal(L.isNoUpload(item, "(勿上網)"), true);
  // ...and it is still an ordinary ticked entry: the single-entry keyword button
  // stays available, this only opts it out of the batch.
  assert.equal(item.included, true);
});

test("the marker reaches the output line but never the slug itself", () => {
  const items = [L.itemFromDto(passedDto({ slug_marker: "(勿上網)" }), 0)];
  items[0].slug = items[0].dto.Passed.slug;
  items[0].style = "SOT";
  items[0].time = "11:32:45";
  items[0].group = "生";
  const out = L.buildOutputText(items);
  assert.match(out, /^\(勿上網\)合成焦點報導1200 SOT 11:32:45 生$/m);
  assert.equal(items[0].slug, "合成焦點報導1200");
});

test("other markers are mapped through untouched and stay in the batch", () => {
  for (const marker of ["(可上網)", "(版權問題)", ""]) {
    const item = L.itemFromDto(passedDto({ slug_marker: marker }), 0);
    assert.equal(item.slug_marker, marker);
    assert.equal(L.selectKeywordTargets([item], "(勿上網)").length, 1, `marker was ${marker}`);
  }
});

test("a DTO with no slug_marker at all maps to an empty string, not undefined", () => {
  const dto = { kind: "UnknownStyle", UnknownStyle: { slug: "合成未知樣式0700", title: "", body: "" } };
  const item = L.itemFromDto(dto, 3);
  assert.equal(item.slug_marker, "");
  assert.equal(item.bucket, "unknown");
  // Not part of the normal flow, so it starts unticked.
  assert.equal(item.included, false);
  assert.equal(item.id, "entry-3");
});

// --- 晚報 (evening bulletin) list ---

const ev = (n, over = {}) => ({
  id: `ev-${n}`,
  slug: `合成稿${n}1200`,
  time: `18:${String(n).padStart(2, "0")}:00`,
  title: `合成標題${n}`,
  keywords: "",
  included: true,
  ...over,
});

test("evening groups: up to 8 stay together, from 9 split evenly with extras last", () => {
  assert.deepEqual(L.eveningGroupSizes(0), []);
  assert.deepEqual(L.eveningGroupSizes(4), [4]);
  assert.deepEqual(L.eveningGroupSizes(8), [8]);
  assert.deepEqual(L.eveningGroupSizes(9), [4, 5]);
  assert.deepEqual(L.eveningGroupSizes(10), [5, 5]);
  assert.deepEqual(L.eveningGroupSizes(13), [6, 7]);
  assert.deepEqual(L.eveningGroupSizes(20), [10, 10]);
  assert.deepEqual(L.eveningGroupSizes(21), [7, 7, 7]);
  assert.deepEqual(L.eveningGroupSizes(25), [8, 8, 9]);
  for (let n = 1; n <= 60; n++) {
    const sizes = L.eveningGroupSizes(n);
    assert.equal(sizes.reduce((a, b) => a + b, 0), n);
    assert.ok(Math.max(...sizes) <= 10 || n <= 8);
  }
});

test("headline prefers 獨家, then 最新, then the first story", () => {
  const a = ev(1), b = ev(2, { title: "最新》合成快訊" }), c = ev(3, { title: "獨家》合成獨家" });
  assert.equal(L.pickHeadline([a, b, c]), c);
  assert.equal(L.pickHeadline([a, b]), b);
  assert.equal(L.pickHeadline([a]), a);
});

test("group hashtag line: generated keywords, unless something was typed by hand", () => {
  assert.equal(L.groupTagLine({ auto: ["#烏龜翻", "#牛肉麵", "#西勢水庫", "#闖泳池"], manual: null }), "#烏龜翻#牛肉麵#西勢水庫#闖泳池");
  assert.equal(L.groupTagLine({ auto: ["#甲"], manual: "#自訂 乙" }), "#自訂#乙");
  // Clearing the hand-typed line falls back to the generated one.
  assert.equal(L.groupTagLine({ auto: ["#甲"], manual: "  " }), "#甲");
  assert.equal(L.groupTagLine(undefined), "");
});

test("evening text: header, blank, titles, group hashtags; only ticked stories in running order", () => {
  const items = [
    ev(2, { title: "獨家》合成牛肉麵", keywords: "#與清單無關" }),
    ev(1, { title: "合成烏龜翻落跑" }),
    ev(3, { included: false }),
  ];
  const key = L.groupKey(L.eveningGroups(items)[0]);
  const groupTags = { [key]: { auto: ["#烏龜翻", "#牛肉麵", "#甲", "#乙"], manual: null } };
  const text = L.buildEveningText(items, { date: "2026-10-17", anchor: "合成主播甲", groupTags });
  assert.equal(
    text,
    "獨家》合成牛肉麵  2026/10/17【合成主播甲晚報】\n\n合成烏龜翻落跑\n獨家》合成牛肉麵\n#烏龜翻#牛肉麵#甲#乙"
  );
  // Per-card keywords never leak into the list, and no tags yet means no tag line.
  assert.ok(!L.buildEveningText(items, { date: "2026-10-17", anchor: "合成主播甲" }).includes("#"));
});

test("evening text: each group gets its own header and its own hashtag line", () => {
  const items = Array.from({ length: 10 }, (_, k) => ev(k + 1));
  const [g1, g2] = L.eveningGroups(items);
  const groupTags = {
    [L.groupKey(g1)]: { auto: ["#一組"], manual: null },
    [L.groupKey(g2)]: { auto: ["#二組"], manual: null },
  };
  const text = L.buildEveningText(items, { date: "2026-10-17", anchor: "合成主播乙", groupTags });
  assert.equal((text.match(/【合成主播乙晚報】/g) || []).length, 2);
  assert.ok(text.includes("合成標題5\n#一組\n\n合成標題6  2026/10/17"));
  assert.ok(text.endsWith("合成標題10\n#二組"));
});

test("a group's key follows its stories, not its position", () => {
  const items = Array.from({ length: 10 }, (_, k) => ev(k + 1));
  const before = L.groupKey(L.eveningGroups(items)[0]);
  items[9].included = false; // 9 left -> 4/5, first group changes
  assert.notEqual(L.groupKey(L.eveningGroups(items)[0]), before);
});

test("evening export puts the slugs at the bottom; copy text has none", () => {
  const items = [ev(1), ev(2)];
  const opts = { date: "2026-10-17", anchor: "合成主播甲" };
  assert.ok(!L.buildEveningText(items, opts).includes("合成稿11200"));
  const out = L.buildEveningExport(items, opts);
  assert.ok(out.endsWith("----- slug -----\n合成稿11200\n合成稿21200\n"));
  assert.equal(L.buildEveningExport([], opts), "");
});

test("evening hit needs a doc hit and no 勿上網 note of its own", () => {
  assert.equal(L.isEveningHit("hit", { marker: "" }, "(勿上網)"), true);
  assert.equal(L.isEveningHit("hit", { marker: "(勿上網)" }, "(勿上網)"), false);
  assert.equal(L.isEveningHit("not_found", { marker: "" }, "(勿上網)"), false);
  assert.equal(L.isEveningHit("no_online", { marker: "" }, "(勿上網)"), false);
  assert.equal(L.isEveningStyle("SL", ["SL"]), false);
  assert.equal(L.isEveningStyle("ＳＬ", ["SL"]), false);
  assert.equal(L.isEveningStyle(" sl ", ["SL"]), false);
  for (const style of ["SOT", "短sot", "LIVE", "SLIVE", ""]) {
    assert.equal(L.isEveningStyle(style, ["SL"]), true, style);
  }
  assert.equal(L.isEveningExcluded({ slug: "專颱風動態1800", group: "生" }, ["專"]), true, "slug starting with 專");
  assert.equal(L.isEveningExcluded({ slug: "颱風動態1800", group: "專" }, ["專"]), true, "group 專");
  assert.equal(L.isEveningExcluded({ slug: "颱風動態1800", group: "專題組" }, ["專"]), true, "group containing 專");
  assert.equal(L.isEveningExcluded({ slug: "醫療專家1800", group: "生" }, ["專"]), false, "專 mid-slug is an ordinary story");
  assert.equal(L.isEveningExcluded({ slug: "專颱風動態1800", group: "" }, []), false, "an empty list turns the check off");
});

test("evening excludes weather anywhere in slug/group while keeping 專 prefix-only", () => {
  const terms = ["專", "氣象"];
  // 氣象（多字詞）：出現在開頭、中間或組別都排除
  for (const item of [
    { slug: "氣象主播-合成主播-3分", style: "LIVE", group: "" },
    { slug: "合成主播氣象1700", style: "SOT", group: "" },
    { slug: "合成氣象播報2100", style: "SOT", group: "" },
    { slug: "合成冷氣團動態1800", style: "SOT", group: "氣象" },
  ]) {
    assert.equal(L.isEveningExcluded(item, terms), true, JSON.stringify(item));
  }
  // 專（單字詞）：只比對 slug 開頭（可略過開頭括號標記）或組別，不誤殺專家／專訪
  for (const item of [
    { slug: "專合成專題1800", group: "生" },
    { slug: "(寰)專合成專題1800", group: "生" },
    { slug: "（寰）【二】專合成專題1800", group: "" },
    { slug: "合成專題報導1800", group: "專" },
  ]) {
    assert.equal(L.isEveningExcluded(item, terms), true, JSON.stringify(item));
  }
  for (const item of [
    { slug: "醫療專家1800", group: "生" },
    { slug: "記者專訪1800", group: "政" },
    { slug: "合成一般新聞1800", group: "生" },
  ]) {
    assert.equal(L.isEveningExcluded(item, terms), false, JSON.stringify(item));
  }
});

test("evening blocks non-SOT studio styles and decideEveningMatch unchecks them like SL and 專", () => {
  const blockedStyles = ["SL", "BS", "改BS", "SOBS", "SO", "DRY", "乾", "乾稿", "PRO", "PROMO", "片頭"];
  const excludedTerms = ["專", "氣象"];
  const opts = { noUploadLabel: "(勿上網)", blockedStyles, excludedTerms };

  for (const style of ["SL", "BS", "ｂｓ", "改BS", " 改bs ", "SOBS", "SO", "DRY", "乾", "乾稿", "PRO", "PROMO", "片頭"]) {
    assert.equal(L.isEveningStyle(style, blockedStyles), false, style);
    assert.deepEqual(
      L.decideEveningMatch("hit", { slug: "合成流星報導", style, group: "", marker: "" }, opts),
      { status: "style_excluded", included: false },
      style
    );
  }
  // 氣象（即使是 LIVE 或 SOT）與專題都標 special_excluded 且不勾選
  assert.deepEqual(
    L.decideEveningMatch("hit", { slug: "氣象主播-合成主播-3分", style: "LIVE", group: "", marker: "" }, opts),
    { status: "special_excluded", included: false }
  );
  assert.deepEqual(
    L.decideEveningMatch("hit", { slug: "合成主播氣象1700", style: "SOT", group: "", marker: "" }, opts),
    { status: "special_excluded", included: false }
  );
  assert.deepEqual(
    L.decideEveningMatch("hit", { slug: "專合成專題1800", style: "SOT", group: "生", marker: "" }, opts),
    { status: "special_excluded", included: false }
  );
  // 一般 SOT（含「專家」不誤殺）照常命中勾選
  assert.deepEqual(
    L.decideEveningMatch("hit", { slug: "醫療專家1800", style: "SOT", group: "生", marker: "" }, opts),
    { status: "hit", included: true }
  );
  // 備註勿上網、文件沒上、當天沒找到
  assert.deepEqual(
    L.decideEveningMatch("hit", { slug: "合成新聞1800", style: "SOT", group: "生", marker: "(勿上網)" }, opts),
    { status: "note_no_upload", included: false }
  );
  assert.deepEqual(
    L.decideEveningMatch("no_online", { slug: "合成新聞1800", style: "SOT", group: "生", marker: "" }, opts),
    { status: "no_online", included: false }
  );
  assert.deepEqual(
    L.decideEveningMatch("unclaimed", { slug: "合成新聞1800", style: "SOT", group: "生", marker: "" }, opts),
    { status: "unclaimed", included: false }
  );
  assert.deepEqual(
    L.decideEveningMatch("not_found", { slug: "合成流星報導", style: "改BS", group: "", marker: "" }, opts),
    { status: "not_found", included: false }
  );
});

test("re-importing keeps edits by slug and takes fresh fields from the new import", () => {
  const prev = [ev(1, { title: "改過的標題", keywords: "#手打", status: "hit", included: true })];
  const fresh = [ev(1, { title: "原標題", time: "19:00:00", included: false }), ev(2)];
  const merged = L.mergeEveningEdits(fresh, prev);
  assert.equal(merged[0].title, "改過的標題");
  assert.equal(merged[0].keywords, "#手打");
  assert.equal(merged[0].time, "19:00:00");
  assert.equal(merged[0].included, true);
  assert.equal(merged[1].title, "合成標題2");
});

test("re-importing replaces an empty or unedited title with the fresh one (v0.3.36)", () => {
  // 11/19：18:07 抓到還沒寫好的版本（標題空），20:49 再抓要換成完整版的標題。
  const prev = [
    ev(1, { title: "", importedTitle: "" }),
    ev(2, { title: "舊匯入標題", importedTitle: "舊匯入標題" }),
    ev(3, { title: "手改標題", importedTitle: "舊匯入標題" }),
    ev(4, { title: "  " }),
  ];
  const fresh = [1, 2, 3, 4].map((k) => ev(k, { title: `新標題${k}`, importedTitle: `新標題${k}` }));
  const merged = L.mergeEveningEdits(fresh, prev);
  assert.deepEqual(merged.map((m) => m.title), ["新標題1", "新標題2", "手改標題", "新標題4"]);
  assert.equal(merged[2].importedTitle, "新標題3", "the fresh import's title becomes the new baseline");
  const item = L.eveningItemFromDto({ kind: "Passed", Passed: { slug: "合成1800", title: "原" } }, 0);
  assert.equal(item.importedTitle, "原");
});

test("date helpers", () => {
  assert.equal(L.mmddOf("2026-10-17"), "1017");
  assert.equal(L.mmddOf("bad"), "");
  assert.equal(L.slashDate("2026-10-17"), "2026/10/17");
});

test("evening card from a parse failure is null", () => {
  assert.equal(L.eveningItemFromDto({ kind: "ParseFailed", ParseFailed: { file_name: "x", reason: "y" } }, 0), null);
  const item = L.eveningItemFromDto({ kind: "FilteredByStyle", FilteredByStyle: { slug: "合成BS1800", title: "t" } }, 2);
  assert.equal(item.slug, "合成BS1800");
  assert.equal(item.id, "ev-2");
});

test("evening groups match what the copied text is built from", () => {
  const items = Array.from({ length: 10 }, (_, k) => ev(k + 1));
  const groups = L.eveningGroups(items);
  assert.deepEqual(groups.map((g) => g.length), [5, 5]);
  const opts = { date: "2026-10-17", anchor: "合成主播甲" };
  assert.equal(groups.map((g) => L.buildEveningGroupText(g, opts)).join("\n\n"), L.buildEveningText(items, opts));
});

test("buildEveningGroupText combines titles and hashtags and findEveningGroupByKey locates a group", () => {
  const items = Array.from({ length: 10 }, (_, k) => ev(k + 1));
  const [g1, g2] = L.eveningGroups(items);
  const k1 = L.groupKey(g1);
  const k2 = L.groupKey(g2);

  assert.equal(L.findEveningGroupByKey(items, k1)?.length, 5);
  assert.deepEqual(L.findEveningGroupByKey(items, k2)?.map((i) => i.slug), g2.map((i) => i.slug));
  assert.equal(L.findEveningGroupByKey(items, "missing-key"), null);

  const baseOpts = { date: "2026-10-17", anchor: "合成主播甲" };
  const noTags = L.buildEveningGroupText(g1, baseOpts);
  assert.equal(noTags, L.buildEveningGroupHead(g1, baseOpts));
  assert.equal(noTags.endsWith("\n"), false);

  const autoTags = L.buildEveningGroupText(g1, {
    ...baseOpts,
    groupTags: { [k1]: { auto: ["烏龜翻", "牛肉麵"], manual: null } },
  });
  assert.equal(autoTags, `${L.buildEveningGroupHead(g1, baseOpts)}\n#烏龜翻#牛肉麵`);

  const manualTags = L.buildEveningGroupText(g1, {
    ...baseOpts,
    groupTags: { [k1]: { auto: ["烏龜翻", "牛肉麵"], manual: "#手改標籤 測試" } },
  });
  assert.equal(manualTags, `${L.buildEveningGroupHead(g1, baseOpts)}\n#手改標籤#測試`);
});

test("buildEveningGroupTitle／buildEveningGroupBody／buildEveningCopyText：標題與內文分層輸出", () => {
  const g = [
    { ...ev(1), title: "第一則普通標題" },
    { ...ev(2), title: "最新》第二則最新標題" },
    { ...ev(3), title: "獨家》第三則獨家標題" },
  ];
  const k = L.groupKey(g);
  const baseOpts = { date: "2026-10-17", anchor: "合成主播甲", exclusivePrefix: "獨家》", latestPrefix: "最新》" };

  // 空組回空字串
  assert.equal(L.buildEveningGroupTitle([], baseOpts), "");
  assert.equal(L.buildEveningGroupBody([], baseOpts), "");

  // 獨家優先於最新
  const title = L.buildEveningGroupTitle(g, baseOpts);
  assert.equal(title, "獨家》第三則獨家標題  2026/10/17【合成主播甲晚報】");
  assert.equal(L.buildEveningCopyText(g, "title", baseOpts), title);

  // 無標籤內文
  const bodyNoTags = L.buildEveningGroupBody(g, baseOpts);
  assert.equal(bodyNoTags, "第一則普通標題\n最新》第二則最新標題\n獨家》第三則獨家標題");
  assert.equal(L.buildEveningCopyText(g, "body", baseOpts), bodyNoTags);

  // 有 auto / manual 標籤內文，且不混入日期主播標題列
  const autoOpts = { ...baseOpts, groupTags: { [k]: { auto: ["關鍵A", "關鍵B"], manual: null } } };
  const bodyAuto = L.buildEveningGroupBody(g, autoOpts);
  assert.equal(bodyAuto, `${bodyNoTags}\n#關鍵A#關鍵B`);
  assert.equal(L.buildEveningCopyText(g, "body", autoOpts), bodyAuto);
  assert.ok(!bodyAuto.includes("【合成主播甲晚報】"));

  const manualOpts = { ...baseOpts, groupTags: { [k]: { auto: ["關鍵A"], manual: "#手改C #手改D" } } };
  assert.equal(L.buildEveningGroupBody(g, manualOpts), `${bodyNoTags}\n#手改C#手改D`);

  // 非 title/body 回退完整全文，且與 buildEveningGroupText 一致
  assert.equal(L.buildEveningCopyText(g, "full", autoOpts), `${title}\n\n${bodyAuto}`);
  assert.equal(L.buildEveningGroupText(g, autoOpts), `${title}\n\n${bodyAuto}`);

  // 僅最新前綴（無獨家）
  const gLatest = [
    { ...ev(1), title: "第一則普通標題" },
    { ...ev(2), title: "最新》第二則最新標題" },
  ];
  assert.equal(L.buildEveningGroupTitle(gLatest, baseOpts), "最新》第二則最新標題  2026/10/17【合成主播甲晚報】");
});

// --- 從 iNEWS 自動匯入 ---

function inewsSummary(show, stories) {
  return {
    entries: stories.map((s) => ({
      kind: "Passed",
      Passed: { file_name: `${s.slug}.txt`, slug: s.slug, style: "SOT", time: "", group: "", title: `${s.slug}標題`, body: "內文", slug_marker: "", raw_title: "", raw_body: "", warnings: [] },
    })),
    inews: { show, stories: stories.map((s) => ({ file_name: `${s.slug}.txt`, key: s.key, version: s.version, cume: "", show: s.show ?? show, hold: s.hold ?? null, recheck: !!s.recheck })) },
  };
}

test("iNEWS cards are keyed by story, not by position", () => {
  const items = L.inewsItemsFromSummary(inewsSummary("0800", [{ slug: "甲", key: "A:1", version: "v1" }]));
  assert.equal(items[0].id, "inews-A:1");
  assert.deepEqual(items[0].inews, { key: "A:1", version: "v1", show: "0800", hold: null, recheck: false });
  assert.equal(items[0].included, true);
});

test("a poll reports new and edited stories, nothing for unchanged ones", () => {
  const prev = new Map([["A:1", "v1"], ["A:2", "v1"]]);
  const d = L.diffInewsVersions(prev, [
    { key: "A:1", version: "v1" },
    { key: "A:2", version: "v2" },
    { key: "A:3", version: "v1" },
  ]);
  assert.deepEqual(d, { added: ["A:3"], changed: ["A:2"] });
});

test("an unchanged story keeps its keywords and edits across polls; an edited one starts fresh", () => {
  const first = L.inewsItemsFromSummary(inewsSummary("0800", [
    { slug: "甲", key: "A:1", version: "v1" },
    { slug: "乙", key: "A:2", version: "v1" },
  ]));
  first[0].keywords = "#a #b";
  first[0].title = "手改標題";
  first[1].keywords = "#舊";
  const fresh = L.inewsItemsFromSummary(inewsSummary("0800", [
    { slug: "甲", key: "A:1", version: "v1" },
    { slug: "乙", key: "A:2", version: "v2" },
    { slug: "丙", key: "A:3", version: "v1" },
  ]));
  const merged = L.mergeInewsItems(first, fresh, new Set());
  assert.equal(merged.length, 3);
  assert.equal(merged[0].keywords, "#a #b");
  assert.equal(merged[0].title, "手改標題");
  assert.equal(merged[1].keywords, "", "edited story is regenerated");
  assert.equal(merged[1].inews.version, "v2");
});

test("a retimed card takes the fresh time until it is written", () => {
  const withTime = (summary, time) => {
    for (const e of summary.entries) e.Passed.time = time;
    return summary;
  };
  const first = L.inewsItemsFromSummary(withTime(inewsSummary("1800", [
    { slug: "甲", key: "A:1", version: "v1" },
    { slug: "乙", key: "A:2", version: "v1" },
  ]), "18:05:52"));
  first[0].keywords = "#a";
  const fresh = L.inewsItemsFromSummary(withTime(inewsSummary("1800", [
    { slug: "甲", key: "A:1", version: "v1" },
    { slug: "乙", key: "A:2", version: "v1" },
  ]), "18:01:51"));
  const merged = L.mergeInewsItems(first, fresh, new Set(["A:2|v1"]));
  assert.equal(merged[0].time, "18:01:51");
  assert.equal(merged[0].dto.Passed.time, "18:01:51", "written text uses the dto time");
  assert.equal(merged[0].keywords, "#a", "the card itself is kept");
  assert.equal(merged[1].time, "18:05:52", "already written: the doc is corrected instead");
});

test("switching show keeps last show's unwritten cards but drops written ones", () => {
  const old = L.inewsItemsFromSummary(inewsSummary("0800", [
    { slug: "甲", key: "A:1", version: "v1" },
    { slug: "乙", key: "A:2", version: "v1" },
  ]));
  old.forEach((i) => { i.matchStatus = "to_cut"; });
  const written = new Set(["A:1|v1"]);
  const fresh = L.inewsItemsFromSummary(inewsSummary("0900", [{ slug: "丙", key: "B:1", version: "v1" }]));
  const merged = L.mergeInewsItems(old, fresh, written);
  assert.deepEqual(merged.map((i) => i.id), ["inews-A:2", "inews-B:1"]);
});

test("only compared, pending entries with keywords are written automatically", () => {
  const items = L.inewsItemsFromSummary(inewsSummary("0800", [
    { slug: "甲", key: "A:1", version: "v1" },
    { slug: "乙", key: "A:2", version: "v1" },
    { slug: "丙", key: "A:3", version: "v1" },
    { slug: "丁", key: "A:4", version: "v1" },
    { slug: "戊", key: "A:5", version: "v1" },
  ]));
  items.forEach((i) => { i.matchStatus = "to_cut"; i.keywords = "#k"; });
  items[1].keywords = ""; // 還在等關鍵字
  items[2].alreadyInDoc = true; // 文件裡已經有
  items[3].matchStatus = null; // 還沒比對
  const written = new Set(["A:5|v1"]); // 已經寫過這個版本
  assert.deepEqual(L.autoWriteCandidates(items, written, "(勿上網)").map((i) => i.id), ["inews-A:1"]);

  // 勿上網不需要關鍵字就能寫。
  items[1].slug_marker = "(勿上網)";
  assert.deepEqual(L.autoWriteCandidates(items, written, "(勿上網)").map((i) => i.id), ["inews-A:1", "inews-A:2"]);
});

test("a re-paste request (要重貼) of an already written version is not written twice", () => {
  const [item] = L.inewsItemsFromSummary(inewsSummary("0800", [{ slug: "甲", key: "A:1", version: "v1" }]));
  item.matchStatus = "keep_refresh";
  item.keywords = "#k";
  assert.equal(L.autoWriteCandidates([item], new Set(), "").length, 1);
  assert.equal(L.autoWriteCandidates([item], new Set(["A:1|v1"]), "").length, 0);
});

test("dividers name the show hour", () => {
  assert.equal(L.formatDivider("==== {hh} ====", "0800"), "==== 08 ====");
  assert.equal(L.formatDivider("== {show} ==", "2400"), "== 2400 ==");
});

const AFTER = { format: "==== {hh} ====", position: "after" };
const BEFORE = { format: "==== {hh} ====", position: "before" };
const mk = (slug, show) => ({ slug, inews: { show } });
const toText = (items) => items.map((i) => i.slug).join("\n");

test("the divider of a show waits for its delayed sweep, and the next show waits for the divider", () => {
  // 08:56：0900 的稿出來了，但 0800 還沒補掃完 → 0800 的最後同步照寫，0900 先等。
  let r = L.composeInewsWrite([mk("八點末", "0800"), mk("九點一", "0900")], { lastShow: "0800" }, AFTER, toText);
  assert.equal(r.text, "八點末");
  assert.deepEqual(r.held.map((i) => i.slug), ["九點一"]);
  assert.equal(r.lastShow, "0800");
  assert.deepEqual(r.dividers, []);

  // 09:10 補掃完成：補到的稿先寫，接著 0800 的分隔線，然後才是等著的 0900。
  const closed = new Set(["0800"]);
  r = L.composeInewsWrite([mk("九點一", "0900"), mk("補到的", "0800")], { lastShow: "0800", closed }, AFTER, toText);
  assert.equal(r.text, "補到的\n\n==== 08 ====\n\n九點一");
  assert.equal(r.lastShow, "0900");
  assert.deepEqual(r.dividers, ["==== 08 ===="]);

  // 補掃完成但沒有任何稿：分隔線照樣寫。
  r = L.composeInewsWrite([], { lastShow: "0800", closed }, AFTER, toText);
  assert.equal(r.text, "==== 08 ====");
  assert.equal(r.lastShow, "");

  // 補掃完成，但 0800 還有稿在等關鍵字：分隔線也要等。
  r = L.composeInewsWrite([mk("九點一", "0900")], { lastShow: "0800", closed, pending: new Set(["0800"]) }, AFTER, toText);
  assert.equal(r.text, "");
  assert.equal(r.held.length, 1);
});

test("a spanned show keeps writing until its sweep at 14:10", () => {
  // 13:10：還是 1200（1300 被跳過），沒有分隔線。
  let r = L.composeInewsWrite([mk("一點稿", "1200")], { lastShow: "1200" }, AFTER, toText);
  assert.equal(r.text, "一點稿");
  // 13:56：1400 開始，1200 還沒補掃 → 1400 的稿等著。
  r = L.composeInewsWrite([mk("兩點稿", "1400")], { lastShow: "1200" }, AFTER, toText);
  assert.equal(r.text, "");
  assert.deepEqual(r.held.map((i) => i.slug), ["兩點稿"]);
  // 14:10 補掃 1200 完成。
  r = L.composeInewsWrite([mk("兩點稿", "1400")], { lastShow: "1200", closed: new Set(["1200"]) }, AFTER, toText);
  assert.equal(r.text, "==== 12 ====\n\n兩點稿");
});

test("before-position dividers name the new show once the old one is swept", () => {
  let r = L.composeInewsWrite([mk("九點一", "0900")], { lastShow: "0800" }, BEFORE, toText);
  assert.equal(r.text, "");
  r = L.composeInewsWrite([mk("補到的", "0800"), mk("九點一", "0900")], { lastShow: "0800", closed: new Set(["0800"]) }, BEFORE, toText);
  assert.equal(r.text, "補到的\n\n==== 09 ====\n\n九點一");
  // 這次 session 第一次寫：before 標上這一節；after 沒有「剛播完的那節」。
  assert.equal(L.composeInewsWrite([mk("甲", "0800")], {}, BEFORE, toText).text, "==== 08 ====\n\n甲");
  assert.equal(L.composeInewsWrite([mk("甲", "0800")], {}, AFTER, toText).text, "甲");
  // 同一節繼續寫：不加分隔線。
  assert.equal(L.composeInewsWrite([mk("甲", "0800")], { lastShow: "0800" }, BEFORE, toText).text, "甲");
});

test("a story of a show already swept and left behind is written where it is", () => {
  const r = L.composeInewsWrite([mk("晚改的", "0800"), mk("九點二", "0900")], { lastShow: "0900", closed: new Set(["0800"]) }, AFTER, toText);
  assert.equal(r.text, "九點二\n\n晚改的");
  assert.equal(r.held.length, 0);
});

test("stories from a final sync or a sweep keep their own show", () => {
  const items = L.inewsItemsFromSummary(inewsSummary("0900", [
    { slug: "八點末", key: "A:9", version: "v1", show: "0800" },
    { slug: "九點一", key: "B:1", version: "v1" },
  ]));
  assert.deepEqual(items.map((i) => i.inews.show), ["0800", "0900"]);
  // 合併時，同一輪有回報的節次不帶舊卡。
  const merged = L.mergeInewsItems(items, items, new Set());
  assert.equal(merged.length, 2);
});

test("slot spans round-trip between settings text and config", () => {
  assert.deepEqual(L.parseSlotSpans("1200=1400, 1800=2000"), { 1200: "1400", 1800: "2000" });
  assert.deepEqual(L.parseSlotSpans("1200＝1400，1800→2000"), { 1200: "1400", 1800: "2000" });
  assert.deepEqual(L.parseSlotSpans(""), {});
  assert.equal(L.parseSlotSpans("1200-1400"), null);
  assert.equal(L.formatSlotSpans({ 1200: "1400", 1800: "2000" }), "1200=1400, 1800=2000");
});

test("a 關鍵時刻 divider follows 2000's divider once 2000 is swept", () => {
  const closed = new Set(["2000"]);
  const programs = new Map([["2000", "==== 22 關鍵時刻 ===="]]);
  // 22:10 補掃 2000：補到的稿、2000 的分隔線，接著節目分隔線。
  let r = L.composeInewsWrite([mk("九點半", "2000")], { lastShow: "2000", closed, programs }, AFTER, toText);
  assert.equal(r.text, "九點半\n\n==== 20 ====\n\n==== 22 關鍵時刻 ====");
  assert.deepEqual(r.dividers, ["==== 20 ====", "==== 22 關鍵時刻 ===="]);
  // 補掃沒有新稿也一樣。
  r = L.composeInewsWrite([], { lastShow: "2000", closed, programs }, AFTER, toText);
  assert.equal(r.text, "==== 20 ====\n\n==== 22 關鍵時刻 ====");
  // 沒有節目對照（0100 收播）就只寫自己的分隔線。
  r = L.composeInewsWrite([], { lastShow: "2400", closed: new Set(["2400"]), programs }, AFTER, toText);
  assert.equal(r.text, "==== 24 ====");
});

test("before-position writes the 關鍵時刻 divider on its own once 2000 is swept", () => {
  const closed = new Set(["2000"]);
  const programs = new Map([["2000", "==== 22 關鍵時刻 ===="]]);
  // 22:10 補掃 2000：補到的稿，接著只有節目分隔線（before 標的是接下來的節目）。
  let r = L.composeInewsWrite([mk("九點半", "2000")], { lastShow: "2000", closed, programs }, BEFORE, toText);
  assert.equal(r.text, "九點半\n\n==== 22 關鍵時刻 ====");
  assert.deepEqual(r.dividers, ["==== 22 關鍵時刻 ===="]);
  assert.equal(r.lastShow, "");
  // 補掃沒有新稿也要寫，而且寫過一次就不再欠。
  r = L.composeInewsWrite([], { lastShow: "2000", closed, programs }, BEFORE, toText);
  assert.equal(r.text, "==== 22 關鍵時刻 ====");
  assert.equal(L.composeInewsWrite([], { lastShow: r.lastShow, closed, programs }, BEFORE, toText).text, "");
  // 收播後的 2400 第一則：照常在前面標 2400。
  r = L.composeInewsWrite([mk("午夜一", "2400")], { lastShow: "", closed, programs }, BEFORE, toText);
  assert.equal(r.text, "==== 24 ====\n\n午夜一");
  // 沒有節目對照的節次補掃完：before 不寫東西。
  assert.equal(L.composeInewsWrite([], { lastShow: "0800", closed: new Set(["0800"]), programs }, BEFORE, toText).text, "");
});

test("after a restart the swept show with a program divider becomes the show being written (v0.3.37)", () => {
  // 11/19：22:03 重開（還沒寫過任何一則），22:10 補掃 2000，帶關鍵時刻。
  const closed = new Set();
  const programs = new Map();
  const meta = { show: "2200", closed_show: "2000", program_divider: "==== 22 關鍵時刻 ====" };
  L.noteInewsRound(closed, programs, meta);
  const lastShow = L.resumeShowForProgram("", meta);
  assert.equal(lastShow, "2000");
  const r = L.composeInewsWrite([mk("合成旅遊話題2100", "2000")], { lastShow, closed, programs }, BEFORE, toText);
  assert.equal(r.text, "合成旅遊話題2100\n\n==== 22 關鍵時刻 ====");
  // 已經寫過的不動；沒有節目分隔線的補掃、沒補掃的輪次都不改。
  assert.equal(L.resumeShowForProgram("1800", meta), "1800");
  assert.equal(L.resumeShowForProgram("", { show: "2200", closed_show: "2000" }), "");
  assert.equal(L.resumeShowForProgram("", { show: "2200" }), "");
});

test("the write progress is saved and restored across a restart (v0.3.38)", () => {
  const programs = new Map([["2000", "==== 22 關鍵時刻 ===="]]);
  const saved = JSON.parse(JSON.stringify(L.writeSessionSnapshot("1119", "2000", new Set(["1800", "2000"]), programs)));
  // v0.3.55 多了 deleted（被人刪掉不重寫的 slug）。
  assert.deepEqual(saved, { version: 1, day: "1119", lastShow: "2000", closed: ["1800", "2000"], programs: { 2000: "==== 22 關鍵時刻 ====" }, prints: [], deleted: [] });
  const r = L.restoreWriteSession(saved, { day: "1119", show: "2200", previous_show: "2000" });
  assert.equal(r.lastShow, "2000");
  assert.deepEqual(r.closed, ["1800", "2000"]);
  assert.deepEqual(r.programs, [["2000", "==== 22 關鍵時刻 ===="]]);
  // 22:03 重開、2000 還沒補掃（還沒收尾）：上一則寫到 2000，是上一個有效節次，接回來。
  const early = L.restoreWriteSession({ ...saved, closed: ["1800"], programs: {} }, { day: "1119", show: "2200", previous_show: "2000" });
  assert.equal(early.lastShow, "2000");
  // 隔天、格式不對：不接。
  assert.equal(L.restoreWriteSession(saved, { day: "1120", show: "0600" }), null);
  assert.equal(L.restoreWriteSession({ ...saved, version: 2 }, { day: "1119", show: "2200" }), null);
  assert.equal(L.restoreWriteSession(null, { day: "1119", show: "2200" }), null);
  // 12:30 關掉、18:10 才重開：1200 不會再補掃，接回來會擋住 1800，所以當成沒寫過。
  const late = L.restoreWriteSession({ ...saved, lastShow: "1200", closed: ["1100"], programs: {} }, { day: "1119", show: "1800", previous_show: "1700" });
  assert.equal(late.lastShow, "");
  assert.deepEqual(late.closed, ["1100"]);
  // 沒收尾的節次不帶節目分隔線。
  const orphan = L.restoreWriteSession({ ...saved, closed: ["1800"] }, { day: "1119", show: "2200", previous_show: "2000" });
  assert.deepEqual(orphan.programs, []);
});

test("reconcileLastShow clears stale lastShow after a multi-show outage so later shows are not deadlocked (12/23)", () => {
  // 重現 2026-12-23：1000 寫過稿後斷線，12:12 恢復時已在 1200，只補掃 1100，1000 永遠不會再收尾。
  const closed = new Set(["0600", "0700", "0800", "0900"]);
  const programs = new Map();
  const meta = { show: "1200", previous_show: "1100", closed_show: "1100" };
  L.noteInewsRound(closed, programs, meta);
  const lastShow = L.reconcileLastShow("1000", closed, meta);
  assert.equal(lastShow, "");
  // 清掉後 1200 新稿可立刻寫入，不再被 1000 擋住。
  const plan = L.composeInewsWrite([mk("十二點一", "1200")], { lastShow, closed, programs }, BEFORE, toText);
  assert.deepEqual(plan.held, []);
  assert.equal(plan.text, "==== 12 ====\n\n十二點一");
  assert.equal(plan.lastShow, "1200");
  // 第二輪仍在 1200：lastShow 維持 1200，不重複清除。
  assert.equal(L.reconcileLastShow(plan.lastShow, closed, { show: "1200", previous_show: "1100" }), "1200");
});

test("reconcileLastShow keeps waiting on normal switches, spanned shows, and closed shows owing dividers", () => {
  const closed = new Set(["0900"]);
  const programs = new Map();
  // 正常換節 1000 → 1100：1000 是 previous_show，照常等待 5 分鐘補掃。
  assert.equal(L.reconcileLastShow("1000", closed, { show: "1100", previous_show: "1000" }), "1000");
  const heldPlan = L.composeInewsWrite([mk("十一點一", "1100")], { lastShow: "1000", closed, programs }, BEFORE, toText);
  assert.equal(heldPlan.written.length, 0);
  assert.equal(heldPlan.held.length, 1);

  // 跨節節目（1200 併入 1300，換到 1400 時 previous_show 仍為 1200）：照常等待 1200 補掃。
  assert.equal(L.reconcileLastShow("1200", closed, { show: "1400", previous_show: "1200" }), "1200");

  // 本輪剛好補掃收尾且欠分隔線：先 noteInewsRound 再 reconcileLastShow，保留 1000 寫出分隔線。
  const sweepMeta = { show: "1100", previous_show: "1000", closed_show: "1000" };
  L.noteInewsRound(closed, programs, sweepMeta);
  const kept = L.reconcileLastShow("1000", closed, sweepMeta);
  assert.equal(kept, "1000");
  const afterPlan = L.composeInewsWrite([], { lastShow: kept, closed, programs }, AFTER, toText);
  assert.equal(afterPlan.text, "==== 10 ====");
  assert.equal(afterPlan.lastShow, "");

  // 已收尾且仍欠節目分隔線（即使已再跨到下一節）：closed 裡有它就保留，不漏寫分隔線。
  const progClosed = new Set(["2000"]);
  assert.equal(L.reconcileLastShow("2000", progClosed, { show: "2400", previous_show: "2200" }), "2000");

  // 跨節斷線後，本輪剛好補掃 2000 帶節目分隔線：先清掉過期的 1800，再由 resumeShowForProgram 接回 2000。
  const skipClosed = new Set(["1700"]);
  const skipPrograms = new Map();
  const skipMeta = { show: "2200", previous_show: "2000", closed_show: "2000", program_divider: "==== 22 關鍵時刻 ====" };
  L.noteInewsRound(skipClosed, skipPrograms, skipMeta);
  const cleared = L.reconcileLastShow("1800", skipClosed, skipMeta);
  assert.equal(cleared, "");
  assert.equal(L.resumeShowForProgram(cleared, skipMeta), "2000");

  // 邊界：空值、缺 meta.show、resumed_show、Array 形式的 closed、跨停播與跨午夜節次。
  assert.equal(L.reconcileLastShow("", closed, { show: "1200", previous_show: "1100" }), "");
  assert.equal(L.reconcileLastShow("1000", closed, {}), "1000");
  assert.equal(L.reconcileLastShow("1000", [], { show: "1200", previous_show: "1100", resumed_show: "1000" }), "1000");
  assert.equal(L.reconcileLastShow("1000", ["1000"], { show: "1200", previous_show: "1100" }), "1000");
  assert.equal(L.reconcileLastShow("2000", new Set(), { show: "2400", previous_show: "2200" }), "");
  assert.equal(L.reconcileLastShow("2000", new Set(), { show: "0100", previous_show: "2400" }), "");
});

test("expired show marked closed lets carried pending stories write as late without duplicate divider, and timeout confirm won't revert lastShow", () => {
  // P1 回歸：1000 還有待寫卡片（例如斷線前等關鍵字）被 mergeInewsItems 帶著，恢復到 1200 時將 1000 標進 closed 並清 lastShow。
  const closed = new Set(["0900", "1000", "1100"]);
  const programs = new Map();
  // before 模式：1000 殘留稿走 late 不重複寫 ==== 10 ====，1200 寫 ==== 12 ==== 並推進 lastShow 到 1200。
  const beforePlan = L.composeInewsWrite(
    [mk("十點殘留", "1000"), mk("十二點一", "1200")],
    { lastShow: "", closed, programs },
    BEFORE,
    toText,
  );
  assert.deepEqual(beforePlan.held, []);
  assert.equal(beforePlan.text, "十點殘留\n\n==== 12 ====\n\n十二點一");
  assert.equal(beforePlan.lastShow, "1200");
  // after 模式：lastShow 已清空，isDividerOwed 為 false，不會補寫多餘的 ==== 10 ====。
  assert.equal(L.isDividerOwed([], new Set(), { lastShow: "", closed, programs }, AFTER, toText), false);
  const afterPlan = L.composeInewsWrite(
    [mk("十點殘留", "1000"), mk("十二點一", "1200")],
    { lastShow: "", closed, programs },
    AFTER,
    toText,
  );
  assert.deepEqual(afterPlan.held, []);
  assert.equal(afterPlan.text, "十點殘留\n\n十二點一");
  assert.equal(afterPlan.lastShow, "1200");

  // P2 回歸：寫入逾時後遇到跨節斷線，補認時不把 lastWrittenShow 倒退回已跨過的 1000。
  assert.equal(L.adoptConfirmedLastShow("", "1000", { show: "1200", previous_show: "1100" }), "");
  assert.equal(L.adoptConfirmedLastShow("1200", "1000", { show: "1200", previous_show: "1100" }), "1200");
  // 正常同節、正常換節（上一有效節次）、剛接續節次、清空 "" 或缺 meta：照常採納。
  assert.equal(L.adoptConfirmedLastShow("", "1000", { show: "1000", previous_show: "0900" }), "1000");
  assert.equal(L.adoptConfirmedLastShow("", "1000", { show: "1100", previous_show: "1000" }), "1000");
  assert.equal(L.adoptConfirmedLastShow("", "1000", { show: "1200", previous_show: "1100", resumed_show: "1000" }), "1000");
  assert.equal(L.adoptConfirmedLastShow("1000", "", { show: "1100", previous_show: "1000" }), "");
  assert.equal(L.adoptConfirmedLastShow("", "1000", null), "1000");
  assert.equal(L.adoptConfirmedLastShow("1200", null, { show: "1200" }), "1200");
});

const rwCard = (slug) => ({ bucket: "passed", kind: "Passed", dto: { Passed: { slug } }, body: "內文", keywords: "" });

// v0.3.41（AUDIT_REPORT #5）：iNEWS 換了 key 的同一則稿，靠內容指紋認回「已寫過」。
const fpCard = (key, { show = "0800", slug = "合成掃街0800", title = "合成標題", body = "合成內文", matchStatus = "to_cut" } = {}) => ({
  bucket: "passed", kind: "Passed", dto: { Passed: { slug } }, title, body, keywords: "#掃街",
  included: true, matchStatus, inews: { key, version: "V1", show, hold: null },
});

test("a re-saved story with the same content is recognised as already written (v0.3.41)", () => {
  const written = fpCard("K-OLD");
  const prints = new Set([L.contentPrint(written)]);
  const keys = new Set(["K-OLD|V1"]);
  // 製作人存檔：key 換了、內容沒變 → 認回，不寫。
  const resaved = fpCard("K-NEW");
  assert.equal(L.autoWriteCandidates([resaved], keys, "").length, 1, "before: would be written again");
  assert.deepEqual(L.adoptWrittenPrints([resaved], keys, prints), [resaved]);
  assert.ok(keys.has("K-NEW|V1"));
  assert.equal(L.autoWriteCandidates([resaved], keys, "").length, 0);
});

test("a changed story, another show, or a refresh request is still written (v0.3.41)", () => {
  const prints = new Set([L.contentPrint(fpCard("K-OLD"))]);
  const cases = [
    fpCard("K1", { body: "記者改過的內文" }), // 內容改了
    fpCard("K2", { title: "改過的標題" }),
    fpCard("K3", { show: "0900" }), // 別的節次
    fpCard("K4", { slug: "合成別則0800" }),
    fpCard("K5", { matchStatus: "keep_refresh" }), // 文件是抓新行：製作人要求重寫
  ];
  const keys = new Set();
  assert.deepEqual(L.adoptWrittenPrints(cases, keys, prints), []);
  assert.equal(keys.size, 0);
  // 沒有 iNEWS 資訊的卡片沒有指紋；空集合什麼都不做。
  assert.equal(L.contentPrint({ title: "t", body: "b" }), "");
  assert.deepEqual(L.adoptWrittenPrints([fpCard("K6")], new Set(), new Set()), []);
});

test("written prints survive a restart on the same broadcast day only (v0.3.41)", () => {
  const p = L.contentPrint(fpCard("K-OLD"));
  const saved = JSON.parse(JSON.stringify(L.writeSessionSnapshot("1120", "0800", new Set(["0700"]), new Map(), new Set([p]))));
  assert.deepEqual(saved.prints, [p]);
  const meta = { day: "1120", show: "0800", previous_show: "0700" };
  assert.deepEqual(L.restoreWriteSession(saved, meta).prints, [p]);
  assert.equal(L.restoreWriteSession(saved, { ...meta, day: "1121" }), null, "next day: not restored");
  // 舊版存檔沒有 prints 欄位：當作空的。
  const old = { ...saved };
  delete old.prints;
  assert.deepEqual(L.restoreWriteSession(old, meta).prints, []);
});

test("a released rewrite is ticked again so the auto write picks it up (v0.3.39)", () => {
  // 11/20 合成重寫測試1800：寫入時被設成不勾選、已在文件；[重寫] 只刪 writtenKeys 的話永遠不會再寫。
  const c = rwCard("合成重寫測試1800");
  c.inews = { key: "K1", version: "V1", show: "0800", hold: null };
  c.matchStatus = "to_cut";
  c.keywords = "#合成重寫";
  c.included = false;
  c.defaultIncluded = false;
  c.alreadyInDoc = true;
  c.userIncluded = false;
  const written = new Set();
  assert.equal(L.autoWriteCandidates([c], written, "").length, 0, "before: stuck");
  L.reopenForRewrite(c);
  assert.equal(L.autoWriteCandidates([c], written, "").length, 1);
  // 下一次比對照樣勾著（待處理）。
  assert.equal(L.decideInclusion({ status: "to_cut", matched_line: null }, c.defaultIncluded, c.userIncluded), true);
  L.reopenForRewrite(undefined); // 找不到卡片不出錯
});

test("stuck reasons say what each unwritten story waits for (v0.3.39)", () => {
  const mkc = (slug, extra) => {
    const c = rwCard(slug);
    c.inews = { key: slug, version: "V", show: "0900", hold: null };
    c.matchStatus = "to_cut";
    c.included = true;
    return Object.assign(c, extra);
  };
  const items = [
    mkc("等關鍵字0900", {}),
    mkc("關鍵字錯0900", { keywordStatus: "error", keywordError: "429 quota" }),
    mkc("等比對0900", { matchStatus: null }),
    mkc("可疑0900", { inews: { key: "S", version: "V", show: "0900", hold: "suspect" } }),
    mkc("可寫0900", { keywords: "#a" }),
    mkc("寫過0900", { keywords: "#a" }),
  ];
  const written = new Set([`寫過0900|V`]);
  const ready = L.autoWriteCandidates(items, written, "");
  const r = L.stuckReasons(items, ready, written, { hasApiKey: true });
  assert.deepEqual(r, [
    { slug: "等關鍵字0900", why: "等關鍵字" },
    { slug: "關鍵字錯0900", why: "關鍵字失敗：429 quota" },
    { slug: "等比對0900", why: "等比對" },
    { slug: "可疑0900", why: "可疑稿，等人工確認" },
  ]);
  assert.equal(L.stuckReasons([items[0]], [], written, { hasApiKey: false })[0].why, "沒有 Gemini API key");
  assert.equal(L.stuckReasons([items[0]], [], written, { hasApiKey: true, cooldownSeconds: 30 })[0].why, "等關鍵字（額度冷卻中）");
  assert.deepEqual(L.stuckReasons(items, ready, written, { hasApiKey: true, skip: () => true }), []);
});

// --- 重開後同播出日（AUDIT_REPORT #4，只補測試、不改架構）---

test("restart, same broadcast day: the closed show's divider is written once, not twice and not never", () => {
  // 重開前：0900 寫到一半（0800 已收尾、分隔線已在 0900 第一則前寫過）。
  const programs = new Map();
  const before = L.composeInewsWrite([mk("九點一", "0900")], { lastShow: "0800", closed: new Set(["0800"]), programs }, AFTER, toText);
  assert.equal(before.text, "==== 08 ====\n\n九點一");
  assert.equal(before.lastShow, "0900");
  // 存檔 → 關 App → 同一個播出日重開。
  const saved = JSON.parse(JSON.stringify(L.writeSessionSnapshot("1120", before.lastShow, new Set(["0800"]), programs)));
  const r = L.restoreWriteSession(saved, { day: "1120", show: "0900", previous_show: "0800" });
  const closed = new Set(r.closed);
  const progs = new Map(r.programs);
  // 重開後 0900 再來一則：不會再寫一次 ==== 08 ====。
  const again = L.composeInewsWrite([mk("九點二", "0900")], { lastShow: r.lastShow, closed, programs: progs }, AFTER, toText);
  assert.equal(again.text, "九點二");
  // 0900 補掃完、第一則 1000：==== 09 ==== 照常寫。
  closed.add("0900");
  const next = L.composeInewsWrite([mk("十點一", "1000")], { lastShow: again.lastShow, closed, programs: progs }, AFTER, toText);
  assert.equal(next.text, "==== 09 ====\n\n十點一");
  // 對照：沒有存檔（v0.3.38 以前）重開，上一則寫到的節次是空的，==== 09 ==== 就漏掉。
  const lost = L.composeInewsWrite([mk("十點一", "1000")], { lastShow: "", closed, programs: progs }, AFTER, toText);
  assert.equal(lost.text, "十點一");
});

test("restart, same broadcast day: a story written before the restart is held back only by the doc compare", () => {
  // writtenKeys 只在記憶體：重開後是空的，同一版本的卡片又是「待寫入」。
  const [card] = L.inewsItemsFromSummary(inewsSummary("0800", [{ slug: "甲0800", key: "A:1", version: "v1" }]));
  card.keywords = "#甲";
  assert.ok(L.isPendingWrite(card, new Set()));
  // 還沒比對：不會自動寫。
  assert.deepEqual(L.autoWriteCandidates([card], new Set(), ""), []);
  // 比對讀到文件裡那一行（已在文件）：取消勾選，不寫。
  const r = { status: "in_doc", matched_line: "甲0800 SOT 08:05:00" };
  card.matchStatus = r.status;
  card.alreadyInDoc = L.isAlreadyInDoc(r);
  card.included = L.decideInclusion(r, card.defaultIncluded, card.userIncluded);
  assert.deepEqual(L.autoWriteCandidates([card], new Set(), ""), []);
});

// --- 寫入後 story key 變了（AUDIT_REPORT #5）---

test("after a write the story is saved in iNEWS (new key): the fresh card waits for the compare and is not rewritten", () => {
  const [card] = L.inewsItemsFromSummary(inewsSummary("0800", [{ slug: "甲0800", key: "A:1", version: "v1" }]));
  card.matchStatus = "to_cut";
  card.keywords = "#甲";
  const written = new Set();
  assert.deepEqual(L.autoWriteCandidates([card], written, ""), [card]);
  // 寫入後（同 app.js writeInewsItems）。
  written.add(L.writtenKey(card));
  card.included = false;
  card.defaultIncluded = false;
  card.alreadyInDoc = true;
  // 製作人存檔：key 換了（版本也可能換）。
  const fresh = L.inewsItemsFromSummary(inewsSummary("0800", [{ slug: "甲0800", key: "A:9", version: "v2" }]));
  const merged = L.mergeInewsItems([card], fresh, written);
  assert.equal(merged.length, 1);
  const f = merged[0];
  assert.equal(f.id, "inews-A:9");
  // writtenKeys 認不得新 key：去重失效，卡片又是「待寫入」……
  assert.ok(L.isPendingWrite(f, written));
  // ……但還沒比對前不會自動寫，
  f.keywords = "#甲";
  assert.deepEqual(L.autoWriteCandidates(merged, written, ""), []);
  // 比對讀到文件裡剛寫的那一行就是「已在文件」，不會重寫。
  const r = { status: "in_doc", matched_line: "甲0800 SOT 08:05:00" };
  f.matchStatus = r.status;
  f.alreadyInDoc = L.isAlreadyInDoc(r);
  f.included = L.decideInclusion(r, f.defaultIncluded, f.userIncluded);
  assert.deepEqual(L.autoWriteCandidates(merged, written, ""), []);
  // 比對沒讀到那一行（文件還沒同步到）：會再寫一次。剩下的保護是寫入前在同一個協作操作裡
  // 重新讀文件（後端 filter_write_parts_with_prelist），讀到的是同一份文件。
  f.matchStatus = "to_cut";
  f.alreadyInDoc = false;
  f.included = true;
  assert.deepEqual(L.autoWriteCandidates(merged, written, ""), [f]);
});

// --- 「為什麼沒寫」只有一份判斷（v0.3.41，AUDIT_REPORT #3）---

const heldCard = (slug, show, extra = {}) => {
  const c = rwCard(slug);
  c.inews = { key: slug, version: "V", show, hold: null, ...(extra.inews ?? {}) };
  c.matchStatus = "to_cut";
  c.included = true;
  delete extra.inews;
  return Object.assign(c, extra);
};
const heldCtx = (over = {}) => ({ lastShow: "0800", closed: new Set(["0800"]), hasApiKey: true, cooldownSeconds: 0, ...over });

test("held line: a cooling-down card says 時間異常, not 等確認", () => {
  const items = [heldCard("冷卻0800", "0800", { inews: { hold: "cooldown" } })];
  const line = L.heldReasonLine([heldCard("九點0900", "0900")], [], items, new Set(), heldCtx());
  assert.equal(line, "[等待寫入] 1 則 0900 的稿等 0800 節收尾：冷卻0800（rundown 時間異常，暫停）");
  assert.equal(L.stuckReasons(items, [], new Set(), { hasApiKey: true })[0].why, "rundown 時間異常，暫停");
});

test("held line: keywords still loading says 關鍵字產生中", () => {
  const items = [heldCard("產生中0800", "0800", { keywordStatus: "loading" })];
  const line = L.heldReasonLine([heldCard("九點0900", "0900")], [], items, new Set(), heldCtx());
  assert.equal(line, "[等待寫入] 1 則 0900 的稿等 0800 節收尾：產生中0800（關鍵字產生中）");
});

test("held line: no API key is named instead of 等關鍵字", () => {
  const items = [heldCard("沒鑰匙0800", "0800")];
  const line = L.heldReasonLine([heldCard("九點0900", "0900")], [], items, new Set(), heldCtx({ hasApiKey: false }));
  assert.equal(line, "[等待寫入] 1 則 0900 的稿等 0800 節收尾：沒鑰匙0800（沒有 Gemini API key）");
  // 有關鍵字、只是還沒輪到寫：等寫入，不是等關鍵字。
  const kw = [heldCard("有關鍵字0800", "0800", { keywords: "#a" })];
  assert.equal(L.stuckReasons(kw, [], new Set(), { hasApiKey: true })[0].why, "等寫入");
});

test("held line: previous show not swept yet vs. swept and waiting to wrap up", () => {
  const held = [heldCard("九點一0900", "0900"), heldCard("九點二0900", "0900")];
  const items = [heldCard("等比對0800", "0800", { matchStatus: null }), heldCard("可疑0800", "0800", { inews: { hold: "suspect" } }), ...held];
  // 0800 還沒補掃完：只說在等補掃，不逐則列。
  assert.equal(
    L.heldReasonLine(held, [], items, new Set(), heldCtx({ closed: new Set() })),
    "[等待寫入] 2 則 0900 的稿等 0800 節延遲補掃完成"
  );
  // 補掃完了：逐則列 0800 還在等的稿；可疑稿和 0900 的稿不列。
  assert.equal(
    L.heldReasonLine(held, [], items, new Set(), heldCtx()),
    "[等待寫入] 2 則 0900 的稿等 0800 節收尾：等比對0800（等比對）"
  );
  // 0800 沒有在等的稿。
  assert.equal(
    L.heldReasonLine(held, [], held, new Set(), heldCtx()),
    "[等待寫入] 2 則 0900 的稿等 0800 節收尾：沒有找到在等的稿"
  );
});

test("program settings parse 開頭=名稱 pairs", () => {
  assert.deepEqual(L.parsePrograms("關鍵KS=關鍵時刻, XX＝某節目"), { 關鍵KS: "關鍵時刻", XX: "某節目" });
  assert.deepEqual(L.parsePrograms(""), {});
  assert.equal(L.parsePrograms("關鍵KS"), null);
});

test("a show that is current again is no longer closed (App left running overnight)", () => {
  const closed = new Set();
  const programs = new Map();
  // 昨晚 22:10 補掃 2000（帶關鍵時刻）。
  L.noteInewsRound(closed, programs, { show: "2200", closed_show: "2000", program_divider: "==== 22 關鍵時刻 ====" });
  assert.ok(closed.has("2000"));
  assert.equal(programs.get("2000"), "==== 22 關鍵時刻 ====");
  // 補掃後才改的晚到稿：目前節次還不是 2000，照樣算已結束。
  L.noteInewsRound(closed, programs, { show: "2400" });
  assert.ok(closed.has("2000"));
  // 今天 19:55 2000 又是目前節次：昨天的補掃作廢，第一則 2000 的稿後面不會馬上寫分隔線。
  L.noteInewsRound(closed, programs, { show: "2000" });
  assert.ok(!closed.has("2000"));
  assert.ok(!programs.has("2000"));
  const r = L.composeInewsWrite([mk("八點一", "2000")], { lastShow: "1800", closed: new Set([...closed, "1800"]), programs }, AFTER, toText);
  assert.equal(r.text, "==== 18 ====\n\n八點一");
  assert.equal(r.lastShow, "2000");
  // 週末 2000 補掃時沒有節目分隔線，不沿用前一天的。
  L.noteInewsRound(closed, programs, { show: "2200", closed_show: "2000", program_divider: "==== 22 關鍵時刻 ====" });
  L.noteInewsRound(closed, programs, { show: "2000" });
  L.noteInewsRound(closed, programs, { show: "2200", closed_show: "2000" });
  assert.ok(!programs.has("2000"));
});

// --- rundown 異常保護（v0.3.11）---

test("held cards (等確認 / 冷卻 / 可疑) are never written automatically", () => {
  const items = L.inewsItemsFromSummary(inewsSummary("1200", [
    { slug: "甲", key: "A:1", version: "v1" },
    { slug: "乙", key: "A:2", version: "v1", hold: "confirm" },
    { slug: "丙", key: "A:3", version: "v1", hold: "cooldown" },
    { slug: "丁", key: "A:4", version: "v1", hold: "suspect" },
  ]));
  items.forEach((i) => { i.matchStatus = "to_cut"; i.keywords = "#k"; });
  assert.deepEqual(L.autoWriteCandidates(items, new Set(), "").map((i) => i.id), ["inews-A:1"]);
  assert.equal(L.holdLabel(items[1]), "⏳ 等下一輪確認");
  assert.equal(L.holdLabel(items[3]), "⚠ 可疑：時間異常，不寫入");
  assert.equal(L.holdLabel(items[0]), "");
});

test("a suspect card gets no keywords until it is released", () => {
  const items = L.inewsItemsFromSummary(inewsSummary("1200", [
    { slug: "甲", key: "A:1", version: "v1", hold: "confirm" },
    { slug: "乙", key: "A:2", version: "v1", hold: "suspect" },
  ]));
  assert.deepEqual(L.selectKeywordTargets(items, "").map((i) => i.id), ["inews-A:1"]);
});

test("a kept card takes the fresh hold, and a held card is not carried once it is gone", () => {
  const first = L.inewsItemsFromSummary(inewsSummary("1200", [
    { slug: "甲", key: "A:1", version: "v1", hold: "confirm" },
    { slug: "乙", key: "B:1", version: "v1", show: "1100", hold: "suspect" },
  ]));
  first[0].keywords = "#a";
  // 下一輪：甲確認過了；乙（上一節的可疑稿）不在這一輪裡。
  const fresh = L.inewsItemsFromSummary(inewsSummary("1200", [{ slug: "甲", key: "A:1", version: "v1" }]));
  const merged = L.mergeInewsItems(first, fresh, new Set());
  assert.deepEqual(merged.map((i) => i.id), ["inews-A:1"]);
  assert.equal(merged[0].inews.hold, null);
  assert.equal(merged[0].keywords, "#a");
});

test("a story found by the 定時複查 is written at the bottom without a divider", () => {
  const late = { slug: "漏寫", inews: { show: "1100", recheck: true } };
  // 1100 是開程式之前的節次，不在 closed 裡，也不能被當成新的一節。
  const r = L.composeInewsWrite([late, mk("午間", "1200")], { lastShow: "1200", closed: new Set() }, AFTER, toText);
  assert.equal(r.text, "午間\n\n漏寫", "after the current show's stories, at the bottom");
  assert.equal(r.lastShow, "1200");
  assert.deepEqual(r.held, []);
  assert.deepEqual(r.dividers, []);
});

test("疑似誤寫 lists written stories that the recheck no longer sees aired", () => {
  const written = new Map([
    ["A:1", { slug: "合成財經甲1200", show: "1200" }],
    ["A:2", { slug: "合成財經乙1200", show: "1200" }],
    ["B:1", { slug: "早安稿0900", show: "0900" }],
  ]);
  const r = L.findMisfires(written, { shows: ["1100", "1200"], aired_keys: ["A:2"] });
  assert.deepEqual(r, [{ key: "A:1", slug: "合成財經甲1200", show: "1200" }]);
  assert.deepEqual(L.findMisfires(written, null), []);
  // v0.3.35：存檔後 key 換了，但同一節還有同 slug 的已播出列 → 不算誤寫。
  const resaved = L.findMisfires(written, { shows: ["1200"], aired_keys: ["A:9"], aired_slugs: ["1200|合成財經甲1200", "1200|合成財經乙1200"] });
  assert.deepEqual(resaved, []);
});

test("cards the recheck brought back, and manual cards, do not hold a show's divider", () => {
  // v0.3.35，11/19：複查撿回的 1200 卡片寫不出去，1200 一直收不了尾，1400 整節等到 15:05。
  const cards = L.inewsItemsFromSummary(inewsSummary("1200", [
    { slug: "撿回的", key: "R:1", version: "v1", recheck: true },
    { slug: "手動的", key: "R:2", version: "v1" },
    { slug: "等關鍵字", key: "R:3", version: "v1" },
    { slug: "可疑", key: "R:4", version: "v1", hold: "suspect" },
  ]));
  cards[1].inews.manual = true;
  for (const c of cards) { c.included = true; c.matchStatus = "to_cut"; }
  assert.deepEqual([...L.pendingShows(cards, [], new Set())], ["1200"], "等關鍵字的一般稿照樣擋");
  assert.deepEqual([...L.pendingShows(cards, [cards[2]], new Set())], [], "只剩撿回的、手動的、可疑的就不擋");
});

// --- 寫入前重新比對逐則傳入（v0.3.14）---

const field = (slug, extra = {}) => ({
  bucket: "passed", included: true, slug, slug_marker: "", style: "SOT", time: "18:00:00", group: "",
  title: `${slug}標題`, body: `${slug}內文。`, keywords: "#k", ...extra,
});

test("每則稿分開傳給後端，串起來跟原本整串文字一模一樣（含沒有關鍵字、被取消勾選的）", () => {
  const stories = [
    { slug: "甲", inews: { show: "1800" }, f: field("甲") },
    { slug: "乙", inews: { show: "1800" }, f: field("乙", { slug_marker: "(勿上網)", keywords: "" }) },
    { slug: "丙", inews: { show: "1800" }, f: field("丙", { included: false }) },
    { slug: "丁", inews: { show: "1800" }, f: field("丁", { body: "", keywords: "" }) },
  ];
  const textOf = (list) => L.buildOutputText(list.map((i) => i.f));
  const r = L.composeInewsWrite(stories, { lastShow: "1800" }, AFTER, textOf);
  const parts = L.writeParts(r.pieces, (i) => i.slug, textOf);
  assert.equal(parts.map((p) => p.text).join("\n\n"), r.text, "joined parts == the old text");
  assert.deepEqual(parts.map((p) => p.slug), ["甲", "乙", "丁"], "unticked stories are left out");
});

test("分隔線也是獨立的一段，沒有 slug", () => {
  const closed = new Set(["1800"]);
  const textOf = (list) => L.buildOutputText(list.map((i) => i.f));
  const stories = [{ slug: "甲", inews: { show: "1800" }, f: field("甲") }, { slug: "戊", inews: { show: "1900" }, f: field("戊") }];
  const r = L.composeInewsWrite(stories, { lastShow: "1800", closed }, AFTER, textOf);
  const parts = L.writeParts(r.pieces, (i) => i.slug, textOf);
  assert.deepEqual(parts.map((p) => p.slug), ["甲", undefined, "戊"]);
  assert.equal(parts[1].text, "==== 18 ====");
  assert.equal(parts.map((p) => p.text).join("\n\n"), r.text);
});

test("沒有任何內容時 pieces 是空的", () => {
  const r = L.composeInewsWrite([], { lastShow: "" }, AFTER, toText);
  assert.deepEqual(r.pieces, []);
  assert.deepEqual(L.writeParts(undefined, () => "", toText), []);
});

// --- 未知樣式強制審查（v0.3.15）---

test("only new unknown-style iNEWS cards are queued for review, once per version", () => {
  const cards = L.inewsItemsFromSummary(inewsSummary("1200", [
    { slug: "甲", key: "A:1", version: "v1" },
    { slug: "乙", key: "A:2", version: "v1" },
    { slug: "丙", key: "A:3", version: "v1" },
  ]));
  cards[0].bucket = "unknown";
  cards[2].bucket = "unknown";
  const seen = new Set(["A:3|v1"]);
  assert.deepEqual(L.unknownReviewTargets(cards, seen), [{ key: "A:1|v1", id: "inews-A:1" }]);
  // 內容改過（新版本）要重新審查。
  cards[2].inews.version = "v2";
  assert.deepEqual(L.unknownReviewTargets(cards, seen).map((t) => t.key), ["A:1|v1", "A:3|v2"]);
  // 資料夾匯入的卡片（沒有 inews）不跳審查。
  assert.deepEqual(L.unknownReviewTargets([{ bucket: "unknown", id: "entry-0" }], new Set()), []);
});

test("a written story missing from the doc for 3 compares in a row is released for a rewrite", () => {
  // v0.3.32：11/17 淑麗報氣象0822 寫入後從文件消失，工具記得寫過就沒再寫。
  const cards = L.inewsItemsFromSummary(inewsSummary("0800", [
    { slug: "淑麗報氣象0822", key: "W:1", version: "v1" },
    { slug: "還在文件1200", key: "W:2", version: "v1" },
    { slug: "沒寫過0800", key: "W:3", version: "v1" },
  ]));
  const written = new Set(["W:1|v1", "W:2|v1"]);
  cards[0].matchStatus = "to_cut";
  cards[0].matchedLine = null;
  cards[1].matchStatus = "in_doc";
  cards[1].matchedLine = "還在文件1200 sot 08:01:00";
  cards[2].matchStatus = "to_cut";
  let r = L.vanishedWrites(cards, written, new Map(), 3);
  assert.deepEqual(r.release, []);
  assert.deepEqual([...r.streaks], [["W:1|v1", 1]]);
  r = L.vanishedWrites(cards, written, r.streaks, 3);
  assert.deepEqual([...r.streaks], [["W:1|v1", 2]]);
  // 中間有一次找到就重新算。
  cards[0].matchStatus = "in_doc";
  cards[0].matchedLine = "淑麗報氣象0822 LIVE 08:20:41";
  const found = L.vanishedWrites(cards, written, r.streaks, 3);
  assert.deepEqual([...found.streaks], []);
  cards[0].matchStatus = "to_cut";
  cards[0].matchedLine = null;
  r = L.vanishedWrites(cards, written, r.streaks, 3);
  assert.deepEqual(r.release, ["W:1|v1"]);
  assert.deepEqual([...r.streaks], []);
  // 有對到某一行（抓新、有標記、前一天的重播）不算消失。
  cards[0].matchStatus = "removed";
  cards[0].matchedLine = "03 淑麗報氣象0822";
  assert.deepEqual(L.vanishedWrites(cards, written, new Map([["W:1|v1", 2]]), 3).release, []);
});

test("a 重播-style card waits for the compare, then is skipped when today's doc already has the slug", () => {
  // v0.3.31：11/11 合成重播審查1200 樣式「重播」，同 slug 12:01 已經寫過，不該跳審查。
  const cards = L.inewsItemsFromSummary(inewsSummary("1200", [
    { slug: "合成重播審查1200", key: "R:1", version: "v1" },
    { slug: "沒寫過的1200", key: "R:2", version: "v1" },
    { slug: "昨天的稿1200", key: "R:3", version: "v1" },
    { slug: "一般未知1200", key: "R:4", version: "v1" },
  ]));
  for (const c of cards) c.bucket = "unknown";
  for (const c of cards.slice(0, 3)) c.dto[c.kind].style = "重播";
  assert.equal(L.isRerunStyle(cards[0]), true);
  assert.equal(L.isRerunStyle(cards[3]), false);
  // 還沒比對：重播先不排，其他未知樣式照舊。
  assert.deepEqual(L.unknownReviewTargets(cards, new Set()).map((t) => t.key), ["R:4|v1"]);
  // 比對後：今天有 → 略過；今天沒有 → 審查；只有前一天有 → 審查。
  cards[0].matchStatus = "to_cut";
  cards[0].matchedLine = "合成重播審查1200 sot 11:59:53";
  cards[1].matchStatus = "to_cut";
  cards[1].matchedLine = null;
  cards[2].matchStatus = "removed";
  cards[2].matchedLine = "03 昨天的稿1200";
  cards[2].crossDay = true;
  assert.deepEqual(L.unknownReviewTargets(cards, new Set(["R:4|v1"])), [
    { key: "R:1|v1", id: "inews-R:1", skip: true },
    { key: "R:2|v1", id: "inews-R:2" },
    { key: "R:3|v1", id: "inews-R:3" },
  ]);
  // 邏輯同一般 SOT：文件是抓新行、要重抓（不同節）→ 照抓新寫入，不審查。
  cards[0].matchStatus = "keep_refresh";
  cards[0].matchedLine = "(抓新)合成重播審查1200 sot 09:59:53";
  assert.deepEqual(L.unknownReviewTargets([cards[0]], new Set()), [{ key: "R:1|v1", id: "inews-R:1", skip: true, write: true }]);
  // 抓新但同一節（後端判成 in_doc）、或有其他標記 → 略過。
  cards[0].matchStatus = "in_doc";
  cards[0].matchedLine = "(抓新)合成重播審查1200 sot 11:59:53";
  assert.deepEqual(L.unknownReviewTargets([cards[0]], new Set()), [{ key: "R:1|v1", id: "inews-R:1", skip: true }]);
  cards[0].matchStatus = "removed";
  cards[0].matchedLine = "03 合成重播審查1200 sot 11:59:53";
  assert.deepEqual(L.unknownReviewTargets([cards[0]], new Set()), [{ key: "R:1|v1", id: "inews-R:1", skip: true }]);
});

test("a 預錄-style card follows the same rerun rules as 重播 without triggering unknown review", () => {
  const cards = L.inewsItemsFromSummary(inewsSummary("1200", [
    { slug: "合成預錄甲1200", key: "P:1", version: "v1" },
    { slug: "合成預錄新稿1200", key: "P:2", version: "v1" },
    { slug: "合成預錄昨日1200", key: "P:3", version: "v1" },
    { slug: "合成預錄預列1200", key: "P:4", version: "v1" },
  ]));
  for (const c of cards) {
    c.bucket = "unknown";
    c.dto[c.kind].style = "預錄";
  }
  assert.equal(L.isRerunStyle(cards[0]), true);
  assert.equal(L.isRerunStyle({ style: " 預錄 " }), true);
  // 還沒比對：預錄先等比對，不進未知樣式審查。
  assert.deepEqual(L.unknownReviewTargets(cards, new Set()), []);
  // 比對後：今天已有 → 略過不審查；今天沒有／跨日／預列 → 照舊審查。
  cards[0].matchStatus = "in_doc";
  cards[0].matchedLine = "合成預錄甲1200 sot 11:59:53";
  cards[1].matchStatus = "to_cut";
  cards[1].matchedLine = null;
  cards[2].matchStatus = "removed";
  cards[2].matchedLine = "03 合成預錄昨日1200";
  cards[2].crossDay = true;
  cards[3].matchStatus = "keep_refresh";
  cards[3].matchedLine = "(X)合成預錄預列1200\tsot";
  cards[3].prelisted = true;
  assert.deepEqual(L.unknownReviewTargets(cards, new Set()), [
    { key: "P:1|v1", id: "inews-P:1", skip: true },
    { key: "P:2|v1", id: "inews-P:2" },
    { key: "P:3|v1", id: "inews-P:3" },
    { key: "P:4|v1", id: "inews-P:4" },
  ]);
  // 文件是抓新行（非預列）→ 照抓新寫入，不跳審查。
  cards[0].matchStatus = "keep_refresh";
  cards[0].matchedLine = "(抓新)合成預錄甲1200 sot 09:59:53";
  assert.deepEqual(L.unknownReviewTargets([cards[0]], new Set()), [{ key: "P:1|v1", id: "inews-P:1", skip: true, write: true }]);
});

// --- 手動勾選記憶（v0.3.15）---

test("a manual tick survives the next compare, even on 已剔除 and 已在文件中 cards", () => {
  const removed = { status: "removed", matched_line: "(x)甲 短sot" };
  const inDoc = { status: "in_doc", matched_line: "乙 短sot" };
  const toCut = { status: "to_cut", matched_line: null };
  // 沒手動動過：照文件狀態。
  assert.equal(L.decideInclusion(removed, true), false);
  assert.equal(L.decideInclusion(inDoc, true), false);
  assert.equal(L.decideInclusion(toCut, true), true);
  // 手動勾過／取消過：照使用者的。
  assert.equal(L.decideInclusion(removed, false, true), true);
  assert.equal(L.decideInclusion(inDoc, false, true), true);
  assert.equal(L.decideInclusion(toCut, true, false), false);
});

test("a manually ticked 已剔除 card is still never written automatically", () => {
  const [item] = L.inewsItemsFromSummary(inewsSummary("1200", [{ slug: "甲", key: "A:1", version: "v1" }]));
  item.matchStatus = "removed";
  item.keywords = "#k";
  item.userIncluded = true;
  item.included = L.decideInclusion({ status: "removed", matched_line: "(x)甲" }, false, item.userIncluded);
  assert.equal(item.included, true);
  assert.deepEqual(L.autoWriteCandidates([item], new Set(), ""), [], "only the manual button writes it");
});

// --- 手動載入的卡片、TEL（v0.3.15）---

test("a manually loaded card lives only in the show it was loaded in", () => {
  const manual = { id: "inews-M:1", inews: { key: "M:1", version: "v1", show: "0700", manual: true, manualFor: "0900" } };
  const fresh = [{ id: "inews-A:1", inews: { key: "A:1", version: "v1", show: "0900" } }];
  assert.deepEqual(L.keepManualCards(fresh, [manual], "0900").map((i) => i.id), ["inews-A:1", "inews-M:1"]);
  // 換節：不再接回來。
  assert.deepEqual(L.keepManualCards(fresh, [manual], "1000").map((i) => i.id), ["inews-A:1"]);
  // 這一輪的 rundown 也有同一則：以合併結果為準，不重複。
  const same = [{ id: "inews-M:1", inews: { key: "M:1", version: "v1", show: "0900" } }];
  assert.equal(L.keepManualCards(same, [manual], "0900").length, 1);
});

test("a manually loaded story of another show is written at the bottom without a divider", () => {
  const manual = { slug: "手動", inews: { show: "0700", manual: true } };
  const r = L.composeInewsWrite([manual, mk("九點", "0900")], { lastShow: "0900", closed: new Set() }, AFTER, toText);
  assert.equal(r.text, "九點\n\n手動");
  assert.deepEqual(r.held, []);
  assert.deepEqual(r.dividers, []);
});

test("TEL stories get no keywords and are written without waiting for them", () => {
  const items = L.inewsItemsFromSummary(inewsSummary("0900", [
    { slug: "甲", key: "A:1", version: "v1" },
    { slug: "乙", key: "A:2", version: "v1" },
  ]));
  items[0].dto.Passed.style = "TEL";
  items[1].dto.Passed.style = "ＴＥＬ";
  items.forEach((i) => { i.matchStatus = "to_cut"; });
  assert.equal(L.isTelStyle(items[0]), true);
  assert.equal(L.isTelStyle(items[1]), true, "全形也算");
  assert.deepEqual(L.selectKeywordTargets(items, ""), []);
  assert.deepEqual(L.autoWriteCandidates(items, new Set(), "").map((i) => i.id), ["inews-A:1", "inews-A:2"]);
});

// --- 從 app.js 搬過來的寫入判斷（v0.3.44）：每個都看「重開 App 之後」和「換播出日」---

const appSlugOf = (item) => (item.dto[item.kind] ?? item.dto).slug; // 同 app.js 的 slugOf
const START_CFG = { broadcast_day_start: "02:00", write_start: "07:00" };
const at = (hhmm) => L.hhmmToMinutes(hhmm);

test("write start: before 07:00 of the broadcast day nothing is written; 00:00–01:59 still belongs to yesterday", () => {
  assert.equal(L.hhmmToMinutes("07:00"), 420);
  assert.equal(L.hhmmToMinutes(" 7:05 "), 425);
  assert.equal(L.hhmmToMinutes(""), null);
  assert.equal(L.hhmmToMinutes("7點"), null);
  assert.equal(L.broadcastMinute(at("02:00"), "02:00"), 0);
  assert.equal(L.broadcastMinute(at("01:59"), "02:00"), 1439);
  assert.equal(L.isBeforeWriteStart(at("06:59"), START_CFG), true);
  assert.equal(L.isBeforeWriteStart(at("07:00"), START_CFG), false);
  assert.equal(L.isBeforeWriteStart(at("23:30"), START_CFG), false);
  // 換播出日：01:30 還是前一天（照寫）；02:00 新的播出日開始，又回到「還沒到開始時間」。
  assert.equal(L.isBeforeWriteStart(at("01:30"), START_CFG), false);
  assert.equal(L.isBeforeWriteStart(at("02:00"), START_CFG), true);
  // 空白＝不限制；播出日分界寫壞了退回 02:00。
  assert.equal(L.isBeforeWriteStart(at("03:00"), { ...START_CFG, write_start: "" }), false);
  assert.equal(L.isBeforeWriteStart(at("06:00"), { broadcast_day_start: "壞掉", write_start: "07:00" }), true);
  // 重開 App：只看設定（從後端重新讀到的同一份），不靠記憶體裡的狀態。
  const reloaded = JSON.parse(JSON.stringify(START_CFG));
  assert.equal(L.isBeforeWriteStart(at("06:59"), reloaded), true);
  assert.equal(L.writeStartMinute(reloaded), 300);
  assert.equal(L.writeStartMinute({ ...START_CFG, write_start: "" }), null);
});

test("write start per show: 0600 waits, 0700 and the midnight shows of the day before do not, manual cards never wait", () => {
  const card = (show, extra = {}) => ({ inews: { show, ...extra } });
  assert.equal(L.isBeforeWriteStartShow(card("0600"), START_CFG), true);
  assert.equal(L.isBeforeWriteStartShow(card("0700"), START_CFG), false);
  // 換播出日的那幾節：2400（午夜那節）、0100 屬於前一天，照寫。
  assert.equal(L.isBeforeWriteStartShow(card("2400"), START_CFG), false);
  assert.equal(L.isBeforeWriteStartShow(card("0100"), START_CFG), false);
  assert.equal(L.isBeforeWriteStartShow(card("0200"), START_CFG), true);
  assert.equal(L.isBeforeWriteStartShow(card("0600", { manual: true }), START_CFG), false);
  assert.equal(L.isBeforeWriteStartShow(card(""), START_CFG), false);
  assert.equal(L.isBeforeWriteStartShow({}, START_CFG), false);
  assert.equal(L.isBeforeWriteStartShow(card("0600"), { ...START_CFG, write_start: "" }), false);
  // 重開 App：同一張卡、重新讀到的設定，結果一樣。
  assert.equal(L.isBeforeWriteStartShow(card("0600"), JSON.parse(JSON.stringify(START_CFG))), true);
});

test("auto refresh drops pre-start shows once the show moves on (12/01: 0600 cards sat at the bottom all morning)", () => {
  const card = (slug, show, extra = {}) => ({ id: slug, slug, inews: { show, ...extra } });
  const list = [card("合成氣象甲", "0600"), card("專合成早班0600", "0600"), card("手動0600", "0600", { manual: true }), card("合成交通糾紛0730", "0900")];
  const slugs = (xs) => xs.map((x) => x.slug);
  // 換到 0900 之後：0600 的 iNEWS 卡不再帶著，手動載入的照留。
  assert.deepEqual(slugs(L.dropBeforeWriteStartShows(list, START_CFG, "0900")), ["手動0600", "合成交通糾紛0730"]);
  // 正在播 0600：照樣列出（偶爾要手動寫）。
  assert.deepEqual(slugs(L.dropBeforeWriteStartShows(list, START_CFG, "0600")), slugs(list));
  // 沒設開始寫入時間：什麼都不拿掉。
  assert.deepEqual(slugs(L.dropBeforeWriteStartShows(list, { ...START_CFG, write_start: "" }, "0900")), slugs(list));
  // 重開 App：設定重新讀進來，結果一樣。
  assert.deepEqual(slugs(L.dropBeforeWriteStartShows(list, JSON.parse(JSON.stringify(START_CFG)), "0900")), ["手動0600", "合成交通糾紛0730"]);
  assert.deepEqual(L.dropBeforeWriteStartShows(null, START_CFG, "0900"), []);
});

test("divider owed: a closed show's divider is due with no story, and survives a restart only through the saved session", () => {
  const owed = (state, items = [], written = new Set()) => L.isDividerOwed(items, written, state, AFTER, toText);
  const programs = new Map();
  assert.equal(owed({ lastShow: "0800", closed: new Set(["0800"]), programs }), true);
  // 還沒補掃完（沒收尾）、或還沒寫過任何稿：不欠。
  assert.equal(owed({ lastShow: "0800", closed: new Set(), programs }), false);
  assert.equal(owed({ lastShow: "", closed: new Set(["0800"]), programs }), false);
  // 0800 還有稿在等關鍵字：分隔線等它，先不欠。
  const waiting = heldCard("等關鍵字0800", "0800");
  assert.equal(owed({ lastShow: "0800", closed: new Set(["0800"]), programs }, [waiting]), false);
  assert.equal(owed({ lastShow: "0800", closed: new Set(["0800"]), programs }, [waiting], new Set([L.writtenKey(waiting)])), true);
  // 重開 App：沒有存檔的話上一則寫到的節次是空的 → 不知道欠分隔線（v0.3.38 以前就是這樣漏寫）。
  assert.equal(owed({ lastShow: "", closed: new Set(), programs: new Map() }), false);
  // 有存檔、同一個播出日：接回來，照樣欠著。
  const saved = JSON.parse(JSON.stringify(L.writeSessionSnapshot("1120", "0800", new Set(["0800"]), programs)));
  const r = L.restoreWriteSession(saved, { day: "1120", show: "0900", previous_show: "0800" });
  assert.equal(owed({ lastShow: r.lastShow, closed: new Set(r.closed), programs: new Map(r.programs) }), true);
  // 換播出日：前一天的存檔不接 → 不欠前一天的分隔線。
  assert.equal(L.restoreWriteSession(saved, { day: "1121", show: "0600" }), null);
});

test("prelist: read once per broadcast day; a restart reads again, a new day reads again", () => {
  assert.equal(L.needsPrelist(true, "1120", ""), true);
  assert.equal(L.needsPrelist(true, "1120", "1120"), false);
  assert.equal(L.needsPrelist(false, "1120", ""), false);
  assert.equal(L.needsPrelist(true, "", ""), false);
  // 換播出日：昨天補過不算今天。
  assert.equal(L.needsPrelist(true, "1121", "1120"), true);
  // 重開 App：記憶體裡的「補過了」沒了，再讀一次（後端寫入當下會再確認今天段落是不是還空著）。
  assert.equal(L.needsPrelist(true, "1120", ""), true);

  const out = [heldCard("早安預列0600", "0600"), heldCard("一般0600", "0600")];
  const lines = L.applyPrelist([{ slug: " 早安預列0600 ", style: "SOT" }, { slug: "空樣式", style: "" }], out, appSlugOf);
  assert.deepEqual(lines, ["(X) 早安預列0600 \tSOT", "(X)空樣式"]);
  assert.equal(out[0].prelisted, true, "前後空白不算");
  assert.equal(out[1].prelisted, undefined);
  assert.deepEqual(L.applyPrelist([], out, appSlugOf), []);
});

test("auto write bookkeeping: a written version is never fresh again this session; after a restart only the doc compare holds it back", () => {
  const rec = () => ({ writtenKeys: new Set(), writtenSlugs: new Set(), writtenStories: new Map(), writtenPrints: new Set() });
  const [card] = L.inewsItemsFromSummary(inewsSummary("0800", [{ slug: "甲0800", key: "A:1", version: "v1" }]));
  card.matchStatus = "to_cut";
  card.keywords = "#甲";
  const r = rec();
  assert.deepEqual(L.freshForWrite([card], r.writtenKeys, r.writtenSlugs, appSlugOf), [card]);
  L.recordAutoWrite([card], r, appSlugOf);
  assert.ok(r.writtenKeys.has("A:1|v1"));
  assert.ok(r.writtenSlugs.has("甲0800") && r.writtenSlugs.has("甲0800|v1"));
  assert.deepEqual(r.writtenStories.get("A:1"), { slug: "甲0800", show: "0800" });
  assert.equal(r.writtenPrints.size, 1);
  assert.equal(card.included, false);
  assert.equal(card.defaultIncluded, false);
  assert.equal(card.alreadyInDoc, true);
  assert.deepEqual(L.freshForWrite([card], r.writtenKeys, r.writtenSlugs, appSlugOf), []);
  // 同一版本換了 key（iNEWS 存檔）：slug｜版本還認得。
  const [rekeyed] = L.inewsItemsFromSummary(inewsSummary("0800", [{ slug: "甲0800", key: "A:9", version: "v1" }]));
  assert.deepEqual(L.freshForWrite([rekeyed], r.writtenKeys, r.writtenSlugs, appSlugOf), []);
  // 重開 App：這些集合只在記憶體（內容指紋另外存檔），新卡片又是「新的」，靠比對文件擋。
  const restarted = rec();
  const [again] = L.inewsItemsFromSummary(inewsSummary("0800", [{ slug: "甲0800", key: "A:1", version: "v1" }]));
  assert.deepEqual(L.freshForWrite([again], restarted.writtenKeys, restarted.writtenSlugs, appSlugOf), [again]);
  // 換播出日：明天同一個 slug 的新版本照寫。
  const [tomorrow] = L.inewsItemsFromSummary(inewsSummary("0800", [{ slug: "甲0800", key: "B:1", version: "v7" }]));
  assert.deepEqual(L.freshForWrite([tomorrow], r.writtenKeys, r.writtenSlugs, appSlugOf), [tomorrow]);
});

test("a manual write records the same as the auto write (v0.3.44): a re-keyed same version is not fresh again", () => {
  const r = { writtenKeys: new Set(), writtenSlugs: new Set(), writtenStories: new Map(), writtenPrints: new Set() };
  const [card] = L.inewsItemsFromSummary(inewsSummary("0800", [{ slug: "乙0800", key: "A:2", version: "v1" }]));
  card.userIncluded = true;
  L.recordAutoWrite([card], r, appSlugOf);
  assert.equal(L.recordManualWrite, undefined, "手動、自動只剩一套記錄");
  assert.ok(r.writtenSlugs.has("乙0800|v1"), "手動寫入也記 slug｜版本");
  assert.deepEqual(r.writtenStories.get("A:2"), { slug: "乙0800", show: "0800" }, "手動寫入也進疑似誤寫的比對");
  assert.equal(card.userIncluded, undefined);
  assert.equal(card.included, false);
  assert.equal(card.alreadyInDoc, true);
  // 以前手動寫完、iNEWS 存檔換了 key，同一版本在寫入前那道擋不住。
  const [rekeyed] = L.inewsItemsFromSummary(inewsSummary("0800", [{ slug: "乙0800", key: "A:7", version: "v1" }]));
  assert.deepEqual(L.freshForWrite([rekeyed], r.writtenKeys, r.writtenSlugs, appSlugOf), []);
});

test("recordAutoWrite skips dropped items from own-written state so next round logs [別台寫入]", () => {
  const rec = { writtenKeys: new Set(), writtenSlugs: new Set(), writtenStories: new Map(), writtenPrints: new Set() };
  const [droppedItem, keptItem] = L.inewsItemsFromSummary(
    inewsSummary("1800", [
      { slug: "合成搶寫甲1800", key: "A:1", version: "v1" },
      { slug: "合成自寫乙1800", key: "A:2", version: "v1" },
    ])
  );
  droppedItem.time = "18:31:44";
  keptItem.time = "18:32:10";
  for (const item of [droppedItem, keptItem]) {
    item.matchStatus = "to_cut";
    item.keywords = "#焦點";
  }
  const actual = L.recordAutoWrite([droppedItem, keptItem], rec, appSlugOf, ["==== 18 ====", "合成搶寫甲1800"]);
  assert.deepEqual(actual.map(appSlugOf), ["合成自寫乙1800"]);
  // 兩則 UI 狀態皆標為已在文件、取消勾選
  assert.equal(droppedItem.alreadyInDoc, true);
  assert.equal(droppedItem.included, false);
  assert.equal(keptItem.alreadyInDoc, true);
  assert.equal(keptItem.included, false);
  // 被寫入前重比對濾掉的稿不進本台自寫紀錄，僅實際寫入的進紀錄
  assert.equal(rec.writtenKeys.has("A:1|v1"), false);
  assert.equal(rec.writtenSlugs.has("合成搶寫甲1800"), false);
  assert.equal(rec.writtenStories.has("A:1"), false);
  assert.equal(rec.writtenPrints.has(L.contentPrint(droppedItem)), false);
  assert.equal(rec.writtenKeys.has("A:2|v1"), true);
  assert.equal(rec.writtenSlugs.has("合成自寫乙1800"), true);
  assert.equal(rec.writtenPrints.has(L.contentPrint(keptItem)), true);
  // 下一輪比對看到兩則都在文件裡時，被濾掉那則仍會正確產生 [別台寫入]，本台自寫的不重複記
  droppedItem.matchStatus = "in_doc";
  droppedItem.docInShow = true;
  keptItem.matchStatus = "in_doc";
  keptItem.docInShow = true;
  const loggedSlugs = new Set();
  const res = L.collectOtherWritten([droppedItem, keptItem], {
    writtenStories: rec.writtenStories,
    writtenSlugs: rec.writtenSlugs,
    writtenPrints: rec.writtenPrints,
    loggedSlugs,
    slugOf: appSlugOf,
    timeOf: (i) => i.time ?? "",
  });
  assert.deepEqual(res.entries.map((e) => e.slug), ["合成搶寫甲1800"]);
  assert.equal(res.logLine, "[別台寫入] 已在文件、不是這台寫的：1 則（合成搶寫甲1800）｜播出 18:31:44");
});

test("a story released for rewrite is fresh again, so its show can close (11/21 1400 stall, v0.3.45)", () => {
  const rec = { writtenKeys: new Set(), writtenSlugs: new Set(), writtenStories: new Map(), writtenPrints: new Set() };
  // 12:03 寫了 1200 的 (寰)合成國際1100。
  const [old] = L.inewsItemsFromSummary(inewsSummary("1200", [{ slug: "(寰)合成國際1100", key: "A:1", version: "v1" }]));
  old.matchStatus = "to_cut";
  old.keywords = "#國際";
  L.recordAutoWrite([old], rec, appSlugOf);
  // 12:45 文件裡連續 3 次找不到 → [重寫]。
  L.releaseForRewrite("A:1|v1", old, rec, appSlugOf);
  assert.equal(L.isPendingWrite(old, rec.writtenKeys), true);
  // 以前 writtenSlugs 還留著「slug｜版本」，這裡會是 []：寫入前默默濾掉、也不記紀錄。
  assert.deepEqual(L.freshForWrite([old], rec.writtenKeys, rec.writtenSlugs, appSlugOf), [old]);
  // 14:05 補掃 1200 完：1400 的稿跟 1200 那則一起寫，1200 收得了尾，1400 不再被擋。
  const [next] = L.inewsItemsFromSummary(inewsSummary("1400", [{ slug: "合成國道1400", key: "B:1", version: "v1" }]));
  next.matchStatus = "to_cut";
  next.keywords = "#國道";
  const fresh = L.freshForWrite([old, next], rec.writtenKeys, rec.writtenSlugs, appSlugOf);
  const plan = L.composeInewsWrite(
    fresh,
    { lastShow: "1200", closed: new Set(["1200"]), pending: L.pendingShows([old, next], fresh, rec.writtenKeys), programs: new Map() },
    { format: "==== {hh} ====", position: "before" },
    (g) => g.map(appSlugOf).join("\n")
  );
  assert.deepEqual(plan.held, []);
  assert.deepEqual(plan.written.map(appSlugOf), ["(寰)合成國際1100", "合成國道1400"]);
  assert.deepEqual(plan.dividers, ["==== 14 ===="]);
  // 重開 App 之後：集合都是空的，本來就不會擋（14:18 重開後就寫了）。
  assert.deepEqual(L.freshForWrite([old], new Set(), new Set(), appSlugOf), [old]);
});

test("the [驗證] line names what the slug|version guard dropped and whether the content print knew it (v0.3.46)", () => {
  const rec = { writtenKeys: new Set(), writtenSlugs: new Set(), writtenStories: new Map(), writtenPrints: new Set() };
  const mk = (slug, key) => {
    const [c] = L.inewsItemsFromSummary(inewsSummary("0900", [{ slug, key, version: "v1" }]));
    c.matchStatus = "to_cut";
    c.keywords = "#x";
    return c;
  };
  const a = mk("合成甲0900", "A:1");
  const b = mk("合成乙0900", "B:1");
  L.recordAutoWrite([a, b], rec, appSlugOf);
  // iNEWS 換了 key、卡片重建：版本 key 不同，slug｜版本相同 → 被擋。
  const a2 = mk("合成甲0900", "A:9");
  const b2 = mk("合成乙0900", "B:9");
  rec.writtenPrints.delete(L.contentPrint(b2)); // 假設乙的指紋沒記到
  const c = mk("合成丙0900", "C:1");
  const ready = [a2, b2, c];
  const fresh = L.freshForWrite(ready, rec.writtenKeys, rec.writtenSlugs, appSlugOf);
  assert.deepEqual(fresh, [c]);
  assert.equal(
    L.slugGuardReport(ready, fresh, rec.writtenPrints, appSlugOf),
    "[驗證] slug｜版本擋下 2 則：合成甲0900（指紋也認得）、合成乙0900（指紋認不出）"
  );
  // 沒擋任何稿：不記。
  assert.equal(L.slugGuardReport([c], [c], rec.writtenPrints, appSlugOf), "");
  // 重開 App 之後：集合都空，什麼都不擋，也不記。
  assert.equal(L.slugGuardReport(ready, L.freshForWrite(ready, new Set(), new Set(), appSlugOf), new Set(), appSlugOf), "");
});

test("prelist is marked done only after the write succeeds (v0.3.44)", () => {
  // 第一次寫入讀了預列清單，但寫入沒成（未就緒）：維持沒補過，下一輪還會再讀。
  let done = "";
  assert.equal(L.needsPrelist(true, "1120", done), true);
  done = L.prelistDoneAfterWrite(done, "1120", false);
  assert.equal(done, "");
  assert.equal(L.needsPrelist(true, "1120", done), true, "沒寫成 → 下一輪再補");
  // 寫成了才記補過。
  done = L.prelistDoneAfterWrite(done, "1120", true);
  assert.equal(L.needsPrelist(true, "1120", done), false);
  // 這次沒讀預列（例如文件已經有今天的內容）：寫入成功也不改。
  assert.equal(L.prelistDoneAfterWrite("1119", "", true), "1119");
  // 換播出日：前一天補過不算今天。
  assert.equal(L.needsPrelist(true, "1121", done), true);
  // 文件裡已經有今天的內容（含別人先補的預列）：比對說不需要補，就不讀。
  assert.equal(L.needsPrelist(false, "1121", ""), false);
});

test("roundLateNote: a round starting over a minute late leaves a line (12/14 24-minute silent gap)", () => {
  const due = new Date(2026, 11, 14, 13, 18, 26).getTime();
  assert.equal(L.roundLateNote(due, due + 2_000), "");
  assert.equal(L.roundLateNote(due, due + 60_000), "");
  const line = L.roundLateNote(due, due + 24 * 60_000);
  assert.match(line, /^\[延遲\] 自動刷新這一輪晚了 24 分鐘才開始（排定 13:18:26）/);
});

test("log note, held text, note-once and the not-ready marker", () => {
  const w = [heldCard("甲0900", "0900"), heldCard("乙0900", "0900")];
  assert.equal(L.writeLogNote(w, ["==== 08 ===="], "==========1120==========", appSlugOf),
    "2 則（甲0900、乙0900）｜分隔線 ==== 08 ====｜日期分隔線 ==========1120==========");
  assert.equal(L.writeLogNote([], [], "", appSlugOf), "0 則");
  // 換播出日的第一次寫入會帶日期分隔線；同一天之後就不帶。
  assert.equal(L.writeLogNote(w.slice(0, 1), [], "", appSlugOf), "1 則（甲0900）");
  // 播出時間跟 slug 同順序附在最後（12/14 工具暫停 24 分鐘後補寫，剪輯靠它找播出位置）；讀不到的寫 -
  const times = { 甲0900: "09:22:16", 乙0900: "" };
  assert.equal(L.writeLogNote(w, [], "", appSlugOf, (i) => times[appSlugOf(i)]),
    "2 則（甲0900、乙0900）｜播出 09:22:16、-");
  assert.equal(L.writeLogNote(w, [], "", appSlugOf, () => ""), "2 則（甲0900、乙0900）");
  assert.equal(L.heldText(w, "0800", 10), "2 則 0900 的稿等 0800 節延遲補掃完成、寫完分隔線後再寫入（換節次後 10 分鐘）。");

  const last = new Map();
  assert.equal(L.noteChange(last, "confirm", "[等待確認] A"), "[等待確認] A");
  assert.equal(L.noteChange(last, "confirm", "[等待確認] A"), "", "一樣的不再記");
  assert.equal(L.noteChange(last, "other", "[等待確認] A"), "[等待確認] A", "不同種類各記各的");
  assert.equal(L.noteChange(last, "confirm", ""), "", "解除不記");
  assert.equal(L.noteChange(last, "confirm", "[等待確認] A"), "[等待確認] A", "解除後再發生會再記");
  // 重開 App：記憶是空的，同一個狀況會再記一次（紀錄裡看得到重開後還卡著）。
  assert.equal(L.noteChange(new Map(), "confirm", "[等待確認] A"), "[等待確認] A");

  assert.equal(L.isCollabNotReady("Error: [未就緒] 協作工具還在載入"), true);
  assert.equal(L.isCollabNotReady(new Error("逾時")), false);
  assert.equal(L.COLLAB_NOT_READY, "[未就緒]");
});

// --- 改版狀態列：只是顯示，但開關、倒數、沒寫過的樣子要對 ---

test("status bar shows ON AIR only while auto refresh runs and a show is known", () => {
  const now = new Date(2026, 10, 21, 17, 53, 2);
  const at = now.getTime();
  const live = L.statusBarView({ now, auto: true, show: "1800", nextRoundAt: at + 42000, lastWrite: { at: at - 32000, count: 4 } });
  assert.deepEqual(live, { clock: "17:53:02", tally: "ON AIR 1800", live: true, next: "0:42", lastWrite: "17:52:30 · 4 則", hideLastWrite: false });

  const off = L.statusBarView({ now, auto: false, show: "1800", nextRoundAt: at + 42000, lastWrite: null });
  assert.equal(off.live, false);
  assert.equal(off.tally, "1800・自動刷新關閉");
  assert.equal(off.next, "—", "no countdown while auto refresh is off, even if a stale timer time is left");
  assert.equal(off.lastWrite, "—");
  assert.equal(off.hideLastWrite, false);

  assert.equal(L.statusBarView({ now, auto: true, show: "", nextRoundAt: null, lastWrite: null }).tally, "連線 iNEWS 中");
  assert.equal(L.statusBarView({ now, auto: true, show: "1800", nextRoundAt: at - 5000, lastWrite: null }).next, "0:00", "an overdue round never counts negative");
});

test("the editor panel opens on the first story that will still be written, not one already in the doc", () => {
  const items = [
    { id: "a", included: false, alreadyInDoc: true },
    { id: "b", included: true, alreadyInDoc: true },
    { id: "c", included: true, alreadyInDoc: false },
  ];
  assert.equal(L.defaultSelection(items), "c");
  assert.equal(L.defaultSelection([{ id: "x", included: false }]), "x", "nothing pending: first row");
  assert.equal(L.defaultSelection([]), null);
});

test("row look: ready-to-write gets the arrow and matches the funnel, written is white, marked 70%, the rest 35%", () => {
  const out = { bucket: "passed", included: true, matchStatus: "to_cut" };
  const inDoc = { bucket: "passed", included: false, alreadyInDoc: true };
  const marked = { bucket: "passed", included: false, matchStatus: "removed" };
  const refresh = { bucket: "passed", included: true, matchStatus: "keep_refresh" };
  const rescued = { bucket: "filtered", included: true };
  const filtered = { bucket: "filtered", included: false };
  const unknown = { bucket: "unknown", included: false };
  const unticked = { bucket: "passed", included: false, matchStatus: "to_cut" };
  assert.deepEqual(
    [out, inDoc, marked, refresh, rescued, filtered, unknown, unticked].map(L.rowTone),
    ["out", "written", "removed", "out", "out", "dim", "dim", "dim"],
  );
  // 準備寫入（有箭頭）的數量＝漏斗的「N 則寫入」。
  const all = [out, inDoc, marked, refresh, rescued, filtered, unknown, unticked];
  assert.equal(all.filter((i) => L.rowTone(i) === "out").length, L.computeFunnel(all).outgoing);
});

// v0.3.55（使用者 11/28）：11/22 合成專題刪除1600 有人刪了三次、工具三次寫回去。已經推上伺服器才消失的
// 當作有人刪掉，不重寫；從沒推上去就消失的（11/17 淑麗報氣象，同步弄丟）照舊重寫。
test("a write that vanishes after it synced is treated as deleted, not rewritten (v0.3.55)", () => {
  const cards = L.inewsItemsFromSummary(inewsSummary("1600", [
    { slug: "有人刪掉1600", key: "D:1", version: "v1" },
    { slug: "同步弄丟1600", key: "D:2", version: "v1" },
  ]));
  const written = new Set(["D:1|v1", "D:2|v1"]);
  const sync = { writtenAt: new Map(), synced: new Set(), deleted: new Set(), deletedSlugs: new Set() };
  L.noteWriteTimes(cards, 1_000_000, sync, appSlugOf);
  // 寫完那一輪：兩則都在文件裡。D:1 之後推送成功、又看到已同步；D:2 一直沒推上去。
  for (const c of cards) {
    c.matchStatus = "in_doc";
    c.matchedLine = `${appSlugOf(c)} SOT 16:10:00`;
  }
  assert.deepEqual(L.confirmSynced(cards, sync, { syncedAt: 1_000_500, pushedAt: 0 }), []); // 舊守門員或還沒推送：不確認
  assert.deepEqual(L.confirmSynced(cards, sync, { syncedAt: 1_002_000, pushedAt: 1_001_000 }), []); // 推送後「已同步」不到 3 秒
  assert.deepEqual(L.confirmSynced(cards, sync, { syncedAt: 1_004_000, pushedAt: 1_001_000 }), ["D:1|v1", "D:2|v1"]);
  sync.synced.delete("D:2|v1"); // D:2 當作從沒確認過（同步弄丟的情境）
  // 之後兩則都從文件消失 3 輪。
  for (const c of cards) {
    c.matchStatus = "to_cut";
    c.matchedLine = null;
  }
  let r = { streaks: new Map() };
  for (let n = 0; n < 3; n++) r = L.vanishedWrites(cards, written, r.streaks, 3, { ...sync, slugOf: appSlugOf });
  assert.deepEqual(r.deleted, ["D:1|v1"]);
  assert.deepEqual(r.release, ["D:2|v1"]);
  // 判成刪除之後不再計數、不再判一次。
  sync.deleted.add("D:1|v1");
  sync.deletedSlugs.add("有人刪掉1600");
  r = L.vanishedWrites(cards, written, new Map([["D:1|v1", 2]]), 3, { ...sync, slugOf: appSlugOf });
  assert.deepEqual(r.deleted, []);
  assert.equal(r.streaks.has("D:1|v1"), false);
  // 沒帶 sync（舊呼叫）照舊重寫。
  assert.deepEqual(L.vanishedWrites(cards, written, new Map([["D:1|v1", 2]]), 3).release, ["D:1|v1"]);
});

test("a write is only confirmed once the line is in the doc (v0.3.55)", () => {
  const [card] = L.inewsItemsFromSummary(inewsSummary("1600", [{ slug: "還沒出現1600", key: "C:1", version: "v1" }]));
  const sync = { writtenAt: new Map(), synced: new Set(), deleted: new Set(), deletedSlugs: new Set() };
  L.noteWriteTimes([card], 1_000_000, sync, appSlugOf);
  card.matchStatus = "to_cut";
  card.matchedLine = null;
  assert.deepEqual(L.confirmSynced([card], sync, { syncedAt: 1_009_000, pushedAt: 1_001_000 }), []);
  // 推送時間早於寫入（推的是前一次的東西）也不算。
  card.matchStatus = "in_doc";
  card.matchedLine = "還沒出現1600 SOT 16:00:00";
  assert.deepEqual(L.confirmSynced([card], sync, { syncedAt: 1_009_000, pushedAt: 999_000 }), []);
  assert.deepEqual(L.confirmSynced([card], sync, { syncedAt: 1_009_000, pushedAt: 1_001_000 }), ["C:1|v1"]);
});

test("a deleted slug stays unwritten under a new key, a restart, until someone writes it by hand (v0.3.55)", () => {
  const sync = { writtenAt: new Map(), synced: new Set(), deleted: new Set(["D:1|v1"]), deletedSlugs: new Set(["有人刪掉1600"]) };
  // iNEWS 換了 key、內容也改了：同一個 slug 照樣不自動寫，卡片標「被刪除」。
  const [renewed, other, refresh] = L.inewsItemsFromSummary(inewsSummary("1600", [
    { slug: "有人刪掉1600", key: "D:9", version: "v2" },
    { slug: "別則1600", key: "O:1", version: "v1" },
    { slug: "有人刪掉1600", key: "D:8", version: "v1" },
  ]));
  for (const c of [renewed, other]) {
    c.matchStatus = "to_cut";
    c.included = true;
  }
  refresh.matchStatus = "keep_refresh"; // 文件裡打了「抓新」：照常重貼
  refresh.included = true;
  assert.deepEqual(L.holdDeleted([renewed, other, refresh], sync.deletedSlugs, appSlugOf), [renewed]);
  assert.equal(renewed.included, false);
  assert.equal(L.matchLabelOf(renewed), "被刪除");
  assert.equal(other.included, true);
  assert.equal(refresh.included, true);
  // 使用者自己勾了：不擋。
  renewed.userIncluded = true;
  renewed.included = true;
  assert.deepEqual(L.holdDeleted([renewed], sync.deletedSlugs, appSlugOf), []);
  // 重開 App：存檔帶著被刪除的 slug；內容指紋認回的 key 沒有寫入時間、不算已同步，
  // 但 slug 在被刪除清單裡，消失也不重寫。
  const saved = JSON.parse(JSON.stringify(L.writeSessionSnapshot("1122", "1600", new Set(), new Map(), new Set(), sync.deletedSlugs)));
  const restored = L.restoreWriteSession(saved, { day: "1122", show: "1600" });
  assert.deepEqual(restored.deleted, ["有人刪掉1600"]);
  const after = { writtenAt: new Map(), synced: new Set(), deleted: new Set(), deletedSlugs: new Set(restored.deleted) };
  const [adopted] = L.inewsItemsFromSummary(inewsSummary("1600", [{ slug: "有人刪掉1600", key: "D:1", version: "v1" }]));
  adopted.matchStatus = "to_cut";
  adopted.matchedLine = null;
  const r = L.vanishedWrites([adopted], new Set(["D:1|v1"]), new Map([["D:1|v1", 2]]), 3, { ...after, slugOf: appSlugOf });
  assert.deepEqual(r.release, []);
  // 手動補寫：被刪除作廢，之後重新確認。
  adopted.deletedFromDoc = true;
  L.noteWriteTimes([adopted], 2_000_000, after, appSlugOf);
  assert.equal(after.deletedSlugs.has("有人刪掉1600"), false);
  assert.equal(adopted.deletedFromDoc, undefined);
  assert.equal(after.writtenAt.get("D:1|v1"), 2_000_000);
});

// v0.3.56（使用者 11/28）：搜尋 rundown 載入後沒有自動勾選，要自己在表格裡找出來勾（13:42 296蔡英文投票sou）。
test("loading a story that already has a card ticks that card instead of just saying so (v0.3.56)", () => {
  const [auto] = L.inewsItemsFromSummary(inewsSummary("1200", [{ slug: "296投票sou", key: "S:1", version: "v1" }]));
  auto.bucket = "failed"; // 樣式空白：解析失敗，預設不勾
  auto.included = false;
  auto.defaultIncluded = false;
  // 搜尋紀錄存的是舊 key：用「節次｜slug」也認得出是同一則。
  const [loaded] = L.inewsItemsFromSummary(inewsSummary("1200", [{ slug: "296投票sou", key: "S:0", version: "v0" }]));
  assert.equal(L.findLoadedCard([auto], loaded), auto);
  L.tickManualLoad(auto);
  assert.equal(auto.included, true);
  assert.equal(auto.userIncluded, true);
  assert.equal(L.decideInclusion({ status: "to_cut" }, auto.defaultIncluded, auto.userIncluded), true);
  // 別節同 slug、或沒有 slug 的不算同一則。
  const [other] = L.inewsItemsFromSummary(inewsSummary("1800", [{ slug: "296投票sou", key: "S:2", version: "v1" }]));
  assert.equal(L.findLoadedCard([other], loaded), undefined);
  assert.equal(L.findLoadedCard([{ id: "x", inews: { show: "1200" }, dto: {} }], { id: "y", inews: { show: "1200" }, dto: {} }), undefined);
});

test("a manually loaded card keeps its tick when iNEWS sends a new version or key (v0.3.56)", () => {
  const [manual] = L.inewsItemsFromSummary(inewsSummary("1200", [{ slug: "手動那則1200", key: "M:1", version: "v1" }]));
  manual.inews.manual = true;
  manual.inews.manualFor = "1200";
  L.tickManualLoad(manual);
  // 下一輪 rundown 裡同一則換了版本（同 key）、或換了 key：新卡片預設不勾。
  for (const [key, version] of [["M:1", "v2"], ["M:9", "v1"]]) {
    const fresh = L.inewsItemsFromSummary(inewsSummary("1200", [{ slug: "手動那則1200", key, version }]));
    fresh[0].included = false;
    fresh[0].defaultIncluded = false;
    const merged = L.keepManualCards(L.mergeInewsItems([manual], fresh, new Set()), [manual], "1200");
    assert.equal(merged.length, 1, `${key}|${version} 不重複`);
    assert.equal(merged[0].included, true, `${key}|${version} 勾選接過來`);
    assert.equal(merged[0].userIncluded, true);
    assert.equal(merged[0].inews.manual, true);
  }
  // 使用者自己取消勾選的，也照使用者的。
  manual.userIncluded = false;
  manual.included = false;
  const fresh = L.inewsItemsFromSummary(inewsSummary("1200", [{ slug: "手動那則1200", key: "M:9", version: "v1" }]));
  const merged = L.mergeInewsItems([manual], fresh, new Set());
  assert.equal(merged.find((i) => i.id === fresh[0].id).included, false);
});

// --- 剪輯頁（剪輯頁_規格.md §4）---

const cutState = {
  "合成甲0700": { status: "已剪輯", show: "0700", written: "07:10:00", check: "對上", tape_file: "a.mxf" },
  "合成乙0700": { status: "已剪輯", show: "0700", written: "07:30:00", check: "對不上", tape_file: "b.mxf" },
  "合成氣象0722": { status: "已剪輯", show: "0700", written: "07:21:33", check: "", tape_file: "" },
  "合成丙0800": { status: "不出片", show: "0800", written: "08:05:00", reason: "標題條太像" },
  "合成電話0800": { status: "不處理", show: "0800", written: "08:20:00", reason: "類型 TEL" },
  "合成丁0800": { status: "等待中", show: "0800", written: "08:40:00" },
  "合成無節次": { status: "已剪輯", show: "", written: "09:00:00", check: "對上", tape_file: "c.mxf" },
};

test("cut list: newest show on top, newest write on top within a show, dividers between shows", () => {
  const rows = L.cutRows(cutState, {}, {});
  const flat = rows.map((r) => (r.type === "divider" ? `==${r.hour}==` : r.slug));
  assert.deepEqual(flat, [
    "==08==", "合成丁0800", "合成丙0800",
    "==07==", "合成乙0700", "合成氣象0722", "合成甲0700",
    "====", "合成無節次",
  ]);
});

test("cut list: within a show, rows go by air time (clip start), so a late write does not jump ahead", () => {
  // 晚寫入：合成晚寫 19:19 播（start 69541）、19:26 才寫入；合成早播 19:16 播、19:15 寫入；合成等待 還沒剪，用寫入時間
  const state = {
    "合成早播1800": { status: "已剪輯", show: "1800", written: "19:15:36", start: 69380.2, check: "對上", tape_file: "a.mxf" },
    "合成晚寫1800": { status: "已剪輯", show: "1800", written: "19:26:21", start: 69661.8, check: "對上", tape_file: "b.mxf" },
    "合成後播1800": { status: "已剪輯", show: "1800", written: "19:24:47", start: 69900.0, check: "對上", tape_file: "c.mxf" },
    "合成等待1800": { status: "等待中", show: "1800", written: "19:29:24" },
  };
  const flat = L.cutRows(state, {}, {}).filter((r) => r.type === "row").map((r) => r.slug);
  assert.deepEqual(flat, ["合成等待1800", "合成後播1800", "合成晚寫1800", "合成早播1800"]);
  assert.equal(L.cutAiredAt({ written: "24:02:14" }), 86534);
  assert.equal(L.cutAiredAt({}), -1);
});

test("cut label: a held draft (re-air of yesterday's story) is pending until 對, then waits for the clip", () => {
  const rec = { status: "已剪輯", show: "0700", written: "07:20:00", start: 26400, end: 26500, check: "對上", hold: true, output: "" };
  assert.deepEqual(L.cutLabel(rec, null), { text: "草稿未出片", kind: "pending" });
  assert.deepEqual(L.cutLabel(rec, { verdict: "對" }), { text: "等出片", kind: "wait" });
  assert.deepEqual(L.cutLabel({ ...rec, output: "E:/x.mp4" }, { verdict: "對" }), { text: "已確認", kind: "reviewed" });
});

test("cut timeline for 不出片: a rough range people can cut by hand, and 移到 a typed time (12/14)", () => {
  // 不出片、沒有起訖：從寫入時間開始、長度用帶長；沒拖過起訖也能送出
  const noclip = { status: "不出片", written: "13:42:48", tape_seconds: 105.81 };
  const e = L.cutEditForRecord(noclip);
  assert.equal(e.origin, 13 * 3600 + 42 * 60 + 48);
  assert.equal(e.rough, true);
  assert.equal(L.cutEdited(e), true);
  assert.equal(Math.round((e.outF + 1) * L.CUT_FRAME), 106);
  // 有自動猜的位置就從那裡；沒帶長用 90 秒
  assert.equal(L.cutEditForRecord({ status: "不出片", written: "13:42:48", guess: 48000 }).origin, 48000);
  assert.equal(Math.round((L.cutEditForRecord({ status: "不出片", written: "13:42:48" }).outF + 1) * L.CUT_FRAME), 90);
  // 等待中與不處理皆允許預設範圍手動定位介入；有成品的照舊
  const waiting = L.cutEditForRecord({ status: "等待中", written: "13:42:48" });
  assert.ok(waiting);
  assert.equal(waiting.origin, 13 * 3600 + 42 * 60 + 48);
  assert.equal(waiting.rough, true);
  assert.equal(Math.round((waiting.outF + 1) * L.CUT_FRAME), 90);
  assert.equal(L.cutEditForRecord({ status: "等待中", written: "" }), null);
  const skipped = L.cutEditForRecord({ status: "不處理", written: "19:25:33" });
  assert.ok(skipped);
  assert.equal(skipped.origin, 19 * 3600 + 25 * 60 + 33);
  assert.equal(skipped.rough, true);
  assert.equal(Math.round((skipped.outF + 1) * L.CUT_FRAME), 90);
  assert.equal(L.cutEditForRecord({ status: "不處理", written: "" }), null);
  assert.equal(L.cutEditForRecord({ status: "已剪輯", start: 100, end: 200 }).rough, undefined);
  // 移到 13:22:16：長度不變，算要送出
  const moved = L.cutEditMoveTo(e, L.cutParseClock("13:22:16"));
  assert.equal(moved.origin, 13 * 3600 + 22 * 60 + 16);
  assert.equal(moved.outF, e.outF);
  assert.equal(L.cutRequestOf(moved).start, 13 * 3600 + 22 * 60 + 16);
  assert.equal(L.cutParseClock("132216"), 48136);
  assert.equal(L.cutParseClock("13:22"), 48120);
  assert.equal(L.cutParseClock("24:05:00"), 86700);
  assert.equal(L.cutParseClock("13:72:00"), null);
  assert.equal(L.cutParseClock("abc"), null);
});

test("cut list: 不處理 is hidden unless asked for; filters keep only their kind", () => {
  assert.ok(!L.cutRows(cutState, {}, {}).some((r) => r.slug === "合成電話0800"));
  assert.ok(L.cutRows(cutState, {}, { showSkipped: true }).some((r) => r.slug === "合成電話0800"));
  const pending = L.cutRows(cutState, {}, { filter: "pending" }).filter((r) => r.type === "row").map((r) => r.slug);
  assert.deepEqual(pending, ["合成乙0700", "合成氣象0722"]);
  const noclip = L.cutRows(cutState, {}, { filter: "noclip" }).filter((r) => r.type === "row").map((r) => r.slug);
  assert.deepEqual(noclip, ["合成丙0800"]);
});

test("cut label: no 2B tape or tail frame missing is 待確認; any hand review is 已確認", () => {
  assert.equal(L.cutLabel(cutState["合成甲0700"]).kind, "done");
  assert.equal(L.cutLabel(cutState["合成乙0700"]).kind, "pending");
  assert.equal(L.cutLabel(cutState["合成氣象0722"]).kind, "pending");
  assert.equal(L.cutLabel(cutState["合成乙0700"], { verdict: "對" }).kind, "reviewed");
  assert.equal(L.cutLabel({ ...cutState["合成甲0700"], check: "人工" }).kind, "reviewed");
  // 12/10：切不出來的剪一份草稿，算待確認、標籤寫「草稿」；按過對就算確認
  assert.deepEqual(L.cutLabel({ ...cutState["合成甲0700"], check: "草稿" }), { text: "草稿", kind: "pending" });
  assert.equal(L.cutLabel({ ...cutState["合成甲0700"], check: "草稿" }, { verdict: "對" }).kind, "reviewed");
  assert.equal(L.cutLabel({ status: "已剪輯", check: "", tape_file: "old.mxf" }).kind, "plain");
});

test("cut stats: rate counts only hand-reviewed clips of this day; none reviewed gives null", () => {
  assert.equal(L.cutStats(cutState, {}).rate, null);
  const reviews = {
    "合成甲0700": { verdict: "對" },
    "合成乙0700": { verdict: "重剪" },
    "合成氣象0722": { verdict: "對" },
    "昨天的稿": { verdict: "重剪" },
  };
  const s = L.cutStats(cutState, reviews);
  assert.deepEqual(
    { done: s.done, pending: s.pending, noclip: s.noclip, seen: s.seen, right: s.right, wrong: s.wrong, rate: s.rate },
    { done: 4, pending: 0, noclip: 1, seen: 3, right: 2, wrong: 1, rate: 67 },
  );
});

test("cut day key and show hour", () => {
  assert.equal(L.cutDayKey("2026-12-08"), "20261208");
  assert.equal(L.cutShowHour("0700"), "07");
  assert.equal(L.cutShowHour(""), "");
  assert.equal(L.cutShowHour("未知節次"), "");
});

test("the cut page opens on the broadcast day: 00:16 is still the day before (24 節)", () => {
  // 12/11 00:16 opened the page on 12/11 and showed nothing; the 24 show belongs to 12/10
  assert.equal(L.cutDefaultDay(new Date(2026, 11, 11, 0, 16), "02:00"), "2026-12-10");
  assert.equal(L.cutDefaultDay(new Date(2026, 11, 11, 1, 59), "02:00"), "2026-12-10");
  assert.equal(L.cutDefaultDay(new Date(2026, 11, 11, 2, 0), "02:00"), "2026-12-11");
  assert.equal(L.cutDefaultDay(new Date(2026, 11, 11, 15, 30), "02:00"), "2026-12-11");
  assert.equal(L.cutDefaultDay(new Date(2027, 0, 1, 0, 30), ""), "2026-12-31");   // 沒設定 → 02:00
});

// 合成的一則：07:17:31.649 起、2591 格（約 86.5 秒）
const tlRec = { start: 26251.649, end: 26251.649 + 2591 * L.CUT_FRAME, status: "已剪輯" };

test("cut timeline: edit starts on the product, view pads max(8 s, 25%) and widens 30 s a step", () => {
  const e = L.cutEditFor(tlRec);
  assert.equal(e.inF, 0);
  assert.equal(e.outF, 2590);
  const pad = Math.round((2591 * L.CUT_FRAME * 0.25) / L.CUT_FRAME);
  assert.deepEqual(e.view, { a: -pad, b: 2590 + pad });
  const short = L.cutEditFor({ start: 100, end: 100 + 300 * L.CUT_FRAME });
  assert.equal(short.view.a, -Math.round(8 / L.CUT_FRAME), "短稿至少留 8 秒");
  const w = L.cutWiden(e);
  assert.equal(w.view.a, -Math.round((2591 * L.CUT_FRAME * 0.25 + 30) / L.CUT_FRAME));
  assert.equal(w.inF, 0, "擴大不動起訖");
  assert.equal(L.cutEditFor({ start: 5, end: 5 }), null);
  assert.equal(L.cutEditFor({ status: "不出片" }), null);
});

test("cut timeline: edges stay inside the view and at least 3 s apart", () => {
  const e = L.cutEditFor(tlRec);
  assert.equal(L.cutSetEdge(e, "in", -999999).inF, e.view.a);
  assert.equal(L.cutSetEdge(e, "out", 999999).outF, e.view.b);
  // 12/10：起點按在終點附近／後面 → 起點就在按的那格，終點往後推（長度不變，碰到顯示範圍就停）
  assert.equal(L.cutSetEdge(e, "in", 2590).inF, 2590);
  assert.equal(L.cutSetEdge(e, "in", 2590).outF, e.view.b);
  assert.equal(L.cutSetEdge(e, "out", 0).outF, 0);
  assert.equal(L.cutSetEdge(e, "out", 0).inF, e.view.a);
  // 擴大範圍後，在原本成品後面設起點、再設終點：兩端都在按的格上
  const wide = L.cutWiden(L.cutWiden(e));
  const moved2 = L.cutSetEdge(L.cutSetEdge(wide, "in", 3000), "out", 3400);
  assert.deepEqual([moved2.inF, moved2.outF], [3000, 3400]);
  const short = L.cutSetEdge(L.cutSetEdge(e, "in", 100), "out", 300);
  assert.deepEqual([L.cutSetEdge(short, "in", 290).inF, L.cutSetEdge(short, "in", 290).outF], [290, 490], "長度不變");
  assert.equal(L.cutSetEdge(e, "in", 12.4).inF, 12, "拖到格與格之間 → 最近的一格");
  const len = (x) => x.outF - x.inF + 1;
  assert.ok(len(L.cutSetEdge(e, "in", 2590)) * L.CUT_FRAME >= 3);
  // 長度上限 900 秒
  const big = L.cutWiden(L.cutWiden(L.cutWiden(L.cutEditFor({ start: 0, end: 890 }))));
  assert.ok(len(L.cutSetEdge(big, "out", big.view.b)) <= L.CUT_MAX_FRAMES);
  assert.ok(L.CUT_MAX_FRAMES * L.CUT_FRAME <= 900);
});

test("cut timeline keys: arrows move one frame (Shift 30), the selected edge or the playhead; I/O set edges", () => {
  let e = L.cutEditFor(tlRec);
  assert.equal(L.cutKey(e, "ArrowRight", false).edit.head, 1);
  assert.equal(L.cutKey(e, "ArrowLeft", true).edit.head, -30);
  e = { ...e, sel: "in" };
  let r = L.cutKey(e, "ArrowLeft", false);
  assert.equal(r.edit.inF, -1);
  assert.equal(r.edit.head, -1, "移端點時播放頭跟著，畫面顯示那一格");
  e = { ...L.cutEditFor(tlRec), sel: "out" };
  assert.equal(L.cutKey(e, "ArrowRight", true).edit.outF, 2620);
  e = L.cutSetHead(L.cutEditFor(tlRec), 100);
  assert.equal(L.cutKey(e, "i", false).edit.inF, 100);
  const in100 = L.cutSetHead(L.cutKey(e, "i", false).edit, 50);
  // 12/10：終點按在起點前面 → 終點就在按的那格，起點往前推、長度不變
  const o50 = L.cutKey(in100, "O", false).edit;
  assert.equal(o50.outF, 50);
  assert.equal(o50.inF, Math.max(50 - (2590 - 100), in100.view.a), "起點往前推，碰到顯示範圍就停");
  assert.equal(L.cutKey(e, " ", false).action, "play");
  assert.equal(L.cutKey({ ...e, sel: "in" }, "Escape", false).edit.sel, "");
  assert.equal(L.cutKey(e, "a", false).action, null);
  assert.equal(L.cutSetHead(e, 1e9).head, e.view.b);
});

test("cut timeline: pixel ↔ frame, ruler ticks on whole seconds, request is start + frames", () => {
  const view = { a: -10, b: 89 }; // 100 格
  assert.equal(L.cutFrameAt(0, 1000, view), -10);
  assert.equal(L.cutFrameAt(15, 1000, view), -9);
  assert.equal(L.cutFrameAt(1000, 1000, view), 89);
  assert.equal(L.cutFrameAt(-5, 1000, view), -10);
  assert.equal(L.cutPos(-10, view), 0);
  assert.equal(L.cutPos(40, view), 0.5);
  const e = L.cutEditFor(tlRec);
  const ticks = L.cutTicks(e, 450);
  const majors = ticks.filter((t) => t.major);
  assert.ok(majors.length >= 2 && majors.length <= 5, "不擠：450 px 最多 5 個有字的刻度");
  assert.equal(majors[0].label, "07:17:30");
  assert.ok(ticks.length > majors.length, "大刻度之間有小刻度");
  assert.ok(ticks.filter((t) => !t.major).every((t) => t.label === ""));
  for (const ext of [0, 1, 3, 10]) {
    let w = L.cutEditFor(tlRec);
    for (let k = 0; k < ext; k++) w = L.cutWiden(w);
    assert.ok(L.cutTicks(w, 900).filter((t) => t.major).length <= 10, `擴大 ${ext} 次也不擠`);
  }
  // 放大到 3 秒：每秒一個大刻度
  const z = L.cutZoom(e, 0.001, 0);
  assert.equal(L.cutTicks(z, 900).filter((t) => t.major).length, 3);
  for (const t of ticks) assert.ok(t.pos >= 0 && t.pos < 1);
  const moved = L.cutSetEdge(L.cutSetEdge(e, "in", 60), "out", 2650);
  assert.ok(L.cutEdited(moved));
  assert.ok(!L.cutEdited(e));
  const req = L.cutRequestOf(moved);
  assert.equal(req.frames, 2591);
  assert.ok(Math.abs(req.start - (26251.649 + 60 * L.CUT_FRAME)) < 1e-6);
  assert.ok(Math.abs(req.end - req.start - 2591 * L.CUT_FRAME) < 1e-9);
});

test("cut timeline: preview frames map to timeline frames both ways, seeking to mid-frame", () => {
  const e = L.cutEditFor(tlRec);
  // 預覽從成品起點前 300 格開始，瀏覽器讀到第 0 格 mediaTime 0.033
  const map = L.cutPreviewMap(e, { start: 26251.649 - 300 * L.CUT_FRAME, frames: 3200, firstPts: 0.033 });
  assert.equal(map.offset, -300);
  const t = L.cutSeekTime(map, 0);
  assert.ok(Math.abs(t - (0.033 + 300.5 * L.CUT_FRAME)) < 1e-9);
  // 瀏覽器回報的是那一格自己的時間（格的開頭），不是跳去的正中間
  assert.equal(L.cutFrameOfMedia(map, 0.033 + 300 * L.CUT_FRAME), 0);
  assert.equal(L.cutFrameOfMedia(map, 0.033 + 300 * L.CUT_FRAME - 0.0004), 0, "時間刻度捨入差一點點也是同一格");
  assert.equal(L.cutFrameOfMedia(map, 0.033 + 301 * L.CUT_FRAME), 1);
  assert.equal(L.cutSeekTime(map, -301), null, "片段沒有這格");
  assert.equal(L.cutSeekTime(map, 2900), null);
  assert.equal(L.cutClockText(26251.649), "07:17:31.649");
  assert.equal(L.cutClockText(-60), "前一天 23:59:00.000");
  assert.equal(L.cutClockText(26251.649, false), "07:17:31");
});

test("cut timeline zoom: Ctrl+wheel keeps the frame under the mouse in place; pan stays inside the view", () => {
  const e = L.cutEditFor(tlRec);
  assert.deepEqual(e.zoom, e.view, "一開始看全部");
  const n = e.view.b - e.view.a + 1;
  const anchor = 1000;
  const z = L.cutZoom(e, 0.5, anchor);
  assert.equal(z.zoom.b - z.zoom.a + 1, Math.round(n * 0.5));
  const before = L.cutPos(anchor, e.zoom);
  assert.ok(Math.abs(L.cutPos(anchor, z.zoom) - before) < 0.001, "滑鼠下那一格不跑掉");
  assert.equal(L.cutZoom(e, 0.0001, anchor).zoom.b - L.cutZoom(e, 0.0001, anchor).zoom.a + 1, 90, "最多放到 3 秒");
  assert.deepEqual(L.cutZoom(z, 50, anchor).zoom, e.view, "縮小不超過整個範圍");
  assert.equal(L.cutPan(z, -1e9).zoom.a, e.view.a);
  assert.equal(L.cutPan(z, 1e9).zoom.b, e.view.b);
  assert.deepEqual(L.cutWiden(z).zoom, L.cutWiden(z).view, "擴大範圍後回到看全部");
  // 播放頭跑出放大的那段：畫面跟過去
  const far = L.cutSetHead(z, z.zoom.b + 300);
  assert.ok(far.head >= far.zoom.a && far.head <= far.zoom.b);
  assert.equal(far.zoom.b - far.zoom.a, z.zoom.b - z.zoom.a, "跟過去不改縮放");
  const back = L.cutSetHead(z, z.zoom.a - 5);
  assert.ok(back.head >= back.zoom.a);
});

test("cut timeline ↑↓ skip inner shots (jump straight to in/out) and visit outer shots; timecode HH:MM:SS:FF", () => {
  const base = L.cutEditFor(tlRec); // inF=0, outF=2590
  const shots = [-250, -120, 0, 120, 800, 1600, 2590, 2720, 2900];
  assert.deepEqual(L.cutOuterShots(base, shots), [-250, -120, 2720, 2900], "區間內與端點上的切點不顯示／不干擾");
  assert.deepEqual(L.cutOuterShots(null, shots), []);
  assert.deepEqual(L.cutOuterShots(base, null), []);

  // 區間內：↑ 直達片頭 inF，↓ 直達片尾 outF
  let e = L.cutSetHead(base, 500);
  assert.equal(L.cutKey(e, "ArrowUp", false, shots).edit.head, 0, "區間內按 ↑ 直達起點");
  assert.equal(L.cutKey(e, "ArrowDown", false, shots).edit.head, 2590, "區間內按 ↓ 直達終點");

  // 站在片頭 inF：再按 ↑ 才跳到左側外側切點；按 ↓ 直達終點
  e = L.cutSetHead(base, 0);
  assert.equal(L.cutKey(e, "ArrowUp", false, shots).edit.head, -120, "起點再按 ↑ 跳到左側切點");
  assert.equal(L.cutKey(e, "ArrowDown", false, shots).edit.head, 2590, "起點按 ↓ 直達終點");

  // 站在片尾 outF：再按 ↓ 才跳到右側外側切點；按 ↑ 直達起點
  e = L.cutSetHead(base, 2590);
  assert.equal(L.cutKey(e, "ArrowDown", false, shots).edit.head, 2720, "終點再按 ↓ 跳到右側切點");
  assert.equal(L.cutKey(e, "ArrowUp", false, shots).edit.head, 0, "終點按 ↑ 直達起點");

  // 最後一個點之後不動；沒有鏡頭切點也能跳起訖
  e = L.cutSetHead(base, 2900);
  assert.equal(L.cutKey(e, "ArrowDown", false, shots).edit.head, 2900, "最後一個點之後不動");
  e = L.cutSetHead(base, 60);
  assert.equal(L.cutKey(e, "ArrowUp", false, []).edit.head, 0, "沒有鏡頭切點也能跳起點");

  assert.equal(L.cutTimecode(26251.649), "07:17:31:19");
  assert.equal(L.cutTimecode(26251), "07:17:31:00");
  assert.equal(L.cutTimecode(26251 + 29 * L.CUT_FRAME), "07:17:31:29");
  assert.equal(L.cutTimecode(-1), "-23:59:59:00");
  assert.equal(L.cutTimecode(NaN), "");
});

test("cut start: download the runtime only when needed and available; check lists what blocks", () => {
  assert.equal(L.cutRuntimeStep({ needed: true, installed: false, available: true }), "download");
  assert.equal(L.cutRuntimeStep({ needed: true, installed: false, available: false }), "unavailable");
  assert.equal(L.cutRuntimeStep({ needed: true, installed: true, available: true }), "ready");
  assert.equal(L.cutRuntimeStep({ needed: false, installed: false }), "ready", "設定指定自己的 Python（這台桌面版）");
  assert.equal(L.cutRuntimeStep(null), "ready");

  const res = {
    ok: false,
    items: [
      { name: "ffmpeg", ok: true, need: true, detail: "7.1.1" },
      { name: "ch04 錄影", ok: false, need: true, detail: "沒有設定 ch04 位置" },
      { name: "2B 帶長掃描", ok: false, need: false, detail: "沒有設定" },
    ],
  };
  assert.deepEqual(L.cutCheckSummary(res), {
    ok: false,
    blocking: ["ch04 錄影：沒有設定 ch04 位置"],
    warnings: ["2B 帶長掃描：沒有設定"],
  });
  const fine = L.cutCheckSummary({ ok: true, items: [{ name: "2B 帶長掃描", ok: false, need: false, detail: "還沒有" }] });
  assert.deepEqual([fine.ok, fine.blocking.length, fine.warnings.length], [true, 0, 1], "只缺不必要的照樣啟動");
  assert.equal(L.cutCheckSummary({ ok: true }).ok, false, "沒回項目不能當作通過");
  assert.deepEqual(L.cutCheckSummary(null).blocking, ["剪輯程式沒有回檢查結果"]);

  assert.equal(L.cutRuntimeProgressText({ done: 35 * 1048576, total: 70 * 1048576 }), "下載剪輯元件中… 35 / 70 MB（50%）");
  assert.equal(L.cutRuntimeProgressText({ done: 3 * 1048576, total: 0 }), "下載剪輯元件中… 3 MB");
});

test("cutRuntimeConfirmText／cutRuntimeStatusView／cutRuntimeUnavailableText：依元件狀態動態顯示版本、大小與升級提示", () => {
  const firstInstall = {
    installed: false,
    needed: true,
    available: true,
    version: "2",
    zip_name: "cutter-runtime-2.zip",
    size_mb: 170,
    has_old_version: false,
    dir: "C:\\rt\\2",
  };
  const upgrade = { ...firstInstall, has_old_version: true };
  const installed = { ...firstInstall, installed: true };
  const stage1 = { ...firstInstall, available: false };
  const stage1Upgrade = { ...upgrade, available: false };
  const customPy = { ...firstInstall, needed: false };

  // confirm 文案動態帶入版本與 MB，不含舊版寫死的 80 MB / cutter-runtime-1.zip
  const cutConfirm = L.cutRuntimeConfirmText(firstInstall, "cut");
  assert.match(cutConfirm, /v2/);
  assert.match(cutConfirm, /170 MB/);
  assert.match(cutConfirm, /cutter-runtime-2\.zip/);
  assert.ok(!cutConfirm.includes("80 MB"));
  assert.match(L.cutRuntimeConfirmText(upgrade, "cut"), /升級為 v2/);
  assert.match(L.cutRuntimeConfirmText(upgrade, "evening"), /升級為 v2/);
  assert.match(L.cutRuntimeConfirmText(upgrade, "settings"), /自動清理舊版/);
  assert.match(L.cutRuntimeConfirmText(firstInstall, "settings"), /安裝剪輯元件 v2/);

  // 尚未開放線上元件下載時的動態提示
  const unavail = L.cutRuntimeUnavailableText(stage1);
  assert.match(unavail, /v2/);
  assert.match(unavail, /cutter-runtime-2\.zip/);
  assert.match(unavail, /設定 → 剪輯 → 程式/);

  // 設定頁狀態 view：六種情境
  const vInstalled = L.cutRuntimeStatusView(installed);
  assert.equal(vInstalled.kind, "installed");
  assert.equal(vInstalled.badgeClass, "passed");
  assert.equal(vInstalled.label, "已安裝 v2");
  assert.equal(vInstalled.canDownload, false);
  assert.equal(vInstalled.downloadLabel, "已安裝最新元件");

  const vUpgrade = L.cutRuntimeStatusView(upgrade);
  assert.equal(vUpgrade.kind, "upgrade");
  assert.equal(vUpgrade.badgeClass, "pending");
  assert.equal(vUpgrade.label, "尚未安裝 v2（可升級）");
  assert.equal(vUpgrade.canDownload, true);
  assert.match(vUpgrade.detail, /170 MB/);

  const vMissing = L.cutRuntimeStatusView(firstInstall);
  assert.equal(vMissing.kind, "missing");
  assert.equal(vMissing.badgeClass, "failed");
  assert.equal(vMissing.label, "尚未安裝 v2");
  assert.equal(vMissing.canDownload, true);

  const vStage1 = L.cutRuntimeStatusView(stage1);
  assert.equal(vStage1.kind, "unavailable");
  assert.equal(vStage1.badgeClass, "failed");
  assert.equal(vStage1.label, "尚未安裝 v2");
  assert.equal(vStage1.canDownload, false);
  assert.match(vStage1.detail, /cutter-runtime-2\.zip/);

  const vStage1Upgrade = L.cutRuntimeStatusView(stage1Upgrade);
  assert.equal(vStage1Upgrade.kind, "unavailable");
  assert.equal(vStage1Upgrade.badgeClass, "pending");
  assert.equal(vStage1Upgrade.label, "尚未安裝 v2（可升級）");
  assert.equal(vStage1Upgrade.canDownload, false);

  const vCustom = L.cutRuntimeStatusView(customPy);
  assert.equal(vCustom.kind, "custom");
  assert.equal(vCustom.badgeClass, "manual");
  assert.equal(vCustom.label, "改用自訂 Python");
  assert.equal(vCustom.canDownload, true);

  const vNull = L.cutRuntimeStatusView(null);
  assert.equal(vNull.kind, "unknown");
  assert.equal(vNull.badgeClass, "failed");
  assert.equal(vNull.label, "讀取失敗");
  assert.equal(vNull.canDownload, false);
});

test("自訂 Python 缺 RapidOCR：偵測步驟、提示文案與一鍵切換狀態", () => {
  const customNoOcr = {
    installed: false,
    needed: false,
    custom_python_missing_rapidocr: true,
    available: true,
    version: "2",
    zip_name: "cutter-runtime-2.zip",
    size_mb: 170,
    has_old_version: false,
    dir: "C:\\rt\\2",
  };
  const customNoOcrInstalled = { ...customNoOcr, installed: true };
  const customWithOcr = { ...customNoOcr, custom_python_missing_rapidocr: false };

  assert.equal(L.cutRuntimeStep(customNoOcr), "custom_no_rapidocr");
  assert.equal(L.cutRuntimeStep(customNoOcrInstalled), "custom_no_rapidocr");
  assert.equal(L.cutRuntimeStep(customWithOcr), "ready");

  const vMissing = L.cutRuntimeStatusView(customNoOcr);
  assert.equal(vMissing.kind, "custom_no_rapidocr");
  assert.equal(vMissing.badgeClass, "pending");
  assert.equal(vMissing.label, "自訂 Python 缺 RapidOCR");
  assert.equal(vMissing.suggestSwitch, true);
  assert.equal(vMissing.canDownload, true);
  assert.match(vMissing.detail, /rapidocr_onnxruntime/);
  assert.match(vMissing.detail, /170 MB/);

  const vInstalled = L.cutRuntimeStatusView(customNoOcrInstalled);
  assert.equal(vInstalled.kind, "custom_no_rapidocr");
  assert.equal(vInstalled.badgeClass, "pending");
  assert.equal(vInstalled.suggestSwitch, true);
  assert.equal(vInstalled.canDownload, false);
  assert.match(vInstalled.detail, /已備妥內建元件 v2/);

  const cutPrompt = L.cutRuntimeSwitchConfirmText(customNoOcr, "cut");
  assert.match(cutPrompt, /自動剪輯/);
  assert.match(cutPrompt, /RapidOCR/);
  assert.match(cutPrompt, /170 MB/);

  const evPrompt = L.cutRuntimeSwitchConfirmText(customNoOcrInstalled, "evening");
  assert.match(evPrompt, /晚報剪輯/);
  assert.match(evPrompt, /已安裝的內建剪輯元件 v2/);

  const setPrompt = L.cutRuntimeSwitchConfirmText(customNoOcrInstalled, "settings");
  assert.match(setPrompt, /剪輯設定/);
  assert.match(setPrompt, /清空自訂 Python 設定/);
});

test("collab health: white window on another PC (12/09) is told apart: no reply / reloading / blank / login / ok", () => {
  const base = { webview: "158.0.4370.61", openedSecs: 20, started: 1, finished: 0 };
  const noLoad = L.collabHealthView({ ...base, probe: null });
  assert.equal(noLoad.kind, "noreply");
  assert.equal(noLoad.ok, false);
  assert.equal(noLoad.text, "協作工具網頁沒有正常開啟：網頁一直沒有載完（開了 20 秒｜開始載入 1 次、載完 0 次｜WebView2 158.0.4370.61）");
  assert.match(L.collabHealthView({ ...base, started: 6, finished: 5, probe: null }).text, /一直重新載入/);
  assert.match(L.collabHealthView({ ...base, finished: 1, probe: null }).text, /頁面忙碌（網頁載完了，但頁面卡住沒有回應；常見原因是這台的協作工具本機快取）/);
  const blank = L.collabHealthView({ ...base, finished: 1, probe: { ready: "complete", text: 0, editor: false } });
  assert.equal(blank.kind, "blank");
  assert.match(blank.text, /空白的（狀態 complete）/);
  assert.equal(L.collabHealthView({ ...base, finished: 1, probe: { text: 40, editor: false } }).kind, "noeditor");
  const ok = L.collabHealthView({ ...base, finished: 1, probe: { text: 900, editor: true } });
  assert.deepEqual([ok.ok, ok.kind], [true, "ok"]);
  assert.equal(L.collabHealthView({ ...base, probe: { error: "x" } }).kind, "error");
  assert.equal(L.collabHealthView(null).ok, false);
  assert.equal(L.collabHealthView({ probe: null, finished: 0 }).text, "協作工具網頁沒有正常開啟：網頁一直沒有載完（開始載入 0 次、載完 0 次｜WebView2 ?）");
});

test("stories another PC wrote are noted once so the cutter still cuts them (12/09: three 1800 stories missed)", () => {
  const slugOf = (i) => i.slug;
  const card = (slug, more = {}) => ({ slug, bucket: "passed", alreadyInDoc: true, ...more });
  const items = [
    card("藍調A"), // 別台寫的
    card("本台B"), // 這台寫的
    card("待寫C", { alreadyInDoc: false }),
    card("重播D", { crossDay: true }),
    card("預列E", { prelisted: true }),
    card("濾除F", { bucket: "filtered" }),
    card("記過G"),
    card("藍調A"), // 同一則兩個版本只記一次
  ];
  assert.deepEqual(L.otherWrittenSlugs(items, new Set(["本台B"]), new Set(["記過G"]), slugOf), ["藍調A"]);
  assert.deepEqual(L.otherWrittenSlugs([], new Set(), new Set(), slugOf), []);
});

test("after the App restarts, its own writes are known by content print, not noted as another PC's (12/09 21:51)", () => {
  const slugOf = (i) => i.dto.Passed.slug;
  const story = (slug, body) => ({
    kind: "Passed", dto: { Passed: { slug } }, title: `${slug}標題`, body,
    inews: { show: "2000", key: `k-${slug}` }, bucket: "passed", alreadyInDoc: true,
  });
  const mine = story("合成自寫2100", "合成內文：這台寫的。");
  const theirs = story("合成他寫2100", "合成內文：另一台寫的。");
  const prints = new Set([L.contentPrint(mine)]);
  // 重開後 writtenSlugs 是空的；只靠存檔接回的內容指紋認出自己寫的
  assert.deepEqual(L.otherWrittenSlugs([mine, theirs], new Set(), new Set(), slugOf, prints), ["合成他寫2100"]);
  assert.deepEqual(L.otherWrittenSlugs([mine], new Set(), new Set(), slugOf), ["合成自寫2100"], "沒給指紋就照舊");
});

test("collab stuck on a stale local cache (12/09): reset the cache once, only when loaded-but-frozen for 50 s+", () => {
  const stuck = { openedSecs: 60, started: 1, finished: 1, probe: null };
  assert.equal(L.collabShouldResetCache(stuck, false), true, "載完了、60 秒還不回應＝被舊快取卡住");
  assert.equal(L.collabShouldResetCache(stuck, true), false, "這次 App 已經自動清過：不再重開，避免一直重開");
  assert.equal(L.collabShouldResetCache({ ...stuck, openedSecs: 20 }, false), false, "第一次 20 秒的檢查先不清");
  assert.equal(L.collabShouldResetCache({ ...stuck, finished: 0 }, false), false, "網頁沒載完是網路問題，不是快取");
  assert.equal(L.collabShouldResetCache({ ...stuck, started: 6, finished: 5 }, false), false, "一直重載不是快取");
  assert.equal(L.collabShouldResetCache({ ...stuck, probe: { text: 0, editor: false } }, false), false, "有回應就不是卡住");
  assert.equal(L.collabShouldResetCache(null, false), false);
});

test("cut watch bar: running / stopping / starting / lost / stopped with reason / unreadable", () => {
  const on = L.cutWatchView({ running: true, status: { from: "07:00", until: "15:00", round: "09:12:30" } });
  assert.deepEqual(on, { kind: "on", text: "自動剪輯：運作中（07:00–15:00），上一輪 09:12:30", button: "停止", action: "stop" });
  assert.equal(
    L.cutWatchView({ running: true, status: { since: "15:23", from: "07:00", until: "01:00" } }).text,
    "自動剪輯：運作中（15:23 起補，做到 01:00）",
    "從啟動時間起補（12/09）",
  );
  assert.equal(L.cutWatchView({ running: true, stopping: true, status: {} }).action, "", "停止中不能再按");
  assert.equal(L.cutWatchView({ running: false, status: {} }, true).text, "自動剪輯：啟動中…");
  assert.equal(L.cutWatchView({ running: false, status: {} }, true).action, "");
  assert.equal(L.cutWatchView({ running: false, lost: true, status: { state: "running" } }).kind, "lost");
  assert.equal(L.cutWatchView({ running: false, lost: true, status: {} }).action, "start");
  const off = L.cutWatchView({ running: false, status: { reason: "從剪輯頁停止", ended: "2026-12-09 15:13:52" } });
  assert.equal(off.text, "自動剪輯：已停止：從剪輯頁停止，12-09 15:13");
  assert.equal(off.action, "start");
  assert.equal(L.cutWatchView({ running: false, status: null }).text, "自動剪輯：已停止");
  assert.equal(L.cutWatchView({ error: "找不到資料夾" }).kind, "error");
  assert.equal(L.cutWatchView(null).action, "");
});

test("cut request state: waiting, waiting for tape, stale after 2 min, results ok / mismatch / error", () => {
  const now = Date.parse("2026-12-08T10:05:00");
  const p = [{ slug: "甲", at: "2026-12-08 10:04:00" }];
  assert.equal(L.cutRequestState("甲", p, {}, now).kind, "waiting");
  assert.equal(L.cutRequestState("甲", [{ slug: "甲", at: "2026-12-08 10:01:00" }], {}, now).kind, "stale");
  assert.match(L.cutRequestState("甲", [{ slug: "甲", at: "2026-12-08 10:01:00", waiting: "錄影還沒錄完" }], {}, now).text, /等錄影/);
  assert.equal(L.cutRequestState("乙", p, {}, now).kind, "none");
  const ok = { 甲: { result: { ok: true, finished: "2026-12-08 10:03:10", frame_check: { result: "對上" } } } };
  assert.deepEqual(L.cutRequestState("甲", [], ok, now), { kind: "ok", text: "已換新片（10:03），頭尾格比對：對上" });
  const off = { 甲: { result: { ok: true, frame_check: { result: "對不上" } } } };
  assert.equal(L.cutRequestState("甲", [], off, now).kind, "error");
  const bad = { 甲: { result: { ok: false, error: "長度 1.0 秒不在 3～900 秒" } } };
  assert.match(L.cutRequestState("甲", [], bad, now).text, /重剪失敗：長度/);
  assert.equal(L.cutRequestState("甲", p, bad, now).kind, "waiting", "有新的需求在跑就先顯示出片中");
});

test("anyBackdropShown：關掉後藏起來的搜尋框不擋剪輯頁的空白鍵（12/10）", () => {
  assert.equal(L.anyBackdropShown(["none"]), false, "開過又關掉的搜尋框：不算開著");
  assert.equal(L.anyBackdropShown(["none", "flex"]), true, "設定頁開著：快捷鍵讓給它");
  assert.equal(L.anyBackdropShown([]), false);
});

test("backdropClickCloses：按下和放開都在背景上才關設定頁", () => {
  assert.equal(L.backdropClickCloses(true, true), true, "在背景上點一下：關");
  assert.equal(L.backdropClickCloses(false, true), false, "在設定頁裡按下、拖到背景放開（選字、拖滑桿）：不關");
  assert.equal(L.backdropClickCloses(true, false), false, "在背景按下、拖進設定頁放開：不關");
  assert.equal(L.backdropClickCloses(false, false), false);
});

test("formatEveningCutSummary：呈現各支晚報則數、時長、封面與輸出路徑", () => {
  const s = L.formatEveningCutSummary({
    output_dir: "D:\\自動剪輯\\1215\\晚報",
    groups: [
      { group: 1, located: 9, total: 9, seconds: 1243.1, thumb: "D:\\自動剪輯\\1215\\晚報\\1215_合成主播晚報_1.jpg" },
      { group: 2, located: 9, total: 9, seconds: 1206.7, thumb: "" },
    ],
  });
  assert.match(s, /第 1 支（9\/9 則，20:43＋封面）/);
  assert.match(s, /第 2 支（9\/9 則，20:07）/);
  assert.match(s, /D:\\自動剪輯\\1215\\晚報/);
});

test("writeLogNote：抓新稿（keep_refresh）在寫入紀錄後標註「｜抓新」，一般稿不變", () => {
  const slugOf = (i) => i.slug;
  const timeOf = (i) => i.time;
  const normal = L.writeLogNote([{ slug: "合成一般1800", time: "18:10:00", matchStatus: "to_cut" }], [], "", slugOf, timeOf);
  assert.equal(normal, "1 則（合成一般1800）｜播出 18:10:00");
  const refresh = L.writeLogNote(
    [
      { slug: "合成抓新1800", time: "19:04:28", matchStatus: "keep_refresh" },
      { slug: "合成一般1800", time: "19:05:00", matchStatus: "to_cut" },
    ],
    [],
    "",
    slugOf,
    timeOf
  );
  assert.equal(refresh, "2 則（合成抓新1800、合成一般1800）｜播出 19:04:28、19:05:00｜抓新 合成抓新1800");
});

test("otherWrittenSlugs：用「節次|slug」追蹤時，別台跨節次抓新仍會記進 [別台寫入]", () => {
  const slugOf = (i) => i.dto.Passed.slug;
  const card = (show, slug) => ({
    kind: "Passed",
    dto: { Passed: { slug } },
    title: `${slug}標題`,
    body: `${show}內文`,
    inews: { show, key: `${show}-${slug}` },
    bucket: "passed",
    alreadyInDoc: true,
  });
  // 本台在 1800 寫過，2000 節別台抓新寫入：written 用「節次|slug」所以 2000 不會被 1800 擋掉
  const written = new Set(["1800|合成跨節1800"]);
  const logged = new Set();
  assert.deepEqual(L.otherWrittenSlugs([card("1800", "合成跨節1800"), card("2000", "合成跨節1800")], written, logged, slugOf), [
    "合成跨節1800",
  ]);
  // 同一節已記過就不再重複記
  logged.add("2000|合成跨節1800");
  assert.deepEqual(L.otherWrittenSlugs([card("2000", "合成跨節1800")], written, logged, slugOf), []);
});

test("adoptWrittenPrints 取消勾選並標記已在文件，不浪費關鍵字額度（P0）", () => {
  const c = {
    kind: "Passed",
    bucket: "passed",
    dto: { Passed: { slug: "合成重開1800", slug_marker: "" } },
    title: "合成標題",
    body: "合成內文",
    keywords: "",
    included: true,
    defaultIncluded: true,
    alreadyInDoc: false,
    matchStatus: "to_cut",
    inews: { show: "1800", key: "K2", version: "V1" },
  };
  const prints = new Set([L.contentPrint(c)]);
  const keys = new Set();
  assert.deepEqual(L.adoptWrittenPrints([c], keys, prints), [c]);
  assert.equal(c.included, false);
  assert.equal(c.alreadyInDoc, true);
  assert.deepEqual(L.selectKeywordTargets([c], "(勿上網)"), []);
});

test("freshForWrite 放行 keep_refresh，pendingShows 不因 writtenSlugs 擋稿而死鎖（P0）", () => {
  const slugOf = (i) => i.dto.Passed.slug;
  const keepCard = {
    kind: "Passed",
    bucket: "passed",
    dto: { Passed: { slug: "合成抓新1800" } },
    included: true,
    matchStatus: "keep_refresh",
    inews: { show: "1800", key: "K-NEW", version: "V1" },
  };
  const dupCard = {
    kind: "Passed",
    bucket: "passed",
    dto: { Passed: { slug: "合成同版1800" } },
    included: true,
    matchStatus: "to_cut",
    inews: { show: "1800", key: "K-MOVED", version: "V1" },
  };
  const writtenKeys = new Set();
  const writtenSlugs = new Set(["合成抓新1800|V1", "合成同版1800|V1"]);
  const fresh = L.freshForWrite([keepCard, dupCard], writtenKeys, writtenSlugs, slugOf);
  assert.deepEqual(fresh, [keepCard]);
  assert.deepEqual([...L.pendingShows([keepCard, dupCard], fresh, writtenKeys, writtenSlugs, slugOf)], []);
});

test("buildOutputText 遵守 entryBlankLines 設定（P1）", () => {
  const mk = (slug) => ({
    bucket: "passed",
    included: true,
    slug,
    slug_marker: "",
    style: "SOT",
    time: "18:00:00",
    group: "",
    title: `${slug}標題`,
    body: "內文",
    keywords: "#A #B",
    keywords_csv: false,
  });
  const t1 = L.buildOutputText([mk("甲"), mk("乙")], 1);
  const t2 = L.buildOutputText([mk("甲"), mk("乙")], 2);
  const t0 = L.buildOutputText([mk("甲"), mk("乙")], 0);
  assert.ok(t1.includes("#A #B\n\n乙"));
  assert.ok(t2.includes("#A #B\n\n\n乙"));
  assert.ok(t0.includes("#A #B\n乙") && !t0.includes("#A #B\n\n乙"));
});

test("selectKeywordTargets 跳過正在產生關鍵字（loading）的卡片，避免重複送 Gemini（P2）", () => {
  const card = (status) => ({
    bucket: "passed",
    included: true,
    body: "有內文",
    keywords: "",
    keywordStatus: status,
    matchStatus: "to_cut",
    alreadyInDoc: false,
    dto: { Passed: { slug: "合成關鍵字", slug_marker: "", style: "SOT" } },
  });
  const loading = card("loading");
  const idle = card("idle");
  assert.deepEqual(L.selectKeywordTargets([loading, idle], "(勿上網)"), [idle]);
});

test("inewsRefreshMode：自動刷新關閉但自動剪輯運作中、或設定僅比對時，一律走 observe（不寫入）", () => {
  assert.equal(L.inewsRefreshMode({ autoToggle: true, observeOnly: false, cutWatchRunning: false }), "full");
  assert.equal(L.inewsRefreshMode({ autoToggle: true, observeOnly: false, cutWatchRunning: true }), "full");
  assert.equal(L.inewsRefreshMode({ autoToggle: true, observeOnly: true, cutWatchRunning: false }), "observe");
  assert.equal(L.inewsRefreshMode({ autoToggle: true, observeOnly: true, cutWatchRunning: true }), "observe");
  assert.equal(L.inewsRefreshMode({ autoToggle: false, observeOnly: false, cutWatchRunning: true }), "observe");
  assert.equal(L.inewsRefreshMode({ autoToggle: false, observeOnly: true, cutWatchRunning: true }), "observe");
  assert.equal(L.inewsRefreshMode({ autoToggle: false, observeOnly: false, cutWatchRunning: false }), "off");
  assert.equal(L.inewsRefreshMode({ autoToggle: false, observeOnly: true, cutWatchRunning: false }), "off");
});

test("shouldCompareInRound：observe 模式有可比對卡片或未讀到今天日期分隔線每輪都比對", () => {
  const base = {
    addedCount: 0,
    changedCount: 0,
    pending: false,
    closedShow: false,
    dividerOwed: false,
    collabDocReady: true,
    vanishCount: 0,
    hasComparableItems: false,
  };
  assert.equal(L.shouldCompareInRound({ ...base, mode: "observe", hasComparableItems: true }), true);
  assert.equal(L.shouldCompareInRound({ ...base, mode: "observe", collabDocReady: false }), true);
  assert.equal(L.shouldCompareInRound({ ...base, mode: "observe" }), false);
  assert.equal(L.shouldCompareInRound({ ...base, mode: "full", hasComparableItems: true }), false);
  assert.equal(L.shouldCompareInRound({ ...base, mode: "full", pending: true }), true);
  assert.equal(L.shouldCompareInRound({ ...base, mode: "full", closedShow: true }), true);
  assert.equal(L.shouldCompareInRound({ ...base, mode: "full", dividerOwed: true }), true);
  assert.equal(L.shouldCompareInRound({ ...base, mode: "full", collabDocReady: false }), true);
  assert.equal(L.shouldCompareInRound({ ...base, mode: "full", vanishCount: 1 }), true);
  assert.equal(L.shouldCompareInRound({ ...base, mode: "off", addedCount: 5, hasComparableItems: true, collabDocReady: false }), false);
});

test("otherWrittenEntries 與 otherWrittenLogLine：跨節同 slug 不誤取舊節時間、不提前鎖未寫節、格式補 -", () => {
  const slugOf = (i) => i.slug;
  const timeOf = (i) => i?.time ?? "";
  const mk = (show, slug, time, more = {}) => ({
    slug,
    time,
    bucket: "passed",
    alreadyInDoc: true,
    inews: { show, key: `${show}-${slug}` },
    ...more,
  });

  // 1800 已由本台寫過（18:10:00），2000 剛由別台寫入（20:05:00）：必須取 20:05:00 而非 18:10:00
  const crossShow = [
    mk("1800", "合成同題1800", "18:10:00"),
    mk("2000", "合成同題1800", "20:05:00"),
  ];
  const e1 = L.otherWrittenEntries(crossShow, new Set(["1800|合成同題1800"]), new Set(), slugOf);
  assert.deepEqual(e1.map((x) => x.showKey), ["2000|合成同題1800"]);
  assert.equal(
    L.otherWrittenLogLine(e1, slugOf, timeOf),
    "[別台寫入] 已在文件、不是這台寫的：1 則（合成同題1800）｜播出 20:05:00"
  );

  // 1800 已寫入、2000 尚未寫入（alreadyInDoc: false）：只記 1800|slug，不提前把 2000|slug 標成已記
  const partial = [
    mk("1800", "合成半寫1800", "18:10:00", { alreadyInDoc: true }),
    mk("2000", "合成半寫1800", "20:05:00", { alreadyInDoc: false }),
  ];
  const logged = new Set();
  const e2 = L.otherWrittenEntries(partial, new Set(), logged, slugOf);
  assert.deepEqual(e2.map((x) => x.showKey), ["1800|合成半寫1800"]);
  for (const e of e2) logged.add(e.showKey);
  partial[1].alreadyInDoc = true;
  const e3 = L.otherWrittenEntries(partial, new Set(), logged, slugOf);
  assert.deepEqual(e3.map((x) => x.showKey), ["2000|合成半寫1800"]);

  // 同輪兩節同 slug 都被別台寫入：兩筆都要保留各自播出時間
  const bothShows = [
    mk("1800", "合成雙節1800", "18:10:00"),
    mk("2000", "合成雙節1800", "20:05:00"),
  ];
  const e4 = L.otherWrittenEntries(bothShows, new Set(), new Set(), slugOf);
  assert.deepEqual(e4.map((x) => x.showKey), ["1800|合成雙節1800", "2000|合成雙節1800"]);
  assert.equal(
    L.otherWrittenLogLine(e4, slugOf, timeOf),
    "[別台寫入] 已在文件、不是這台寫的：2 則（合成雙節1800、合成雙節1800）｜播出 18:10:00、20:05:00"
  );

  // 部分缺時間或格式異常補 "-"，全無時間省略「｜播出」
  const mixed = [
    mk("1400", "合成無時間1400", ""),
    mk("1400", "合成正常1400", "14:15:30"),
    mk("1400", "合成怪時間1400", "14:15｜抓新"),
  ];
  const e5 = L.otherWrittenEntries(mixed, new Set(), new Set(), slugOf);
  assert.equal(
    L.otherWrittenLogLine(e5, slugOf, timeOf),
    "[別台寫入] 已在文件、不是這台寫的：3 則（合成無時間1400、合成正常1400、合成怪時間1400）｜播出 -、14:15:30、-"
  );
  assert.equal(
    L.otherWrittenLogLine([mixed[0]], slugOf, timeOf),
    "[別台寫入] 已在文件、不是這台寫的：1 則（合成無時間1400）"
  );
  assert.equal(L.otherWrittenLogLine([], slugOf, timeOf), "");
});

test("mergeInewsItems：observe 模式（carryPending: false）跨節不累積已比對舊稿，但保留尚未比對的輸出稿", () => {
  const prev = L.inewsItemsFromSummary(inewsSummary("1400", [{ slug: "舊節未寫1400", key: "A:1", version: "v1" }]));
  prev[0].matchStatus = "to_cut";
  prev[0].included = true;
  const fresh = L.inewsItemsFromSummary(inewsSummary("1500", [{ slug: "新節1500", key: "B:1", version: "v1" }]));
  // full 模式（預設）：保留舊節次待寫卡片
  assert.deepEqual(L.mergeInewsItems(prev, fresh, new Set()).map((i) => i.id), ["inews-A:1", "inews-B:1"]);
  // observe 模式：已比對過（matchStatus != null）不跨節累積
  assert.deepEqual(L.mergeInewsItems(prev, fresh, new Set(), { carryPending: false }).map((i) => i.id), ["inews-B:1"]);

  // observe 模式：尚未比對（matchStatus == null）的輸出稿必須保留到比對完成，避免漏記 [別台寫入]
  const uncompared = L.inewsItemsFromSummary(inewsSummary("1400", [{ slug: "舊節未比1400", key: "A:2", version: "v1" }]));
  assert.equal(uncompared[0].matchStatus, undefined);
  assert.deepEqual(
    L.mergeInewsItems(uncompared, fresh, new Set(), { carryPending: false }).map((i) => i.id),
    ["inews-A:2", "inews-B:1"],
  );
  // 一旦完成比對（in_doc / to_cut / removed），下一輪換節即清除
  for (const st of ["in_doc", "to_cut", "removed"]) {
    const done = L.inewsItemsFromSummary(inewsSummary("1400", [{ slug: "舊節已比1400", key: "A:3", version: "v1" }]));
    done[0].matchStatus = st;
    assert.deepEqual(
      L.mergeInewsItems(done, fresh, new Set(), { carryPending: false }).map((i) => i.id),
      ["inews-B:1"],
      `observe 模式下 matchStatus=${st} 應可清除`,
    );
  }
});

test("statusBarView、cutRefreshNote 與 cutWatchView：僅比對模式與異常提示", () => {
  const now = new Date(2026, 11, 17, 15, 0, 0);
  const v = L.statusBarView({
    now,
    auto: false,
    observe: true,
    cutObserve: true,
    show: "1500",
    nextRoundAt: now.getTime() + 45_000,
    lastWrite: null,
  });
  assert.equal(v.tally, "僅比對（供剪輯） 1500");
  assert.equal(v.live, true);
  assert.equal(v.next, "0:45");
  assert.equal(v.hideLastWrite, true);

  const vConnecting = L.statusBarView({
    now,
    auto: false,
    observe: true,
    cutObserve: true,
    show: "",
    nextRoundAt: null,
    lastWrite: null,
  });
  assert.equal(vConnecting.tally, "僅比對（供剪輯）・連線 iNEWS 中");
  assert.equal(vConnecting.live, false);

  // 缺帳密時絕不亮綠燈
  const vErr = L.statusBarView({
    now,
    auto: false,
    observe: true,
    cutObserve: true,
    observeError: "尚未設定 iNEWS 帳號密碼",
    show: "1500",
    nextRoundAt: now.getTime() + 45_000,
    lastWrite: null,
  });
  assert.equal(vErr.tally, "僅比對停擺（缺 iNEWS 帳密）");
  assert.equal(vErr.live, false);
  assert.equal(vErr.next, "—");

  const vSetting = L.statusBarView({
    now,
    auto: true,
    observe: true,
    cutObserve: false,
    show: "1500",
    nextRoundAt: now.getTime() + 10_000,
    lastWrite: null,
  });
  assert.equal(vSetting.tally, "僅比對 1500");
  assert.equal(vSetting.live, true);
  assert.equal(vSetting.hideLastWrite, true);

  assert.equal(L.cutRefreshNote({ cutWatchRunning: false, mode: "observe", show: "1500" }), "");
  assert.equal(L.cutRefreshNote({ cutWatchRunning: true, mode: "observe", show: "1500" }), "iNEWS 僅比對中（1500）");
  assert.equal(L.cutRefreshNote({ cutWatchRunning: true, mode: "full", show: "1500" }), "iNEWS 自動刷新中（1500）");
  assert.equal(
    L.cutRefreshNote({ cutWatchRunning: true, mode: "observe", credError: "缺帳密", compareError: "失敗", notReady: "載入中" }),
    "⚠ 缺帳密"
  );
  assert.equal(
    L.cutRefreshNote({ cutWatchRunning: true, mode: "observe", compareError: "未登入", notReady: "載入中" }),
    "⚠ 協作比對失敗（將自動重試）"
  );
  assert.equal(
    L.cutRefreshNote({ cutWatchRunning: true, mode: "observe", show: "1800", notReady: "協作工具顯示「正在載入共同文章」" }),
    "⏳ 協作視窗尚未就緒，暫停比對"
  );

  const w = L.cutWatchView(
    { running: true, status: { since: "13:50", until: "01:00", round: "15:01:00" } },
    false,
    "iNEWS 僅比對中（1500）"
  );
  assert.equal(w.text, "自動剪輯：運作中（13:50 起補，做到 01:00），上一輪 15:01:00｜iNEWS 僅比對中（1500）");
  // stopping 或 stopped 時不附 refreshNote
  assert.equal(
    L.cutWatchView({ running: true, stopping: true, status: {} }, false, "iNEWS 僅比對中").text,
    "自動剪輯：停止中，這一輪做完就停"
  );
});

test("otherWrittenEntries：排除較早節次重播（docInShow: false）與暫緩／可疑稿（inews.hold）", () => {
  const slugOf = (i) => i.slug;
  const mk = (show, slug, more = {}) => ({
    slug,
    bucket: "passed",
    alreadyInDoc: true,
    docInShow: true,
    inews: { show, key: `${show}-${slug}`, hold: null },
    ...more,
  });
  const items = [
    mk("1500", "合成舊節重播1200", { docInShow: false }),
    mk("1500", "合成可疑暫緩1500", { inews: { show: "1500", key: "k2", hold: "suspect" } }),
    mk("1500", "合成冷卻暫緩1500", { inews: { show: "1500", key: "k3", hold: "cooldown" } }),
    mk("1500", "合成待確認1500", { inews: { show: "1500", key: "k4", hold: "confirm" } }),
    mk("1500", "合成當節新稿1500"),
  ];
  const entries = L.otherWrittenEntries(items, new Set(), new Set(), slugOf);
  assert.deepEqual(entries.map((e) => e.showKey), ["1500|合成當節新稿1500"]);
});

test("otherWrittenEntries：本機暫停後同事已加領稿前綴（removed + docInShow: true）仍補記 [別台寫入]，但不誤記不上網或本台稿", () => {
  const slugOf = (i) => i.slug;
  const mk = (show, slug, more = {}) => ({
    slug,
    title: `${slug}標題`,
    body: `${slug}內文`,
    bucket: "passed",
    alreadyInDoc: false,
    matchStatus: "removed",
    docInShow: false,
    inews: { show, key: `${show}-${slug}`, hold: null },
    ...more,
  });
  const own = mk("1700", "合成本台已寫1700", { docInShow: true });
  const items = [
    mk("1700", "合成暫停後領稿1600", { docInShow: true }),
    mk("1700", "合成已記過領稿1700", { docInShow: true }),
    own,
    mk("1700", "合成不上網剔除1700", { docInShow: false }),
    mk("1700", "合成舊節領稿1200", { docInShow: false }),
    mk("1700", "合成跨日領稿1700", { docInShow: true, crossDay: true }),
    mk("1700", "合成暫緩領稿1700", { docInShow: true, inews: { show: "1700", key: "h1", hold: "suspect" } }),
  ];
  // 模擬重開後只剩 writtenPrints，仍能認出本台已寫過不重記
  const prints = new Set([L.contentPrint(own)]);
  const logged = new Set(["1700|合成已記過領稿1700"]);
  const entries = L.otherWrittenEntries(items, new Set(), logged, slugOf, prints);
  assert.deepEqual(entries.map((e) => e.showKey), ["1700|合成暫停後領稿1600"]);
  // 第二輪已進 logged，不再重複記
  logged.add("1700|合成暫停後領稿1600");
  assert.deepEqual(L.otherWrittenEntries(items, new Set(), logged, slugOf, prints), []);
});

test("協作房間工具函式：正規化、顯示標籤、建議房名、跟隨搬家同步判斷", () => {
  assert.equal(L.normalizeCollabRoom("  helper4 2026/12/17  "), "helper4-20261217");
  assert.equal(L.normalizeCollabRoom("中文房名 01"), "中文房名-01");
  assert.equal(L.collabRoomLabel(""), "預設");
  assert.equal(L.collabRoomLabel(L.DEFAULT_COLLAB_ROOM), "預設");
  assert.equal(L.collabRoomLabel("helper4-20261217"), "helper4-20261217");

  const d = new Date(2026, 11, 17, 16, 0, 0);
  assert.equal(L.suggestCollabRoom("", d), "helper4-20261217");
  assert.equal(L.suggestCollabRoom("helper4-20261217", d), "helper4-20261217-2");
  assert.equal(L.suggestCollabRoom("helper4-20261217-2", d), "helper4-20261217-3");

  assert.equal(L.syncObservedCollabRoom("", L.DEFAULT_COLLAB_ROOM), null, "預設房對預設房不重寫");
  assert.equal(L.syncObservedCollabRoom("", "helper4-20261217"), "helper4-20261217", "跟隨搬家到新房時同步");
  assert.equal(L.syncObservedCollabRoom("helper4-20261217", "helper4-20261217"), null, "相同房間不重複寫");
  assert.equal(L.syncObservedCollabRoom("helper4-20261217", L.DEFAULT_COLLAB_ROOM), "", "搬回預設房清成空字串");
});

test("cutWheelZoom：Ctrl+滾輪放大縮小；縮到 view 邊界再往下滾自動擴大範圍並受上限保護", () => {
  const base = L.cutEditFor({ start: 26251.649, end: 26338.109 });
  // 原本已在全範圍（zoom === view）：Ctrl+往上滾放大、不擴大範圍
  const zoomedIn = L.cutWheelZoom(base, -100, 1000);
  assert.equal(zoomedIn.widened, false);
  assert.ok(zoomedIn.edit.zoom.b - zoomedIn.edit.zoom.a < base.view.b - base.view.a);

  // 還在放大狀態時 Ctrl+往下滾：只縮小回 view，不立刻擴大範圍
  const zoomedOut = L.cutWheelZoom(zoomedIn.edit, 100, 1000);
  assert.equal(zoomedOut.widened, false);
  assert.equal(zoomedOut.edit.extra, 0);

  // 已縮到全範圍再 Ctrl+往下滾：自動擴大範圍（extra +1）
  const widened = L.cutWheelZoom(base, 100, 1000);
  assert.equal(widened.widened, true);
  assert.equal(widened.edit.extra, 1);
  assert.ok(widened.edit.view.a < base.view.a && widened.edit.view.b > base.view.b);

  // 達 1200 秒預覽上限（CUT_PREVIEW_MAX_SECONDS）後停止擴大，避免超過後端限制
  assert.equal(L.CUT_PREVIEW_MAX_SECONDS, 1200);
  let cur = base;
  let guard = 0;
  while (L.cutCanWiden(cur) && guard++ < 50) cur = L.cutWiden(cur);
  assert.ok(guard > 10 && guard < 30, `預期約 18 次內達上限，實際 ${guard}`);
  assert.equal(L.cutCanWiden(cur), false);
  assert.ok((cur.view.b - cur.view.a + 1) * L.CUT_FRAME <= L.CUT_PREVIEW_MAX_SECONDS);
  const capped = L.cutWheelZoom(cur, 100, 1000);
  assert.equal(capped.widened, false);
  assert.equal(capped.edit.extra, cur.extra);
  const sameWiden = L.cutWiden(cur);
  assert.equal(sameWiden.extra, cur.extra);

  // deltaY = 0 或 null edit 不動
  assert.equal(L.cutWheelZoom(base, 0, 1000).widened, false);
  assert.deepEqual(L.cutWheelZoom(null, 100, 1000), { edit: null, widened: false });
});

test("cutProgressState：依重剪請求與剪輯狀態回傳對應四階段步驟與進度", () => {
  const baseRec = { status: "已剪輯", check: "對上", tape_file: "t.mxf" };

  // 重剪出片中
  const exporting = L.cutProgressState(baseRec, null, { kind: "waiting", text: "出片中…" });
  assert.equal(exporting.kind, "working");
  assert.equal(exporting.animated, true);
  assert.deepEqual(exporting.steps.map((s) => s.state), ["done", "active", "todo", "todo"]);

  // 等錄影
  const waitRec = L.cutProgressState(baseRec, null, { kind: "waiting", text: "出片中（等錄影錄完）" });
  assert.deepEqual(waitRec.steps.map((s) => s.state), ["active", "todo", "todo", "todo"]);

  // 剪輯程式未回應（stale）
  const stale = L.cutProgressState(baseRec, null, { kind: "stale", text: "剪輯程式好像沒在跑" });
  assert.equal(stale.kind, "warn");
  assert.equal(stale.steps[0].state, "warn");

  // 重剪失敗或頭尾比對異常
  const err = L.cutProgressState(baseRec, null, { kind: "error", text: "重剪失敗" });
  assert.equal(err.kind, "error");
  assert.equal(err.steps[2].state, "error");

  // 已確認（按過「對」）
  const confirmed = L.cutProgressState(baseRec, { verdict: "對" }, { kind: "none", text: "" });
  assert.equal(confirmed.kind, "confirmed");
  assert.equal(confirmed.percent, 100);
  assert.deepEqual(confirmed.steps.map((s) => s.state), ["done", "done", "done", "done"]);

  // 已剪但待確認（對不上／草稿／無 2B）
  const pending = L.cutProgressState({ status: "已剪輯", check: "草稿", tape_file: "t.mxf" }, null, { kind: "none", text: "" });
  assert.equal(pending.kind, "pending");
  assert.deepEqual(pending.steps.map((s) => s.state), ["done", "done", "warn", "todo"]);

  // 已剪完成（對上、尚未人工按對）
  const done = L.cutProgressState(baseRec, null, { kind: "ok", text: "已換新片" });
  assert.equal(done.kind, "done");
  assert.equal(done.percent, 100);

  // 等待中 / 不出片 / 不處理 / 未選取
  assert.equal(L.cutProgressState({ status: "等待中", reason: "等錄影" }, null, null).kind, "working");
  assert.equal(L.cutProgressState({ status: "不出片", reason: "找不到" }, null, null).kind, "error");
  assert.equal(L.cutProgressState({ status: "不處理", reason: "TEL" }, null, null).kind, "idle");
  assert.equal(L.cutProgressState(null, null, null).kind, "idle");
});

test("cutDeliverState／cutDeliverAlerts／cutRightButtonText：搬移進度、滿碟告警與左側標籤切換", () => {
  const rec = { status: "已剪輯", check: "對上", output: "E:\\cut\\a.mp4", start: 64800 };
  const rev = { verdict: "對" };
  const nowMs = 1_797_504_000_000;

  // 未啟用 deliver_root：維持 none，不顯示搬移中
  const off = L.cutDeliverState("合成A1800", rec, rev, { day: "20261217", deliverEnabled: false, nowMs });
  assert.equal(off.kind, "none");
  assert.equal(L.cutRightButtonText(true, off), "✓ 已確認（撤回）");

  // 已按對、但自動剪輯未啟動同步 → paused（待搬移）
  const paused = L.cutDeliverState("合成A1800", rec, rev, {
    day: "20261217",
    deliverEnabled: true,
    watchRunning: false,
    nowMs,
  });
  assert.equal(paused.kind, "paused");
  assert.equal(paused.busy, false);
  assert.deepEqual(L.cutLabel(rec, rev, paused), { text: "待搬移", kind: "deliver-paused" });
  assert.equal(L.cutRightButtonText(true, paused), "⏸ 未啟動同步（待搬移）");

  // 已按對、同步運作中剛排進搬移佇列 → queued（等待搬移）
  const queued = L.cutDeliverState("合成A1800", rec, rev, {
    day: "20261217",
    deliverEnabled: true,
    watchRunning: true,
    nowMs,
  });
  assert.equal(queued.kind, "queued");
  assert.equal(queued.busy, true);
  assert.deepEqual(L.cutLabel(rec, rev, queued), { text: "等待搬移", kind: "moving" });
  assert.equal(L.cutRightButtonText(true, queued), "⏳ 等待搬移…");

  // 正在複製中（0% 與 45%）
  const copyingStart = L.cutDeliverState("合成A1800", rec, rev, {
    day: "20261217",
    deliverEnabled: true,
    delivering: { day: "20261217", slug: "合成A1800", folder: "1218早播", percent: 0, updated_at: nowMs / 1000 - 1 },
    nowMs,
  });
  assert.equal(copyingStart.kind, "copying");
  assert.deepEqual(L.cutLabel(rec, rev, copyingStart), { text: "搬移中", kind: "moving" });
  assert.equal(L.cutRightButtonText(true, copyingStart), "🚚 搬移中…");

  const copying = L.cutDeliverState("合成A1800", rec, rev, {
    day: "20261217",
    deliverEnabled: true,
    delivering: { day: "20261217", slug: "合成A1800", folder: "1218早播", percent: 45, updated_at: nowMs / 1000 - 2 },
    nowMs,
  });
  assert.equal(copying.kind, "copying");
  assert.deepEqual(L.cutLabel(rec, rev, copying), { text: "搬移中 45%", kind: "moving" });
  assert.equal(L.cutRightButtonText(true, copying), "🚚 搬移中 45%");

  // 滿碟失敗後重試中（retrying: true）
  const retrying = L.cutDeliverState("合成A1800", rec, rev, {
    day: "20261217",
    deliverEnabled: true,
    delivering: { day: "20261217", slug: "合成A1800", folder: "1218早播", percent: 30, retrying: true, updated_at: nowMs / 1000 - 1 },
    nowMs,
  });
  assert.equal(retrying.kind, "retrying");
  assert.deepEqual(L.cutLabel(rec, rev, retrying), { text: "重試搬移 30%", kind: "moving" });
  assert.equal(L.cutRightButtonText(true, retrying), "↻ 重試搬移中 30%");

  // 搬移超過 25 秒無進度 → stalled 並進入告警
  const stalled = L.cutDeliverState("合成A1800", rec, rev, {
    day: "20261217",
    deliverEnabled: true,
    delivering: { day: "20261217", slug: "合成A1800", folder: "1218早播", percent: 60, started_at: 100, updated_at: nowMs / 1000 - 40 },
    nowMs,
  });
  assert.equal(stalled.kind, "stalled");
  assert.equal(stalled.alert, true);
  assert.deepEqual(L.cutLabel(rec, rev, stalled), { text: "搬移卡住", kind: "deliver-err" });

  // 對方滿碟錯誤 → 紅標「空間不足」＋「對」按鈕顯示重試搬移中；未啟動同步時不標 busy
  const diskFull = L.cutDeliverState("合成A1800", rec, rev, {
    day: "20261217",
    deliverEnabled: true,
    watchRunning: true,
    delivered: {
      合成A1800: { status: "error", error_kind: "disk_full", folder: "1218早播", error: "空間不足（剩 5 MB）", first_at: "2026-12-17T18:35:00" },
    },
    nowMs,
  });
  assert.equal(diskFull.kind, "error");
  assert.equal(diskFull.busy, true);
  assert.equal(diskFull.alert, true);
  assert.deepEqual(L.cutLabel(rec, rev, diskFull), { text: "空間不足", kind: "deliver-err" });
  assert.equal(L.cutRightButtonText(true, diskFull), "⚠ 空間不足（重試搬移中）");

  const diskFullPaused = L.cutDeliverState("合成A1800", rec, rev, {
    day: "20261217",
    deliverEnabled: true,
    watchRunning: false,
    delivered: {
      合成A1800: { status: "error", error_kind: "disk_full", folder: "1218早播", error: "空間不足（剩 5 MB）", first_at: "2026-12-17T18:35:00" },
    },
    nowMs,
  });
  assert.equal(diskFullPaused.kind, "error");
  assert.equal(diskFullPaused.busy, false);
  assert.equal(diskFullPaused.alert, true);
  assert.equal(L.cutRightButtonText(true, diskFullPaused), "⚠ 空間不足（未啟動同步）");

  // 搬移完成後回到「已確認」
  const done = L.cutDeliverState("合成A1800", rec, rev, {
    day: "20261217",
    deliverEnabled: true,
    delivered: { 合成A1800: { status: "ok", stamp: "100:1", dest: "\\\\nas\\1218早播\\a.mp4" } },
    nowMs,
  });
  assert.equal(done.kind, "done");
  assert.equal(done.busy, false);
  assert.deepEqual(L.cutLabel(rec, rev, done), { text: "已確認", kind: "reviewed" });

  // cutDeliverAlerts 去重並合併 delivered／watchAlerts／stalled delivering
  const alerts = L.cutDeliverAlerts({
    delivered: { 合成A1800: { status: "error", error_kind: "disk_full", error: "空間不足", first_at: "t1" } },
    watchAlerts: {
      "20261217|合成A1800": { slug: "合成A1800", error_kind: "disk_full", error: "空間不足", first_at: "t1" },
      "20261217|合成B1800": { slug: "合成B1800", error_kind: "io_error", error: "連線中斷", first_at: "t2" },
    },
    delivering: { slug: "合成C1800", folder: "1218早播", started_at: 1, updated_at: nowMs / 1000 - 35 },
    nowMs,
  });
  assert.equal(alerts.length, 3);
  assert.deepEqual(alerts.map((a) => a.slug), ["合成C1800", "合成A1800", "合成B1800"]);
  assert.ok(alerts[1].title.includes("空間不足"));
});

test("cutDeliverControl／cutDeliverState／cutDeliverAlerts：人工重剪與對皆可停止搬移與恢復", () => {
  const nowMs = 1_797_504_000_000;
  const humanRec = { status: "已剪輯", check: "人工", output: "E:\\cut\\h.mp4", start: 64800 };
  const humanRev = { verdict: "重剪" };

  // 人工重剪在等待／搬移／重試／錯誤／待搬移狀態皆顯示「⏹ 停止搬移」
  for (const extra of [
    { watchRunning: true },
    { watchRunning: false },
    { watchRunning: true, delivering: { day: "20261217", slug: "人工A1800", folder: "1218早播", percent: 25, updated_at: nowMs / 1000 - 1 } },
    { watchRunning: true, delivering: { day: "20261217", slug: "人工A1800", folder: "1218早播", percent: 25, retrying: true, updated_at: nowMs / 1000 - 1 } },
    { watchRunning: true, delivered: { 人工A1800: { status: "error", error_kind: "disk_full", error: "空間不足" } } },
  ]) {
    const st = L.cutDeliverState("人工A1800", humanRec, humanRev, { day: "20261217", deliverEnabled: true, nowMs, ...extra });
    const ctrl = L.cutDeliverControl(st);
    assert.equal(ctrl.show, true);
    assert.equal(ctrl.action, "stop");
    assert.equal(ctrl.text, "⏹ 停止搬移");
  }

  // 停止後忽略過期錯誤，標籤顯示「已停止搬移」，按鈕切回「▶ 繼續搬移」，且正確率維持「重剪」
  const stoppedRev = { verdict: "重剪", deliver: "stop" };
  const stopped = L.cutDeliverState("人工A1800", humanRec, stoppedRev, {
    day: "20261217",
    deliverEnabled: true,
    watchRunning: false,
    delivered: { 人工A1800: { status: "error", error_kind: "disk_full", error: "空間不足" } },
    nowMs,
  });
  assert.equal(stopped.kind, "stopped");
  assert.equal(stopped.busy, false);
  assert.equal(stopped.alert, false);
  assert.deepEqual(L.cutLabel(humanRec, stoppedRev, stopped), { text: "已停止搬移", kind: "deliver-stopped" });
  assert.equal(L.cutDeliverControl(stopped).action, "resume");
  assert.equal(L.cutDeliverControl(stopped).text, "▶ 繼續搬移");
  const stats = L.cutStats({ 人工A1800: humanRec }, { 人工A1800: stoppedRev });
  assert.equal(stats.wrong, 1);
  assert.equal(stats.right, 0);

  // 背景運作中尚殘留 active.json → stopping；背景未啟動則忽略過期 active.json 直接顯示 stopped
  const stopping = L.cutDeliverState("人工A1800", humanRec, stoppedRev, {
    day: "20261217",
    deliverEnabled: true,
    watchRunning: true,
    delivering: { day: "20261217", slug: "人工A1800", folder: "1218早播", percent: 50, updated_at: nowMs / 1000 - 1 },
    nowMs,
  });
  assert.equal(stopping.kind, "stopping");
  assert.equal(L.cutDeliverControl(stopping).disabled, true);
  assert.deepEqual(L.cutLabel(humanRec, stoppedRev, stopping), { text: "停止搬移中", kind: "moving" });

  const staleActiveWhenOff = L.cutDeliverState("人工A1800", humanRec, stoppedRev, {
    day: "20261217",
    deliverEnabled: true,
    watchRunning: false,
    delivering: { day: "20261217", slug: "人工A1800", folder: "1218早播", percent: 50, updated_at: nowMs / 1000 - 60 },
    nowMs,
  });
  assert.equal(staleActiveWhenOff.kind, "stopped");
  assert.equal(staleActiveWhenOff.alert, false);

  // cutDeliverAlerts 傳入 state/reviews/day 時過濾當日已停止與已撤回確認，不誤濾跨日告警
  const filtered = L.cutDeliverAlerts({
    day: "20261217",
    state: {
      人工A1800: humanRec,
      撤回B1800: { status: "已剪輯", check: "對上", output: "E:\\cut\\b.mp4", start: 64860 },
      正常C1800: humanRec,
    },
    reviews: {
      人工A1800: stoppedRev,
    },
    delivered: {
      人工A1800: { status: "error", error_kind: "disk_full", error: "空間不足" },
      撤回B1800: { status: "error", error_kind: "disk_full", error: "空間不足" },
      正常C1800: { status: "error", error_kind: "disk_full", error: "空間不足" },
    },
    watchAlerts: {
      "20261216|人工A1800": { day: "20261216", slug: "人工A1800", error_kind: "io_error", error: "昨日斷線" },
      "20261216|跨日D2400": { day: "20261216", slug: "跨日D2400", error_kind: "io_error", error: "昨日斷線" },
    },
    nowMs,
  });
  assert.deepEqual(filtered.map((a) => a.slug), ["正常C1800", "人工A1800", "跨日D2400"]);
});

test("describeInewsRound／stuckLine／freshEmptyLine：自動刷新與等待紀錄文案", () => {
  const normal = L.describeInewsRound({
    show: "1800",
    now: "18:05:00",
    switched_early: true,
    range_start: "18:00:00",
    start_source: "硬時間",
    range_end: "18:05:00",
    end_show: "1900",
    end_source: "開播",
    stories: [{ show: "1800" }, { show: "1700" }],
    pending: 3,
    retrieved: 10,
    list_count: 15,
    cutoff_title: "廣告",
    cutoff_rule: "last_prefixed",
    events: ["換節"],
    warnings: ["有警告"],
  });
  assert.match(normal, /1800 節（現在 18:05:00，已提前換到這一節）/);
  assert.match(normal, /已播出 1 則、範圍內尚未播出 3 則/);
  assert.match(normal, /標記式截止：「廣告」/);
  assert.match(normal, /・換節/);
  assert.match(normal, /⚠ 有警告/);

  const offAir = L.describeInewsRound({
    show: "2200",
    off_air: true,
    program: "關鍵時刻",
    now: "22:01:00",
    range_start: "22:00:00",
    start_source: "設定",
    range_end: "23:00:00",
  });
  assert.match(offAir, /2200 停播（關鍵時刻）/);

  const stuckItems = [
    { kind: "Passed", bucket: "passed", included: true, dto: { Passed: { slug: "測試A1800" } }, inews: { key: "k1", version: "1", hold: "suspect" } },
  ];
  assert.equal(L.stuckLine(stuckItems, [], new Set()), "[等待寫入] 1 則還沒寫：測試A1800（可疑稿，等人工確認）");
  assert.equal(L.stuckLine([], [], new Set()), "");

  const freshLine = L.freshEmptyLine(stuckItems, [], [{ id: "h1" }], "1700", L.cardSlug);
  assert.equal(freshLine, "[等待寫入] 寫入前再擋一次後沒有可寫的：1 則這次 session 已寫過同一版本（測試A1800）；1 則等 1700 節收尾");
});

test("cutClock／cutSeconds／cutDetailTitle／cutFrameNote：剪輯清單與詳情標題", () => {
  assert.equal(L.cutClock("18:05:12"), "18:05");
  assert.equal(L.cutClock(""), "");
  assert.equal(L.cutSeconds({ start: 10.2, end: 25.8 }), 16);
  assert.equal(L.cutSeconds({ start: 10 }), null);
  assert.equal(L.cutDetailTitle({ title: "  合成焦點新聞 標題測試範例  " }), "合成焦點新聞 標題測試範例");
  assert.equal(L.cutDetailTitle({ title: "   " }), "");
  assert.equal(L.cutDetailTitle({}), "");
  assert.equal(L.cutDetailTitle(null), "");

  assert.equal(L.cutFrameNote({ player: "product" }), "");
  assert.equal(L.cutFrameNote({ player: "preview", pv: { loading: true, seconds: 30 } }), "預覽準備中（約 3s）…");
  assert.equal(L.cutFrameNote({ player: "preview", pv: { error: "讀不到" } }), "⚠ 預覽失敗");
  assert.equal(L.cutFrameNote({ player: "preview", pv: { error: "無法讀取超長錯誤訊息".repeat(10) } }), "⚠ 預覽失敗");
  assert.equal(L.cutFrameNote({ player: "preview", shownFrame: { want: 5, got: null } }), "超出預覽範圍");
  assert.equal(L.cutFrameNote({ player: "preview", shownFrame: { want: 5, got: 4 } }), "⚠ 格號不符");
  assert.equal(L.cutFrameNote({ player: "preview", shownFrame: { want: 5, got: 5 } }), "格號已確認 ✓");
  assert.equal(L.cutFrameNote({ player: "preview" }), "");

  assert.equal(L.cutFrameNoteTitle({ player: "product" }), "");
  assert.match(L.cutFrameNoteTitle({ player: "preview", pv: { loading: true, seconds: 30 } }), /ch04 預覽準備中（30 秒的範圍，約 3 秒）/);
  assert.equal(L.cutFrameNoteTitle({ player: "preview", pv: { error: "讀不到" } }), "⚠ ch04 預覽失敗：讀不到");
  const longErr = "無法讀取超長錯誤訊息".repeat(10);
  assert.equal(L.cutFrameNoteTitle({ player: "preview", pv: { error: longErr } }), `⚠ ch04 預覽失敗：${longErr}`);
  assert.equal(L.cutFrameNoteTitle({ player: "preview", shownFrame: { want: 5, got: null } }), "播放頭在預覽範圍外");
  assert.equal(L.cutFrameNoteTitle({ player: "preview", shownFrame: { want: 5, got: 4 } }), "⚠ 畫面是第 4 格，時間軸是第 5 格：不能送出");
  assert.equal(L.cutFrameNoteTitle({ player: "preview", shownFrame: { want: 5, got: 5 } }), "畫面格號已確認 ✓");
  assert.equal(L.cutFrameNoteTitle({ player: "preview" }), "");
});

test("collectOtherWritten：排除本台已寫與清除 keep_refresh 舊紀錄", () => {
  const item = (slug, show, extra = {}) => ({
    kind: "Passed",
    bucket: "passed",
    alreadyInDoc: true,
    docInShow: true,
    dto: { Passed: { slug, time: "18:05:00" } },
    inews: show ? { show, key: slug, version: "1" } : null,
    ...extra,
  });
  const loggedSlugs = new Set(["1800|抓新稿1800", "1800|已記稿1800"]);
  const writtenStories = new Map([["k1", { show: "1800", slug: "本台稿1800" }]]);
  const res = L.collectOtherWritten(
    [
      item("本台稿1800", "1800"),
      item("手動稿1800", null),
      item("已記稿1800", "1800"),
      item("抓新稿1800", "1800", { matchStatus: "keep_refresh" }),
      item("別台稿1800", "1800"),
    ],
    {
      writtenStories,
      writtenSlugs: new Set(["手動稿1800"]),
      writtenPrints: new Set(),
      loggedSlugs,
      slugOf: L.cardSlug,
      timeOf: (i) => i.dto.Passed.time,
    },
  );
  assert.deepEqual(res.clearedSlugs, ["1800|抓新稿1800"]);
  assert.deepEqual(res.entries.map((e) => e.slug), ["抓新稿1800", "別台稿1800"]);
  assert.equal(loggedSlugs.has("1800|別台稿1800"), true);
  assert.equal(res.logLine, "[別台寫入] 已在文件、不是這台寫的：2 則（抓新稿1800、別台稿1800）｜播出 18:05:00、18:05:00");
});

test("cutEdgeFrameAt：點在右邊線 pos(outF + 1) 回傳 outF（不跳 +1 格），左右邊界皆精準對齊", () => {
  const view = { a: -10, b: 89 }; // 100 格
  const width = 1000;
  // 重現舊 BUG：原本用 cutFrameAt(pos(outF + 1) * w) 會算出 outF + 1
  const outF = 50;
  const xOut = L.cutPos(outF + 1, view) * width;
  assert.equal(L.cutFrameAt(xOut, width, view), outF + 1, "舊的 cutFrameAt 在右邊線會多 1 格");
  assert.equal(L.cutEdgeFrameAt("out", xOut, width, view), outF, "cutEdgeFrameAt('out') 精準回傳 outF");

  // 點在左邊線 pos(inF) 回傳 inF
  const inF = 12;
  const xIn = L.cutPos(inF, view) * width;
  assert.equal(L.cutEdgeFrameAt("in", xIn, width, view), inF);

  // 非整除寬度下，所有格的左右邊線都無誤差
  const oddWidth = 733;
  for (const f of [-10, -1, 0, 25, 50, 88, 89]) {
    assert.equal(L.cutEdgeFrameAt("in", L.cutPos(f, view) * oddWidth, oddWidth, view), f, `in f=${f}`);
    assert.equal(L.cutEdgeFrameAt("out", L.cutPos(f + 1, view) * oddWidth, oddWidth, view), f, `out f=${f}`);
  }

  // 超出視窗兩端會夾回 [view.a, view.b]
  assert.equal(L.cutEdgeFrameAt("in", -50, width, view), view.a);
  assert.equal(L.cutEdgeFrameAt("in", width + 50, width, view), view.b);
  assert.equal(L.cutEdgeFrameAt("out", 0, width, view), view.a);
  assert.equal(L.cutEdgeFrameAt("out", width + 50, width, view), view.b);
});

test("cutGrabTarget：邊線 ±8px 與 warm-studio 外側起點／終點膠囊皆可命中，尺規與其他區域為播放頭", () => {
  const e = { inF: 20, outF: 69, zoom: { a: 0, b: 99 } }; // xIn = 200, xOut = 700 (width 1000)
  const base = { width: 1000, rulerH: 24, trackTop: 32, trackHeight: 92 };
  // 尺規上永遠是播放頭
  assert.equal(L.cutGrabTarget(e, { ...base, x: 200, y: 12, hasCapsules: true }), "head");
  // 左右邊線 ±8px 內命中
  assert.equal(L.cutGrabTarget(e, { ...base, x: 206, y: 40, hasCapsules: false }), "in");
  assert.equal(L.cutGrabTarget(e, { ...base, x: 694, y: 110, hasCapsules: false }), "out");
  assert.equal(L.cutGrabTarget(e, { ...base, x: 450, y: 78, hasCapsules: true }), "head");
  // 外側「起點／終點」膠囊（軌道中間高度 y=78，邊線外側 24px）只在有膠囊主題命中
  assert.equal(L.cutGrabTarget(e, { ...base, x: 176, y: 78, hasCapsules: true }), "in");
  assert.equal(L.cutGrabTarget(e, { ...base, x: 724, y: 78, hasCapsules: true }), "out");
  assert.equal(L.cutGrabTarget(e, { ...base, x: 176, y: 78, hasCapsules: false }), "head");
  assert.equal(L.cutGrabTarget(e, { ...base, x: 724, y: 78, hasCapsules: false }), "head");
  // 膠囊上方／下方空白處不誤抓邊線，維持移動播放頭
  assert.equal(L.cutGrabTarget(e, { ...base, x: 176, y: 40, hasCapsules: true }), "head");
  assert.equal(L.cutGrabTarget(e, { ...base, x: 724, y: 116, hasCapsules: true }), "head");
});

test("cutShouldStopAtOut／cutHitOutStop：ch04 從區間內播放到 OUT 自動暫停，停在 OUT 再按繼續播", () => {
  const e = L.cutEditFor(tlRec); // inF=0, outF=2590, head=0
  assert.equal(L.cutShouldStopAtOut(e, "preview"), true, "ch04 預覽且 head < outF → 啟用 OUT 自動暫停");
  assert.equal(L.cutShouldStopAtOut(L.cutSetHead(e, 2589), "preview"), true);
  assert.equal(L.cutShouldStopAtOut(L.cutSetHead(e, 2590), "preview"), false, "停在 OUT 再按播放 → 繼續往後播");
  assert.equal(L.cutShouldStopAtOut(L.cutSetHead(e, 2600), "preview"), false, "OUT 之後按播放 → 不停");
  assert.equal(L.cutShouldStopAtOut(e, "product"), false, "成品模式不用 ch04 OUT 暫停");
  assert.equal(L.cutShouldStopAtOut(null, "preview"), false);

  assert.equal(L.cutHitOutStop(e, 2589, true), false, "尚未到達 OUT");
  assert.equal(L.cutHitOutStop(e, 2590, true), true, "剛好播到 OUT → 觸發暫停");
  assert.equal(L.cutHitOutStop(e, 2592, true), true, "跳格超過 OUT → 觸發暫停並校正回 OUT");
  assert.equal(L.cutHitOutStop(e, 2590, false), false, "未啟用 stopAtOut → 不停");
  assert.equal(L.cutHitOutStop(e, NaN, true), false);
});

test("cutEditForRecord：允許跨午夜負數 guess（>= -7200），拒絕過小負數、NaN／Infinity 與無效 written（P3-2）", () => {
  // 跨午夜前一日片段：例如 00:05 播出的 24 節新聞，guess 在前一天 23:58（-120 秒）
  const crossMid = L.cutEditForRecord({ status: "不出片", written: "00:05:00", guess: -120, tape_seconds: 60 });
  assert.ok(crossMid);
  assert.equal(crossMid.origin, -120);
  assert.equal(crossMid.rough, true);
  assert.equal(L.cutClockText(crossMid.origin), "前一天 23:58:00.000");

  // 邊界 -7200 允許；低於 -7200、NaN、Infinity 一律回 null
  assert.equal(L.cutEditForRecord({ status: "不出片", written: "00:05:00", guess: -7200 }).origin, -7200);
  assert.equal(L.cutEditForRecord({ status: "不出片", written: "00:05:00", guess: -7201 }), null);
  assert.equal(L.cutEditForRecord({ status: "不出片", written: "00:05:00", guess: NaN }), null);
  assert.equal(L.cutEditForRecord({ status: "不出片", written: "00:05:00", guess: Infinity }), null);

  // 缺少 guess（undefined / null）時退回 cutAiredAt；written 無效（cutAiredAt 回 -1）回 null
  assert.equal(L.cutEditForRecord({ status: "不出片", guess: null, written: "00:05:00" }).origin, 300);
  assert.equal(L.cutEditForRecord({ status: "不出片", guess: null, written: "" }), null);
  assert.equal(L.cutEditForRecord({ status: "不出片" }), null);
});

test("cutView／cutCanWiden：801～900 秒長片段自動夾住單邊 pad，預覽總長不超過 1200 秒（P3-2）", () => {
  for (const dur of [850, 900]) {
    const edit = L.cutEditFor({ status: "已剪輯", start: 1000, end: 1000 + dur });
    assert.ok(edit);
    const totalSec = (edit.view.b - edit.view.a + 1) * L.CUT_FRAME;
    assert.ok(totalSec <= L.CUT_PREVIEW_MAX_SECONDS, `${dur}s 預覽總長 ${totalSec}s 不可超過 ${L.CUT_PREVIEW_MAX_SECONDS}s`);
    assert.ok(edit.view.a < edit.baseIn && edit.view.b > edit.baseOut, `${dur}s 仍有預留兩側 pad`);
    assert.equal(L.cutCanWiden(edit), false, `${dur}s 已達 1200s 上限，不可再擴大`);
    assert.deepEqual(L.cutWiden(edit).view, edit.view);
  }

  // 極端超長片段（> 1200s）：pad 夾成 0，不爆負 pad
  const hugeView = L.cutView(0, Math.ceil(1300 / L.CUT_FRAME));
  assert.equal(hugeView.a, 0);
  assert.equal(L.cutCanWiden({ baseIn: 0, baseOut: Math.ceil(1300 / L.CUT_FRAME), extra: 0, view: hugeView }), false);
  assert.equal(L.cutCanWiden(null), false);
});

test("cutShouldReattachPreview／cutShouldRetryPreview：DOM 重建自動重掛預覽與失敗重試判斷（P3-1）", () => {
  assert.equal(L.cutShouldReattachPreview({ player: "preview", pv: { url: "cutmedia/p.mp4", token: 5 }, mediaSeq: 5 }), true);
  assert.equal(L.cutShouldReattachPreview({ player: "product", pv: { url: "cutmedia/p.mp4", token: 5 }, mediaSeq: 5 }), false);
  assert.equal(L.cutShouldReattachPreview({ player: "preview", pv: { loading: true, token: 5 }, mediaSeq: 5 }), false);
  assert.equal(L.cutShouldReattachPreview({ player: "preview", pv: { url: "cutmedia/p.mp4", token: 4 }, mediaSeq: 5 }), false);
  assert.equal(L.cutShouldReattachPreview({}), false);

  assert.equal(L.cutShouldRetryPreview({ pv: { error: "讀不到錄影" }, edit: { origin: 100 } }), true);
  assert.equal(L.cutShouldRetryPreview({ pv: { url: "cutmedia/p.mp4" }, edit: { origin: 100 } }), false);
  assert.equal(L.cutShouldRetryPreview({ pv: { error: "讀不到錄影" }, edit: null }), false);
  assert.equal(L.cutShouldRetryPreview({}), false);
});

test("recordAutoWrite 整批被 dropped_slugs 濾掉時不記本台自寫，且保留 refreshArmed 讓下輪 [別台寫入] 補認", () => {
  const rec = { writtenKeys: new Set(), writtenSlugs: new Set(), writtenStories: new Map(), writtenPrints: new Set() };
  const [a, b] = L.inewsItemsFromSummary(
    inewsSummary("1800", [
      { slug: "合成整批濾甲1800", key: "A:1", version: "v1" },
      { slug: "合成整批濾乙1800", key: "A:2", version: "v1" },
    ])
  );
  a.time = "18:10:00";
  b.time = "18:11:00";
  a.matchStatus = "to_cut";
  b.matchStatus = "keep_refresh";

  // 整批都被寫前重比對濾掉
  const actual = L.recordAutoWrite([a, b], rec, appSlugOf, ["合成整批濾甲1800", "合成整批濾乙1800"]);
  assert.deepEqual(actual, []);
  assert.equal(rec.writtenKeys.size, 0);
  assert.equal(rec.writtenSlugs.size, 0);
  assert.equal(rec.writtenStories.size, 0);
  assert.equal(rec.writtenPrints.size, 0);
  assert.equal(a.alreadyInDoc, true);
  assert.equal(a.included, false);
  assert.equal(b.alreadyInDoc, true);
  assert.equal(b.included, false);

  // prelistDoneAfterWrite 在 wrote=false（res.message === null 或逾時）不推進
  assert.equal(L.prelistDoneAfterWrite("1218", "1219", false), "1218");
  assert.equal(L.prelistDoneAfterWrite("1218", "1219", true), "1219");

  // 下一輪比對看到兩則皆已在文件，正確進 [別台寫入]
  a.matchStatus = "in_doc";
  a.docInShow = true;
  b.matchStatus = "in_doc";
  b.docInShow = true;
  const res = L.collectOtherWritten([a, b], {
    writtenStories: rec.writtenStories,
    writtenSlugs: rec.writtenSlugs,
    writtenPrints: rec.writtenPrints,
    loggedSlugs: new Set(),
    slugOf: appSlugOf,
    timeOf: (i) => i.time,
  });
  assert.deepEqual(res.entries.map((e) => e.slug), ["合成整批濾甲1800", "合成整批濾乙1800"]);
});

test("normalizeAiredTime 與 writePartsWithMeta：1-to-1 meta 與時間正規化", () => {
  assert.equal(L.normalizeAiredTime("9:05:00"), "09:05:00");
  assert.equal(L.normalizeAiredTime("18:31:44"), "18:31:44");
  assert.equal(L.normalizeAiredTime("24:05:00"), "24:05:00");
  assert.equal(L.normalizeAiredTime("-"), "");
  assert.equal(L.normalizeAiredTime(""), "");
  assert.equal(L.normalizeAiredTime("18:31"), "");
  assert.equal(L.normalizeAiredTime("26:00:00"), "");
  assert.equal(L.normalizeAiredTime("12:60:00"), "");
  assert.equal(L.normalizeAiredTime(null), "");

  const [s1, s2] = L.inewsItemsFromSummary(
    inewsSummary("1800", [
      { slug: "合成甲1800", key: "K:1", version: "v1" },
      { slug: "合成乙1800", key: "K:2", version: "v1" },
    ])
  );
  s1.time = "9:05:00";
  s1.matchStatus = "to_cut";
  s2.time = "-";
  s2.matchStatus = "keep_refresh";

  const pieces = [{ text: "==== 18 ====" }, { items: [s1, s2] }];
  const { parts, eventMetas, items } = L.writePartsWithMeta(
    pieces,
    appSlugOf,
    (list) => list.map((x) => `${appSlugOf(x)} body`).join("\n"),
    (x) => ({
      show: x.inews?.show ?? "",
      aired: L.normalizeAiredTime(x.time),
      refresh: x.matchStatus === "keep_refresh",
    }),
  );
  assert.equal(parts.length, 3);
  assert.equal(eventMetas.length, 3);
  assert.equal(items.length, 3);
  assert.deepEqual(parts[0], { text: "==== 18 ====" });
  assert.deepEqual(eventMetas[0], { show: "", aired: "", refresh: false });
  assert.equal(items[0], null);
  assert.equal(parts[1].slug, "合成甲1800");
  assert.deepEqual(eventMetas[1], { show: "1800", aired: "09:05:00", refresh: false });
  assert.equal(items[1], s1);
  assert.equal(parts[2].slug, "合成乙1800");
  assert.deepEqual(eventMetas[2], { show: "1800", aired: "", refresh: true });
  assert.equal(items[2], s2);
});

test("reconcileUnconfirmedWrites：覆蓋 key／(show,slug)／資料夾無 inews／領稿／(勿上網)／prelisted／crossDay／未進文件重寫", () => {
  const mk = (slug, show, key, extra = {}) => ({
    kind: "Passed",
    bucket: "passed",
    alreadyInDoc: false,
    docInShow: false,
    crossDay: false,
    prelisted: false,
    matchStatus: "to_cut",
    dto: { Passed: { slug, time: "18:05:00" } },
    inews: show !== null ? { show, key, version: "v1" } : null,
    ...extra,
  });

  const cByKey = mk("合成Key甲1800", "1800", "A:1", { alreadyInDoc: true, docInShow: true, matchStatus: "in_doc" });
  const cByShowSlug = mk("合成換Key乙1800", "1800", "A:9", { alreadyInDoc: true, docInShow: true, matchStatus: "in_doc" });
  const cFolder = mk("合成資料夾丙", null, null, { alreadyInDoc: true, docInShow: true, matchStatus: "in_doc" });
  const cClaimed = mk("合成領稿丁1800", "1800", "A:4", { alreadyInDoc: false, docInShow: true, matchStatus: "removed" });
  const cNoUpload = mk("合成勿上網戊1800", "1800", "A:5", { alreadyInDoc: false, docInShow: false, matchStatus: "removed" });
  const cPrelisted = mk("合成預列己1800", "1800", "A:6", { alreadyInDoc: false, docInShow: false, matchStatus: "removed", prelisted: true });
  const cCrossDay = mk("合成跨天庚1800", "1800", "A:7", { alreadyInDoc: false, docInShow: false, matchStatus: "removed", crossDay: true, prelisted: true });
  const cStillToCut = mk("合成未進辛1800", "1800", "A:8", { alreadyInDoc: false, docInShow: false, matchStatus: "to_cut" });
  const cStillRefresh = mk("合成仍抓新壬1800", "1800", "A:10", { alreadyInDoc: false, docInShow: false, matchStatus: "keep_refresh" });
  const cOtherShowSameSlug = mk("合成同題1700", "1700", "B:1", { alreadyInDoc: true, docInShow: true, matchStatus: "in_doc" });
  const cUnmarkedRemoved = mk("合成人工X癸1800", "1800", "A:11", { alreadyInDoc: false, docInShow: false, matchStatus: "removed" });

  const unconfirmed = [
    { slug: "合成Key甲1800", show: "1800", key: "A:1|v1", hasMarker: false, manual: false, refresh: false },
    { slug: "合成換Key乙1800", show: "1800", key: "A:2|v1", hasMarker: false, manual: false, refresh: true },
    { slug: "合成資料夾丙", show: "", key: null, hasMarker: false, manual: true, refresh: false },
    { slug: "合成領稿丁1800", show: "1800", key: "A:4|v1", hasMarker: false, manual: false, refresh: false },
    { slug: "合成勿上網戊1800", show: "1800", key: "A:5|v1", hasMarker: true, manual: false, refresh: false },
    { slug: "合成預列己1800", show: "1800", key: "A:6|v1", hasMarker: false, manual: false, refresh: false },
    { slug: "合成跨天庚1800", show: "1800", key: "A:7|v1", hasMarker: true, manual: false, refresh: false },
    { slug: "合成未進辛1800", show: "1800", key: "A:8|v1", hasMarker: false, manual: false, refresh: false },
    { slug: "合成仍抓新壬1800", show: "1800", key: "A:10|v1", hasMarker: false, manual: false, refresh: true },
    { slug: "合成同題1700", show: "1800", key: "C:1|v1", hasMarker: false, manual: false, refresh: false },
    { slug: "合成人工X癸1800", show: "1800", key: "A:11|v1", hasMarker: false, manual: false, refresh: false },
    { slug: "合成已消失1800", show: "1800", key: "Z:1|v1", hasMarker: false, manual: false, refresh: false },
  ];

  const items = [
    cByKey, cByShowSlug, cFolder, cClaimed, cNoUpload, cPrelisted,
    cCrossDay, cStillToCut, cStillRefresh, cOtherShowSameSlug, cUnmarkedRemoved,
  ];
  const { confirmed, cleared } = L.reconcileUnconfirmedWrites(unconfirmed, items, appSlugOf);
  assert.deepEqual(
    confirmed.map((c) => c.entry.slug),
    ["合成Key甲1800", "合成換Key乙1800", "合成資料夾丙", "合成領稿丁1800", "合成勿上網戊1800", "合成預列己1800"],
  );
  assert.deepEqual(
    cleared.map((c) => c.entry.slug),
    ["合成跨天庚1800", "合成未進辛1800", "合成仍抓新壬1800", "合成同題1700", "合成人工X癸1800", "合成已消失1800"],
  );

  // shouldCompareInRound 在 full 模式只要有 unconfirmedCount > 0 即觸發下一輪比對確認
  assert.equal(L.shouldCompareInRound({ mode: "full", collabDocReady: true, unconfirmedCount: 1 }), true);
  assert.equal(L.shouldCompareInRound({ mode: "full", collabDocReady: true, unconfirmedCount: 0 }), false);
});

test("collectOtherWritten + refreshArmed：本台寫過之同節 keep_refresh 被別台搶寫或領稿時解鎖並輸出｜抓新", () => {
  const rec = { writtenKeys: new Set(), writtenSlugs: new Set(), writtenStories: new Map(), writtenPrints: new Set() };
  const [card, claimedCard] = L.inewsItemsFromSummary(
    inewsSummary("1800", [
      { slug: "合成同節抓新甲1800", key: "K:1", version: "v1" },
      { slug: "合成同節抓新領稿乙1800", key: "K:2", version: "v1" },
    ])
  );
  card.time = "18:20:00";
  claimedCard.time = "18:21:00";
  L.recordAutoWrite([card, claimedCard], rec, appSlugOf);

  const loggedSlugs = new Set();
  const refreshArmed = new Set();

  // 第 2 輪：兩則在文件都被標記 (抓新) → keep_refresh 且 !alreadyInDoc
  card.matchStatus = "keep_refresh";
  card.alreadyInDoc = false;
  card.docInShow = false;
  claimedCard.matchStatus = "keep_refresh";
  claimedCard.alreadyInDoc = false;
  claimedCard.docInShow = false;

  const r2 = L.collectOtherWritten([card, claimedCard], {
    writtenStories: rec.writtenStories,
    writtenSlugs: rec.writtenSlugs,
    writtenPrints: rec.writtenPrints,
    loggedSlugs,
    refreshArmed,
    slugOf: appSlugOf,
    timeOf: (i) => i.time,
  });
  assert.deepEqual(r2.entries, []);
  assert.equal(refreshArmed.has("1800|合成同節抓新甲1800"), true);
  assert.equal(refreshArmed.has("1800|合成同節抓新領稿乙1800"), true);

  // 第 3 輪：別台搶寫完成（一則為 in_doc，一則別台寫完立刻領稿 removed + docInShow=true）
  card.matchStatus = "in_doc";
  card.alreadyInDoc = true;
  card.docInShow = true;
  claimedCard.matchStatus = "removed";
  claimedCard.alreadyInDoc = false;
  claimedCard.docInShow = true;

  const r3 = L.collectOtherWritten([card, claimedCard], {
    writtenStories: rec.writtenStories,
    writtenSlugs: rec.writtenSlugs,
    writtenPrints: rec.writtenPrints,
    loggedSlugs,
    refreshArmed,
    slugOf: appSlugOf,
    timeOf: (i) => i.time,
  });
  assert.deepEqual(r3.entries.map((e) => ({ slug: e.slug, refresh: e.refresh })), [
    { slug: "合成同節抓新甲1800", refresh: true },
    { slug: "合成同節抓新領稿乙1800", refresh: true },
  ]);
  assert.equal(
    r3.logLine,
    "[別台寫入] 已在文件、不是這台寫的：2 則（合成同節抓新甲1800、合成同節抓新領稿乙1800）｜播出 18:20:00、18:21:00｜抓新 合成同節抓新甲1800、合成同節抓新領稿乙1800",
  );
  assert.equal(refreshArmed.size, 0, "補認後清除 refreshArmed");

  // 第 4 輪：不重複記
  const r4 = L.collectOtherWritten([card, claimedCard], {
    writtenStories: rec.writtenStories,
    writtenSlugs: rec.writtenSlugs,
    writtenPrints: rec.writtenPrints,
    loggedSlugs,
    refreshArmed,
    slugOf: appSlugOf,
    timeOf: (i) => i.time,
  });
  assert.deepEqual(r4.entries, []);
});

test("cutDragPlaybackState：拖 IN／OUT 邊線主動暫停；播著拖播放頭回 OUT 之前重啟到 OUT 自動停", () => {
  const rec = { start: 36000, end: 36010, written: "10:00:00" };
  const base = L.cutEditForRecord(rec);
  const inside = L.cutSetHead(base, base.outF - 30);
  const atOut = L.cutSetHead(base, base.outF);
  const afterOut = L.cutSetHead(base, base.outF + 30);

  // 拖 IN / OUT 邊線：無論正在播放或暫停、位置前後，一律主動暫停並關閉 stopAtOut
  for (const kind of ["in", "out"]) {
    assert.deepEqual(L.cutDragPlaybackState(kind, inside, { player: "preview", playing: true }), {
      pause: true,
      stopAtOut: false,
    });
    assert.deepEqual(L.cutDragPlaybackState(kind, afterOut, { player: "preview", playing: false }), {
      pause: true,
      stopAtOut: false,
    });
  }

  // 拖白色播放頭：維持原播放狀態；播放中拖回 OUT 之前 → 重啟 stopAtOut；拖到 OUT 或之後 → 關閉 stopAtOut
  assert.deepEqual(L.cutDragPlaybackState("head", inside, { player: "preview", playing: true }), {
    pause: false,
    stopAtOut: true,
  });
  assert.deepEqual(L.cutDragPlaybackState("head", atOut, { player: "preview", playing: true }), {
    pause: false,
    stopAtOut: false,
  });
  assert.deepEqual(L.cutDragPlaybackState("head", afterOut, { player: "preview", playing: true }), {
    pause: false,
    stopAtOut: false,
  });

  // 暫停中拖播放頭、或在成品模式下：不改變播放狀態且 stopAtOut 為 false
  assert.deepEqual(L.cutDragPlaybackState("head", inside, { player: "preview", playing: false }), {
    pause: false,
    stopAtOut: false,
  });
  assert.deepEqual(L.cutDragPlaybackState("head", inside, { player: "product", playing: true }), {
    pause: false,
    stopAtOut: false,
  });
});

test("cutKey 與 cutNormalizeKey：支援 J／K／L 快捷鍵與中文輸入法下的 e.code 對應", () => {
  const e = L.cutEditFor({ start: 36000, end: 36010 });
  assert.equal(L.cutKey(e, "j", false).action, "shuttle_rev");
  assert.equal(L.cutKey(e, "J", false).action, "shuttle_rev");
  assert.equal(L.cutKey(e, "k", false).action, "shuttle_stop");
  assert.equal(L.cutKey(e, "K", false).action, "shuttle_stop");
  assert.equal(L.cutKey(e, "l", false).action, "shuttle_fwd");
  assert.equal(L.cutKey(e, "L", false).action, "shuttle_fwd");
  // 中文輸入法（注音）啟用時瀏覽器送 e.key="Process" 或注音符號，靠 e.code 仍能觸發
  assert.equal(L.cutKey(e, "Process", false, [], "KeyJ").action, "shuttle_rev");
  assert.equal(L.cutKey(e, "Process", false, [], "KeyK").action, "shuttle_stop");
  assert.equal(L.cutKey(e, "Process", false, [], "KeyL").action, "shuttle_fwd");
  assert.equal(L.cutKey(L.cutSetHead(e, 10), "Process", false, [], "KeyI").edit.inF, 10);
  assert.equal(L.cutKey(L.cutSetHead(e, 200), "Process", false, [], "KeyO").edit.outF, 200);
  assert.equal(L.cutKey(e, "x", false, [], "KeyX").action, null);
});

test("cutShuttleNext／cutShuttleShouldMute／cutShuttleBadge：J-K-L 2 的次方加速至 16x、K 暫停與慢動作微調", () => {
  let st = L.cutShuttleInitial();
  assert.deepEqual(st, { rate: 0, mode: "idle" });
  assert.equal(L.cutShuttleBadge(st).visible, false);

  // L 連按：1x → 2x → 4x → 8x → 16x，最高鎖定 16x
  const fwdSeq = [];
  for (let i = 0; i < 6; i++) {
    st = L.cutShuttleNext(st, "fwd");
    fwdSeq.push(st.rate);
  }
  assert.deepEqual(fwdSeq, [1, 2, 4, 8, 16, 16]);
  assert.deepEqual(L.cutShuttleBadge(st), { visible: true, text: "16x", kind: "fwd", buffering: false });
  assert.deepEqual(L.cutShuttleBadge(st, { buffering: true }), { visible: true, text: "16x …", kind: "fwd", buffering: true });

  // 快轉中按 J → 立即切為 -1x，再連按 -2x → -4x → -8x → -16x（最高鎖定 -16x）
  const revSeq = [];
  for (let i = 0; i < 6; i++) {
    st = L.cutShuttleNext(st, "rev");
    revSeq.push(st.rate);
  }
  assert.deepEqual(revSeq, [-1, -2, -4, -8, -16, -16]);
  assert.deepEqual(L.cutShuttleBadge(st), { visible: true, text: "-16x", kind: "rev", buffering: false });

  // 倒轉中按 L → 立即切為 +1x；按 K → 無論快轉或倒轉立即停
  assert.deepEqual(L.cutShuttleNext(st, "fwd"), { rate: 1, mode: "shuttle" });
  assert.deepEqual(L.cutShuttleNext(st, "stop"), { rate: 0, mode: "idle" });

  // K+J / K+L 慢動作微調（±0.25x）與從慢動作切回正常 J/L
  const slowFwd = L.cutShuttleNext(L.cutShuttleInitial(), "slow_fwd");
  const slowRev = L.cutShuttleNext(L.cutShuttleInitial(), "slow_rev");
  assert.deepEqual(slowFwd, { rate: 0.25, mode: "slow" });
  assert.deepEqual(slowRev, { rate: -0.25, mode: "slow" });
  assert.deepEqual(L.cutShuttleBadge(slowFwd), { visible: true, text: "+0.25x", kind: "slow", buffering: false });
  assert.deepEqual(L.cutShuttleBadge(slowRev), { visible: true, text: "-0.25x", kind: "slow", buffering: false });
  assert.deepEqual(L.cutShuttleNext(slowFwd, "fwd"), { rate: 1, mode: "shuttle" });
  assert.deepEqual(L.cutShuttleNext(slowRev, "rev"), { rate: -1, mode: "shuttle" });

  // 空白鍵 toggle：任何播放狀態（含倒轉／慢動作）都直接暫停；暫停按一下回 +1x
  assert.deepEqual(L.cutShuttleNext({ rate: -4, mode: "shuttle" }, "toggle"), { rate: 0, mode: "idle" });
  assert.deepEqual(L.cutShuttleNext(slowRev, "toggle"), { rate: 0, mode: "idle" });
  assert.deepEqual(L.cutShuttleNext({ rate: 0, mode: "idle" }, "toggle"), { rate: 1, mode: "shuttle" });

  // 音訊靜音規則：1x／2x／4x 保有聲音；8x／16x／慢動作／倒轉靜音避免解碼卡頓
  for (const r of [0, 1, 2, 4]) assert.equal(L.cutShuttleShouldMute(r), false, `rate=${r}`);
  for (const r of [0.25, 8, 16, -0.25, -1, -2, -4, -8, -16]) assert.equal(L.cutShuttleShouldMute(r), true, `rate=${r}`);
});

test("cutReverseStep：正常倒轉精準維持倍速不漂移，載入卡頓時夾制單步防止暴衝跳格", () => {
  const F = L.CUT_FRAME;

  // -0.25x 慢動作：60Hz 每次 16.67ms 累積，滿 1 格（~133.5ms）才發 1 次 seek，不重複也不掉格
  let cur = 10.0;
  let carry = 0;
  let seeks = 0;
  for (let i = 0; i < 60; i++) {
    const s = L.cutReverseStep({ currentTime: cur, minTime: 0, rate: -0.25, elapsedSec: 1 / 60, carrySec: carry });
    carry = s.carrySec;
    if (s.shouldSeek) {
      seeks += 1;
      assert.ok(Math.abs(cur - s.targetTime - F) < 1e-6, "慢動作每次只退剛好 1 格");
      cur = s.targetTime;
    }
  }
  assert.equal(seeks, 7, "1 秒內 -0.25x 約退 7 格（29.97 * 0.25 = 7.49 格）");
  assert.ok(Math.abs(10.0 - cur - 7 * F) < 1e-6);

  // -1x～-16x 正常解碼（單步 30ms）：1 秒實時推進接近精準倍速
  for (const mult of [1, 2, 4, 8, 16]) {
    let t = 100.0;
    let c = 0;
    const dt = 0.03;
    const steps = 33; // 0.99 秒
    for (let i = 0; i < steps; i++) {
      const s = L.cutReverseStep({ currentTime: t, minTime: 0, rate: -mult, elapsedSec: dt, carrySec: c });
      c = s.carrySec;
      if (s.shouldSeek) t = s.targetTime;
    }
    const moved = 100.0 - t;
    const expected = steps * dt * mult;
    assert.ok(Math.abs(moved - expected) <= F + 1e-6, `-${mult}x 應退 ~${expected.toFixed(2)}s，實際 ${moved.toFixed(2)}s`);
  }

  // 載入／I/O 卡頓保護：單次停頓 800ms 在 -16x 下被夾在 CUT_REVERSE_MAX_WALL_DT (100ms)，不會一次暴衝 12.8 秒
  const stalled = L.cutReverseStep({ currentTime: 50.0, minTime: 0, rate: -16, elapsedSec: 0.8, carrySec: 0 });
  assert.equal(stalled.shouldSeek, true);
  const jumped = 50.0 - stalled.targetTime;
  assert.ok(jumped <= L.CUT_REVERSE_MAX_WALL_DT * 16 + 1e-6, `卡頓單步最多退 1.6s，實際 ${jumped.toFixed(3)}s`);
  assert.ok(jumped >= 1.5, `仍正常前進約 1.6s，實際 ${jumped.toFixed(3)}s`);

  // 碰到片頭邊界：接近 minTime 時對齊 minTime 並標記 reachedStart；已在片頭則不發 seek 直接停止
  const nearStart = L.cutReverseStep({ currentTime: 0.05, minTime: 0, rate: -4, elapsedSec: 0.04, carrySec: 0 });
  assert.deepEqual(nearStart, { targetTime: 0, carrySec: 0, shouldSeek: true, reachedStart: true });
  const atStart = L.cutReverseStep({ currentTime: 0.001, minTime: 0, rate: -1, elapsedSec: 0.04, carrySec: 0 });
  assert.deepEqual(atStart, { targetTime: 0, carrySec: 0, shouldSeek: false, reachedStart: true });

  // 非負速或無效值：安全不動作
  assert.equal(L.cutReverseStep({ currentTime: 10, minTime: 0, rate: 2, elapsedSec: 0.03 }).shouldSeek, false);
  assert.equal(L.cutReverseStep({ currentTime: NaN, minTime: 0, rate: -1, elapsedSec: 0.03 }).shouldSeek, false);
});

test("cutProductStepTime：成品模式逐格微調與頭尾夾制", () => {
  const F = L.CUT_FRAME;
  const s1 = L.cutProductStepTime(0, 10, 1);
  assert.equal(s1.index, 1);
  assert.ok(Math.abs(s1.time - 1.5 * F) < 1e-6);

  const back0 = L.cutProductStepTime(1.5 * F, 10, -1);
  assert.deepEqual(back0, { index: 0, time: 0 });

  const clamp0 = L.cutProductStepTime(0, 10, -1);
  assert.deepEqual(clamp0, { index: 0, time: 0 });

  const clampEnd = L.cutProductStepTime(10, 10, 1);
  assert.ok(clampEnd.time < 10 && clampEnd.time > 9.9);
  assert.equal(L.cutProductStepTime(0, 0, 1), null);
});

test("compare timeout (1B): single timeout enters timeout state without stopping auto-refresh", () => {
  const now = new Date(2026, 11, 24, 18, 5, 0);
  const timeoutErr = "[比對逾時] 協作視窗 10 秒內沒有回應（頁面可能正在載入或忙碌），本輪略過比對與寫入，下一輪會自動重試。";
  assert.equal(L.isCollabCompareTimeout(timeoutErr), true);
  assert.equal(L.isCollabCompareTimeout("逾時（10 秒）。請按「診斷協作連線」查看實際原因。"), true);

  const r1 = L.resolveCompareOutcome(0, { ok: false, error: timeoutErr, observe: false });
  assert.equal(r1.action, "retry_timeout");
  assert.equal(r1.stopAuto, false);
  assert.equal(r1.streak, 1);
  assert.ok(r1.logLine.includes("[比對逾時]"), `首次進入逾時應記開始紀錄，實際：${r1.logLine}`);
  assert.equal(r1.bannerKind, "warn");
  assert.equal(L.shouldCompareInRound({ mode: "full", collabDocReady: true, compareTimeoutStreak: 1 }), true);

  const sb = L.statusBarView({
    now,
    auto: true,
    show: "1800",
    nextRoundAt: now.getTime() + 10_000,
    lastWrite: null,
    compareTimeoutStreak: 1,
  });
  assert.ok(sb.tally.includes("⚠") && sb.tally.includes("逾時"), `狀態列應顯示逾時警告，實際：${sb.tally}`);
});

test("compare timeout (1B): consecutive timeouts keep auto-refresh alive without spamming decision log", () => {
  const now = new Date(2026, 11, 24, 18, 6, 0);
  const timeoutErr = "[比對逾時] 協作視窗 10 秒內沒有回應";
  let streak = 0;
  const logs = [];
  for (let round = 1; round <= 10; round++) {
    const r = L.resolveCompareOutcome(streak, { ok: false, error: timeoutErr, observe: false });
    assert.equal(r.action, "retry_timeout");
    assert.equal(r.stopAuto, false, `第 ${round} 次連續逾時仍不可關閉自動刷新`);
    assert.equal(r.streak, round);
    if (r.logLine) logs.push(r.logLine);
    streak = r.streak;
  }
  assert.equal(logs.length, 1, "連續逾時只在首次進入時記一行，不重複洗版");
  const sb = L.statusBarView({
    now,
    auto: true,
    show: "1800",
    nextRoundAt: now.getTime() + 10_000,
    lastWrite: null,
    compareTimeoutStreak: streak,
  });
  assert.ok(sb.tally.includes("10"), `狀態列應顯示連續逾時次數，實際：${sb.tally}`);
});

test("compare timeout (1B): recovery clears warning and logs one recovery line; window-not-open still stops auto-refresh", () => {
  const now = new Date(2026, 11, 24, 18, 8, 0);
  const rec = L.resolveCompareOutcome(3, { ok: true, observe: false });
  assert.equal(rec.action, "ok");
  assert.equal(rec.streak, 0);
  assert.equal(rec.stopAuto, false);
  assert.ok(rec.logLine.includes("[比對逾時]") && rec.logLine.includes("3"), `恢復時應記一行恢復紀錄，實際：${rec.logLine}`);

  const normalNext = L.resolveCompareOutcome(0, { ok: true, observe: false });
  assert.equal(normalNext.logLine, "", "恢復後的正常輪次不重複記恢復紀錄");

  const sbRecovered = L.statusBarView({
    now,
    auto: true,
    show: "1800",
    nextRoundAt: now.getTime() + 10_000,
    lastWrite: null,
    compareTimeoutStreak: 0,
  });
  assert.equal(sbRecovered.tally, "ON AIR 1800");

  const notOpen = "還沒開啟協作工具視窗，請先點「開啟協作工具」。";
  assert.equal(L.isCollabCompareTimeout(notOpen), false);
  const stopped = L.resolveCompareOutcome(2, { ok: false, error: notOpen, observe: false });
  assert.equal(stopped.action, "stop");
  assert.equal(stopped.stopAuto, true);
  assert.equal(stopped.streak, 0);
});

test("pre-write scrape timeout (1B): retries without stopping auto-refresh and never treats as maybe-written", () => {
  const preWriteErr = "[比對逾時] 寫入前重讀協作文件 10 秒逾時（尚未送出寫入），下一輪會自動重試。";
  const r1 = L.resolveWriteError(0, preWriteErr);
  assert.equal(r1.action, "retry_timeout");
  assert.equal(r1.stopAuto, false);
  assert.equal(r1.maybeWritten, false);
  assert.equal(r1.streak, 1);
  assert.ok(r1.logLine.includes("[比對逾時]"));
  assert.ok(r1.compareBanner.includes("尚未送出寫入") && !r1.compareBanner.includes("可能已經寫進文件"));

  // 連續重讀逾時同樣不停自動刷新且不重複洗版
  const r2 = L.resolveWriteError(r1.streak, preWriteErr);
  assert.equal(r2.action, "retry_timeout");
  assert.equal(r2.stopAuto, false);
  assert.equal(r2.maybeWritten, false);
  assert.equal(r2.streak, 2);
  assert.equal(r2.logLine, "");

  // [未就緒] 維持原等待行為；視窗沒開仍停止自動刷新
  const wait = L.resolveWriteError(0, "[未就緒] 協作文件剛有大量變動，等 60 秒");
  assert.equal(wait.action, "wait_not_ready");
  assert.equal(wait.stopAuto, false);
  assert.equal(wait.maybeWritten, false);

  const fatal = L.resolveWriteError(1, "還沒開啟協作工具視窗，請先點「開啟協作工具」。");
  assert.equal(fatal.action, "stop");
  assert.equal(fatal.stopAuto, true);
  assert.equal(fatal.maybeWritten, false);
});

test("P0-4: previous_sweep_pending=false closes lastWrittenShow without dropping after-mode divider (before & after)", () => {
  const saved = { version: 1, day: "1224", lastShow: "0800", closed: [], programs: {}, prints: [], deleted: [] };
  const metaNotPending = { day: "1224", show: "0900", previous_show: "0800", closed_show: null, previous_sweep_pending: false };
  const metaPending = { day: "1224", show: "0900", previous_show: "0800", closed_show: null, previous_sweep_pending: true };

  // 後端已不會再補掃 0800（session 遺失、損毀、或只寫了後端）：必須視為已收尾且保留 lastShow（不可清空）
  const r = L.restoreWriteSession(saved, metaNotPending);
  assert.ok(r);
  assert.equal(r.lastShow, "0800", "不可把 lastShow 清空，否則 after 模式漏寫 08 分隔線");
  assert.ok(r.closed.includes("0800"), "後端已不再補掃時應把 0800 視為已收尾");

  const closedSet = new Set(r.closed);
  L.noteInewsRound(closedSet, new Map(), metaNotPending);
  assert.equal(closedSet.has("0800"), true);

  const item09 = {
    bucket: "passed",
    included: true,
    matchStatus: "to_cut",
    keywords: "#合成",
    body: "內文",
    inews: { key: "K:0900", version: "1", show: "0900", hold: null, recheck: false },
    dto: { Passed: { slug: "合成九一0900", style: "SOT", time: "09:05:00", group: "" } },
  };
  const toText = (group) => group.map((i) => i.dto.Passed.slug).join("\n");

  // after 模式：寫出 08 分隔線並直接進入 0900 寫入，不卡住
  const afterPlan = L.composeInewsWrite(
    [item09],
    { lastShow: r.lastShow, closed: closedSet, pending: new Set(), programs: new Map() },
    { format: "==== {hh} ====", position: "after" },
    toText,
  );
  assert.deepEqual(afterPlan.held, []);
  assert.deepEqual(afterPlan.dividers, ["==== 08 ===="]);
  assert.ok(afterPlan.text.indexOf("==== 08 ====") < afterPlan.text.indexOf("合成九一0900"));

  // before 模式：直接寫出 09 分隔線與 0900 稿件，不卡住也不重寫 08 分隔線
  const beforePlan = L.composeInewsWrite(
    [item09],
    { lastShow: r.lastShow, closed: closedSet, pending: new Set(), programs: new Map() },
    { format: "==== {hh} ====", position: "before" },
    toText,
  );
  assert.deepEqual(beforePlan.held, []);
  assert.deepEqual(beforePlan.dividers, ["==== 09 ===="]);
  assert.ok(beforePlan.text.indexOf("==== 09 ====") < beforePlan.text.indexOf("合成九一0900"));

  // 保護：後端還會再補掃 0800（previous_sweep_pending=true）時，兩種模式照舊等待
  const rWait = L.restoreWriteSession(saved, metaPending);
  assert.equal(rWait.lastShow, "0800");
  assert.equal(rWait.closed.includes("0800"), false);
  const waitClosed = new Set(rWait.closed);
  L.noteInewsRound(waitClosed, new Map(), metaPending);
  assert.equal(waitClosed.has("0800"), false);
  for (const position of ["before", "after"]) {
    const plan = L.composeInewsWrite(
      [item09],
      { lastShow: rWait.lastShow, closed: waitClosed, pending: new Set(), programs: new Map() },
      { format: "==== {hh} ====", position },
      toText,
    );
    assert.equal(plan.held.length, 1, `${position} 模式在 previous_sweep_pending=true 時仍須等待`);
  }
});

test("P0-5: prelisted stories never count as refresh in logNote, otherWritten, or unknownReviewTargets", () => {
  const preItem = {
    id: "inews-K:pre",
    kind: "Passed",
    bucket: "passed",
    included: true,
    matchStatus: "keep_refresh",
    prelisted: true,
    alreadyInDoc: false,
    docInShow: false,
    matchedLine: "(X)合成預列0700\t短sot",
    crossDay: false,
    inews: { key: "K:pre", version: "1", show: "0700", hold: null, recheck: false },
    dto: { Passed: { slug: "合成預列0700", style: "SOT", time: "07:10:00" } },
  };
  const grabItem = {
    id: "inews-K:grab",
    kind: "Passed",
    bucket: "passed",
    included: true,
    matchStatus: "keep_refresh",
    prelisted: false,
    alreadyInDoc: false,
    docInShow: false,
    matchedLine: "(抓新)合成抓新0700 SOT",
    crossDay: false,
    inews: { key: "K:grab", version: "1", show: "0700", hold: null, recheck: false },
    dto: { Passed: { slug: "合成抓新0700", style: "SOT", time: "07:12:00" } },
  };

  // writeLogNote：預列稿不記｜抓新，真抓新照舊記｜抓新
  const preNote = L.writeLogNote([preItem], [], "", L.cardSlug, (i) => i.dto.Passed.time);
  assert.equal(preNote.includes("抓新"), false, `預列稿不可記抓新：${preNote}`);
  const grabNote = L.writeLogNote([grabItem], [], "", L.cardSlug, (i) => i.dto.Passed.time);
  assert.equal(grabNote.includes("｜抓新 合成抓新0700"), true, `真抓新仍應記抓新：${grabNote}`);

  // collectOtherWritten：先看到預列稿不得 arm refreshArmed；之後別台寫入時 refresh 為 false
  const refreshArmed = new Set();
  const loggedSlugs = new Set();
  L.collectOtherWritten([preItem, grabItem], {
    writtenStories: new Map(),
    writtenSlugs: new Set(),
    writtenPrints: new Set(),
    loggedSlugs,
    refreshArmed,
    slugOf: L.cardSlug,
    timeOf: (i) => i.dto.Passed.time,
  });
  assert.equal(refreshArmed.has("0700|合成預列0700"), false, "預列稿不可進入 refreshArmed");
  assert.equal(refreshArmed.has("0700|合成抓新0700"), true, "真抓新仍應進入 refreshArmed");

  // unknownReviewTargets：預列的「重播」稿不走重播抓新，必須進一般審查佇列
  const preRerun = {
    id: "inews-K:rerun-pre",
    kind: "UnknownStyle",
    bucket: "unknown",
    included: false,
    matchStatus: "keep_refresh",
    prelisted: true,
    matchedLine: "(X)合成預列重播0700\t短sot",
    crossDay: false,
    inews: { key: "K:rerun-pre", version: "1", show: "0700", hold: null, recheck: false },
    dto: { UnknownStyle: { slug: "合成預列重播0700", style: "重播", time: "07:15:00" } },
  };
  const grabRerun = {
    id: "inews-K:rerun-grab",
    kind: "UnknownStyle",
    bucket: "unknown",
    included: false,
    matchStatus: "keep_refresh",
    prelisted: false,
    matchedLine: "(抓新)合成真抓重播0700 SOT",
    crossDay: false,
    inews: { key: "K:rerun-grab", version: "1", show: "0700", hold: null, recheck: false },
    dto: { UnknownStyle: { slug: "合成真抓重播0700", style: "重播", time: "07:16:00" } },
  };
  const targets = L.unknownReviewTargets([preRerun, grabRerun], new Set());
  assert.deepEqual(targets, [
    { key: "K:rerun-pre|1", id: "inews-K:rerun-pre" },
    { key: "K:rerun-grab|1", id: "inews-K:rerun-grab", skip: true, write: true },
  ]);
});

test("P1-10: unreviewed unknown-style cards survive show switches & rechecks without blocking next show", () => {
  const mkUnknown = (slug, show, key) => ({
    id: `inews-${key}`,
    kind: "UnknownStyle",
    bucket: "unknown",
    included: false,
    defaultIncluded: false,
    alreadyInDoc: false,
    matchStatus: "to_cut",
    title: `${slug}標題`,
    body: "內文",
    keywords: "",
    inews: { key, version: "1", show, hold: null, recheck: false },
    dto: { UnknownStyle: { slug, style: "怪樣", time: "08:10:00" } },
  });
  const mkNormal = (slug, show, key, extra = {}) => ({
    id: `inews-${key}`,
    kind: "Passed",
    bucket: "passed",
    included: true,
    defaultIncluded: true,
    alreadyInDoc: false,
    matchStatus: "to_cut",
    title: `${slug}標題`,
    body: "內文",
    keywords: "#合成",
    inews: { key, version: "1", show, hold: null, recheck: false, ...extra },
    dto: { Passed: { slug, style: "SOT", time: "09:05:00" } },
  });

  const u = mkUnknown("合成怪樣0800", "0800", "U:1");
  const n09 = mkNormal("合成九點0900", "0900", "N:1");
  const writtenKeys = new Set();

  // 換節到 0900（0800 不在 fresh）：未審未知樣式稿必須保留
  const afterSwitch = L.mergeInewsItems([u], [n09], writtenKeys);
  assert.ok(afterSwitch.some((i) => i.id === u.id), "換節後未審未知樣式稿不能遺失");

  // 複查同一輪帶回同節 (0800) 的別則稿：仍不可把未審未知樣式稿擠掉
  const recheck08 = mkNormal("合成補寫0800", "0800", "R:1", { recheck: true });
  const afterRecheck = L.mergeInewsItems(afterSwitch, [recheck08, n09], writtenKeys);
  assert.ok(afterRecheck.some((i) => i.id === u.id), "複查帶回同節別則稿時，不可把未審未知樣式稿擠掉");

  // 未審未知樣式稿不能進入 pendingShows，不能擋住下一節寫入（before & after）
  const pending = L.pendingShows(afterSwitch, [n09], writtenKeys);
  assert.equal(pending.has("0800"), false);
  for (const position of ["before", "after"]) {
    const plan = L.composeInewsWrite(
      [n09],
      { lastShow: "0800", closed: new Set(["0800"]), pending, programs: new Map() },
      { format: "==== {hh} ====", position },
      (g) => g.map(L.cardSlug).join("\n"),
    );
    assert.deepEqual(plan.held, [], `${position} 模式下未審未知樣式稿不可擋住下一節寫入`);
    assert.deepEqual(plan.written.map(L.cardSlug), ["合成九點0900"]);
  }

  // 使用者決定「略過」（userIncluded = false）後，下一節不再續留
  u.userIncluded = false;
  u.included = false;
  const afterSkip = L.mergeInewsItems([u], [n09], writtenKeys);
  assert.equal(afterSkip.some((i) => i.id === u.id), false);
});

test("P1-11: hold release marks item for follow-up compare and survives immediate show switch", () => {
  const mkHeld = (hold) => ({
    id: "inews-K:other",
    kind: "Passed",
    bucket: "passed",
    included: false,
    defaultIncluded: false,
    alreadyInDoc: true,
    docInShow: true,
    matchStatus: "in_doc",
    title: "合成別台標題",
    body: "內文",
    keywords: "",
    inews: { key: "K:other", version: "1", show: "0800", hold, recheck: false },
    dto: { Passed: { slug: "合成別台0800", style: "SOT", time: "08:10:00" } },
  });

  for (const holdKind of ["confirm", "cooldown", "suspect"]) {
    const prev = [mkHeld(holdKind)];
    const fresh = [mkHeld(null)];
    const merged = L.mergeInewsItems(prev, fresh, new Set());
    assert.equal(merged[0].inews.hold, null);
    assert.equal(merged[0].inews.compareAfterHold, true, `${holdKind} 解除後應標記補比對`);

    // shouldCompareInRound 在無新增變動但有 holdReleased 時必須觸發比對
    assert.equal(
      L.shouldCompareInRound({ mode: "full", collabDocReady: true, holdReleased: true }),
      true,
    );
    assert.equal(
      L.shouldCompareInRound({ mode: "full", collabDocReady: true, holdReleased: false }),
      false,
    );

    // 若解除那輪來不及比對就緊接著換節，卡片必須保留到比對完成
    const switched = L.mergeInewsItems(merged, [], new Set());
    assert.equal(switched.length, 1, "解除後尚未完成補比對前，換節不可丟掉該卡片");
    assert.equal(switched[0].id, "inews-K:other");

    // 補比對完成清除 compareAfterHold 後，下一輪換節自然清掉
    switched[0].inews.compareAfterHold = false;
    const afterDone = L.mergeInewsItems(switched, [], new Set());
    assert.equal(afterDone.length, 0);
  }
});

test("P1-17: cutFrameOfSeekTime round-trips every frame and reverse shuttle -0.25x..-16x steps backward", () => {
  const map = { offset: -240, frames: 1200, firstPts: 0.021333 };
  assert.equal(typeof L.cutFrameOfSeekTime, "function", "cutFrameOfSeekTime must be exported");

  // 每一格經過 cutSeekTime 再換算回來都必須等於原格號
  for (let f = map.offset; f < map.offset + map.frames; f++) {
    const t = L.cutSeekTime(map, f);
    assert.equal(L.cutFrameOfSeekTime(map, t), f, `round-trip failed at frame ${f}`);
  }

  // cutFrameOfMedia 維持給 requestVideoFrameCallback 的 PTS 換算（含 ±1ms 誤差）
  for (let i = 0; i < 60; i++) {
    for (const jitter of [-0.001, 0, 0.001]) {
      assert.equal(L.cutFrameOfMedia(map, map.firstPts + i * L.CUT_FRAME + jitter), map.offset + i);
    }
  }

  // 模擬 ch04 預覽從第 300 格倒轉 1 秒（-0.25x, -1x, -2x, -4x, -8x, -16x）
  const minTime = L.cutSeekTime(map, map.offset);
  for (const rate of [-0.25, -1, -2, -4, -8, -16]) {
    let head = 300;
    let carrySec = 0;
    const tickSec = 1 / 60;
    for (let tick = 0; tick < 60; tick++) {
      const curTime = L.cutSeekTime(map, head);
      const step = L.cutReverseStep({
        currentTime: curTime,
        minTime,
        rate,
        elapsedSec: tickSec,
        carrySec,
      });
      carrySec = step.carrySec;
      if (step.shouldSeek) {
        head = L.cutFrameOfSeekTime(map, step.targetTime);
      }
      if (step.reachedStart) break;
    }
    const expected = Math.max(map.offset, Math.round(300 + rate * (1 / L.CUT_FRAME)));
    assert.ok(
      Math.abs(head - expected) <= 2,
      `rate ${rate}x: expected ~${expected}, got ${head}`,
    );
  }
});

test("P1-18: cutDetailSig ignores updated while tracking finished, and cutShouldPreserveEdit guards unsubmitted edits", () => {
  assert.equal(typeof L.cutDetailSig, "function", "cutDetailSig must be exported");
  assert.equal(typeof L.cutShouldPreserveEdit, "function", "cutShouldPreserveEdit must be exported");

  const baseRec = {
    slug: "合成稿1000",
    status: "已剪輯",
    start: 36000,
    end: 36020,
    output: "out.mp4",
    updated: "2026-12-24 10:05:00",
    finished: "2026-12-24 10:05:00",
    notes: [],
  };
  // updated 變動不可造成簽章改變
  assert.equal(
    L.cutDetailSig("合成稿1000", baseRec, null),
    L.cutDetailSig("合成稿1000", { ...baseRec, updated: "2026-12-24 10:09:00" }, null),
  );
  // finished 變動（新片輸出）或備註變動必須觸發簽章改變
  assert.notEqual(
    L.cutDetailSig("合成稿1000", baseRec, null),
    L.cutDetailSig("合成稿1000", { ...baseRec, finished: "2026-12-24 10:30:00" }, null),
  );
  assert.notEqual(
    L.cutDetailSig("合成稿1000", baseRec, null),
    L.cutDetailSig("合成稿1000", { ...baseRec, notes: ["抓新"] }, null),
  );

  // 未修改起訖時，背景更新新 start/end 應切換到新起訖
  const edit = L.cutEditFor(baseRec);
  assert.equal(
    L.cutShouldPreserveEdit({
      edit,
      editKey: "合成稿1000|36000|36020",
      slug: "合成稿1000",
      nextKey: "合成稿1000|36005|36025",
      submitted: null,
    }),
    false,
  );

  // 使用者改了起訖尚未送出時，背景更新新 start/end 不可蓋掉
  const edited = L.cutSetEdge(edit, "in", 90);
  assert.equal(
    L.cutShouldPreserveEdit({
      edit: edited,
      editKey: "合成稿1000|36000|36020",
      slug: "合成稿1000",
      nextKey: "合成稿1000|36005|36025",
      submitted: null,
    }),
    true,
  );

  // 已送出該組起訖後，新片完成（start/end 變動）應切換到新片
  const req = L.cutRequestOf(edited);
  const submitted = { slug: "合成稿1000", start: req.start, frames: req.frames };
  assert.equal(
    L.cutShouldPreserveEdit({
      edit: edited,
      editKey: "合成稿1000|36000|36020",
      slug: "合成稿1000",
      nextKey: "合成稿1000|36003.003|36020",
      submitted,
    }),
    false,
  );

  // 切換到別則稿一律不保留舊稿的編輯
  assert.equal(
    L.cutShouldPreserveEdit({
      edit: edited,
      editKey: "合成稿1000|36000|36020",
      slug: "別則稿1000",
      nextKey: "別則稿1000|36100|36120",
      submitted: null,
    }),
    false,
  );
});

test("P1-16: formatEveningCutSummary surfaces 還沒錄完 warning on evening page", () => {
  const normal = L.formatEveningCutSummary({
    output_dir: "E:\\cut\\1224\\晚報",
    groups: [{ group: 1, located: 2, total: 2, seconds: 120, rendered: true, thumb: "" }],
  });
  assert.match(normal, /^✅ 晚報剪輯完成/);

  const partial = L.formatEveningCutSummary({
    output_dir: "E:\\cut\\1224\\晚報",
    warning: "第 2 支 ch04 錄影還沒錄完（合成晚報2）",
    still_recording: [{ slug: "合成晚報2", group: 2, reason: "ch04 還沒錄完" }],
    groups: [
      { group: 1, located: 2, total: 2, seconds: 120, rendered: true, thumb: "" },
      { group: 2, located: 1, total: 2, seconds: 60, rendered: false, thumb: "" },
    ],
  });
  assert.match(partial, /還沒錄完/);
  assert.match(partial, /⚠/);
});

test("P1-4: resolveObservedCollabRoom blocks stale old room forever while allowing subsequent genuine moves", () => {
  assert.equal(typeof L.beginCollabRoomSwitch, "function", "beginCollabRoomSwitch must be exported");
  assert.equal(typeof L.markCollabRoomSwitchResult, "function", "markCollabRoomSwitchResult must be exported");
  assert.equal(typeof L.resolveObservedCollabRoom, "function", "resolveObservedCollabRoom must be exported");

  // 匯入範本 roomA → roomB，視窗正忙換不過去（openFailed: true）
  let sw = L.beginCollabRoomSwitch(null, "roomA", "roomB", { openFailed: true });
  for (let i = 0; i < 10; i++) {
    const r = L.resolveObservedCollabRoom("roomB", "roomA", sw);
    assert.equal(r.syncTo, null, "視窗換不過去時，舊房間不可改回設定");
    assert.ok(r.nextState, "未到達目標房前持續保持保護狀態");
    sw = r.nextState;
  }
  // 即使舊視窗自己跳去別間，在 openFailed 狀態下也不覆蓋使用者新設的 roomB
  assert.equal(L.resolveObservedCollabRoom("roomB", "roomOldMoved", sw).syncTo, null);

  // 切房成功後，尚未載完前若仍回報舊房 roomA，仍擋下
  sw = L.markCollabRoomSwitchResult(sw, true);
  assert.equal(L.resolveObservedCollabRoom("roomB", "roomA", sw).syncTo, null);

  // 協作視窗回報已到達 roomB → 確認完成並解除等待狀態
  const confirmed = L.resolveObservedCollabRoom("roomB", "roomB", sw);
  assert.equal(confirmed.syncTo, null);
  assert.equal(confirmed.nextState, null);

  // 之後新房間 roomB 再自行搬家到 roomC（或回 roomA），照常跟隨
  assert.deepEqual(L.resolveObservedCollabRoom("roomB", "roomC", confirmed.nextState), {
    syncTo: "roomC",
    nextState: null,
  });
  assert.deepEqual(L.resolveObservedCollabRoom("roomB", "roomA", confirmed.nextState), {
    syncTo: "roomA",
    nextState: null,
  });

  // 預設房（""）↔ 指定房正規化一致
  let swDef = L.beginCollabRoomSwitch(null, "roomA", "", { openFailed: false });
  assert.equal(L.resolveObservedCollabRoom("", "roomA", swDef).syncTo, null);
  const doneDef = L.resolveObservedCollabRoom("", L.DEFAULT_COLLAB_ROOM, swDef);
  assert.equal(doneDef.syncTo, null);
  assert.equal(doneDef.nextState, null);
});

test("P1-4: isCollabRoomSwitchBlocked and blocked message track openFailed and lastError", () => {
  assert.equal(typeof L.isCollabRoomSwitchBlocked, "function", "isCollabRoomSwitchBlocked must be exported");
  assert.equal(typeof L.collabRoomSwitchBlockedMessage, "function", "collabRoomSwitchBlockedMessage must be exported");

  assert.equal(L.isCollabRoomSwitchBlocked(null), false);
  let sw = L.beginCollabRoomSwitch(null, "roomA", "roomB", { openFailed: true });
  assert.equal(L.isCollabRoomSwitchBlocked(sw), true);

  sw = L.markCollabRoomSwitchResult(sw, false, "等鎖 30 秒逾時");
  assert.equal(L.isCollabRoomSwitchBlocked(sw), true);
  assert.equal(sw.lastError, "等鎖 30 秒逾時");
  const msg = L.collabRoomSwitchBlockedMessage(sw);
  assert.match(msg, /roomB/);
  assert.match(msg, /等鎖 30 秒逾時/);

  sw = L.markCollabRoomSwitchResult(sw, true);
  assert.equal(L.isCollabRoomSwitchBlocked(sw), false);
  assert.equal(sw.lastError, "");
  assert.equal(L.collabRoomSwitchBlockedMessage(sw), "");
});

test("P1-20: templateEndpointChanges detects server, port, and collab_url changes and formats confirm text", () => {
  assert.equal(typeof L.templateEndpointChanges, "function", "templateEndpointChanges must be exported");
  assert.equal(typeof L.formatTemplateEndpointConfirm, "function", "formatTemplateEndpointConfirm must be exported");

  const base = { server: "old-host.example", port: 21, collab_url: "https://old.example.com/doc" };
  assert.deepEqual(L.templateEndpointChanges(base, { ...base }), []);
  assert.equal(L.formatTemplateEndpointConfirm([]), "");

  const chAll = L.templateEndpointChanges(base, {
    server: "new-host.example",
    port: 2121,
    collab_url: "https://new.example.com/doc",
  });
  assert.equal(chAll.length, 3);
  const msg = L.formatTemplateEndpointConfirm(chAll);
  assert.ok(msg.includes("old-host.example") && msg.indexOf("old-host.example") < msg.lastIndexOf("new-host.example"));
  assert.ok(msg.includes("21") && msg.indexOf("21") < msg.lastIndexOf("2121"));
  assert.ok(msg.includes("https://old.example.com/doc") && msg.indexOf("https://old.example.com/doc") < msg.lastIndexOf("https://new.example.com/doc"));

  // 空白 ↔ 有值（改回預設或從預設改自訂）都算變更
  const toCustom = L.templateEndpointChanges({ ...base, collab_url: "" }, { ...base, collab_url: "https://new.example.com/doc" });
  assert.equal(toCustom.length, 1);
  assert.ok(L.formatTemplateEndpointConfirm(toCustom).includes("https://new.example.com/doc"));

  const toDefault = L.templateEndpointChanges(base, { ...base, collab_url: "" });
  assert.equal(toDefault.length, 1);
  assert.ok(L.formatTemplateEndpointConfirm(toDefault).includes("https://old.example.com/doc"));
});

test("P2-17: escapeHtml handles non-string inputs and special characters without throwing", () => {
  assert.equal(typeof L.escapeHtml, "function", "escapeHtml must be exported");
  assert.equal(L.escapeHtml(null), "");
  assert.equal(L.escapeHtml(undefined), "");
  assert.equal(L.escapeHtml(42), "42");
  assert.equal(L.escapeHtml(false), "false");
  assert.equal(L.escapeHtml({ toString: () => '<a "x">' }), "&lt;a &quot;x&quot;&gt;");
  assert.equal(L.escapeHtml(`&<>"'`), "&amp;&lt;&gt;&quot;&#39;");
});

test("P2-17: eveningStatusClass whitelists status classes and cssEscape safely escapes special selector chars", () => {
  assert.equal(typeof L.eveningStatusClass, "function", "eveningStatusClass must be exported");
  assert.equal(typeof L.cssEscape, "function", "cssEscape must be exported");

  assert.equal(L.eveningStatusClass("hit"), "hit");
  assert.equal(L.eveningStatusClass("not_found"), "not_found");
  assert.equal(L.eveningStatusClass("no_online"), "no_online");
  assert.equal(L.eveningStatusClass("note_no_upload"), "no_online");
  assert.equal(L.eveningStatusClass("style_excluded"), "no_online");
  assert.equal(L.eveningStatusClass("special_excluded"), "no_online");
  assert.equal(L.eveningStatusClass("unclaimed"), "no_online");
  assert.equal(L.eveningStatusClass(null), "pending");
  assert.equal(L.eveningStatusClass(`"><img src=x onerror=alert(1)>`), "pending");

  const tricky = `inews-a"b\\c]d'e`;
  const escaped = L.cssEscape(tricky);
  assert.ok(!escaped.includes(`"`) || escaped.includes(`\\"`), `雙引號未跳脫：${escaped}`);
  assert.ok(escaped.includes(`\\\\`), `反斜線未跳脫：${escaped}`);
});

test("P2-17: script-list.js and evening.js escape id/statusClass in HTML and handle quotes in selector", () => {
  // browser-harness.html（無 Node 的電腦退回模式）沒有 vm／fs／__dirname；此測試在 Node（含 CI）執行。
  if (typeof __dirname === "undefined") return;
  const vm = require("node:vm");
  const fs = require("node:fs");
  const path = require("node:path");
  const srcDir = path.join(__dirname, "..", "src");

  const byId = new Map();
  const queriedSelectors = [];
  class FakeEl {
    constructor(id = "") {
      this.id = id;
      this.innerHTML = "";
      this.textContent = "";
      this.value = "";
      this.disabled = false;
      this.dataset = {};
      this.style = { setProperty() {} };
      this.classList = { add() {}, remove() {}, toggle() {}, contains: () => false };
    }
    querySelector() { return null; }
    querySelectorAll() { return []; }
    addEventListener() {}
    setAttribute() {}
    contains() { return false; }
  }
  const doc = {
    getElementById(id) {
      if (!byId.has(id)) byId.set(id, new FakeEl(id));
      return byId.get(id);
    },
    querySelector(sel) {
      queriedSelectors.push(sel);
      return { scrollIntoView() {} };
    },
    querySelectorAll() { return []; },
    addEventListener() {},
    documentElement: new FakeEl(),
    body: new FakeEl(),
    activeElement: null,
  };
  const evilId = `id"><img src=x onerror=alert(1)>'`;
  const evilEvening = [
    {
      id: evilId,
      slug: "合成晚報1800",
      fileName: "ev.txt",
      style: "SOT",
      time: "18:10:00",
      group: "",
      marker: "",
      title: "合成晚報標題",
      body: "合成晚報內文",
      keywords: "",
      status: `"><svg onload=alert(1)>`,
      matchedLine: null,
      included: true,
      collapsed: false,
      keywordStatus: "idle",
      keywordError: "",
    },
  ];
  const cssEscapeCalls = [];
  const ctx = {
    document: doc,
    console,
    Date,
    setTimeout,
    clearTimeout,
    matchMedia: () => ({ matches: true }),
    getComputedStyle: (e) => e.style,
    CSS: { escape: (s) => { cssEscapeCalls.push(s); return String(s).replace(/([^a-zA-Z0-9_-])/g, "\\$1"); } },
    __TAURI__: {
      core: {
        invoke: async (cmd) => {
          if (cmd === "load_evening_state") {
            const d = new Date();
            const pad = (n) => String(n).padStart(2, "0");
            const today = `${d.getFullYear()}-${pad(d.getMonth() + 1)}-${pad(d.getDate())}`;
            return JSON.stringify({ version: 1, date: today, anchor: "", itemsDate: today, items: evilEvening, groupTags: {} });
          }
          return null;
        },
        convertFileSrc: (p) => p,
      },
      event: { listen() {} },
    },
  };
  ctx.window = ctx.self = ctx;
  vm.createContext(ctx);
  for (const f of ["logic/script.js", "logic/evening.js", "logic/inews.js", "logic/cut.js", "logic/collab.js", "logic.js", "app/shared.js", "app/script-list.js", "app/evening.js"]) {
    vm.runInContext(fs.readFileSync(path.join(srcDir, f), "utf8"), ctx, { filename: f });
  }

  // shared.js escapeHtml 非字串輸入不拋錯
  assert.equal(ctx.App.escapeHtml(12345), "12345");

  // script-list.js：含引號與標籤的 id 不得注入屬性或標籤，且 selectCard 用 CSS.escape 組選擇器
  ctx.App.state.items = [
    {
      id: evilId,
      kind: "Passed",
      bucket: "passed",
      included: true,
      defaultIncluded: true,
      title: "合成標題",
      body: "合成內文",
      keywords: "",
      keywordStatus: "idle",
      keywordError: "",
      time: "09:10:00",
      dto: { Passed: { slug: "合成甲0900", style: "SOT", time: "09:10:00", group: "", file_name: "a.txt", raw_title: "a", raw_body: "b" } },
    },
  ];
  ctx.App.render();
  const listHtml = doc.getElementById("listRows").innerHTML;
  const editorHtml = doc.getElementById("editor").innerHTML;
  assert.ok(!listHtml.includes("<img"), `listRows 發生 HTML 注入：${listHtml}`);
  assert.ok(!editorHtml.includes("<img"), `editor 發生 HTML 注入：${editorHtml}`);
  assert.ok(!listHtml.includes("file-name"), `listRows 不應顯示冗餘檔名：${listHtml}`);
  assert.ok(!editorHtml.includes("file-name"), `editor 不應顯示冗餘檔名：${editorHtml}`);
  assert.ok(listHtml.includes("&quot;&gt;&lt;img"), `id 未被跳脫：${listHtml}`);

  // 換選另一個含特殊字元的 id 並捲動，確認 selector 使用跳脫後字串且不留裸引號
  ctx.App.state.items.push({ ...ctx.App.state.items[0], id: `second"id]`, time: "09:12:00" });
  ctx.App.render();
  // 透過鍵盤下移或直接呼叫 selectCard（若匯出）或模擬點擊觸發 scroll
  // 檢查 script-list.js 原始碼中 querySelector 路徑由 CSS.escape / L.cssEscape 保護，並直接觸發 keydown ArrowDown 走 selectCard(..., { scroll: true })
  assert.equal(typeof ctx.App.selectCard, "function", "selectCard 應可測試或以事件驗證");
  ctx.App.selectCard(evilId, { scroll: true });
  assert.ok(cssEscapeCalls.includes(evilId), `selectCard 應透過 CSS.escape 跳脫 id，實際呼叫：${JSON.stringify(cssEscapeCalls)}`);
  assert.ok(queriedSelectors.some((s) => !s.includes(`data-id="${evilId}"`) && s.includes(`data-id="`)), `選擇器含未跳脫引號：${JSON.stringify(queriedSelectors)}`);

  // evening.js：id 與 statusClass 均須跳脫（statusClass 加白名單）
  return ctx.App.loadEvening().then(() => {
    const evHtml = doc.getElementById("evList").innerHTML;
    assert.ok(evHtml.includes("合成晚報1800"), `evList 應渲染晚報卡片：${evHtml}`);
    assert.ok(!evHtml.includes("<img"), `evList id 發生 HTML 注入：${evHtml}`);
    assert.ok(!evHtml.includes("<svg"), `evList statusClass 發生 HTML 注入：${evHtml}`);
    assert.ok(evHtml.includes(`class="badge pending"`), `非法 statusClass 應回退白名單 pending：${evHtml}`);
    assert.ok(!evHtml.includes("c-group"), `evList 不應留空白組別欄：${evHtml}`);
    assert.ok(!evHtml.includes("ev-keywords"), `evList 不應留無作用的單筆關鍵字欄：${evHtml}`);
    assert.ok(!evHtml.includes("ev-gen-one"), `evList 不應留單筆產生關鍵字鈕：${evHtml}`);
    assert.ok(!evHtml.includes("file-name"), `evList 不應顯示冗餘檔名：${evHtml}`);
  });
});

test("evening: resolveEveningTitle, dedupeEveningItems, and cancelled summary", () => {
  // 空標題自動退回協作文件標題；已有標題則保留原值
  assert.equal(L.resolveEveningTitle("", "協作補回標題"), "協作補回標題");
  assert.equal(L.resolveEveningTitle("   ", " 協作補回標題 "), "協作補回標題");
  assert.equal(L.resolveEveningTitle("原標題", "協作補回標題"), "原標題");

  // 1700 空標題草稿 vs 1800 有標題正稿：去重保留有標題那筆；皆有標題則保留較晚出現者
  const deduped = L.dedupeEveningItems([
    { slug: "合成小吃1800", title: "", time: "18:53:50" },
    { slug: "合成小吃1800", title: "獨家》合成小吃標題", time: "19:21:53" },
    { slug: "合成政壇1800", title: "合成政壇標題", time: "17:43:30" },
    { slug: "合成政壇1800", title: "", time: "18:33:57" },
    { slug: "合成股市1800", title: "舊版標題", time: "18:37:35" },
    { slug: "合成股市1800", title: "新版標題", time: "18:38:40" },
  ]);
  assert.deepEqual(
    deduped.map((i) => [i.slug, i.title, i.time]),
    [
      ["合成小吃1800", "獨家》合成小吃標題", "19:21:53"],
      ["合成政壇1800", "合成政壇標題", "17:43:30"],
      ["合成股市1800", "新版標題", "18:38:40"],
    ],
  );

  // 緊急停止摘要格式
  assert.equal(
    L.formatEveningCutSummary({ cancelled: true, output_dir: "D:\\自動剪輯\\1228\\晚報" }),
    "⏹ 已緊急停止晚報剪輯（未完成的暫存檔已清理，已完成的前幾支會保留），輸出：D:\\自動剪輯\\1228\\晚報。",
  );
  assert.equal(
    L.formatEveningCutSummary({ cancelled: true }),
    "⏹ 已緊急停止晚報剪輯（未完成的暫存檔已清理，已完成的前幾支會保留）。",
  );
});

test("notReadyLogLine 與 unpushedWriteSlugs／unpushedWriteWarning：未就緒紀錄與寫入未推送警告", () => {
  assert.equal(L.notReadyLogLine("一般錯誤"), "");
  assert.equal(L.notReadyLogLine("[未就緒] 協作工具顯示「連線中」"), "[等待文件] 協作工具顯示「連線中」");
  assert.equal(L.notReadyLogLine("[未就緒]"), "[等待文件] 協作文件尚未就緒");

  const slugOf = (i) => i.slug;
  const mk = (slug, key, version) => ({
    slug,
    inews: { key, version, show: "1800" },
  });
  const now = 200_000;
  const items = [
    mk("剛寫A", "kA", "v1"),
    mk("未推B", "kB", "v1"),
    mk("未推B", "kB", "v1"), // 同 slug 去重
    mk("已推C", "kC", "v1"),
    mk("已同步D", "kD", "v1"),
    mk("已刪E", "kE", "v1"),
  ];
  const writeSync = {
    writtenAt: new Map([
      ["kA|v1", now - 30_000], // 未滿 90 秒
      ["kB|v1", now - 100_000], // 超過 90 秒且 pushedAt < writtenAt
      ["kC|v1", now - 120_000], // pushedAt >= writtenAt
      ["kD|v1", now - 120_000], // 已進 synced
      ["kE|v1", now - 120_000], // 已進 deleted
    ]),
    synced: new Set(["kD|v1"]),
    deleted: new Set(["kE|v1"]),
    deletedSlugs: new Set(),
  };
  const guardSync = { pushedAt: now - 110_000, syncedAt: now - 105_000 };
  const slugs = L.unpushedWriteSlugs(items, writeSync, guardSync, now, 90_000, slugOf);
  assert.deepEqual(slugs, ["未推B"]);
  assert.match(L.unpushedWriteWarning(slugs, 90_000), /\[同步警告\].*90 秒.*未推B/);
  assert.equal(L.unpushedWriteWarning([], 90_000), "");
});

test("中途接收停擺與背景補讀的 [未就緒] 錯誤一律維持 wait_not_ready、不停自動刷新且留紀錄", () => {
  const stalledErr = "[未就緒] 守門員偵測到協作頁收不到別人的更新（伺服器那段（101～150）沒拿到），這一輪先不比對、不寫入。";
  const backfillErr = "[未就緒] 守門員正在背景補讀整份協作文件，這一輪先不比對、不寫入。";
  for (const err of [stalledErr, backfillErr]) {
    const cmp = L.resolveCompareOutcome(0, { ok: false, error: err, observe: false });
    assert.equal(cmp.action, "wait_not_ready");
    assert.equal(cmp.stopAuto, false);
    const wr = L.resolveWriteError(0, err);
    assert.equal(wr.action, "wait_not_ready");
    assert.equal(wr.stopAuto, false);
    assert.equal(wr.maybeWritten, false);
    assert.equal(
      L.notReadyLogLine(err),
      `[等待文件] ${err.replace("[未就緒]", "").trim()}`,
    );
  }
});

test("evening preview: 不露出任何書寫框、產生關鍵字直接覆蓋舊手動值並顯示、維持兩組分開 icon 複製", async () => {
  if (typeof __dirname === "undefined") return;
  const vm = require("node:vm");
  const fs = require("node:fs");
  const path = require("node:path");
  const srcDir = path.join(__dirname, "..", "src");

  const makeClassList = () => {
    const set = new Set();
    return {
      add: (c) => set.add(c),
      remove: (c) => set.delete(c),
      toggle: (c, force) => {
        if (force === undefined) {
          if (set.has(c)) { set.delete(c); return false; }
          set.add(c); return true;
        }
        if (force) set.add(c); else set.delete(c);
        return Boolean(force);
      },
      contains: (c) => set.has(c),
    };
  };

  const byId = new Map();
  class FakeEl {
    constructor(id = "") {
      this.id = id;
      this.innerHTML = "";
      this.textContent = "";
      this.value = "";
      this.disabled = false;
      this.title = "";
      this.dataset = {};
      this.attrs = {};
      this.isConnected = true;
      this.style = { setProperty() {}, width: "" };
      this.classList = makeClassList();
      this.listeners = new Map();
      this.options = [];
    }
    querySelector() { return null; }
    querySelectorAll() { return []; }
    addEventListener(type, fn) {
      if (!this.listeners.has(type)) this.listeners.set(type, []);
      this.listeners.get(type).push(fn);
    }
    setAttribute(k, v) { this.attrs[k] = String(v); }
    getAttribute(k) { return this.attrs[k]; }
    contains() { return false; }
  }

  const doc = {
    getElementById(id) {
      if (!byId.has(id)) byId.set(id, new FakeEl(id));
      return byId.get(id);
    },
    querySelector() { return null; },
    querySelectorAll() { return []; },
    addEventListener() {},
    documentElement: new FakeEl(),
    body: new FakeEl(),
    activeElement: null,
  };

  const d = new Date();
  const pad = (n) => String(n).padStart(2, "0");
  const today = `${d.getFullYear()}-${pad(d.getMonth() + 1)}-${pad(d.getDate())}`;

  const items = Array.from({ length: 10 }, (_, idx) => ({
    id: `ev-${idx + 1}`,
    slug: `合成晚報${idx + 1}1800`,
    fileName: `ev${idx + 1}.txt`,
    style: "SOT",
    time: `18:${pad(idx)}:00`,
    group: "",
    marker: "",
    title: `合成晚報標題${pad(idx + 1)}`,
    importedTitle: `合成晚報標題${pad(idx + 1)}`,
    body: `合成晚報內文${pad(idx + 1)}`,
    keywords: "",
    status: "hit",
    matchedLine: null,
    included: true,
    collapsed: true,
    keywordStatus: "idle",
    keywordError: "",
  }));
  const g1Key = items.slice(0, 5).map((i) => i.slug).join("|");
  const g2Key = items.slice(5, 10).map((i) => i.slug).join("|");
  const copied = [];
  const timers = new Map();
  let nextTimerId = 1;
  let lastGenReq = null;

  const ctx = {
    document: doc,
    console,
    Date,
    setTimeout: (fn) => {
      const id = nextTimerId++;
      timers.set(id, fn);
      return id;
    },
    clearTimeout: (id) => { timers.delete(id); },
    navigator: {
      clipboard: {
        writeText: async (text) => { copied.push(text); },
      },
    },
    addEventListener() {},
    matchMedia: () => ({ matches: true }),
    getComputedStyle: (e) => e.style,
    __TAURI__: {
      core: {
        invoke: async (cmd, args) => {
          if (cmd === "load_evening_state") {
            return JSON.stringify({
              version: 1,
              date: today,
              anchor: "合成主播",
              itemsDate: today,
              items,
              groupTags: {
                [g1Key]: { auto: ["舊標籤甲"], manual: "#舊手動1" },
                [g2Key]: { auto: [], manual: "#舊手動2" },
              },
            });
          }
          if (cmd === "generate_group_keywords") {
            lastGenReq = args.groups;
            return [
              { id: "g0", keywords: ["新關鍵甲1", "新關鍵甲2"], error: null },
              { id: "g1", keywords: ["新關鍵乙1", "新關鍵乙2"], error: null },
            ];
          }
          if (cmd === "save_evening_state") return null;
          return null;
        },
        convertFileSrc: (p) => p,
      },
      event: { listen() {} },
    },
  };
  ctx.window = ctx.self = ctx;
  vm.createContext(ctx);
  for (const f of ["logic/script.js", "logic/evening.js", "logic/inews.js", "logic/cut.js", "logic/collab.js", "logic.js", "app/shared.js", "app/evening.js"]) {
    vm.runInContext(fs.readFileSync(path.join(srcDir, f), "utf8"), ctx, { filename: f });
  }

  doc.getElementById("evAnchor").options = [{ value: "合成主播" }];
  ctx.App.state.hasApiKey = true;
  ctx.App.state.keywordCount = 4;
  ctx.App.initEvening();
  await ctx.App.loadEvening();

  const previewEl = doc.getElementById("evPreview");
  const initialHtml = previewEl.innerHTML;
  assert.ok(!/<input\b/i.test(initialHtml), `evPreview 不應露出 input 書寫框：${initialHtml}`);
  assert.ok(!/<textarea\b/i.test(initialHtml), `evPreview 不應露出 textarea 書寫框：${initialHtml}`);
  assert.ok(!initialHtml.includes("ev-group-edit"), "不應出現編輯關鍵字按鈕");
  assert.ok(!initialHtml.includes("編輯關鍵字"), "不應出現編輯關鍵字文字");
  assert.ok(!initialHtml.includes("複製這組"), "不應顯示舊的「複製這組」文字按鈕");
  assert.ok(!initialHtml.includes("ev-group-copy"), "不應再出現整組全文複製按鈕 ev-group-copy");

  const copyBtnMatches = [...initialHtml.matchAll(/<button[^>]*class="[^"]*\bev-part-copy\b[^"]*"[^>]*>[\s\S]*?<\/button>/g)];
  assert.equal(copyBtnMatches.length, 4, "10 則晚報（2 組）應產生 4 個分層複製 icon 按鈕（標題／內文各一）");
  for (const m of copyBtnMatches) {
    assert.ok(m[0].includes("<svg"), `複製按鈕應為 SVG icon：${m[0]}`);
  }
  assert.equal([...initialHtml.matchAll(/data-part="title"/g)].length, 2, "2 組應各有 1 個標題複製按鈕");
  assert.equal([...initialHtml.matchAll(/data-part="body"/g)].length, 2, "2 組應各有 1 個內文複製按鈕");

  // 點選「產生關鍵字」後直接更新各組 pre，且覆蓋舊 manual 值
  const genClick = doc.getElementById("evGenKeywordsBtn").listeners.get("click")[0];
  await genClick();
  assert.equal(lastGenReq.length, 2);

  const afterGenHtml = previewEl.innerHTML;
  assert.ok(!/<input\b/i.test(afterGenHtml), "產生關鍵字後仍不應露出任何 input 書寫框");
  assert.ok(!afterGenHtml.includes("ev-group-edit"), "產生關鍵字後仍不應出現編輯按鈕");
  assert.ok(afterGenHtml.includes("#新關鍵甲1#新關鍵甲2"), `第 1 組應直接顯示新關鍵字：${afterGenHtml}`);
  assert.ok(afterGenHtml.includes("#新關鍵乙1#新關鍵乙2"), `第 2 組應直接顯示新關鍵字：${afterGenHtml}`);
  assert.ok(!afterGenHtml.includes("#舊手動1"), "第 1 組舊 manual 不得蓋掉新產生關鍵字");
  assert.ok(!afterGenHtml.includes("#舊手動2"), "第 2 組舊 manual 不得蓋掉新產生關鍵字");

  // 分別點擊兩組標題／內文複製 icon，確認兩層獨立複製並切換打勾狀態
  const previewClick = previewEl.listeners.get("click")[0];
  const makeCopyBtn = (key, part, label) => {
    const btn = new FakeEl();
    btn.dataset = { key, part, label };
    btn.closest = (sel) => (sel === ".ev-part-copy" ? btn : null);
    return btn;
  };
  const btn1Title = makeCopyBtn(g1Key, "title", "複製第 1 組標題");
  const btn1Body = makeCopyBtn(g1Key, "body", "複製第 1 組內文");
  const btn2Title = makeCopyBtn(g2Key, "title", "複製第 2 組標題");
  const btn2Body = makeCopyBtn(g2Key, "body", "複製第 2 組內文");

  await previewClick({ target: btn1Title });
  await previewClick({ target: btn1Body });
  await previewClick({ target: btn2Title });
  await previewClick({ target: btn2Body });

  const slashToday = today.replace(/-/g, "/");
  assert.equal(copied.length, 4);
  assert.equal(copied[0], `合成晚報標題01  ${slashToday}【合成主播晚報】`);
  assert.ok(!copied[0].includes("合成晚報標題02") && !copied[0].includes("#新關鍵甲1"));

  assert.ok(copied[1].includes("合成晚報標題01") && copied[1].includes("合成晚報標題05"));
  assert.ok(copied[1].includes("#新關鍵甲1#新關鍵甲2"));
  assert.ok(!copied[1].includes(`【合成主播晚報】`));
  assert.ok(!copied[1].includes("合成晚報標題06") && !copied[1].includes("#新關鍵乙1"));

  assert.equal(copied[2], `合成晚報標題06  ${slashToday}【合成主播晚報】`);
  assert.ok(!copied[2].includes("合成晚報標題07") && !copied[2].includes("#新關鍵乙1"));

  assert.ok(copied[3].includes("合成晚報標題06") && copied[3].includes("合成晚報標題10"));
  assert.ok(copied[3].includes("#新關鍵乙1#新關鍵乙2"));
  assert.ok(!copied[3].includes(`【合成主播晚報】`));
  assert.ok(!copied[3].includes("合成晚報標題01") && !copied[3].includes("#新關鍵甲1"));

  assert.ok(btn1Title.classList.contains("copied") && btn1Title.innerHTML.includes("<polyline"));
  assert.equal(btn1Title.title, "已複製");
  assert.equal(btn1Title.getAttribute("aria-label"), "已複製");
  assert.ok(btn1Body.classList.contains("copied") && btn1Body.innerHTML.includes("<polyline"));
  assert.ok(btn2Title.classList.contains("copied") && btn2Title.innerHTML.includes("<polyline"));
  assert.ok(btn2Body.classList.contains("copied") && btn2Body.innerHTML.includes("<polyline"));

  // 觸發 1200ms 還原計時器，確認還原回複製 icon 與各自標籤
  for (const fn of [...timers.values()]) fn();
  assert.ok(!btn1Title.classList.contains("copied") && btn1Title.innerHTML.includes("<rect"));
  assert.equal(btn1Title.title, "複製第 1 組標題");
  assert.equal(btn1Title.getAttribute("aria-label"), "複製第 1 組標題");
  assert.ok(!btn1Body.classList.contains("copied") && btn1Body.innerHTML.includes("<rect"));
  assert.equal(btn1Body.title, "複製第 1 組內文");
  assert.equal(btn1Body.getAttribute("aria-label"), "複製第 1 組內文");

  // 已移除「比對當天」按鈕與舊提示，改引導重新按「抓晚報稿」
  const indexHtml = fs.readFileSync(path.join(srcDir, "index.html"), "utf8");
  const eveningJs = fs.readFileSync(path.join(srcDir, "app", "evening.js"), "utf8");
  assert.ok(!indexHtml.includes("evCompareBtn") && !indexHtml.includes("比對當天"), "index.html 不應再包含 evCompareBtn／比對當天");
  assert.ok(!eveningJs.includes("evCompareBtn") && !eveningJs.includes("比對當天"), "evening.js 不應再引用 evCompareBtn／比對當天");
  assert.ok(eveningJs.includes("請先開啟協作工具再按一次抓晚報稿"), "比對失敗提示應改引導先開協作工具再按一次抓晚報稿");

  const dateInput = doc.getElementById("evDate");
  dateInput.value = "2026-01-01";
  dateInput.listeners.get("change")[0]();
  assert.equal(doc.getElementById("evStatus").textContent, "日期已改為 2026-01-01，請按「抓晚報稿」重新抓取並比對。");
});

test("collectOtherWritten + docRefreshCount：PC B 錯過 keep_refresh 視窗仍補記 [別台寫入] ... ｜抓新，並對 PC A 與重開防誤報", () => {
  const mkCard = (show, slug, key, version, opts = {}) => {
    const [item] = L.inewsItemsFromSummary(inewsSummary(show, [{ slug, key, version, title: opts.title ?? "運勢標題" }]));
    item.body = opts.body ?? "運勢內文";
    item.matchStatus = opts.matchStatus ?? "in_doc";
    item.alreadyInDoc = opts.alreadyInDoc ?? (item.matchStatus === "in_doc");
    item.docInShow = opts.docInShow ?? true;
    item.docRefreshCount = opts.docRefreshCount ?? 0;
    item.matchedLine = opts.matchedLine ?? `${slug} 重播 13:39:11 生`;
    item.time = opts.time ?? "13:39:11";
    return item;
  };
  const timeOf = (i) => i.time ?? "";

  // 情境 A：PC B 12:27 已記過 1200|合成運勢重播1200；13:41 才看到文件時已是重播新行（docRefreshCount = 1）。
  const loggedB = new Set(["1200|合成運勢重播1200"]);
  const cardB = mkCard("1200", "合成運勢重播1200", "R:2", "v2", { docRefreshCount: 1 });
  const rB1 = L.collectOtherWritten([cardB], {
    writtenStories: new Map(),
    writtenSlugs: new Set(),
    writtenPrints: new Set(),
    writtenRefreshCounts: new Map(),
    loggedSlugs: loggedB,
    refreshArmed: new Set(),
    slugOf: appSlugOf,
    timeOf,
  });
  assert.equal(rB1.entries.length, 1);
  assert.equal(rB1.entries[0].refresh, true);
  assert.equal(rB1.logLine, "[別台寫入] 已在文件、不是這台寫的：1 則（合成運勢重播1200）｜播出 13:39:11｜抓新 合成運勢重播1200");

  // 之後同事加上 AB 前綴變成 Removed + same_show_in_doc，且 docRefreshCount 仍為 1 → 冪等不再重複記。
  const cardBClaimed = mkCard("1200", "合成運勢重播1200", "R:2", "v2", {
    matchStatus: "removed",
    alreadyInDoc: false,
    docInShow: true,
    docRefreshCount: 1,
    matchedLine: "AB   合成運勢重播1200 重播 13:39:11 生",
  });
  const rB2 = L.collectOtherWritten([cardBClaimed], {
    writtenStories: new Map(),
    writtenSlugs: new Set(),
    writtenPrints: new Set(),
    writtenRefreshCounts: new Map(),
    loggedSlugs: loggedB,
    refreshArmed: new Set(),
    slugOf: appSlugOf,
    timeOf,
  });
  assert.equal(rB2.entries.length, 0);

  // 情境 B：PC A 自己寫第 1 版（prior=0）並自己寫了第 2 版抓新（writtenRefreshCounts=1）→ 不誤記別台寫入。
  const cardA = mkCard("1200", "合成運勢重播1200", "R:1", "v1", { docRefreshCount: 0 });
  const recA = {
    writtenKeys: new Set(),
    writtenSlugs: new Set(),
    writtenStories: new Map(),
    writtenPrints: new Set(),
    writtenRefreshCounts: new Map(),
  };
  L.recordAutoWrite([cardA], recA, appSlugOf);
  assert.equal(recA.writtenRefreshCounts.get("1200|合成運勢重播1200"), 0);
  const cardARef = mkCard("1200", "合成運勢重播1200", "R:2", "v2", {
    matchStatus: "keep_refresh",
    alreadyInDoc: false,
    docRefreshCount: 0,
  });
  L.recordAutoWrite([cardARef], recA, appSlugOf);
  assert.equal(recA.writtenRefreshCounts.get("1200|合成運勢重播1200"), 1);
  const cardAAfter = mkCard("1200", "合成運勢重播1200", "R:2", "v2", { docRefreshCount: 1 });
  const rA = L.collectOtherWritten([cardAAfter], {
    ...recA,
    loggedSlugs: new Set(),
    refreshArmed: new Set(),
    slugOf: appSlugOf,
    timeOf,
  });
  assert.equal(rA.entries.length, 0);

  // 情境 C：PC B 寫初版（ownWritten + writtenRefreshCounts=0），別台搶先寫抓新版（docRefreshCount=1）→ 仍補記 ｜抓新。
  const recOwn = {
    writtenKeys: new Set(),
    writtenSlugs: new Set(),
    writtenStories: new Map(),
    writtenPrints: new Set(),
    writtenRefreshCounts: new Map(),
  };
  L.recordAutoWrite([mkCard("1200", "合成運勢重播1200", "R:1", "v1", { docRefreshCount: 0 })], recOwn, appSlugOf);
  const cardOtherRef = mkCard("1200", "合成運勢重播1200", "R:1", "v1", { docRefreshCount: 1 });
  const rC = L.collectOtherWritten([cardOtherRef], {
    ...recOwn,
    loggedSlugs: new Set(),
    refreshArmed: new Set(),
    slugOf: appSlugOf,
    timeOf,
  });
  assert.equal(rC.entries.length, 1);
  assert.equal(rC.entries[0].refresh, true);
  assert.match(rC.logLine, /｜抓新 合成運勢重播1200$/);

  // 情境 D：重開後 ownWritten 為空、僅 writtenPrints 有同內容指紋 → 尊重 writtenPrints 防重開誤報。
  const reopenedPrints = new Set([L.contentPrint(mkCard("1200", "合成運勢重播1200", "R:1", "v1"))]);
  const rD = L.collectOtherWritten([mkCard("1200", "合成運勢重播1200", "R:2", "v2", { docRefreshCount: 1 })], {
    writtenStories: new Map(),
    writtenSlugs: new Set(),
    writtenPrints: reopenedPrints,
    writtenRefreshCounts: new Map(),
    loggedSlugs: new Set(["1200|合成運勢重播1200"]),
    refreshArmed: new Set(),
    slugOf: appSlugOf,
    timeOf,
  });
  assert.equal(rD.entries.length, 0);
});

test("noteOtherSynced + vanishedWrites + holdDeleted：[別台寫入] 被同事刪除後判 [被刪除] 不重寫，加 (抓新) 則釋放", () => {
  const [card] = L.inewsItemsFromSummary(inewsSummary("1400", [{ slug: "合成列車事故2400", key: "B:1", version: "v1" }]));
  card.matchStatus = "in_doc";
  card.alreadyInDoc = true;
  card.docInShow = true;
  card.matchedLine = "合成列車事故2400 短SOT 13:55:40";
  const writtenKeys = new Set();
  const sync = { writtenAt: new Map(), synced: new Set(), deleted: new Set(), deletedSlugs: new Set(), otherKeys: new Set() };
  const logged = new Set(["1400|合成列車事故2400"]);

  const added = L.noteOtherSynced([card], writtenKeys, sync, logged, appSlugOf);
  assert.deepEqual(added, ["B:1|v1"]);
  assert.equal(writtenKeys.has("B:1|v1"), true);
  assert.equal(sync.synced.has("B:1|v1"), true);
  assert.equal(sync.otherKeys.has("B:1|v1"), true);

  // 同事刪掉該行，連續 3 輪找不到 → 判成 deleted（不進 release）。
  card.matchStatus = "to_cut";
  card.alreadyInDoc = false;
  card.docInShow = false;
  card.matchedLine = null;
  let r = { streaks: new Map() };
  for (let n = 0; n < 3; n++) {
    r = L.vanishedWrites([card], writtenKeys, r.streaks, 3, { ...sync, slugOf: appSlugOf });
  }
  assert.deepEqual(r.deleted, ["B:1|v1"]);
  assert.deepEqual(r.release, []);
  sync.deleted.add("B:1|v1");
  sync.deletedSlugs.add("合成列車事故2400");
  card.included = true;
  assert.deepEqual(L.holdDeleted([card], sync.deletedSlugs, appSlugOf), [card]);
  assert.equal(card.included, false);

  // 文件改為 (抓新) 時自動解除 otherKeys／writtenKeys／sync.synced。
  const [cardRef] = L.inewsItemsFromSummary(inewsSummary("1400", [{ slug: "合成列車事故2400", key: "B:1", version: "v1" }]));
  cardRef.matchStatus = "keep_refresh";
  cardRef.prelisted = false;
  sync.deleted.delete("B:1|v1");
  L.noteOtherSynced([cardRef], writtenKeys, sync, logged, appSlugOf);
  assert.equal(writtenKeys.has("B:1|v1"), false);
  assert.equal(sync.synced.has("B:1|v1"), false);
  assert.equal(sync.otherKeys.has("B:1|v1"), false);
});

test("confirmSynced 同批 peer 確認與 hasReadySyncWindow：同批一則已確認同步時，另一則遭速刪也一併確認", () => {
  const [bread, road] = L.inewsItemsFromSummary(inewsSummary("1400", [
    { slug: "合成列車事故2400", key: "B:1", version: "v1" },
    { slug: "合成國道事故1340", key: "R:1", version: "v1" },
  ]));
  const sync = { writtenAt: new Map(), synced: new Set(), deleted: new Set(), deletedSlugs: new Set(), otherKeys: new Set() };
  L.noteWriteTimes([bread, road], 1_000_000, sync, appSlugOf);

  // 尚未滿足推送 + 3 秒：hasReadySyncWindow 回空陣列。
  assert.deepEqual(L.hasReadySyncWindow([bread, road], sync, { pushedAt: 1_001_000, syncedAt: 1_002_000 }), []);
  // 已滿足推送 + 3 秒：回傳尚未確認的兩則。
  const ready = L.hasReadySyncWindow([bread, road], sync, { pushedAt: 1_001_000, syncedAt: 1_004_000 });
  assert.deepEqual(ready.map(appSlugOf), ["合成列車事故2400", "合成國道事故1340"]);

  // 同事在輪詢間隔內刪掉合成列車事故2400，只剩同批的合成國道事故1340 在文件裡。
  bread.matchStatus = "to_cut";
  bread.matchedLine = null;
  road.matchStatus = "in_doc";
  road.matchedLine = "合成國道事故1340 SOT 14:04:23";

  const confirmed = L.confirmSynced([bread, road], sync, { pushedAt: 1_001_000, syncedAt: 1_004_000 });
  assert.deepEqual(confirmed.sort(), ["B:1|v1", "R:1|v1"]);
  assert.equal(sync.synced.has("B:1|v1"), true);
  assert.deepEqual(L.hasReadySyncWindow([bread, road], sync, { pushedAt: 1_001_000, syncedAt: 1_004_000 }), []);

  // 單筆寫入且不在文件時，confirmedBatches 為空，仍不確認（保留防同步遺失保護）。
  const [solo] = L.inewsItemsFromSummary(inewsSummary("1400", [{ slug: "單筆消失1400", key: "S:1", version: "v1" }]));
  L.noteWriteTimes([solo], 2_000_000, sync, appSlugOf);
  solo.matchStatus = "to_cut";
  solo.matchedLine = null;
  assert.deepEqual(L.confirmSynced([solo], sync, { pushedAt: 2_001_000, syncedAt: 2_004_000 }), []);
  assert.equal(sync.synced.has("S:1|v1"), false);
});

test("720p 防抖動回歸檢查：單列 topbar／cut-transport、隱藏捲軸 overflow-x:hidden、固定影片高度、浮動進度條與 JS 去重更新", () => {
  if (typeof process === "undefined" || !process.versions?.node) return;
  const fs = require("node:fs");
  const path = require("node:path");
  const read = (rel) => fs.readFileSync(path.join(__dirname, "..", "src", rel), "utf8");

  const styles = read("styles.css");
  const warm = read("theme-warm-studio.css");
  const sharedJs = read("app/shared.js");
  const cutPageJs = read("app/cut-page.js");
  const collabJs = read("app/collab.js");
  const inewsAutoJs = read("app/inews-auto.js");
  const scriptListJs = read("app/script-list.js");

  // 根視窗高度與捲軸穩定鎖定
  assert.match(styles, /html\s*\{[^}]*height:\s*100%;[^}]*scrollbar-gutter:\s*stable;/s);
  assert.match(styles, /html:has\(body\.script-mode\),\s*html:has\(body\.cut-mode\)\s*\{[^}]*overflow:\s*hidden;/s);
  assert.match(styles, /body\.script-mode\s*\{[^}]*height:\s*100%;[^}]*max-height:\s*100%;/s);
  assert.match(styles, /body\.cut-mode\s*\{[^}]*height:\s*100%;[^}]*max-height:\s*100%;/s);

  // statusbar / toolbar 單列不折行（toolbar 不可加 overflow:hidden 以免裁切下拉選單）
  assert.match(styles, /\.statusbar\s*\{[^}]*flex-wrap:\s*nowrap;[^}]*overflow:\s*hidden;/s);
  const toolbarBlock = styles.match(/\.toolbar\s*\{[^}]*\}/s)?.[0] ?? "";
  assert.match(toolbarBlock, /flex-wrap:\s*nowrap;/);
  assert.equal(/overflow\s*:/.test(toolbarBlock), false, ".toolbar 不可設 overflow 以免裁切下拉選單");
  assert.match(styles, /@media\s*\(max-width:\s*1320px\)/);
  assert.match(styles, /@media\s*\(max-width:\s*1080px\)/);

  // 進度條改 fixed 浮動不推擠版面
  assert.match(styles, /\.progress-wrap\s*\{[^}]*position:\s*fixed;[^}]*top:\s*var\(--top-h,\s*92px\);/s);

  // 所有隱藏捲軸容器明確加 overflow-x: hidden
  for (const re of [
    /body\.script-mode\s+#inewsStatus\s*\{[^}]*overflow-x:\s*hidden;[^}]*scrollbar-width:\s*none;/s,
    /body\.script-mode\s+#compareStatus\s*\{[^}]*overflow-x:\s*hidden;[^}]*scrollbar-width:\s*none;/s,
    /body\.script-mode\s+#list\s*\{[^}]*overflow-x:\s*hidden;[^}]*scrollbar-width:\s*none;/s,
    /body\.script-mode\s+\.editor-panel\s*\{[^}]*overflow-x:\s*hidden;/s,
    /\.search-modal\s+\.modal-body\s*\{[^}]*overflow-x:\s*hidden;[^}]*scrollbar-width:\s*none;/s,
    /\.cut-list\s*\{[^}]*overflow-x:\s*hidden;[^}]*scrollbar-width:\s*none;/s,
    /\.cut-detail\s*\{[^}]*overflow-x:\s*hidden;[^}]*scrollbar-width:\s*none;/s,
  ]) {
    assert.match(styles, re);
  }
  assert.equal(/body\.script-mode\s+\.editor-panel\s*\{[^}]*scrollbar-width:\s*thin;/s.test(styles), false);

  // 全主題 cut-transport 固定單列高度且不建立橫向捲軸
  assert.match(styles, /\.cut-transport\s*\{[^}]*height:\s*36px;[^}]*flex-wrap:\s*nowrap;[^}]*overflow:\s*hidden;/s);
  assert.match(warm, /\[data-theme="warm-studio"\]\s+\.cut-transport\s*\{[^}]*height:\s*34px;[^}]*flex-wrap:\s*nowrap;[^}]*overflow:\s*hidden;/s);
  assert.equal(/cut-transport::-webkit-scrollbar/.test(warm), false);

  // 影片容器固定明確 height（避免載入前後或切換來源高度跳動）
  assert.match(styles, /\.cut-video\s*\{[^}]*height:\s*clamp\(160px,[^;]+;\s*max-height:\s*clamp\(160px,/s);
  assert.match(styles, /\.cut-novideo\s*\{[^}]*height:\s*clamp\(160px,[^;]+;\s*max-height:\s*clamp\(160px,/s);
  assert.match(warm, /\[data-theme="warm-studio"\]\s+\.cut-novideo\s*\{[^}]*height:\s*clamp\(160px,/s);

  // send-up 動畫改用 transform，不動畫 top 觸發版面重算
  const sendUpBlock = styles.match(/@keyframes\s+send-up\s*\{[\s\S]*?\n\}/)?.[0] ?? "";
  assert.ok(sendUpBlock.includes("transform:"));
  assert.equal(/\btop\s*:/.test(sendUpBlock), false);

  // JS 防抖動：--top-h 去重、cutMsg 不在 loadCutWatch 前清空、清單重繪去重並保 scrollTop、keepBanner
  assert.match(sharedJs, /lastTopH/);
  assert.match(cutPageJs, /await loadCutWatch\(\);\s*renderCut\(\);\s*syncCutDeliverAlerts\(\);\s*if \(!cutMsgIsDeliverAlert\) cutMsg\(nextMsg, nextMsgKind\);/);
  assert.match(cutPageJs, /lastCutListHtml/);
  assert.match(collabJs, /keepBanner\s*=\s*false/);
  assert.match(inewsAutoJs, /keepBanner:\s*true/);
  assert.match(scriptListJs, /lastListRowsHtml/);
  assert.match(scriptListJs, /lastEditorHtml/);
});

test("waiting manual cut: anchor priority, untouchedRough edit preservation, tail clamp notice, and pending lock labels", () => {
  // Anchor priority: guess > aired > written (supports 24:xx cross-midnight strings and numbers)
  const wGuess = L.cutEditForRecord({
    status: "等待中",
    guess: 79200,
    aired: "22:05:10",
    written: "22:08:00",
    tape_seconds: 120,
    start: null,
    end: null,
  });
  assert.ok(wGuess);
  assert.equal(wGuess.origin, 79200);
  assert.equal(wGuess.rough, true);
  assert.equal(wGuess.untouchedRough, true);
  assert.equal(Math.round((wGuess.outF + 1) * L.CUT_FRAME), 120);
  assert.equal(L.cutEdited(wGuess), true, "等待中初始粗糙範圍應可直接按送出");
  assert.equal(L.cutHasUnsubmittedEdit(wGuess, "合成甲2200", null), false, "未拉動頭尾前不應擋切換稿件或輪詢更新");

  // Moving edge or cutEditMoveTo marks it as a genuine unsubmitted edit
  const dragged = L.cutSetEdge(wGuess, "in", wGuess.inF + 10);
  assert.equal(L.cutHasUnsubmittedEdit(dragged, "合成甲2200", null), true);
  const moved = L.cutEditMoveTo(wGuess, L.cutParseClock("22:03:00"));
  assert.equal(L.cutHasUnsubmittedEdit(moved, "合成甲2200", null), true);

  // aired string (including 24:xx) wins over written when guess is absent
  const wAired = L.cutEditForRecord({
    status: "等待中",
    aired: "24:05:10",
    written: "24:08:00",
    tape_seconds: 0,
    start: null,
    end: null,
  });
  assert.ok(wAired);
  assert.equal(wAired.origin, 24 * 3600 + 5 * 60 + 10);
  assert.equal(Math.round((wAired.outF + 1) * L.CUT_FRAME), 90);
  assert.ok(Number.isFinite(L.cutRequestOf(wAired).start));
  assert.ok(Number.isFinite(L.cutRequestOf(wAired).end));

  // written fallback when guess and aired are absent
  const wWritten = L.cutEditForRecord({
    status: "等待中",
    written: "22:08:00",
    start: null,
    end: null,
  });
  assert.ok(wWritten);
  assert.equal(wWritten.origin, 22 * 3600 + 8 * 60);

  // Numeric aired anchor works too
  const wAiredNum = L.cutEditForRecord({
    status: "等待中",
    aired: 79500,
    written: "22:08:00",
  });
  assert.equal(wAiredNum.origin, 79500);

  // All anchors missing -> null (no NaN)
  assert.equal(L.cutEditForRecord({ status: "等待中", written: "" }), null);
  assert.equal(L.cutEditForRecord({ status: "等待中" }), null);

  // Tail clamping notice & retry eligibility
  assert.equal(
    L.cutPreviewClampNotice({ clampedTo: 79200, clampedClock: "22:00:00", clampedNotice: "22:00:00 之後仍在錄影封檔中，目前已載入至最新封檔位置" }),
    "22:00:00 之後仍在錄影封檔中，目前已載入至最新封檔位置",
  );
  assert.equal(
    L.cutPreviewClampNotice({ clampedTo: 79200, clampedClock: "22:00:00" }),
    "22:00:00 之後仍在錄影封檔中，目前已載入至最新封檔位置",
  );
  assert.equal(L.cutPreviewClampNotice({}), "");
  assert.equal(L.cutShouldRetryPreview({ pv: { clampedTo: 79200 }, edit: wGuess }), true);

  // Pending manual request waiting for recording seal shows range, label, and stepper text
  const nowMs = Date.parse("2026-12-31T22:10:00");
  const reqWait = L.cutRequestState(
    "合成等待2200",
    [{
      slug: "合成等待2200",
      at: "2026-12-31 22:08:00",
      start: 79500,
      end: 79560,
      waiting: "ch04 錄影還沒錄完這段，錄完自動出片",
    }],
    {},
    nowMs,
  );
  assert.equal(reqWait.kind, "waiting");
  assert.equal(reqWait.waitingRecording, true);
  assert.match(reqWait.text, /等錄影/);
  assert.match(reqWait.text, /22:05:00/);
  assert.match(reqWait.text, /22:06:00/);

  assert.deepEqual(
    L.cutLabel({ status: "等待中" }, null, null, reqWait),
    { text: "等封檔出片", kind: "wait" },
  );
  assert.deepEqual(
    L.cutLabel({ status: "等待中" }, null, null, { kind: "waiting", waitingRecording: false, text: "出片中…" }),
    { text: "出片中", kind: "moving" },
  );
  const prog = L.cutProgressState({ status: "等待中" }, null, reqWait);
  assert.match(prog.sub, /已鎖定人工剪點/);
});

test("Phase 1 (P1-A): cutEditKeyOf, cutShouldPreserveEdit, cutCanUndo, cutProductHeadFrame, cutCanPatchDetail", () => {
  // Waiting record initially without guess/tape_seconds
  const wInit = {
    status: "等待中",
    written: "22:08:00",
    tape_seconds: 0,
    guess: null,
    aired: "",
    start: null,
    end: null,
  };
  const keyInit = L.cutEditKeyOf("合成等待2200", wInit);
  const wFilled = {
    ...wInit,
    tape_seconds: 48,
    guess: 79510,
  };
  const keyFilled = L.cutEditKeyOf("合成等待2200", wFilled);
  assert.notEqual(keyInit, keyFilled, "等待中補入 tape_seconds / guess 時 key 必須改變");

  const editInit = L.cutEditForRecord(wInit);
  assert.equal(editInit.untouchedRough, true);
  assert.equal(
    L.cutShouldPreserveEdit({
      edit: editInit,
      editKey: keyInit,
      slug: "合成等待2200",
      nextKey: keyFilled,
      submitted: null,
    }),
    false,
    "untouchedRough 時補入 guess/tape_seconds 應允許更新時間軸",
  );

  // Active interaction (drag / shuttle) preserves untouchedRough on same slug, not on different slug
  assert.equal(
    L.cutShouldPreserveEdit({
      edit: editInit,
      editKey: keyInit,
      slug: "合成等待2200",
      nextKey: keyFilled,
      submitted: null,
      activeInteraction: true,
    }),
    true,
    "拖曳或走帶播放中應保留同稿件 S.cutEdit 不中斷看片",
  );
  assert.equal(
    L.cutShouldPreserveEdit({
      edit: editInit,
      editKey: keyInit,
      slug: "合成別則2200",
      nextKey: L.cutEditKeyOf("合成別則2200", wFilled),
      submitted: null,
      activeInteraction: true,
    }),
    false,
    "切換至不同稿件時不可因 activeInteraction 保留舊稿件 S.cutEdit",
  );

  // Only reason/notes changing keeps the exact same editKey
  const keyNotes = L.cutEditKeyOf("合成等待2200", { ...wInit, reason: "等帶子中", notes: ["重試"] });
  assert.equal(keyNotes, keyInit);
  assert.equal(
    L.cutShouldPreserveEdit({
      edit: editInit,
      editKey: keyInit,
      slug: "合成等待2200",
      nextKey: keyNotes,
      submitted: null,
    }),
    true,
  );

  // Once user drags edge or moves via goto, unsubmitted edit MUST be preserved even if auto-cut finishes
  const dragged = L.cutSetEdge(editInit, "in", editInit.inF + 10);
  const doneRec = { status: "已剪輯", start: 79512, end: 79560, output: "E:\\out.mp4" };
  const keyDone = L.cutEditKeyOf("合成等待2200", doneRec);
  assert.equal(
    L.cutShouldPreserveEdit({
      edit: dragged,
      editKey: keyInit,
      slug: "合成等待2200",
      nextKey: keyFilled,
      submitted: null,
    }),
    true,
  );
  assert.equal(
    L.cutShouldPreserveEdit({
      edit: dragged,
      editKey: keyInit,
      slug: "合成等待2200",
      nextKey: keyDone,
      submitted: null,
    }),
    true,
  );
  const moved = L.cutEditMoveTo(editInit, 79500);
  assert.equal(
    L.cutShouldPreserveEdit({
      edit: moved,
      editKey: keyInit,
      slug: "合成等待2200",
      nextKey: keyDone,
      submitted: null,
    }),
    true,
  );

  // cutCanUndo
  assert.equal(L.cutCanUndo(null), false);
  assert.equal(L.cutCanUndo(editInit), false, "untouchedRough 未拉動前 undo 應 disabled");
  assert.equal(L.cutCanUndo(dragged), true, "拉動後 undo 應可用");
  assert.equal(L.cutCanUndo(moved), true, "移到後 undo 應可用");
  const doneEdit = L.cutEditForRecord(doneRec);
  assert.equal(L.cutCanUndo(doneEdit), false, "正式成品未改時 undo 應 disabled");
  assert.equal(L.cutCanUndo(L.cutSetEdge(doneEdit, "out", doneEdit.outF - 5)), true);

  // cutProductHeadFrame maps product playback time against edit.origin
  const roughEdit = L.cutEditMoveTo(null, 79500, 60);
  assert.equal(L.cutProductHeadFrame(roughEdit, doneRec, 0), Math.round((79512 - 79500) / L.CUT_FRAME));
  assert.equal(L.cutProductHeadFrame(doneEdit, doneRec, 0), 0);
  assert.equal(L.cutProductHeadFrame(doneEdit, doneRec, L.CUT_FRAME * 10), 10);

  // cutCanPatchDetail
  assert.equal(L.cutCanPatchDetail({ prevSlug: "合成甲", nextSlug: "合成甲", hasEditorDom: true, hasEdit: true }), true);
  assert.equal(L.cutCanPatchDetail({ prevSlug: "合成甲", nextSlug: "合成乙", hasEditorDom: true, hasEdit: true }), false);
  assert.equal(L.cutCanPatchDetail({ prevSlug: "合成甲", nextSlug: "合成甲", hasEditorDom: false, hasEdit: true }), false);
  assert.equal(L.cutCanPatchDetail({ prevSlug: "合成甲", nextSlug: "合成甲", hasEditorDom: true, hasEdit: false }), false);
});

test("Phase 1 (P0-A / P0-B): cutRequestState watchRunning/tie-break/cancel, cutRecutActionState, labels", () => {
  const nowMs = Date.parse("2026-12-31T22:10:00");
  const queued = {
    slug: "合成等待2200",
    at: "2026-12-31 22:08:00",
    file: "合成等待2200__20261231-220800_100.json",
    start: 79500,
    frames: 1800,
    end: 79500 + 1800 * L.CUT_FRAME,
    waiting: "ch04 錄影還沒錄完這段",
  };
  const stWaitOn = L.cutRequestState("合成等待2200", [queued], {}, nowMs, { watchRunning: true });
  assert.equal(stWaitOn.kind, "waiting");
  assert.equal(stWaitOn.waitingRecording, true);
  assert.equal(stWaitOn.start, 79500);
  assert.equal(stWaitOn.frames, 1800);
  assert.equal(stWaitOn.file, queued.file);

  const stWaitOff = L.cutRequestState("合成等待2200", [queued], {}, nowMs, { watchRunning: false });
  assert.equal(stWaitOff.kind, "stale");
  assert.equal(stWaitOff.waitingRecording, true);
  assert.match(stWaitOff.text, /自動剪輯未在運作，啟動後才會繼續等封檔出片/);
  assert.deepEqual(L.cutLabel({ status: "等待中" }, null, null, stWaitOff), { text: "暫停等封檔", kind: "pending" });
  const progOff = L.cutProgressState({ status: "等待中" }, null, stWaitOff);
  assert.equal(progOff.kind, "warn");
  assert.equal(progOff.animated, false);

  // Same-second non-waiting request with watch stopped -> stale immediately
  const nonWait = { slug: "合成等轉2200", at: "2026-12-31 22:09:50", file: "合成等轉2200__1.json" };
  assert.equal(L.cutRequestState("合成等轉2200", [nonWait], {}, nowMs, { watchRunning: false }).kind, "stale");
  assert.equal(L.cutRequestState("合成等轉2200", [nonWait], {}, nowMs, { watchRunning: true }).kind, "waiting");

  // Same `at` tie-break picks lexicographically newer `file`
  const q1 = { ...queued, file: "合成等待2200__20261231-220800_100.json", start: 79500 };
  const q2 = { ...queued, file: "合成等待2200__20261231-220800_250.json", start: 79520 };
  assert.equal(L.cutRequestState("合成等待2200", [q1, q2], {}, nowMs, { watchRunning: true }).start, 79520);
  assert.equal(L.cutRequestState("合成等待2200", [q2, q1], {}, nowMs, { watchRunning: true }).start, 79520);
  const s1 = { ...queued, file: "合成等待2200__1.json", start: 79500 };
  const s2 = { ...queued, file: "合成等待2200__1_001.json", start: 79530 };
  assert.equal(L.cutRequestState("合成等待2200", [s1, s2], {}, nowMs, { watchRunning: true }).start, 79530);

  // Cancelled result hides red error banner
  const cancelled = { 合成取消2200: { result: { ok: false, cancelled: true, error: "使用者已取消排隊" } } };
  assert.deepEqual(L.cutRequestState("合成取消2200", [], cancelled, nowMs), { kind: "none", text: "" });

  // cutRecutActionState
  const editBase = L.cutEditFor({ start: 79500, end: 79500 + 1800 * L.CUT_FRAME });
  const editSame = { ...editBase, rough: true };
  const editDiff = L.cutEditMoveTo(editBase, 79510);
  const rec = { status: "等待中" };
  const renderingReq = { kind: "waiting", waitingRecording: false, text: "出片中…" };
  const actRendering = L.cutRecutActionState({ edit: editDiff, rec, req: renderingReq });
  assert.equal(actRendering.disabled, true);
  assert.equal(actRendering.showCancel, false);

  const actSameQueued = L.cutRecutActionState({ edit: editSame, rec, req: stWaitOn });
  assert.equal(actSameQueued.disabled, true);
  assert.equal(actSameQueued.showCancel, true);
  assert.equal(actSameQueued.sameAsQueued, true);
  assert.match(actSameQueued.text, /更新排隊剪點/);

  const actDiffQueued = L.cutRecutActionState({ edit: editDiff, rec, req: stWaitOn });
  assert.equal(actDiffQueued.disabled, false);
  assert.equal(actDiffQueued.primary, true);
  assert.equal(actDiffQueued.showCancel, true);
  assert.match(actDiffQueued.text, /更新排隊剪點/);

  const actStaleWait = L.cutRecutActionState({ edit: editDiff, rec, req: stWaitOff });
  assert.equal(actStaleWait.disabled, false);
  assert.equal(actStaleWait.showCancel, true);

  const actMismatch = L.cutRecutActionState({ edit: editDiff, rec, req: stWaitOn, shownFrame: { want: 10, got: 11 } });
  assert.equal(actMismatch.disabled, true);
});

test("Phase 1 (P0-C / P2): cutWatchView outdated handoff and cutResolveGotoClock cross-midnight alignment", () => {
  const outdated = L.cutWatchView({
    running: true,
    outdated: true,
    expected_version: "0.5.24",
    status: { version: "0.5.23" },
  });
  assert.equal(outdated.kind, "outdated");
  assert.equal(outdated.action, "restart");
  assert.match(outdated.button, /重啟/);
  assert.match(outdated.text, /0\.5\.23/);
  assert.match(outdated.text, /0\.5\.24/);

  const handoff = L.cutWatchView({
    running: true,
    outdated: true,
    stopping: true,
    status: { version: "0.5.23" },
  });
  assert.equal(handoff.kind, "stopping");
  assert.equal(handoff.action, "");
  assert.match(handoff.text, /平滑重啟/);

  const fresh = L.cutWatchView({
    running: true,
    outdated: false,
    expected_version: "0.5.24",
    status: { version: "0.5.24", round: "10:00:00" },
  });
  assert.equal(fresh.kind, "on");
  assert.equal(fresh.action, "stop");

  // cutResolveGotoClock
  assert.equal(L.cutResolveGotoClock("00:05:10", { show: "2400" }, null), 86710);
  assert.equal(L.cutResolveGotoClock("00:05:10", { show: "" }, { origin: 86500 }), 86710);
  assert.equal(L.cutResolveGotoClock("24:05:10", { show: "2400" }, null), 86710);
  assert.equal(L.cutResolveGotoClock("23:58:00", { show: "2400" }, null), 86280);
  assert.equal(L.cutResolveGotoClock("05:50:00", { show: "0900" }, { origin: 32400 }), 21000);
  assert.equal(L.cutResolveGotoClock("abc", { show: "2400" }, null), null);
});

test("Phase 3 (P1-A / P1-B): renderCutDetail patches editor DOM without rebuilding video/tl/goto, undo resets untouchedRough, product switch preserves offset", () => {
  if (typeof process === "undefined" || !process.versions?.node) return;
  const fs = require("node:fs");
  const path = require("node:path");
  const vm = require("node:vm");

  const makeEl = (tag = "div", id = "") => {
    const classes = new Set();
    const listeners = new Map();
    const node = {
      tagName: String(tag).toUpperCase(),
      id,
      innerHTML: "",
      textContent: "",
      title: "",
      value: "",
      disabled: false,
      checked: false,
      src: "",
      currentTime: 0,
      duration: 60,
      paused: true,
      readyState: 4,
      playbackRate: 1,
      muted: false,
      clientWidth: 600,
      offsetHeight: 24,
      offsetTop: 32,
      scrollTop: 0,
      style: {},
      dataset: {},
      className: "",
      classList: {
        add: (...ks) => ks.forEach((k) => classes.add(k)),
        remove: (...ks) => ks.forEach((k) => classes.delete(k)),
        toggle: (k, force) => {
          const on = force === undefined ? !classes.has(k) : Boolean(force);
          if (on) classes.add(k);
          else classes.delete(k);
          return on;
        },
        contains: (k) => classes.has(k),
      },
      addEventListener: (ev, fn) => {
        if (!listeners.has(ev)) listeners.set(ev, []);
        listeners.get(ev).push(fn);
      },
      removeEventListener: () => {},
      dispatch: (ev, payload = {}) => {
        for (const fn of listeners.get(ev) || []) fn({ target: node, preventDefault: () => {}, ...payload });
      },
      querySelector: () => null,
      querySelectorAll: () => [],
      getBoundingClientRect: () => ({ left: 0, top: 0, width: 600, height: 132 }),
      setPointerCapture: () => {},
      focus: () => {},
      pause: () => { node.paused = true; },
      play: () => Promise.resolve(),
      closest: () => null,
    };
    return node;
  };

  const els = new Map();
  const registerKnownIds = () => {
    const ids = [
      "cutDate", "cutMsg", "cutUpdated", "cutWatch", "cutWatchText", "cutWatchBtn",
      "cutStatsLine", "cutList", "cutShowSkipped", "cutDetail", "modeCutBtn",
      "cutHeadTag", "cutHeadTitle", "cutHeadSlug", "cutVideo", "cutMonitorSrc",
      "cutShowProductBtn", "cutShowPreviewBtn", "cutRevBtn", "cutPlayBtn", "cutFwdBtn",
      "cutSpeedBadge", "cutTc", "cutIo", "cutFrameNote", "cutTl", "cutTlRuler",
      "cutTlTrack", "cutTlStrip", "cutTlWave", "cutTlDimL", "cutTlDimR", "cutTlClip",
      "cutTlLabel", "cutTlShots", "cutTlHead", "cutClampNotice", "cutRightBtn",
      "cutDeliverBtn", "cutRecutBtn", "cutCancelReqBtn", "cutUndoBtn", "cutWidenBtn",
      "cutGotoTime", "cutGotoBtn", "cutRevealBtn", "cutActionNote", "cutStepper",
      "cutRequestNote", "cutInfo", "cutNotes", "cutDeliverKv", "cutDeliverVal",
    ];
    for (const id of ids) {
      const tag = id === "cutVideo" ? "video" : id === "cutGotoTime" || id === "cutDate" ? "input" : "div";
      els.set(id, makeEl(tag, id));
    }
    els.get("cutDate").value = "2026-12-31";
  };
  registerKnownIds();

  // When box.innerHTML is overwritten, simulate DOM replacement of child instances inside cutDetail
  const rebuildableIds = [
    "cutHeadTag", "cutHeadTitle", "cutHeadSlug", "cutVideo", "cutMonitorSrc",
    "cutShowProductBtn", "cutShowPreviewBtn", "cutRevBtn", "cutPlayBtn", "cutFwdBtn",
    "cutSpeedBadge", "cutTc", "cutIo", "cutFrameNote", "cutTl", "cutTlRuler",
    "cutTlTrack", "cutTlStrip", "cutTlWave", "cutTlDimL", "cutTlDimR", "cutTlClip",
    "cutTlLabel", "cutTlShots", "cutTlHead", "cutClampNotice", "cutRightBtn",
    "cutDeliverBtn", "cutRecutBtn", "cutCancelReqBtn", "cutUndoBtn", "cutWidenBtn",
    "cutGotoTime", "cutGotoBtn", "cutRevealBtn", "cutActionNote", "cutStepper",
    "cutRequestNote", "cutInfo", "cutNotes", "cutDeliverKv", "cutDeliverVal",
  ];
  let detailInner = "";
  const detailBox = els.get("cutDetail");
  Object.defineProperty(detailBox, "innerHTML", {
    get: () => detailInner,
    set: (html) => {
      detailInner = String(html);
      for (const id of rebuildableIds) {
        const tag = id === "cutVideo" ? "video" : id === "cutGotoTime" ? "input" : "div";
        els.set(id, makeEl(tag, id));
      }
    },
  });
  detailBox.querySelector = (sel) => (sel === ".cut-editor" && detailInner.includes("cut-editor") ? {} : null);

  const App = {
    state: {
      viewMode: "cut",
      inewsCfg: { broadcast_day_start: "02:00" },
      cutEnabled: true,
      cutWatch: { running: true, outdated: false, status: { version: "0.5.23" } },
      cutWatchStartingUntil: 0,
      cutWatchBgTimer: null,
      cutDay: { state: {}, reviews: {}, root: "E:\\cut", pending: [], results: {}, delivered: {}, delivering: null, deliverEnabled: false },
      cutSelected: "合成等待2200",
      cutEdit: null,
      cutEditKey: "",
      cutSubmitted: null,
      cutPlayer: "preview",
      cutPv: null,
      cutThumbs: null,
      cutMediaSeq: 0,
      cutShownFrame: null,
      cutDrag: null,
      cutStopAtOut: false,
      cutWidenMediaTimer: null,
      cutShuttle: { rate: 0, mode: "idle" },
      cutShuttleBuffering: false,
    },
    tauri: {
      invoke: () => Promise.resolve({ items: [] }),
      convertFileSrc: (p) => `cutvideo://${p}`,
      listen: () => Promise.resolve(() => {}),
    },
    el: (id) => els.get(id) || null,
    setBanner: () => {},
    escapeHtml: L.escapeHtml,
    logDecision: () => {},
    cutRefreshNote: () => "",
    syncInewsRefreshLoop: () => Promise.resolve(),
    flashTaskbar: () => {},
    reviewBeep: () => {},
    modalShown: () => false,
  };

  const sandbox = {
    window: { App, AppLogic: L },
    document: {
      documentElement: { dataset: {} },
      activeElement: null,
      hidden: false,
      addEventListener: () => {},
      getElementById: (id) => els.get(id) || null,
    },
    performance: { now: () => 0 },
    requestAnimationFrame: () => 0,
    cancelAnimationFrame: () => {},
    setTimeout: () => 0,
    clearTimeout: () => {},
    Date,
    Math,
    JSON,
    Map,
    Set,
    Array,
    Object,
    String,
    Number,
    Boolean,
    RegExp,
    Promise,
    Error,
    encodeURIComponent,
    console,
  };
  sandbox.window.window = sandbox.window;
  sandbox.window.document = sandbox.document;
  vm.createContext(sandbox);
  for (const rel of ["app/cut-timeline.js", "app/cut-page.js"]) {
    const code = fs.readFileSync(path.join(__dirname, "..", "src", rel), "utf8");
    vm.runInContext(code, sandbox, { filename: rel });
  }

  assert.equal(typeof App.renderCutDetail, "function", "cut-page.js must export renderCutDetail");

  const waitRec1 = {
    slug: "合成等待2200",
    status: "等待中",
    show: "2200",
    written: "22:00:00",
    aired: "",
    guess: null,
    tape_seconds: 0,
    tape_file: "",
    start: null,
    end: null,
    title: "原標題",
    reason: "2B 掃描還沒有這支帶子",
    notes: ["note1"],
    output: "",
  };
  App.state.cutDay.state = { 合成等待2200: waitRec1 };
  App.renderCutDetail();

  const videoRef = els.get("cutVideo");
  const tlRef = els.get("cutTl");
  const gotoRef = els.get("cutGotoTime");
  assert.equal(els.get("cutUndoBtn").disabled, true, "untouchedRough 未拉動時還原鈕應禁用");

  // User starts dragging, plays 2x shuttle, and types in #cutGotoTime
  App.state.cutDrag = { kind: "in" };
  App.state.cutShuttle = { rate: 2, mode: "shuttle" };
  gotoRef.value = "00:05:10";

  // Background poll updates reason, notes, tape_file, title
  const waitRec2 = {
    ...waitRec1,
    title: "新標題",
    reason: "ch04 錄影還沒錄完這段",
    tape_file: "t1.mxf",
    notes: ["note1", "note2"],
  };
  App.state.cutDay.state = { 合成等待2200: waitRec2 };
  App.renderCutDetail();

  assert.equal(els.get("cutVideo"), videoRef, "背景輪詢不可重建 #cutVideo");
  assert.equal(els.get("cutTl"), tlRef, "背景輪詢不可重建 #cutTl");
  assert.equal(els.get("cutGotoTime"), gotoRef, "背景輪詢不可重建 #cutGotoTime");
  assert.deepEqual(App.state.cutDrag, { kind: "in" }, "不可中斷拖曳");
  assert.equal(App.state.cutShuttle.rate, 2, "不可中斷走帶播放");
  assert.equal(gotoRef.value, "00:05:10", "不可清空輸入框");
  assert.match(els.get("cutInfo").innerHTML, /t1\.mxf/);
  assert.match(els.get("cutNotes").innerHTML, /note2/);

  // Drag edge then click Undo on still-WAITING record -> restores untouchedRough & disables Undo
  App.state.cutDrag = null;
  App.state.cutEdit = L.cutSetEdge(App.state.cutEdit, "in", App.state.cutEdit.inF + 15);
  assert.equal(L.cutCanUndo(App.state.cutEdit), true);
  els.get("cutUndoBtn").dispatch("click");
  assert.equal(App.state.cutEdit.untouchedRough, true);
  assert.equal(els.get("cutUndoBtn").disabled, true);

  // Move to unsubmitted rough origin 79500; auto-cut finishes at start=79512, end=79560
  App.state.cutEdit = L.cutEditMoveTo(App.state.cutEdit, 79500);
  const doneRec = {
    ...waitRec2,
    status: "已剪輯",
    start: 79512,
    end: 79560,
    output: "E:\\cut\\a.mp4",
    finished: "2026-12-31 22:15:00",
    check: "對上",
  };
  App.state.cutDay.state = { 合成等待2200: doneRec };
  App.renderCutDetail();
  assert.equal(App.state.cutEdit.origin, 79500, "未送出剪點不可被背景自動出片覆蓋");
  assert.equal(els.get("cutShowProductBtn").disabled, false);

  // Click 「成品」 button -> playhead jumps to rec.start offset relative to edit.origin
  els.get("cutShowProductBtn").dispatch("click");
  assert.equal(App.state.cutPlayer, "product");
  assert.equal(App.state.cutEdit.head, Math.round((79512 - 79500) / L.CUT_FRAME));

  // timeupdate while playing product clip keeps using rec.start offset
  App.state.cutShuttle = { rate: 0, mode: "idle" };
  videoRef.currentTime = L.CUT_FRAME * 10;
  videoRef.dispatch("timeupdate");
  assert.equal(App.state.cutEdit.head, Math.round((79512 - 79500) / L.CUT_FRAME) + 10);

  // P0 regression: 成品 -> ch04 -> 成品 must restore product URL (delete video.dataset.productSrc in cutUsePreview)
  const expectedProductUrl = `cutvideo://${doneRec.output}?v=${encodeURIComponent(doneRec.finished)}`;
  assert.equal(videoRef.src, expectedProductUrl);
  App.state.cutPv = {
    token: App.state.cutMediaSeq,
    url: "cutvideo://pv.mp4",
    map: { offset: 0, frames: 300, firstPts: 0 },
    ready: true,
  };
  els.get("cutShowPreviewBtn").dispatch("click");
  assert.equal(App.state.cutPlayer, "preview");
  assert.equal(videoRef.src, "cutvideo://pv.mp4");
  assert.equal(videoRef.dataset.productSrc, undefined, "cutUsePreview 應清除 dataset.productSrc");
  els.get("cutShowProductBtn").dispatch("click");
  assert.equal(App.state.cutPlayer, "product");
  assert.equal(videoRef.src, expectedProductUrl, "切回成品時 video.src 必須還原為成品 URL");

  // Polish 1: active shuttle preserves untouchedRough edit during background poll updating guess/tape_seconds
  const waitBase = {
    ...waitRec1,
    slug: "合成走帶保護2200",
    guess: null,
    tape_seconds: 0,
  };
  App.state.cutSelected = "合成走帶保護2200";
  App.state.cutDay.state = { 合成走帶保護2200: waitBase };
  App.renderCutDetail();
  const originBeforeShuttle = App.state.cutEdit.origin;
  assert.equal(App.state.cutEdit.untouchedRough, true);
  App.state.cutShuttle = { rate: 2, mode: "shuttle" };
  App.state.cutDay.state = { 合成走帶保護2200: { ...waitBase, guess: 79510, tape_seconds: 48 } };
  App.renderCutDetail();
  assert.equal(App.state.cutEdit.origin, originBeforeShuttle, "走帶播放中背景補入 guess 不可重置時間軸");
  assert.equal(App.state.cutShuttle.rate, 2, "走帶播放中不可中斷 shuttle");

  // Polish 2: widen then undo reloads media because view.a/view.b changed
  App.state.cutShuttle = { rate: 0, mode: "idle" };
  App.state.cutDrag = null;
  els.get("cutWidenBtn").dispatch("click");
  const widenedView = { ...App.state.cutEdit.view };
  const seqBeforeUndo = App.state.cutMediaSeq;
  App.state.cutEdit = L.cutSetEdge(App.state.cutEdit, "in", App.state.cutEdit.inF + 10);
  els.get("cutUndoBtn").dispatch("click");
  assert.notDeepEqual(App.state.cutEdit.view, widenedView, "還原後應恢復原始 view 範圍");
  assert.ok(App.state.cutMediaSeq > seqBeforeUndo, "擴大範圍後還原必須重載媒體對齊縮圖");

  // Polish 3: canPatch transitions cleanly to full rebuild when syncCutEditForRecord yields !S.cutEdit
  App.state.cutSelected = "合成轉無編2200";
  App.state.cutDay.state = { 合成轉無編2200: { ...waitRec1, slug: "合成轉無編2200" } };
  App.renderCutDetail();
  assert.ok(App.state.cutEdit, "初始等待中應有 S.cutEdit");
  App.state.cutDay.state = {
    合成轉無編2200: {
      ...waitRec1,
      slug: "合成轉無編2200",
      status: "不處理",
      written: "",
      aired: "",
      guess: null,
      start: null,
      end: null,
    },
  };
  App.renderCutDetail();
  assert.equal(App.state.cutEdit, null, "無時間錨點後 S.cutEdit 應為 null");
  assert.equal(detailBox.querySelector(".cut-editor"), null, "應退回完整重建且不含 .cut-editor");
  assert.match(detailInner, /cut-novideo/, "退回完整重建應顯示無影片區塊");
});






