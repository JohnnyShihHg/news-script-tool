/** P1-4 前端整合測試：換房失敗時禁止比對／自動寫入／手動寫入／時間校正並自動重試，以及存檔失敗還原狀態。 */
const test = require("node:test");
const assert = require("node:assert/strict");
const fs = require("node:fs");
const path = require("node:path");
const vm = require("node:vm");

const SRC = path.join(__dirname, "..", "src");
const FILES = [
  "logic/script.js",
  "logic/evening.js",
  "logic/inews.js",
  "logic/cut.js",
  "logic/collab.js",
  "logic.js",
  "app/shared.js",
  "app/script-list.js",
  "app/collab.js",
  "app/inews-auto.js",
  "app/modals.js",
];
const DEFAULT_ROOM = "helper4-blank-room-20260724";
const LAZY = new Set(["unknownReview", "rundownSearch", "settingsBackdrop", "cooldown", "collabToolStatus"]);

function makeFakeDocument() {
  const byId = new Map();
  class El {
    constructor(id = "") {
      Object.assign(this, {
        id,
        style: { setProperty() {} },
        dataset: {},
        on: {},
        kids: new Map(),
        textContent: "",
        value: "",
        checked: false,
        disabled: false,
        open: false,
        html: "",
      });
      const cls = new Set();
      this.classList = {
        add: (c) => cls.add(c),
        remove: (c) => cls.delete(c),
        contains: (c) => cls.has(c),
        toggle: (c, v = !cls.has(c)) => (v ? cls.add(c) : cls.delete(c)),
      };
    }
    get innerHTML() {
      return this.html;
    }
    set innerHTML(v) {
      this.html = v;
      this.kids.clear();
    }
    querySelector(sel) {
      if (!sel.startsWith("#") || !this.html.includes(`id="${sel.slice(1)}"`)) return null;
      if (!this.kids.has(sel)) this.kids.set(sel, new El(sel.slice(1)));
      return this.kids.get(sel);
    }
    querySelectorAll() {
      return [];
    }
    addEventListener(type, fn) {
      (this.on[type] ??= []).push(fn);
    }
    appendChild(c) {
      if (c.id) byId.set(c.id, c);
    }
    insertAdjacentHTML(_where, html) {
      for (const m of html.matchAll(/id="([\w-]+)"/g)) byId.set(m[1], new El(m[1]));
    }
    remove() {
      byId.delete(this.id);
    }
    contains() {
      return false;
    }
    setAttribute() {}
    scrollIntoView() {}
    focus() {}
    blur() {}
    click() {
      for (const fn of this.on.click ?? []) fn({ target: this });
    }
  }
  return {
    getElementById(id) {
      if (!byId.has(id) && !LAZY.has(id)) byId.set(id, new El(id));
      return byId.get(id) ?? null;
    },
    createElement: () => new El(),
    querySelector: () => null,
    querySelectorAll: () => [],
    addEventListener() {},
    documentElement: new El(),
    body: new El(),
    activeElement: null,
  };
}

function makeRound(stories, timeRows = []) {
  const fields = (s) => ({
    file_name: `${s.slug}.txt`,
    slug: s.slug,
    style: "SOT",
    time: s.time ?? "09:10:00",
    group: "",
    title: `${s.slug}標題`,
    slug_marker: "",
    tel_marker: "",
    body: "合成內文。",
    raw_title: "",
    raw_body: "",
    warnings: [],
  });
  return {
    entries: stories.map((s) => ({ kind: "Passed", ...fields(s) })),
    inews: {
      day: "1224",
      show: "0900",
      previous_show: "0800",
      resumed_show: null,
      closed_show: null,
      switched_from: null,
      program_divider: null,
      recheck: null,
      off_air: false,
      now: "",
      range_start: "",
      range_end: "",
      pending: 0,
      retrieved: 0,
      list_count: stories.length,
      events: [],
      warnings: [],
      time_rows: timeRows,
      stories: stories.map((s) => ({
        file_name: `${s.slug}.txt`,
        key: s.key ?? `K:${s.slug}`,
        version: "1",
        show: "0900",
        hold: null,
        recheck: false,
      })),
    },
  };
}

class Harness {
  constructor(room = "roomA") {
    this.config = {
      ui: { theme: "light", open_collab_on_start: false, auto_refresh_on_start: false },
      gemini: { model: "gemini-2.5-flash", max_per_run: 5 },
      output: { keyword_count: 4, keyword_separator: " ", entry_blank_lines: 1, keyword_csv_line: true },
      annotations: { no_upload_label: "(勿上網)", no_upload_terms: [], copyright_terms: [], copyright_label: "", allowed_upload_terms: [], allowed_upload_label: "", exclusive_terms: [], exclusive_prefix: "", latest_styles: [], latest_prefix: "", slug_title_prefixes: [] },
      punctuation: { map: {}, quotes_to_corner: true, title_dot_to_enumeration: true, dot_to_enumeration: true, protect_urls: true },
      clean: { strip_marker_symbols: true, drop_non_cjk_lines: true, strip_trailing_symbols: true },
      filter: { allowed_styles: [], blocked_styles: [], excluded_slug_suffixes: [], flag_styles: [], title_tag_pattern: "", title_tag_fallback_pattern: "", slug_style_terms: [], video_id_styles: [], force_pass_slug_prefixes: [], blank_style_timecode_pass: true, blank_style_body_pass_terms: [], no_body_pass_terms: [], blocked_note_terms: [] },
      markers: { refresh_keywords: ["抓新"] },
      import: { default_folder: "" },
      evening: { anchors: [], no_online_markers: [], blocked_styles: [], excluded_terms: [], window_start: "18:30", window_end: "19:30", inews_show: "1900" },
      cut: { enabled: false, root: "", recording_root: "", tape_dir: "", rundown_url: "", bar_png: "", deliver_root: "", program_dir: "", python: "", ffmpeg: "", preview_dir: "" },
      inews: {
        server: "127.0.0.1",
        port: 21,
        root: "",
        queue: "ONAIR",
        poll_seconds: 60,
        auto_write: true,
        observe_only: false,
        correct_time: true,
        write_start: "",
        broadcast_day_start: "02:00",
        divider_format: "==== {hh} ====",
        divider_position: "before",
        sweep_delay_minutes: 5,
        unknown_review: true,
        unknown_review_sound: false,
        unknown_review_sound_kind: "double",
        unknown_review_volume: 50,
        collab_url: "",
        collab_room: room,
        slot_spans: {},
        programs: {},
        program_divider_format: "==== {hh} {name} ====",
        off_air_on_empty: true,
        lead_minutes: 5,
        hold_after_open_live: true,
        open_live_max_minutes: 15,
        cutoff_by_marker: false,
        cutoff_preview_keyword: "",
        cutoff_page_prefix: "",
        prelist_queue: "",
        auto_date_header: true,
        cross_day_title_match: true,
        include_floated: false,
        fill_computed_time: true,
        write_stable_rounds: 1,
        anomaly_threshold_seconds: 120,
        anomaly_quiet_rounds: 2,
        anomaly_max_cooldown_minutes: 3,
        recheck_interval_minutes: 30,
        bulk_change_lines: 20,
        bulk_change_wait_seconds: 60,
        correct_time_stable_rounds: 2,
        correct_time_max_delta_minutes: 10,
      },
    };
    this.windowRoom = room || DEFAULT_ROOM;
    this.windowBusy = null;
    this.saveConfigError = null;
    this.confirms = [];
    this.confirmAnswer = () => true;
    this.saves = 0;
    this.openAttempts = 0;
    this.compares = 0;
    this.appends = [];
    this.timeFixes = 0;
    this.logs = [];
    this.now = new Date(2026, 11, 24, 9, 0).getTime();
    this.roundData = makeRound([], []);
    this.doc = [];
  }

  invoke(cmd, a) {
    switch (cmd) {
      case "import_inews":
        return structuredClone(this.roundData);
      case "get_config":
        return structuredClone(this.config);
      case "save_config":
        this.saves += 1;
        if (this.saveConfigError) throw this.saveConfigError;
        this.config = structuredClone(a.config);
        return null;
      case "import_config_template":
        return structuredClone(this.template);
      case "open_collab_window":
        this.openAttempts += 1;
        if (this.windowBusy) throw this.windowBusy;
        this.windowRoom = this.config.inews.collab_room || DEFAULT_ROOM;
        return false;
      case "get_autostart":
        return false;
      case "cut_runtime_status":
        return null;
      case "get_inews_credential_status":
        return { has_credentials: true };
      case "get_api_key_status":
        return { has_key: true };
      case "collab_idle_seconds":
        return { idle: 999, room: this.windowRoom };
      case "load_write_session":
        return null;
      case "save_write_session":
        return null;
      case "append_decision_log":
        this.logs.push(a.line);
        return null;
      case "record_aired_events":
        return null;
      case "generate_keywords_batch":
        return a.items.map((i) => ({ id: i.id, keywords: ["#合成"] }));
      case "correct_collab_times":
        this.timeFixes += 1;
        return { corrected: [], failed: [], waiting: 0, held_seconds: 0 };
      case "compare_with_collab_doc":
        this.compares += 1;
        return {
          results: a.entries.map((e) => {
            const line = this.doc.find((l) => l.startsWith(e.slug));
            return {
              slug: e.slug,
              status: line ? "in_doc" : "to_cut",
              matched_line: line ?? null,
              cross_day: false,
              prelisted: false,
              same_show_in_doc: !!line,
            };
          }),
          day: { today: "1224", today_found: true, header_to_add: null, warning: null, hold_auto_write: false, prelist_wanted: false, bulk_hold_seconds: 0 },
        };
      case "append_to_collab_doc_checked":
        this.appends.push({ room: this.windowRoom, parts: structuredClone(a.parts), manual: !!a.manual });
        for (const p of a.parts) this.doc.push(p.text);
        return { message: "ok", timed_out: false, dropped: [], dropped_slugs: [] };
      default:
        throw new Error(`unexpected command: ${cmd}`);
    }
  }

  async open() {
    const h = this;
    const document = makeFakeDocument();
    const timers = new Map();
    let id = 0;
    const setTimer = (fn) => {
      timers.set(++id, fn);
      return id;
    };
    const clear = (t) => timers.delete(t);
    class FakeDate extends Date {
      constructor(...a) {
        super(...(a.length ? a : [h.now]));
      }
      static now() {
        return h.now;
      }
    }
    const w = {
      document,
      console: { log() {}, warn() {}, error: (...a) => h.logs.push(`console.error ${a.join(" ")}`) },
      Date: FakeDate,
      structuredClone,
      setTimeout: setTimer,
      setInterval: setTimer,
      clearTimeout: clear,
      clearInterval: clear,
      matchMedia: () => ({ matches: true }),
      getComputedStyle: (e) => e.style,
      confirm: (msg) => {
        h.confirms.push(msg);
        return h.confirmAnswer(msg);
      },
      alert() {},
      __TAURI__: { core: { invoke: async (c, a) => h.invoke(c, a) }, event: { listen() {} } },
    };
    w.window = w.self = w;
    vm.createContext(w);
    for (const f of FILES) {
      vm.runInContext(fs.readFileSync(path.join(SRC, f), "utf8"), w, { filename: f });
    }
    this.app = w.App;
    this.document = document;
    this.timers = timers;
    w.App.showCurrentVersion = () => {};
    w.App.initScriptList();
    w.App.initCollab();
    w.App.applyAppConfig(structuredClone(this.config));
    await w.App.refreshApiKeyStatus();
    document.getElementById("inewsAutoToggle").checked = true;
    await w.App.toggleInewsAuto();
    return this;
  }

  async run(n = 1) {
    for (let k = 0; k < n; k++) {
      const fn = this.timers.get(this.app.state.inewsTimer);
      assert.ok(fn, `自動刷新不該停掉：${this.logs.join("\n")}`);
      this.timers.delete(this.app.state.inewsTimer);
      this.now += 60_000;
      await fn();
      await new Promise(setImmediate);
    }
  }

  async importTemplate(room, inewsPatch = {}) {
    this.template = structuredClone(this.config);
    if (room !== undefined) this.template.inews.collab_room = room;
    Object.assign(this.template.inews, inewsPatch);
    await this.app.openSettings();
    this.document.getElementById("importConfigTemplateBtn").click();
    for (let i = 0; i < 6; i++) await new Promise(setImmediate);
  }
}

test("P1-4 換房失敗時禁止比對／自動寫入／手動寫入／時間校正、自動刷新不停且同原因不洗版；重試成功後恢復寫進新房", async () => {
  const h = await new Harness("roomA").open();
  await h.run(1);

  // 模擬換房時協作視窗正忙（等鎖逾時）
  h.windowBusy = "另一個協作操作還在進行中（等了 30 秒）。";
  await h.importTemplate("roomB");

  // 歸零計數，放入新播出的稿與時間校正列
  const openBefore = h.openAttempts;
  h.compares = 0;
  h.appends = [];
  h.timeFixes = 0;
  h.roundData = makeRound(
    [{ slug: "合成新稿0900", key: "K:new1" }],
    [{ show: "0900", slug: "合成新稿0900", time: "09:10:00", nominal: 32400, start: 30600, end: 35700 }],
  );

  // 跑 4 輪自動刷新：每輪應重試一次換房，但不可比對、不可自動寫入、不可校正時間、不可停自動刷新
  await h.run(4);
  assert.equal(h.config.inews.collab_room, "roomB", "設定不可改回舊房");
  assert.equal(h.windowRoom, "roomA", "前提：視窗仍在舊房");
  assert.equal(h.appends.length, 0, "換房失敗期間自動寫入次數必須為 0");
  assert.equal(h.compares, 0, "換房失敗期間比對次數必須為 0");
  assert.equal(h.timeFixes, 0, "換房失敗期間時間校正次數必須為 0");
  assert.ok(h.openAttempts >= openBefore + 4, `自動刷新每輪應重試換房（實際重試 ${h.openAttempts - openBefore} 次）`);
  assert.ok(h.app.state.inewsTimer, "自動刷新不可因換房失敗而停止");

  // 畫面應有不會被比對結果蓋掉的專屬提示
  const alertEl = h.document.getElementById("collabRoomSwitchAlert");
  assert.ok(alertEl && !alertEl.classList.contains("hidden"), "畫面應顯示換房失敗警告");
  assert.match(alertEl.textContent, /roomB/);

  // 同一個失敗原因不可每輪重複寫進決策紀錄
  const blockedLogs = h.logs.filter((l) => l.includes("尚未切換到新房間") && l.includes("roomB"));
  assert.equal(blockedLogs.length, 1, `同一原因應只記 1 次決策紀錄，實際 ${blockedLogs.length} 次：${blockedLogs.join("\n")}`);

  // 手動按「寫入協作工具」與「比對」也要擋下，不能寫進舊房
  h.document.getElementById("writeBackBtn").click();
  for (let i = 0; i < 4; i++) await new Promise(setImmediate);
  h.document.getElementById("compareBtn").click();
  for (let i = 0; i < 4; i++) await new Promise(setImmediate);
  assert.equal(h.appends.length, 0, "換房失敗期間手動寫入也必須被擋下");
  assert.equal(h.compares, 0, "換房失敗期間手動比對也必須被擋下");

  // 協作視窗恢復空閒：重試換房成功當輪先結束（避免頁面還沒換完就讀寫舊房），下一輪才比對寫入、再下一輪校正時間
  h.windowBusy = null;
  await h.run(1);
  assert.equal(h.windowRoom, "roomB", "重試後協作視窗應已切到 roomB");
  assert.equal(h.compares, 0, "重試換房成功當輪不可立即比對");
  assert.equal(h.appends.length, 0, "重試換房成功當輪不可立即寫入");
  assert.ok(alertEl.classList.contains("hidden"), "切房成功後警告應自動清除");
  await h.run(2);
  assert.ok(h.compares >= 1, "切房成功後下一輪應恢復比對");
  assert.equal(h.appends.length, 1, "切房成功後應恢復寫入新稿");
  assert.equal(h.appends[0].room, "roomB", "稿件必須寫進新房間 roomB，不是舊房 roomA");
  assert.ok(h.timeFixes >= 1, "切房成功後應恢復時間校正");
});

test("P1-4 applyCollabRoomChange 存檔失敗或 persistCollabRoom 回 false 時應還原 collabRoomSwitch，不影響後續正常搬家", async () => {
  const h = await new Harness("roomA").open();
  await h.run(1);

  // 情境 A：save_config 失敗拋錯
  h.saveConfigError = "磁碟已滿";
  h.document.getElementById("collabRoomInput").value = "roomB";
  h.document.getElementById("collabRoomApplyBtn").click();
  for (let i = 0; i < 5; i++) await new Promise(setImmediate);
  assert.equal(h.app.state.collabRoomSwitch, null, "save_config 失敗後 collabRoomSwitch 必須還原");
  assert.equal(h.config.inews.collab_room, "roomA");

  // 還原後，協作視窗自行搬家到 roomC 必須正常同步
  h.saveConfigError = null;
  h.windowRoom = "roomC";
  await h.run(1);
  assert.equal(h.config.inews.collab_room, "roomC", "還原後正常搬家應照常同步");

  // 情境 B：persistCollabRoom 因 collabRoomSaving 忙線而回 false
  h.app.state.collabRoomSaving = true;
  h.document.getElementById("collabRoomInput").value = "roomD";
  h.document.getElementById("collabRoomApplyBtn").click();
  for (let i = 0; i < 5; i++) await new Promise(setImmediate);
  assert.equal(h.app.state.collabRoomSwitch, null, "persistCollabRoom 回 false 時 collabRoomSwitch 必須還原");

  h.app.state.collabRoomSaving = false;
  h.windowRoom = "roomE";
  await h.run(1);
  assert.equal(h.config.inews.collab_room, "roomE", "還原後後續搬家應照常同步");
});

test("P1-4 收尾：retryPendingCollabRoomSwitch 成功那一輪直接結束不比對不寫入，下一輪才比對寫入", async () => {
  const h = await new Harness("roomA").open();
  await h.run(1);

  h.windowBusy = "另一個協作操作還在進行中（等了 30 秒）。";
  await h.importTemplate("roomB");

  h.compares = 0;
  h.appends = [];
  h.timeFixes = 0;
  h.roundData = makeRound(
    [{ slug: "合成換房後0900", key: "K:after-switch" }],
    [{ show: "0900", slug: "合成換房後0900", time: "09:10:00", nominal: 32400, start: 30600, end: 35700 }],
  );

  // 先確認失敗輪不會讀寫
  await h.run(1);
  assert.equal(h.windowRoom, "roomA");
  assert.equal(h.compares, 0);
  assert.equal(h.appends.length, 0);

  // 解除忙線：重試換房成功的那一輪應立即結束，不可在同輪就比對／寫入／校正
  h.windowBusy = null;
  await h.run(1);
  assert.equal(h.windowRoom, "roomB", "重試換房應已完成呼叫");
  assert.equal(h.compares, 0, "重試換房成功當輪不可立即比對（頁面可能還沒換完）");
  assert.equal(h.appends.length, 0, "重試換房成功當輪不可立即寫入");
  assert.equal(h.timeFixes, 0, "重試換房成功當輪不可立即校正時間");

  // 下一輪才開始在新房間比對與寫入
  await h.run(1);
  assert.equal(h.compares, 1, "下一輪應開始比對新房間");
  assert.equal(h.appends.length, 1, "下一輪應寫入新房間");
  assert.equal(h.appends[0].room, "roomB");
});

test("P1-20 匯入範本變更端點時先確認：取消不改設定與視窗，確認後存檔並觸發 syncCollabWindowIfChanged", async () => {
  const h = await new Harness("roomA").open();
  await h.run(1);

  const beforeConfig = structuredClone(h.config);
  const openBefore = h.openAttempts;
  h.confirmAnswer = () => false;
  await h.importTemplate("roomB", { server: "new-inews.example", port: 2121, collab_url: "https://new.example.com/helper4" });

  assert.equal(h.confirms.length, 1, "變更端點必須先顯示確認視窗");
  assert.ok(h.confirms[0].includes("127.0.0.1") && h.confirms[0].includes("new-inews.example"), `確認訊息應含主機舊值→新值：${h.confirms[0]}`);
  assert.ok(h.confirms[0].includes("21") && h.confirms[0].includes("2121"), `確認訊息應含連接埠舊值→新值：${h.confirms[0]}`);
  assert.ok(h.confirms[0].includes("https://new.example.com/helper4"), `確認訊息應含協作網址新值：${h.confirms[0]}`);
  assert.equal(h.saves, 0, "按取消不可呼叫 save_config");
  assert.deepEqual(h.config, beforeConfig, "按取消不可修改設定");
  assert.equal(h.app.state.inewsCfg.server, "127.0.0.1", "按取消不可修改畫面設定");
  assert.equal(h.windowRoom, "roomA", "按取消不可切換協作視窗");
  assert.equal(h.openAttempts, openBefore, "按取消不可呼叫 open_collab_window");

  // 改按確定：存檔並呼叫 syncCollabWindowIfChanged（切到 roomB，不破壞 4B P1-4）
  h.confirmAnswer = () => true;
  await h.importTemplate("roomB", { server: "new-inews.example", port: 2121, collab_url: "https://new.example.com/helper4" });
  assert.equal(h.confirms.length, 2);
  assert.equal(h.saves, 1, "按確定後應呼叫 save_config");
  assert.equal(h.config.inews.server, "new-inews.example");
  assert.equal(h.config.inews.port, 2121);
  assert.equal(h.config.inews.collab_url, "https://new.example.com/helper4");
  assert.equal(h.config.inews.collab_room, "roomB");
  assert.equal(h.windowRoom, "roomB", "確認後應呼叫 syncCollabWindowIfChanged 切換協作視窗");
  assert.ok(h.openAttempts > openBefore, "確認後應重開／切換協作視窗");
});
