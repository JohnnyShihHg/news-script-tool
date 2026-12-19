/**
 * 剪輯頁時間軸與播放器：縮圖／ch04 預覽／波形載入、指標拖曳與滾輪縮放、
 * `requestVideoFrameCallback` 格號確認、步驟進度條渲染與送出重剪需求。
 */
(function (root) {
  const App = (root.App = root.App || {});
  const S = App.state;
  const { invoke, convertFileSrc } = App.tauri;
  const L = window.AppLogic;
  const {
    el,
    escapeHtml,
    logDecision,
  } = App;

  function resetCutTimeline() {
    clearTimeout(S.cutWidenMediaTimer);
    S.cutWidenMediaTimer = null;
    S.cutEdit = null;
    S.cutEditKey = "";
    S.cutMediaSeq += 1;
    S.cutPv = null;
    S.cutThumbs = null;
    S.cutShownFrame = null;
    S.cutStopAtOut = false;
  }

  function syncCutEditForRecord(rec) {
    const editKey = `${S.cutSelected}|${rec.start}|${rec.end}`;
    if (editKey === S.cutEditKey) return;
    clearTimeout(S.cutWidenMediaTimer);
    S.cutWidenMediaTimer = null;
    S.cutEditKey = editKey;
    S.cutEdit = L.cutEditForRecord(rec);
    S.cutPlayer = rec.output ? "product" : "preview";
    S.cutPv = null;
    S.cutThumbs = null;
    S.cutShownFrame = null;
    S.cutStopAtOut = false;
    if (S.cutEdit) cutLoadMedia();
  }

  function scheduleCutWidenMedia() {
    clearTimeout(S.cutWidenMediaTimer);
    S.cutWidenMediaTimer = setTimeout(() => {
      S.cutWidenMediaTimer = null;
      if (S.cutEdit) cutLoadMedia();
    }, 400);
  }

  function cutLoadMedia() {
    clearTimeout(S.cutWidenMediaTimer);
    S.cutWidenMediaTimer = null;
    const edit = S.cutEdit;
    const day = L.cutDayKey(el("cutDate").value);
    const token = ++S.cutMediaSeq;
    const from = L.cutTimeOf(edit, edit.view.a);
    const to = L.cutTimeOf(edit, edit.view.b + 1);
    S.cutPv = { token, loading: true, asked: Date.now(), seconds: Math.round(to - from) };
    S.cutThumbs = { token, loading: true };
    invoke("cut_thumbs", { day, from, to, count: 24 })
      .then((r) => {
        if (S.cutThumbs?.token !== token) return;
        const items = (r.items || []).map((it) => ({
          url: convertFileSrc(`${r.dir}\\${it.file}`, "cutvideo"),
          f: Math.round((it.t - edit.origin) / L.CUT_FRAME),
        }));
        S.cutThumbs = { token, items };
        renderCutTimeline();
      })
      .catch((err) => {
        if (S.cutThumbs?.token !== token) return;
        S.cutThumbs = { token, error: String(err) };
        logDecision(`[剪輯] 縮圖失敗：${S.cutSelected}　${err}`);
        renderCutTimeline();
      });
    invoke("cut_preview", { day, from, to })
      .then((r) => {
        if (S.cutPv?.token !== token || !S.cutEdit) return;
        const map = L.cutPreviewMap(S.cutEdit, r);
        S.cutPv = {
          token,
          url: convertFileSrc(r.out, "cutvideo"),
          map,
          ready: false,
          shots: [],
          wave: "",
          source: r.source || "",
        };
        if (S.cutPlayer === "preview") cutUsePreview();
        renderCutTimeline();
        const slug = S.cutSelected;
        invoke("cut_marks", { clip: r.out })
          .then((m) => {
            if (S.cutPv?.token !== token) return;
            S.cutPv.shots = (m.cuts || []).map((c) => c + map.offset);
            S.cutPv.wave = m.wave ? convertFileSrc(m.wave, "cutvideo") : "";
            renderCutTimeline();
          })
          .catch((err) => logDecision(`[剪輯] 鏡頭切點／波形沒做出來：${slug}　${err}`));
      })
      .catch((err) => {
        if (S.cutPv?.token !== token) return;
        S.cutPv = { token, error: String(err) };
        logDecision(`[剪輯] ch04 預覽失敗：${S.cutSelected}　${err}`);
        renderCutTimeline();
      });
  }

  function cutWireTimeline(rec) {
    const video = el("cutVideo");
    S.cutPlayer = rec.output && !S.cutEdit?.rough ? "product" : "preview";
    if (rec.output) video.src = `${convertFileSrc(rec.output, "cutvideo")}?v=${encodeURIComponent(rec.finished || "")}`;
    if (L.cutShouldReattachPreview({ player: S.cutPlayer, pv: S.cutPv, mediaSeq: S.cutMediaSeq })) cutUsePreview();
    video.addEventListener("timeupdate", () => {
      if (S.cutPlayer !== "product" || !S.cutEdit || S.cutDrag) return;
      S.cutEdit = L.cutSetHead(S.cutEdit, S.cutEdit.baseIn + Math.floor(video.currentTime / L.CUT_FRAME));
      renderCutTimeline();
    });
    video.addEventListener("play", () => {
      el("cutPlayBtn").textContent = "❚❚";
      cutFollowPlayback(video);
    });
    video.addEventListener("pause", () => {
      S.cutStopAtOut = false;
      el("cutPlayBtn").textContent = "▶";
    });
    const toggle = () => (video.paused ? cutPlay(video) : video.pause());
    video.addEventListener("click", toggle);
    el("cutPlayBtn").addEventListener("click", toggle);
    el("cutShowProductBtn").addEventListener("click", () => cutUseProduct(rec));
    el("cutShowPreviewBtn").addEventListener("click", () => {
      if (L.cutShouldRetryPreview({ pv: S.cutPv, edit: S.cutEdit })) {
        S.cutPlayer = "preview";
        cutLoadMedia();
        renderCutTimeline();
        return;
      }
      cutUsePreview();
    });
    el("cutRecutBtn").addEventListener("click", () => cutSubmitRecut());
    el("cutUndoBtn").addEventListener("click", () => {
      S.cutEdit = { ...S.cutEdit, inF: S.cutEdit.baseIn, outF: S.cutEdit.baseOut, sel: "" };
      renderCutTimeline();
    });
    el("cutWidenBtn").addEventListener("click", () => {
      if (!L.cutCanWiden(S.cutEdit)) return;
      S.cutEdit = L.cutWiden(S.cutEdit);
      cutLoadMedia();
      renderCutTimeline();
    });
    const gotoTime = () => {
      const t = L.cutParseClock(el("cutGotoTime").value);
      if (t === null) {
        el("cutActionNote").textContent = "⚠ 時間格式看不懂，請輸入 13:22:16";
        return;
      }
      el("cutActionNote").textContent = "";
      S.cutEdit = L.cutEditMoveTo(S.cutEdit, t);
      S.cutPlayer = "preview";
      S.cutPv = null;
      S.cutThumbs = null;
      S.cutShownFrame = null;
      S.cutStopAtOut = false;
      cutLoadMedia();
      renderCutTimeline();
    };
    el("cutGotoBtn").addEventListener("click", gotoTime);
    el("cutGotoTime").addEventListener("keydown", (e) => {
      if (e.key === "Enter") gotoTime();
    });
    el("cutIo").addEventListener("click", (e) => {
      const btn = e.target.closest("[data-cut-jump]");
      if (!btn || !S.cutEdit) return;
      S.cutStopAtOut = false;
      const target = btn.dataset.cutJump === "in" ? S.cutEdit.inF : S.cutEdit.outF;
      S.cutEdit = L.cutSetHead(S.cutEdit, target);
      cutShowHead();
      el("cutTl")?.focus({ preventScroll: true });
    });

    const tl = el("cutTl");
    const ruler = el("cutTlRuler");
    const track = el("cutTlTrack");
    const grabAt = (e, rect) =>
      L.cutGrabTarget(S.cutEdit, {
        x: e.clientX - rect.left,
        y: e.clientY - rect.top,
        width: rect.width,
        rulerH: ruler.offsetHeight,
        trackTop: track.offsetTop,
        trackHeight: track.offsetHeight,
        hasCapsules: document.documentElement.dataset.theme === "warm-studio",
      });
    tl.addEventListener("pointerdown", (e) => {
      if (!S.cutEdit || e.button !== 0) return;
      S.cutStopAtOut = false;
      const rect = tl.getBoundingClientRect();
      const x = e.clientX - rect.left;
      const kind = grabAt(e, rect);
      const edgeX =
        kind === "in"
          ? L.cutPos(S.cutEdit.inF, S.cutEdit.zoom) * rect.width
          : kind === "out"
            ? L.cutPos(S.cutEdit.outF + 1, S.cutEdit.zoom) * rect.width
            : x;
      S.cutDrag = { kind, rect, startX: x, grabOffset: x - edgeX, moved: kind === "head" };
      S.cutEdit = { ...S.cutEdit, sel: kind === "head" ? "" : kind };
      tl.setPointerCapture(e.pointerId);
      tl.focus();
      tl.classList.add("dragging");
      tl.classList.toggle("over-edge", kind !== "head");
      if (kind === "head") {
        cutDragTo(x);
      } else {
        S.cutEdit = L.cutSetHead(S.cutEdit, kind === "in" ? S.cutEdit.inF : S.cutEdit.outF);
        cutSyncDragPlayback(kind);
        cutShowHead();
      }
    });
    tl.addEventListener("pointermove", (e) => {
      if (S.cutDrag) {
        const x = e.clientX - S.cutDrag.rect.left;
        if (!S.cutDrag.moved) {
          if (Math.abs(x - S.cutDrag.startX) <= 2) return;
          S.cutDrag.moved = true;
        }
        cutDragTo(x);
        return;
      }
      if (S.cutEdit) tl.classList.toggle("over-edge", grabAt(e, tl.getBoundingClientRect()) !== "head");
    });
    const end = () => {
      S.cutDrag = null;
      tl.classList.remove("dragging");
      renderCutTimeline();
    };
    tl.addEventListener("pointerup", end);
    tl.addEventListener("pointercancel", end);
    tl.addEventListener(
      "wheel",
      (e) => {
        if (!S.cutEdit) return;
        e.preventDefault();
        const rect = tl.getBoundingClientRect();
        const n = S.cutEdit.zoom.b - S.cutEdit.zoom.a + 1;
        if (e.ctrlKey) {
          const anchor = L.cutFrameAt(e.clientX - rect.left, rect.width, S.cutEdit.zoom);
          const res = L.cutWheelZoom(S.cutEdit, e.deltaY, anchor);
          S.cutEdit = res.edit;
          if (res.widened) scheduleCutWidenMedia();
        } else {
          const d = Math.abs(e.deltaX) > Math.abs(e.deltaY) ? e.deltaX : e.deltaY;
          S.cutEdit = L.cutPan(S.cutEdit, Math.sign(d) * Math.max(Math.round(n * 0.08), 1));
        }
        renderCutTimeline();
      },
      { passive: false },
    );
    renderCutTimeline();
  }

  function cutPlay(video) {
    S.cutStopAtOut = L.cutShouldStopAtOut(S.cutEdit, S.cutPlayer);
    video.play().catch((err) => {
      S.cutStopAtOut = false;
      el("cutActionNote").textContent = `⚠ 播不了：${err}`;
    });
  }

  function cutJumpPoints() {
    return S.cutPv?.shots || [];
  }

  function cutSyncDragPlayback(kind) {
    const video = el("cutVideo");
    const playing = !!(video && !video.paused);
    const st = L.cutDragPlaybackState(kind, S.cutEdit, { player: S.cutPlayer, playing });
    if (st.pause && playing) video.pause();
    S.cutStopAtOut = st.stopAtOut;
  }

  function cutDragTo(x) {
    if (S.cutDrag.kind === "in" || S.cutDrag.kind === "out") {
      const edge = S.cutDrag.kind;
      const f = L.cutEdgeFrameAt(edge, x - S.cutDrag.grabOffset, S.cutDrag.rect.width, S.cutEdit.zoom);
      S.cutEdit = L.cutSetEdge(S.cutEdit, edge, f);
      S.cutEdit = L.cutSetHead(S.cutEdit, edge === "in" ? S.cutEdit.inF : S.cutEdit.outF);
    } else {
      const f = L.cutFrameAt(x, S.cutDrag.rect.width, S.cutEdit.zoom);
      S.cutEdit = L.cutSetHead(S.cutEdit, f);
    }
    cutSyncDragPlayback(S.cutDrag.kind);
    cutShowHead();
  }

  function cutShowHead() {
    if (S.cutPlayer !== "preview") cutUsePreview();
    else cutSeekHead();
    renderCutTimeline();
  }

  function cutUseProduct(rec) {
    const video = el("cutVideo");
    if (!video || !rec.output) return;
    S.cutStopAtOut = false;
    S.cutPlayer = "product";
    delete video.dataset.src;
    video.src = `${convertFileSrc(rec.output, "cutvideo")}?v=${encodeURIComponent(rec.finished || "")}`;
    renderCutTimeline();
  }

  function cutUsePreview() {
    S.cutStopAtOut = false;
    S.cutPlayer = "preview";
    const video = el("cutVideo");
    if (!video || !S.cutPv?.url) {
      renderCutTimeline();
      return;
    }
    if (video.dataset.src === S.cutPv.url) {
      cutSeekHead();
      return;
    }
    const pv = S.cutPv;
    pv.ready = false;
    S.cutShownFrame = null;
    video.pause();
    video.dataset.src = pv.url;
    video.src = pv.url;
    video.addEventListener(
      "loadeddata",
      () => {
        if (S.cutPv !== pv) return;
        pv.ready = true;
        cutSeekHead();
      },
      { once: true },
    );
  }

  function cutSeekHead(retry = 1) {
    const video = el("cutVideo");
    if (!video || S.cutPlayer !== "preview" || !S.cutPv?.ready) return;
    const t = L.cutSeekTime(S.cutPv.map, S.cutEdit.head);
    if (t === null) {
      S.cutShownFrame = { want: S.cutEdit.head, got: null };
      renderCutTimeline();
      return;
    }
    const want = S.cutEdit.head;
    if (Math.abs(video.currentTime - t) < L.CUT_FRAME / 4 && S.cutShownFrame?.got === want) return;
    video.currentTime = t;
    if (typeof video.requestVideoFrameCallback !== "function") return;
    video.requestVideoFrameCallback((_now, meta) => {
      if (S.cutPlayer !== "preview" || S.cutEdit?.head !== want) return;
      const got = L.cutFrameOfMedia(S.cutPv.map, meta.mediaTime);
      S.cutShownFrame = { want, got };
      if (got !== want && retry > 0) {
        cutSeekHead(retry - 1);
        return;
      }
      if (got !== want) logDecision(`[剪輯] 預覽畫面格號對不上：要第 ${want} 格，畫面是第 ${got} 格（${S.cutSelected}）`);
      renderCutTimeline();
    });
  }

  /** App CSP 禁內嵌 style="…"，改由 data-left／data-width 套用 element.style。 */
  function placeByData(container) {
    for (const node of container.querySelectorAll("[data-left]")) {
      node.style.left = node.dataset.left;
      if (node.dataset.width) node.style.width = node.dataset.width;
    }
  }

  function renderCutTimeline() {
    const edit = S.cutEdit;
    if (!edit || !el("cutTl")) return;
    const win = edit.zoom;
    const pos = (f) => L.cutPos(f, win) * 100;
    const pct = (f) => `${pos(f).toFixed(4)}%`;
    const winSig = `${win.a}|${win.b}`;
    const width = el("cutTl").clientWidth || 450;

    const ruler = el("cutTlRuler");
    if (ruler.dataset.sig !== `${winSig}|${width}`) {
      ruler.dataset.sig = `${winSig}|${width}`;
      ruler.innerHTML = L.cutTicks(edit, width)
        .map((t) => `<span class="cut-tl-tick${t.major ? " major" : ""}" data-left="${(t.pos * 100).toFixed(3)}%">${escapeHtml(t.label)}</span>`)
        .join("");
      placeByData(ruler);
    }

    const strip = el("cutTlStrip");
    const thumbSig = `${S.cutThumbs?.items ? S.cutThumbs.token : S.cutThumbs?.error ? "err" : "wait"}|${winSig}`;
    if (strip.dataset.sig !== thumbSig) {
      strip.dataset.sig = thumbSig;
      if (S.cutThumbs?.items?.length) {
        const items = S.cutThumbs.items;
        strip.innerHTML = items
          .map((it, i) => {
            const next = i + 1 < items.length ? items[i + 1].f : edit.view.b + 1;
            return `<img alt="" src="${escapeHtml(it.url)}" data-left="${pct(it.f)}" data-width="${(pos(next) - pos(it.f)).toFixed(4)}%">`;
          })
          .join("");
        placeByData(strip);
      } else {
        strip.innerHTML = `<span class="cut-tl-wait">${S.cutThumbs?.error ? `縮圖失敗：${escapeHtml(S.cutThumbs.error)}` : "縮圖準備中…"}</span>`;
      }
    }

    const wave = el("cutTlWave");
    const waveSig = `${S.cutPv?.wave || ""}|${winSig}`;
    if (wave.dataset.sig !== waveSig) {
      wave.dataset.sig = waveSig;
      wave.innerHTML = S.cutPv?.wave
        ? `<img alt="" src="${escapeHtml(S.cutPv.wave)}" data-left="${pct(S.cutPv.map.offset)}" data-width="${(pos(S.cutPv.map.offset + S.cutPv.map.frames) - pos(S.cutPv.map.offset)).toFixed(4)}%">`
        : "";
      placeByData(wave);
    }

    const shotsEl = el("cutTlShots");
    const outerShots = L.cutOuterShots(edit, S.cutPv?.shots);
    const shotsSig = `${S.cutPv?.token || 0}|${outerShots.length}|${edit.inF}|${edit.outF}|${winSig}`;
    if (shotsEl.dataset.sig !== shotsSig) {
      shotsEl.dataset.sig = shotsSig;
      shotsEl.innerHTML = outerShots
        .filter((f) => f >= win.a && f <= win.b)
        .map((f) => `<span data-left="${pct(f)}"></span>`)
        .join("");
      placeByData(shotsEl);
    }

    const left = pct(edit.inF);
    const clipW = `${(pos(edit.outF + 1) - pos(edit.inF)).toFixed(4)}%`;
    const clip = el("cutTlClip");
    Object.assign(clip.style, { left, width: clipW });
    clip.classList.toggle("sel-in", edit.sel === "in");
    clip.classList.toggle("sel-out", edit.sel === "out");
    el("cutTlDimL").style.width = left;
    el("cutTlDimR").style.left = pct(edit.outF + 1);
    const headEl = el("cutTlHead");
    const headVisible = edit.head >= win.a && edit.head <= win.b;
    headEl.classList.toggle("hidden", !headVisible);
    if (headVisible) {
      const hL = pos(edit.head);
      const hR = Math.min(pos(edit.head + 1), 100);
      headEl.style.left = `${hL.toFixed(4)}%`;
      headEl.style.width = `${Math.max(hR - hL, 0).toFixed(4)}%`;
    }

    const edited = L.cutEdited(edit);
    const frames = edit.outF - edit.inF + 1;
    const inT = L.cutTimeOf(edit, edit.inF);
    el("cutTlLabel").textContent = `${S.cutSelected}　${(frames * L.CUT_FRAME).toFixed(2)}s`;
    el("cutTc").textContent = L.cutTimecode(L.cutTimeOf(edit, edit.head));
    el("cutIo").classList.toggle("cut-edited", edited);
    el("cutIo").innerHTML = `
      <button type="button" class="cut-io-jump" data-cut-jump="in" title="跳到起點（第 1 格）"><small>IN</small>${L.cutTimecode(inT)}</button>
      <button type="button" class="cut-io-jump" data-cut-jump="out" title="跳到終點（最後 1 格）"><small>OUT</small>${L.cutTimecode(L.cutTimeOf(edit, edit.outF))}</button>
      <span><small>DUR</small>${(frames * L.CUT_FRAME).toFixed(2)}s · ${frames}f</span>
      ${edited ? `<span class="cut-io-flag">已改，按「重新輸出影片」才生效</span>` : ""}`;
    el("cutMonitorSrc").textContent = S.cutPlayer === "preview" ? "ch04 預覽" : "成品";

    const req = L.cutRequestState(S.cutSelected, S.cutDay.pending, S.cutDay.results, Date.now());
    const busy = req.kind === "waiting" || req.kind === "stale";
    const mismatch = S.cutShownFrame && S.cutShownFrame.got !== null && S.cutShownFrame.got !== S.cutShownFrame.want;
    const recut = el("cutRecutBtn");
    recut.disabled = !edited || busy || mismatch;
    recut.classList.toggle("primary", edited && !busy && !mismatch);
    recut.title = busy ? "上一個重剪需求還在處理" : mismatch ? "預覽畫面的格號跟時間軸對不上，不能送出" : "用時間軸上的起訖重新輸出影片（舊成品搬到 舊版\\）";
    el("cutUndoBtn").disabled = !edited;
    const canWiden = L.cutCanWiden(edit);
    el("cutWidenBtn").disabled = !canWiden;
    el("cutWidenBtn").title = canWiden ? "時間軸前後各多 30 秒（起點錯很多時用）" : "已達預覽最大範圍上限（20 分鐘）";
    el("cutShowProductBtn").classList.toggle("active", S.cutPlayer === "product");
    el("cutShowPreviewBtn").classList.toggle("active", S.cutPlayer === "preview");
    el("cutFrameNote").textContent = L.cutFrameNote({ player: S.cutPlayer, pv: S.cutPv, shownFrame: S.cutShownFrame });
  }

  function renderCutRequestNote() {
    const node = el("cutRequestNote");
    const st = L.cutRequestState(S.cutSelected, S.cutDay.pending, S.cutDay.results, Date.now());
    if (node) {
      node.className = `cut-request-note cut-req-${st.kind}${st.kind === "none" ? " hidden" : ""}`;
      node.textContent = st.text;
    }
    const stepper = el("cutStepper");
    if (stepper) {
      const rec = S.cutDay.state[S.cutSelected];
      const review = S.cutDay.reviews[S.cutSelected];
      const showStepper = st.kind !== "none" || rec?.status === "等待中";
      if (!showStepper) {
        stepper.className = "cut-stepper-card hidden";
        stepper.innerHTML = "";
      } else {
        const p = L.cutProgressState(rec, review, st);
        stepper.className = `cut-stepper-card kind-${p.kind}`;
        const glyph = (state, i) =>
          state === "done" ? "✓" : state === "active" ? `<span class="cut-step-glyph">↻</span>` : state === "warn" || state === "error" ? "!" : String(i + 1);
        stepper.innerHTML = `
          <div class="cut-stepper-top">
            <div class="cut-stepper-steps">
              ${p.steps
                .map((s, i) => `<div class="cut-step-node step-${s.state}"><span class="cut-step-dot">${glyph(s.state, i)}</span><span class="cut-step-label">${escapeHtml(s.label)}</span></div>`)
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
    if (S.cutEdit) renderCutTimeline();
  }

  async function cutSubmitRecut() {
    if (!S.cutEdit || !L.cutEdited(S.cutEdit)) return;
    const slug = S.cutSelected;
    const day = L.cutDayKey(el("cutDate").value);
    const req = L.cutRequestOf(S.cutEdit);
    const rec = S.cutDay.state[slug];
    const range = `${L.cutClockText(req.start)}–${L.cutClockText(req.end)}（${req.frames} 格）`;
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
    await App.loadCutDay();
  }

  function cutLeaveOk() {
    if (!S.cutEdit || !L.cutEdited(S.cutEdit)) return true;
    return window.confirm(`「${S.cutSelected}」的起訖改了還沒按「重新輸出影片」，要放棄修改嗎？`);
  }

  function cutFollowPlayback(video) {
    if (S.cutPlayer !== "preview" || typeof video.requestVideoFrameCallback !== "function") return;
    const step = (_now, meta) => {
      if (S.cutPlayer !== "preview" || video.paused || !S.cutEdit || !S.cutPv?.map) return;
      if (S.cutDrag || video.seeking) {
        video.requestVideoFrameCallback(step);
        return;
      }
      const got = L.cutFrameOfMedia(S.cutPv.map, meta.mediaTime);
      if (L.cutHitOutStop(S.cutEdit, got, S.cutStopAtOut)) {
        S.cutStopAtOut = false;
        video.pause();
        S.cutEdit = L.cutSetHead(S.cutEdit, S.cutEdit.outF);
        S.cutShownFrame = null;
        cutSeekHead();
        renderCutTimeline();
        return;
      }
      S.cutEdit = L.cutSetHead(S.cutEdit, got);
      S.cutShownFrame = { want: S.cutEdit.head, got: S.cutEdit.head };
      renderCutTimeline();
      video.requestVideoFrameCallback(step);
    };
    video.requestVideoFrameCallback(step);
  }

  function initCutTimeline() {
    document.addEventListener("keydown", (e) => {
      if (S.viewMode !== "cut" || !S.cutEdit || e.ctrlKey || e.altKey || e.metaKey) return;
      if (App.modalShown()) return;
      const a = document.activeElement;
      if (a && (a.isContentEditable || ["INPUT", "TEXTAREA", "SELECT"].includes(a.tagName))) return;
      const r = L.cutKey(S.cutEdit, e.key, e.shiftKey, cutJumpPoints());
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
      const moved = r.edit.head !== S.cutEdit.head;
      S.cutEdit = r.edit;
      if (moved) {
        cutSyncDragPlayback("head");
        cutShowHead();
      } else {
        renderCutTimeline();
      }
    });
  }

  Object.assign(App, {
    resetCutTimeline,
    syncCutEditForRecord,
    cutWireTimeline,
    renderCutTimeline,
    renderCutRequestNote,
    cutLeaveOk,
    initCutTimeline,
  });
})(window);
